//! Non-model-visible semantic & hybrid attribution (B6c2-α §9).
//!
//! Attribution is developer/debug provenance only — it is never rendered to the
//! model, never enters `MemoryCandidate::text`, and carries no raw source text.
//! It records ranking evidence for the three honest views (§5).

use haremcore_core::memory::{CharacterMemoryScope, MemoryId, RevisionId};

use crate::attribution::LexicalScoreEvidence;

/// Attribution for one entry of the **semantic ranked universe** (§5).
///
/// `similarity` is a finite cosine value and only a ranking signal — never a
/// thresholded "match" claim. `position` is the zero-based location in the
/// deterministic ranked universe, assigned after the authority gate.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SemanticAttribution {
    /// The ranked Memory.
    pub memory: MemoryId,
    /// The authoritative head Revision confirmed by the second read.
    pub revision: RevisionId,
    /// The owning scope.
    pub scope: CharacterMemoryScope,
    /// Zero-based position in the deterministic ranked universe (not quality).
    pub position: u64,
    /// Finite cosine similarity (ranking signal only, no threshold).
    pub similarity: f32,
}

/// Which retrieval path(s) surfaced a Memory in the provisional hybrid view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HybridSource {
    /// Present in both the lexical matched set and the semantic ranked universe.
    Both,
    /// Present only in the semantic ranked universe.
    SemanticOnly,
    /// Present only in the lexical matched set (retains B6c1 lexical order).
    LexicalOnly,
}

/// Attribution for one entry of the **provisional hybrid evaluation view** (§9,
/// O-2). This ordering is α-only and explicitly non-final (`provisional
/// evaluation ordering`); it must still pass the authority gate before injection.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct HybridAttribution {
    /// The Memory.
    pub memory: MemoryId,
    /// The authoritative head Revision confirmed by the second read.
    pub revision: RevisionId,
    /// The owning scope.
    pub scope: CharacterMemoryScope,
    /// Zero-based position in the provisional hybrid order.
    pub position: u64,
    /// Which path(s) surfaced this Memory.
    pub source: HybridSource,
    /// Finite cosine similarity when semantic evidence exists.
    pub semantic_similarity: Option<f32>,
    /// Lexical containment evidence when lexical evidence exists.
    pub lexical: Option<LexicalScoreEvidence>,
}

/// Why a semantically-ranked candidate was omitted at the authority gate (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmissionReason {
    /// No longer Active (Deprecated / SoftDeleted) at the second read.
    NoLongerActive,
    /// Absent from the second authoritative read entirely.
    Missing,
    /// Current head Revision differs from the embedded/scored Revision.
    HeadChanged,
}

/// A record of a semantically-ranked candidate omitted by the authority gate.
///
/// Preserved for evaluation transparency; stale text is **never** injected.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct AuthorityOmission {
    /// The omitted Memory.
    pub memory: MemoryId,
    /// The Revision that had been embedded/scored (now stale or gone).
    pub scored_revision: RevisionId,
    /// Why it was omitted.
    pub reason: OmissionReason,
}
