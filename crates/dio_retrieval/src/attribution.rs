//! Non-model-visible retrieval attribution and lexical score evidence (§8/§11).

use serde::Serialize;

use dio_core::memory::{CharacterMemoryScope, MemoryId, RevisionId};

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
/// [`dio_core::scope::MemoryCandidate::text`], and carries no `SourceRef`,
/// raw source material, SQL, or database path. The type is intentionally
/// extensible so a future semantic backend can add fields without moving any
/// vector type into `dio_core`.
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
    /// Preview of the memory content (first 200 chars of visible_text).
    pub content_preview: String,
    /// Which retrieval path surfaced this Memory: "lexical" / "semantic" / "hybrid".
    pub source: String,
    /// Whether this candidate was filtered by the authority gate.
    pub was_filtered: bool,
    /// Reason for filtering, if `was_filtered` is true.
    pub filter_reason: Option<String>,
}

/// Redacted, frontend-safe representation of a [`RetrievalAttribution`].
///
/// The DTO strips every field the UI has no business seeing: MemoryId,
/// RevisionId, and SourceRef. `content_preview` is truncated to 200 chars.
/// `similarity` is `None` for lexical retrieval (no semantic score exists).
#[derive(Debug, Clone, Serialize)]
pub struct RetrievalAttributionDto {
    /// Memory content preview (first 200 chars).
    pub content_preview: String,
    /// Zero-based position in the deterministic result.
    pub position: usize,
    /// Semantic similarity score (None for lexical).
    pub similarity: Option<f32>,
    /// Lexical match count (inter).
    pub inter: usize,
    /// Query total gram count (q_total).
    pub q_total: usize,
    /// Retrieval source: "lexical" / "semantic" / "hybrid".
    pub source: String,
    /// Whether filtered by authority gate.
    pub was_filtered: bool,
    /// Filter reason, if filtered.
    pub filter_reason: Option<String>,
}

impl From<RetrievalAttribution> for RetrievalAttributionDto {
    fn from(attr: RetrievalAttribution) -> Self {
        Self {
            content_preview: attr.content_preview,
            position: attr.position as usize,
            similarity: None,
            inter: attr.score.inter as usize,
            q_total: attr.score.q_total as usize,
            source: attr.source,
            was_filtered: attr.was_filtered,
            filter_reason: attr.filter_reason,
        }
    }
}
