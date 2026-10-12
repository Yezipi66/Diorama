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
#[derive(Debug, Clone, PartialEq)]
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
    /// Semantic similarity score (None for lexical-only recall).
    ///
    /// Populated by the semantic retrieval orchestration layer when a cosine
    /// score is available. Lexical-only rows carry `None` — the truth about
    /// them, not a missing backfill.
    pub similarity: Option<f32>,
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
            similarity: attr.similarity,
            inter: attr.score.inter as usize,
            q_total: attr.score.q_total as usize,
            source: attr.source,
            was_filtered: attr.was_filtered,
            filter_reason: attr.filter_reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::{CharacterId, SessionId};

    fn test_scope() -> CharacterMemoryScope {
        CharacterMemoryScope::new(
            SessionId::new("test_session"),
            CharacterId::new("char_00000001"),
        )
    }

    fn test_attribution() -> RetrievalAttribution {
        RetrievalAttribution {
            memory: MemoryId::new("mem_00000001"),
            revision: RevisionId::new("rev_00000001"),
            scope: test_scope(),
            position: 0,
            score: LexicalScoreEvidence {
                inter: 5,
                q_total: 10,
            },
            content_preview: "Test memory content preview".to_string(),
            source: "lexical".to_string(),
            was_filtered: false,
            filter_reason: None,
            similarity: None,
        }
    }

    #[test]
    fn dto_converts_from_attribution() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        assert_eq!(dto.content_preview, "Test memory content preview");
        assert_eq!(dto.position, 0);
        assert_eq!(dto.inter, 5);
        assert_eq!(dto.q_total, 10);
        assert_eq!(dto.source, "lexical");
        assert!(!dto.was_filtered);
        assert!(dto.filter_reason.is_none());
    }

    #[test]
    fn dto_similarity_is_none_for_lexical() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        assert!(
            dto.similarity.is_none(),
            "similarity must be None for lexical retrieval"
        );
    }

    #[test]
    fn dto_serializes_to_json() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        let json = serde_json::to_string(&dto).expect("serializes");

        // Verify expected fields are present
        assert!(json.contains("\"content_preview\":\"Test memory content preview\""));
        assert!(json.contains("\"position\":0"));
        assert!(json.contains("\"inter\":5"));
        assert!(json.contains("\"q_total\":10"));
        assert!(json.contains("\"source\":\"lexical\""));
        assert!(json.contains("\"was_filtered\":false"));
        assert!(json.contains("\"similarity\":null"));
    }

    #[test]
    fn dto_does_not_contain_memory_id() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("mem_00000001"),
            "DTO must not leak MemoryId: {json}"
        );
    }

    #[test]
    fn dto_does_not_contain_revision_id() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("rev_00000001"),
            "DTO must not leak RevisionId: {json}"
        );
    }

    #[test]
    fn dto_does_not_contain_source_ref() {
        let attr = test_attribution();
        let dto = RetrievalAttributionDto::from(attr);

        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("SourceRef"),
            "DTO must not leak SourceRef: {json}"
        );
        assert!(
            !json.contains("source_ref"),
            "DTO must not leak source_ref: {json}"
        );
    }

    #[test]
    fn dto_with_filter_reason() {
        let mut attr = test_attribution();
        attr.was_filtered = true;
        attr.filter_reason = Some("HeadChanged".to_string());

        let dto = RetrievalAttributionDto::from(attr);

        assert!(dto.was_filtered);
        assert_eq!(dto.filter_reason.as_deref(), Some("HeadChanged"));
    }

    #[test]
    fn dto_with_semantic_source() {
        let mut attr = test_attribution();
        attr.source = "semantic".to_string();

        let dto = RetrievalAttributionDto::from(attr);

        assert_eq!(dto.source, "semantic");
        // Similarity still None for semantic source in basic From impl
        // (semantic similarity is set by semantic orchestration layer)
        assert!(dto.similarity.is_none());
    }

    #[test]
    fn dto_preserves_content_preview() {
        let mut attr = test_attribution();
        attr.content_preview = "A very long content preview that should be preserved as-is in the DTO without any truncation at this layer".to_string();

        let dto = RetrievalAttributionDto::from(attr);

        assert_eq!(
            dto.content_preview,
            "A very long content preview that should be preserved as-is in the DTO without any truncation at this layer"
        );
    }

    #[test]
    fn dto_position_converts_u64_to_usize() {
        let mut attr = test_attribution();
        attr.position = 42;

        let dto = RetrievalAttributionDto::from(attr);

        assert_eq!(dto.position, 42);
    }
}
