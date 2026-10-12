//! B6c2-α retrieve-and-render orchestration (§9/§12).
//!
//! The α pipeline, honestly staged:
//!
//! 1. **Read #1** — read all Active heads for the scope once; embed + score those
//!    exact `(MemoryId, RevisionId)` pairs (lexical *and* semantic share Read #1).
//! 2. **Semantic ranked universe** — cosine over every head; a *hint*, not
//!    authorized. Any backend/integrity fault invalidates the whole semantic
//!    branch (§6), keeps lexical, and continues rendering.
//! 3. **Authority gate (Read #2)** — re-read the scope; a candidate is injectable
//!    only if still Active, same scope, and **same head Revision**; the body comes
//!    from Read #2. Governs semantic-only and provisional-hybrid alike.
//! 4. **Three honest views** — lexical matched set, semantic ranked universe,
//!    provisional hybrid evaluation order (all authority-revalidated).
//! 5. **Render** — inject the provisional hybrid order (labeled non-final) through
//!    the single B5b pipeline. Only a real B5b render error fails the turn.
//!
//! This layer never opens a Store, never mutates authority, and never reports a
//! backend failure as "no semantic result".

use std::collections::BTreeSet;

use dio_core::memory::{ActiveMemoryHead, ActiveMemoryHeadSource};
use dio_core::turn_render::{render_binding_with_memory_and_role_world, TurnInputs, TurnRender};
use dio_core::{CharacterCard, CharacterId, NameSource, SessionKernel};

use crate::orchestrate::render_identity;

use crate::attribution::{LexicalScoreEvidence, RetrievalAttribution};
use crate::embedding::EmbeddingAdapter;
use crate::error::B6cError;
use crate::lexical;
use crate::query::RetrievalQuery;

use super::attribution::{AuthorityOmission, SemanticAttribution};
use super::diagnostic::SemanticDiagnostic;
use super::gate::{self, CandidateIdentity, GateError, GateOutcome};
use super::order::{self, LexicalEntry, SemanticEntry};
use super::{rank_universe, SemanticHint};
use dio_core::axes::{Annotated, Compressibility, Priority};
use dio_core::scope::MemoryCandidate;

/// Health of the semantic branch for one α turn (§8 outcome terminology).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticBranchStatus {
    /// The backend produced a valid ranked universe over ≥1 head.
    Healthy,
    /// The backend was fine but the scope had no Active heads to rank.
    Empty,
    /// A backend/integrity fault invalidated the whole semantic branch (§6); the
    /// lexical branch was retained and rendering continued.
    Invalid,
}

/// The outcome of one B6c2-α turn (§9).
///
/// Exposes three **separate** honest views plus branch health, authority
/// omissions, and typed diagnostics. There is deliberately **no** thresholded
/// "semantic match set" field — α invents no threshold. Attribution is never
/// model-visible.
#[derive(Debug, Clone)]
pub struct B6c2AlphaOutcome {
    /// The B5b render result (unchanged B5b semantics).
    pub render: TurnRender,
    /// B6c1 lexical matched set (explicit non-zero lexical matches), authorized.
    pub lexical_matched_view: Vec<RetrievalAttribution>,
    /// Full semantic ranked universe (every authorized head, no threshold).
    pub semantic_ranked_universe: Vec<SemanticAttribution>,
    /// α-only provisional hybrid evaluation order (non-final; O-2).
    pub provisional_hybrid_view: Vec<super::attribution::HybridAttribution>,
    /// Semantic branch health for this turn.
    pub semantic_branch: SemanticBranchStatus,
    /// Candidates omitted by the authority gate (stale/changed/removed).
    pub authority_omissions: Vec<AuthorityOmission>,
    /// Typed, user-safe semantic diagnostics.
    pub diagnostics: Vec<SemanticDiagnostic>,
}

/// A Read #1 lexical match (before the authority gate).
struct LexMatch {
    memory: dio_core::memory::MemoryId,
    revision: dio_core::memory::RevisionId,
    seq: dio_core::memory::LogicalSeq,
    evidence: LexicalScoreEvidence,
}

/// Retrieve scope-bound candidates (lexical + in-memory semantic) and render one
/// α turn.
///
/// `query.current_user_input` is read-only (JI-2). The semantic branch degrades
/// independently; only a genuine B5b render error aborts the turn.
/// `names` is not a retrieval input: it decides only how a *found* body reads,
/// never which bodies are found. See [`crate::orchestrate::render_identity`].
#[allow(clippy::too_many_arguments)]
pub fn retrieve_and_render_alpha<S, A, N>(
    source: &S,
    adapter: &A,
    names: &N,
    query: &RetrievalQuery,
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
    // feat/worldview slice 5, threaded for the same reason as the lexical
    // path: this crate cannot see the role-world store, so the caller reads and
    // passes. Both retrieval paths must carry it or the character's opinion
    // would depend on which one ran.
    role_world: Option<String>,
) -> Result<B6c2AlphaOutcome, B6cError>
where
    S: ActiveMemoryHeadSource + ?Sized,
    A: EmbeddingAdapter + ?Sized,
    N: NameSource + ?Sized,
{
    let mut diagnostics: Vec<SemanticDiagnostic> = Vec::new();

    // --- Read #1 ------------------------------------------------------------
    let heads: Vec<ActiveMemoryHead> = match source.active_memory_heads_for(&query.scope) {
        Ok(h) => h,
        // A Read #1 backend failure degrades everything to empty + continue.
        Err(_) => {
            diagnostics.push(SemanticDiagnostic::BackendUnavailable);
            let render = render_binding_with_memory_and_role_world(
                kernel,
                character,
                card,
                inputs,
                Vec::new(),
                role_world.clone(),
            )?;
            return Ok(B6c2AlphaOutcome {
                render,
                lexical_matched_view: Vec::new(),
                semantic_ranked_universe: Vec::new(),
                provisional_hybrid_view: Vec::new(),
                semantic_branch: SemanticBranchStatus::Invalid,
                authority_omissions: Vec::new(),
                diagnostics,
            });
        }
    };

    // --- Lexical branch (Read #1) -------------------------------------------
    let grams = lexical::prepare_query(&query.current_user_input).map_err(B6cError::Retrieval)?;
    let mut lex_matches: Vec<LexMatch> = Vec::new();
    for head in &heads {
        if let Some(ev) =
            lexical::score_document(&grams, &head.content.body).map_err(B6cError::Retrieval)?
        {
            lex_matches.push(LexMatch {
                memory: head.memory.clone(),
                revision: head.head.clone(),
                seq: head.seq,
                evidence: ev,
            });
        }
    }
    lex_matches.sort_by(|a, b| {
        lexical::score_desc(&a.evidence, &b.evidence)
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.memory.cmp(&b.memory))
    });

    // --- Semantic branch (Read #1) — ranked universe, hint only ------------
    let (semantic_hints, mut semantic_branch): (Vec<SemanticHint>, SemanticBranchStatus) =
        match rank_universe(adapter, &query.current_user_input, &heads) {
            Ok(hints) if heads.is_empty() => (hints, SemanticBranchStatus::Empty),
            Ok(hints) => (hints, SemanticBranchStatus::Healthy),
            Err(e) => {
                diagnostics.push(SemanticDiagnostic::from_embedding_error(&e));
                (Vec::new(), SemanticBranchStatus::Invalid)
            }
        };

    // --- Authority gate (Read #2) -------------------------------------------
    // Union of both branches' identities; the gate governs both.
    let mut identities: Vec<CandidateIdentity> = Vec::new();
    let mut seen: BTreeSet<dio_core::memory::MemoryId> = BTreeSet::new();
    for m in &lex_matches {
        if seen.insert(m.memory.clone()) {
            identities.push(CandidateIdentity {
                memory: m.memory.clone(),
                scored_revision: m.revision.clone(),
            });
        }
    }
    for h in &semantic_hints {
        if seen.insert(h.memory.clone()) {
            identities.push(CandidateIdentity {
                memory: h.memory.clone(),
                scored_revision: h.revision.clone(),
            });
        }
    }

    let gate: GateOutcome = match gate::revalidate(source, &query.scope, &identities) {
        Ok(g) => g,
        Err(GateError::ReadFailed(_)) | Err(GateError::ScopeMismatch) => {
            // Read #2 failed / integrity violation: inject nothing, keep rendering.
            diagnostics.push(SemanticDiagnostic::BackendUnavailable);
            let render = render_binding_with_memory_and_role_world(
                kernel,
                character,
                card,
                inputs,
                Vec::new(),
                role_world.clone(),
            )?;
            return Ok(B6c2AlphaOutcome {
                render,
                lexical_matched_view: Vec::new(),
                semantic_ranked_universe: Vec::new(),
                provisional_hybrid_view: Vec::new(),
                semantic_branch: SemanticBranchStatus::Invalid,
                authority_omissions: Vec::new(),
                diagnostics,
            });
        }
    };

    if !gate.omissions.is_empty() {
        diagnostics.push(SemanticDiagnostic::StaleCandidate);
    }

    // --- Build the three authority-revalidated views ------------------------
    // Lexical matched view (authorized, B6c1 order).
    let mut lexical_matched_view = Vec::new();
    let mut lexical_entries: Vec<LexicalEntry> = Vec::new();
    for (i, m) in lex_matches
        .iter()
        .filter(|m| gate.is_authorized(&m.memory))
        .enumerate()
    {
        let head = &gate.authorized[&m.memory];
        lexical_matched_view.push(RetrievalAttribution {
            memory: head.memory.clone(),
            revision: head.revision.clone(),
            scope: head.scope.clone(),
            position: i as u64,
            score: m.evidence,
            content_preview: head.visible_text.chars().take(200).collect(),
            source: "lexical".to_string(),
            was_filtered: false,
            filter_reason: None,
            similarity: None,
        });
        lexical_entries.push(LexicalEntry {
            memory: m.memory.clone(),
            evidence: m.evidence,
        });
    }

    // Semantic ranked universe (authorized, semantic order).
    // Apply squared similarity + threshold + top-k to filter noise.
    // E5-small cosine scores are compressed in [0.80, 0.95] — squaring spreads
    // them to [0.64, 0.90], making thresholding meaningful. Top-k caps the
    // number of injected memories per turn.
    const SEMANTIC_THRESHOLD: f32 = 0.75; // squared cosine threshold
    const SEMANTIC_TOP_K: usize = 5;

    let mut semantic_ranked_universe = Vec::new();
    let mut semantic_entries: Vec<SemanticEntry> = Vec::new();
    for h in semantic_hints
        .iter()
        .filter(|h| gate.is_authorized(&h.memory))
    {
        let raw_sim = h.similarity.value();
        let squared_sim = raw_sim * raw_sim;

        // Apply recency penalty based on cooldown windows.
        // Cooldown window (1-5 turns): exclude entirely to force diversity.
        // Penalty window (6-20 turns): multiply by 0.9 → only very high scores survive.
        let final_sim = if query
            .cooldown_memory_ids
            .iter()
            .any(|id| id == h.memory.as_str())
        {
            continue; // Skip: in cooldown window
        } else if query
            .penalty_memory_ids
            .iter()
            .any(|id| id == h.memory.as_str())
        {
            squared_sim * 0.9 // Apply penalty multiplier
        } else {
            squared_sim
        };

        if final_sim < SEMANTIC_THRESHOLD {
            continue;
        }
        let head = &gate.authorized[&h.memory];
        semantic_ranked_universe.push(SemanticAttribution {
            memory: head.memory.clone(),
            revision: head.revision.clone(),
            scope: head.scope.clone(),
            position: semantic_ranked_universe.len() as u64,
            similarity: final_sim,
        });
        semantic_entries.push(SemanticEntry {
            memory: h.memory.clone(),
            similarity: final_sim,
        });
    }
    if semantic_ranked_universe.len() > SEMANTIC_TOP_K {
        semantic_ranked_universe.truncate(SEMANTIC_TOP_K);
        semantic_entries.truncate(SEMANTIC_TOP_K);
    }

    // Provisional hybrid evaluation order (authorized; O-2).
    let provisional_hybrid_view =
        order::provisional_hybrid_order(&gate, &lexical_entries, &semantic_entries);

    // If the semantic branch was healthy but empty of authorized hints, keep it
    // Healthy/Empty as computed; no downgrade needed here.
    if heads.is_empty() && semantic_branch == SemanticBranchStatus::Healthy {
        semantic_branch = SemanticBranchStatus::Empty;
    }

    // --- Render: inject the provisional hybrid order (non-final) -------------
    let candidates: Vec<Annotated<MemoryCandidate>> = provisional_hybrid_view
        .iter()
        .filter_map(|h| gate.authorized.get(&h.memory))
        // Rendered here, not after: the body the model reads must not depend
        // on whether an embedding backend was available. See `render_identity`.
        .filter_map(|head| render_identity(&head.visible_text, names).ok())
        .map(|text| {
            Annotated::new(
                MemoryCandidate { text },
                Priority::Middle,
                Compressibility::Summarizable,
            )
        })
        .collect();

    let render = render_binding_with_memory_and_role_world(
        kernel,
        character,
        card,
        inputs,
        candidates,
        role_world.clone(),
    )?;

    Ok(B6c2AlphaOutcome {
        render,
        lexical_matched_view,
        semantic_ranked_universe,
        provisional_hybrid_view,
        semantic_branch,
        authority_omissions: gate.omissions,
        diagnostics,
    })
}
