//! B6c1 retrieve-and-render orchestration (§10/§12).
//!
//! This is the only place that ties the neutral Active Head port to the
//! authoritative B5b render pipeline. It:
//!
//! 1. prepares the lexical query from the immutable current user input;
//! 2. reads **all** Active heads for the query scope and matches them
//!    (complete set — no top-k, no truncation);
//! 3. projects the complete matched set into model-visible candidates;
//! 4. builds non-model-visible attribution with final deterministic positions;
//! 5. injects the candidates through
//!    [`render_binding_with_memory_candidates`], reusing the single B5b pipeline.
//!
//! A recoverable backend read failure degrades to **empty candidates + a typed
//! [`RetrievalDiagnostic`]**, and rendering continues; it is never reported as
//! "no matches" and never hides a genuine B5b render error. This layer never
//! opens or instantiates a concrete Store — the caller supplies an
//! [`ActiveMemoryHeadSource`] implementation.

use haremcore_core::memory::ActiveMemoryHeadSource;
use haremcore_core::turn_render::{render_binding_with_memory_candidates, TurnInputs, TurnRender};
use haremcore_core::{CharacterCard, CharacterId, SessionKernel};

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
        });
    }
    Ok(out)
}

/// Retrieve scope-bound lexical candidates and render one turn.
///
/// `query.current_user_input` is read-only and is never rewritten, compressed,
/// or replaced. The `inputs` carry the render-side current user input unchanged.
pub fn retrieve_and_render<S: ActiveMemoryHeadSource + ?Sized>(
    source: &S,
    query: &RetrievalQuery,
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
) -> Result<B6cTurnOutcome, B6cError> {
    let grams =
        lexical::prepare_query(&query.current_user_input).map_err(B6cError::Retrieval)?;

    let mut retrieval_diagnostics = Vec::new();
    let (candidates, attributions) =
        match rank::matched_candidates(source, &query.scope, &grams) {
            Ok(matches) => {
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

    // Single authoritative B5b pipeline; a real render error is never masked.
    let render = render_binding_with_memory_candidates(kernel, character, card, inputs, candidates)?;

    Ok(B6cTurnOutcome {
        render,
        attributions,
        retrieval_diagnostics,
    })
}
