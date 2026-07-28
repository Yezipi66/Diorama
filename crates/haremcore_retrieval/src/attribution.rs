//! Non-model-visible retrieval attribution and lexical score evidence (§8/§11).

use haremcore_core::memory::{CharacterMemoryScope, MemoryId, RevisionId};

/// The minimal evidence behind one lexical containment score (U-1).
///
/// Exactly the two counts the containment metric uses: `inter = |query ∩ doc|`
/// and `q_total = |query|`. The document gram count is **not** part of this
/// public contract — it participates in neither scoring nor ordering. Both
/// counts are derived from the complete, untruncated input via checked
/// conversion; the fixed `u32` width is an evidence representation, **not** a
/// product-level retrieval limit.
///
/// This score reflects **lexical coverage only** — never Memory quality,
/// importance, confidence, or semantic relevance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexicalScoreEvidence {
    /// `|query grams ∩ document grams|` (checked).
    pub inter: u32,
    /// `|query grams|` (checked; the containment denominator).
    pub q_total: u32,
}

/// Non-model-visible attribution for **every** matched candidate (not top-k).
///
/// Attribution is developer/debug provenance for the retrieval result; it is
/// never rendered to the model, never enters
/// [`haremcore_core::scope::MemoryCandidate::text`], and carries no `SourceRef`,
/// raw source material, SQL, or database path. The type is intentionally
/// extensible so a future semantic backend can add fields without moving any
/// vector type into `haremcore_core`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RetrievalAttribution {
    /// The matched Memory.
    pub memory: MemoryId,
    /// The Memory's current head revision.
    pub revision: RevisionId,
    /// The owning scope.
    pub scope: CharacterMemoryScope,
    /// Zero-based position in the final deterministic retrieval result.
    ///
    /// Assigned **only after** deduplication and final sorting, from the final
    /// `Vec` order (never stored before sorting). It means only "location in
    /// this deterministic result" — not quality, importance, confidence, or
    /// semantic rank.
    pub position: u64,
    /// The lexical containment evidence (coverage only).
    pub score: LexicalScoreEvidence,
}
