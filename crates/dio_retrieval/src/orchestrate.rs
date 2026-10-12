//! B6c1 retrieve-and-render orchestration (§10/§12).
//!
//! This is the only place that ties the neutral Active Head port to the
//! authoritative B5b render pipeline. It:
//!
//! 1. prepares the lexical query from the immutable current user input;
//! 2. reads **all** Active heads for the query scope and matches them
//!    (complete set — no top-k, no truncation);
//! 3. renders the identities stored in each matched body into the names the
//!    cast currently gives them, omitting any body that cannot be rendered;
//! 4. projects the complete matched set into model-visible candidates;
//! 5. builds non-model-visible attribution with final deterministic positions;
//! 6. injects the candidates through
//!    [`render_binding_with_memory_candidates`], reusing the single B5b pipeline.
//!
//! Rendering happens **before** projection and attribution, not after: a body
//! that cannot be rendered is dropped from the matched set itself, so the
//! candidate list and the attribution positions describe the same set. Doing it
//! one step later would leave attribution numbering a set the model never saw.
//!
//! A recoverable backend read failure degrades to **empty candidates + a typed
//! [`RetrievalDiagnostic`]**, and rendering continues; it is never reported as
//! "no matches" and never hides a genuine B5b render error. This layer never
//! opens or instantiates a concrete Store — the caller supplies an
//! [`ActiveMemoryHeadSource`] implementation.

use dio_core::memory::ActiveMemoryHeadSource;
use dio_core::placeholder::{expand_for_model, PlaceholderError};
use dio_core::scope::MemoryCandidate;
use dio_core::turn_render::{render_binding_with_memory_and_role_world, TurnInputs, TurnRender};
use dio_core::{axes::Annotated, CharacterCard, CharacterId, NameSource, SessionKernel};

use crate::attribution::RetrievalAttribution;
use crate::diagnostic::RetrievalDiagnostic;
use crate::error::{B6cError, RetrievalError};
use crate::lexical;
use crate::project;
use crate::query::RetrievalQuery;
use crate::rank::{self, RetrievedMemory};

/// The outcome of one B6c1 turn: the authoritative render plus the
/// non-model-visible retrieval attribution and any degradation diagnostics.
#[derive(Debug, Clone)]
pub struct B6cTurnOutcome {
    /// The B5b render result (unchanged semantics).
    pub render: TurnRender,
    /// Non-model-visible attribution for **every** matched candidate.
    pub attributions: Vec<RetrievalAttribution>,
    /// Typed retrieval diagnostics; empty on both success and normal no-match.
    pub retrieval_diagnostics: Vec<RetrievalDiagnostic>,
}

/// Truncate a string to at most `max_chars` characters (Unicode-safe).
fn preview(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Build attribution for the complete, already-sorted matched set.
///
/// `position` is zero-based and derived **only** from the final `Vec` order via
/// checked conversion — never stored before sorting.
fn build_attributions(
    matches: &[RetrievedMemory],
) -> Result<Vec<RetrievalAttribution>, RetrievalError> {
    let mut out = Vec::with_capacity(matches.len());
    for (i, m) in matches.iter().enumerate() {
        let position = u64::try_from(i).map_err(|_| RetrievalError::CountUnrepresentable {
            what: "attribution_position",
        })?;
        out.push(RetrievalAttribution {
            memory: m.memory.clone(),
            revision: m.revision.clone(),
            scope: m.scope.clone(),
            position,
            score: m.score,
            content_preview: preview(&m.visible_text, 200),
            source: "lexical".to_string(),
            was_filtered: false,
            filter_reason: None,
        });
    }
    Ok(out)
}

/// Render every matched body into the form the model reads, dropping the ones
/// that refuse.
///
/// Takes the matched set by value and returns the kept subset with each
/// `visible_text` replaced by its rendered form, so everything downstream --
/// projection *and* attribution -- sees exactly the text the model will see.
///
/// The model view is `{{char_00000002:苏晚}}`, not a bare name. Retrieval,
/// dedup and relationship updates all resolve by id, and this is the one place
/// the ids reach the prompt: replacing them with names here would be invisible
/// in the output and permanent in the behaviour. Embedding does not go through
/// this function — the semantic index embeds stored bodies, not model-visible
/// text — so nothing that searches by name is affected by the braces.
///
/// The one place a memory body's references are rewritten for the model.
///
/// An optional backend may change *which* memories are found. It must never
/// change what a found memory *says*. When the semantic path skipped this and
/// handed the raw body on, installing an embedding model silently swapped the
/// output of `recall` — legacy `{{char:ID}}` spellings reached the model
/// unrewritten, and a renamed character's old name survived in every memory
/// written before the rename. Both paths now go through here, so a user's
/// retrieval quality is a performance decision and not a correctness one.
pub fn render_identity<N>(text: &str, names: &N) -> Result<String, PlaceholderError>
where
    N: NameSource + ?Sized,
{
    expand_for_model(text, names)
}

/// A body that cannot be rendered is omitted rather than repaired or passed
/// through raw: injecting `{{...}}` would hand the model machinery it
/// cannot read, and guessing at a repair would put words in a character's
/// mouth. The omission is reported, never silent.
pub fn render_identities<N>(
    matches: Vec<RetrievedMemory>,
    names: &N,
    diagnostics: &mut Vec<RetrievalDiagnostic>,
) -> Vec<RetrievedMemory>
where
    N: NameSource + ?Sized,
{
    let mut kept = Vec::with_capacity(matches.len());
    for mut m in matches {
        match render_identity(&m.visible_text, names) {
            Ok(text) => {
                m.visible_text = text;
                kept.push(m);
            }
            Err(reason) => diagnostics.push(RetrievalDiagnostic::UnrenderableCandidate {
                memory: m.memory,
                revision: m.revision,
                reason,
            }),
        }
    }
    kept
}

/// The outcome of one retrieval pass: candidates, attribution, and diagnostics.
pub type RetrievalCandidatesOutcome = (
    Vec<Annotated<MemoryCandidate>>,
    Vec<RetrievalAttribution>,
    Vec<RetrievalDiagnostic>,
);

/// Retrieve scope-bound lexical candidates **without** rendering.
///
/// This is the minimal public retrieval entry shared by `recall` and `chat`:
/// it prepares the lexical query, reads **all** Active heads for the query
/// scope, matches them (complete set — no top-k, no truncation), renders the
/// identities stored in each matched body into the names the cast currently
/// gives them, projects the complete matched set into model-visible
/// [`Annotated<MemoryCandidate>`]s, and builds non-model-visible attribution.
///
/// The caller owns rendering: `recall` renders through the B5b pipeline
/// itself, while `chat` injects the candidates into its own
/// [`render_binding_with_memory_candidates`] call. Neither path duplicates the
/// retrieval implementation.
///
/// `query.current_user_input` is read-only and is never rewritten, compressed,
/// or replaced. `names` is the cast the stored identities are read through
/// ([`NameSource`], not a card library).
///
/// A recoverable backend read failure degrades to **empty candidates + a typed
/// [`RetrievalDiagnostic`]**; a non-degradable integrity failure aborts with
/// [`B6cError::Retrieval`].
///
/// Matching still runs on the **stored** body, so a query naming a character
/// does not match a memory that stores that character as an id. That gap is
/// older than this function and is not closed here.
pub fn retrieve_candidates<S, N>(
    source: &S,
    names: &N,
    query: &RetrievalQuery,
) -> Result<RetrievalCandidatesOutcome, B6cError>
where
    S: ActiveMemoryHeadSource + ?Sized,
    N: NameSource + ?Sized,
{
    let grams = lexical::prepare_query(&query.current_user_input).map_err(B6cError::Retrieval)?;

    let mut retrieval_diagnostics = Vec::new();
    let (candidates, attributions) = match rank::matched_candidates(source, &query.scope, &grams) {
        Ok(matches) => {
            let matches = render_identities(matches, names, &mut retrieval_diagnostics);
            let candidates = project::project_all(&matches);
            let attributions = build_attributions(&matches).map_err(B6cError::Retrieval)?;
            (candidates, attributions)
        }
        // Recoverable backend failure: degrade, but keep rendering.
        Err(RetrievalError::Backend(_)) => {
            retrieval_diagnostics.push(RetrievalDiagnostic::BackendUnavailable);
            (Vec::new(), Vec::new())
        }
        // Non-degradable integrity failure: abort the turn.
        Err(e @ RetrievalError::CountUnrepresentable { .. }) => {
            return Err(B6cError::Retrieval(e));
        }
    };

    Ok((candidates, attributions, retrieval_diagnostics))
}

/// Retrieve scope-bound lexical candidates and render one turn.
///
/// `query.current_user_input` is read-only and is never rewritten, compressed,
/// or replaced. The `inputs` carry the render-side current user input unchanged.
///
/// `names` is the cast the stored identities are read through. It is a
/// [`NameSource`], not a card library: this layer never learns what a card is,
/// where cards live, or how many there are. Supplying [`dio_core::NoNames`]
/// is legal and means every identity tombstones.
///
/// Matching still runs on the **stored** body, so a query naming a character
/// does not match a memory that stores that character as an id. That gap is
/// older than this function and is not closed here.
// `role_world` is the eighth argument, and this is the one that pushed it
// over. The sibling `retrieve_and_render_alpha` already carries the same allow
// for the same shape — a retrieval call that has grown a parameter per concern
// rather than a bag of options. A bag would hide which of these are load-bearing
// for a reader of a call site, and the call sites are where the role-world has
// to be visibly threaded, not hidden inside a struct a caller forgets to fill.
#[allow(clippy::too_many_arguments)]
pub fn retrieve_and_render<S, N>(
    source: &S,
    names: &N,
    query: &RetrievalQuery,
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
    role_world: Option<String>,
) -> Result<B6cTurnOutcome, B6cError>
where
    S: ActiveMemoryHeadSource + ?Sized,
    N: NameSource + ?Sized,
{
    let (candidates, attributions, retrieval_diagnostics) =
        retrieve_candidates(source, names, query)?;

    // Single authoritative B5b pipeline; a real render error is never masked.
    //
    // feat/worldview slice 5: `role_world` is threaded here rather than read
    // inside. `dio_retrieval` cannot see the role-world store — the dependency
    // runs the other way — so the caller reads it and passes it down. That keeps
    // this function honest about what it depends on instead of reaching for a
    // store it does not have.
    let render = render_binding_with_memory_and_role_world(
        kernel, character, card, inputs, candidates, role_world,
    )?;

    Ok(B6cTurnOutcome {
        render,
        attributions,
        retrieval_diagnostics,
    })
}


/// Persist attributions to the store if the store supports it.
///
/// This is called from the application layer after `retrieve_and_render`
/// completes, using the returned attributions and the turn_id.
pub fn persist_attributions(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    turn_id: &str,
    attributions: &[crate::attribution::RetrievalAttribution],
) -> Result<(), String> {
    for attr in attributions {
        let record = dio_store::sqlite::repo::RetrievalAttributionRecord {
            turn_id: turn_id.to_string(),
            memory_id: attr.memory.to_string(),
            revision_id: attr.revision.as_str().to_string(),
            session: attr.scope.session().as_str().to_string(),
            character: attr.scope.character().to_string(),
            position: attr.position,
            inter: attr.score.inter,
            q_total: attr.score.q_total,
            content_preview: attr.content_preview.clone(),
            source: attr.source.clone(),
            was_filtered: attr.was_filtered,
            filter_reason: attr.filter_reason.clone(),
        };
        repo.save_retrieval_attribution(turn_id, &record)?;
    }
    Ok(())
}
