//! Complete matched-set retrieval: read → score → filter → dedup → sort (§7).
//!
//! There is **no** top-k, candidate-count ceiling, or truncation here.
//! `MemoryId`-based deduplication only guarantees one authoritative Memory
//! cannot appear twice — it is not a limit.

use std::collections::BTreeSet;

use haremcore_core::memory::{
    ActiveMemoryHeadSource, CharacterMemoryScope, LogicalSeq, MemoryId, RevisionId,
};

use crate::attribution::LexicalScoreEvidence;
use crate::error::RetrievalError;
use crate::lexical::{self, QueryGrams};

/// One matched Memory before projection to a model-visible candidate.
///
/// Holds retrieval identity, the complete visible head body, the containment
/// score evidence, and the deterministic tie-break `seq`. It deliberately does
/// **not** store a final list position — that is derived from the final sorted
/// `Vec` order in [`crate::orchestrate`] so it can never go stale before sorting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievedMemory {
    /// The matched Memory id.
    pub memory: MemoryId,
    /// The Memory's current head revision id.
    pub revision: RevisionId,
    /// The owning scope.
    pub scope: CharacterMemoryScope,
    /// The complete, untruncated head body — the model-visible candidate text.
    pub visible_text: String,
    /// The lexical containment evidence (coverage only, never quality).
    pub score: LexicalScoreEvidence,
    /// The head revision's logical sequence — deterministic tie-break only.
    pub seq: LogicalSeq,
}

/// Read all Active heads for the query scope, score them against the prepared
/// query, keep every match, deduplicate by `MemoryId`, and sort deterministically.
///
/// Order: **containment score descending → `LogicalSeq` ascending → `MemoryId`
/// ascending**. `LogicalSeq` is a deterministic tie-break only (not freshness /
/// relevance / importance). Returns the **complete** matched set.
///
/// A backend read failure is surfaced as [`RetrievalError::Backend`]; the
/// orchestration layer decides whether to degrade. An empty result is a normal
/// no-match, never an error.
pub fn matched_candidates<S: ActiveMemoryHeadSource + ?Sized>(
    source: &S,
    scope: &CharacterMemoryScope,
    query: &QueryGrams,
) -> Result<Vec<RetrievedMemory>, RetrievalError> {
    let heads = source.active_memory_heads_for(scope)?;

    let mut seen: BTreeSet<MemoryId> = BTreeSet::new();
    let mut matches: Vec<RetrievedMemory> = Vec::new();
    for head in heads {
        // Dedup by MemoryId (contract safeguard; the port yields one row per
        // Active Memory). Not a truncation.
        if !seen.insert(head.memory.clone()) {
            continue;
        }
        if let Some(score) = lexical::score_document(query, &head.content.body)? {
            matches.push(RetrievedMemory {
                memory: head.memory,
                revision: head.head,
                scope: head.scope,
                visible_text: head.content.body,
                score,
                seq: head.seq,
            });
        }
    }

    matches.sort_by(|a, b| {
        lexical::score_desc(&a.score, &b.score)
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.memory.cmp(&b.memory))
    });
    Ok(matches)
}
