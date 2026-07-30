//! The neutral, authoritative Active-Head read port (B6c1 §4).
//!
//! [`ActiveMemoryHeadSource`] is a **read-only** capability that returns, for one
//! [`CharacterMemoryScope`], every `Active` Memory paired with its current Head
//! Revision content. It is deliberately **not** retrieval logic: it performs no
//! matching, ranking, top-k, embedding, or rendering. It exists so a retrieval
//! layer (B6c1) can read authoritative heads through a narrow contract without
//! expanding the mutating [`super::repository::CharacterMemoryRepository`] with
//! retrieval-specific behavior, and without any embedding/vector type entering
//! the pure-domain core.
//!
//! ## Contract
//!
//! - **Scope-bound only.** One explicit `CharacterMemoryScope`; no cross-scope,
//!   cross-Session, or global read (JI-7, MEMORY_SCOPE_SPEC §7.3).
//! - **Active only.** `Deprecated` / `SoftDeleted` Memories are excluded — they
//!   are omitted by *lifecycle*, which is a normal read filter.
//! - **Complete set.** Every Active Memory in the scope is returned; there is no
//!   count ceiling, `LIMIT`, or truncation (B6c1: complete matched-set semantics
//!   are decided one layer up; this layer never pre-truncates).
//! - **Deterministic read order.** `LogicalSeq` ascending, then [`MemoryId`]
//!   ascending. This is a *read* contract for determinism only — **not**
//!   relevance or recency; retrieval re-sorts by its own score afterwards.
//! - **Integrity is an error, never a silent omission (§4.1).** If an `Active`
//!   Memory's `head` does not resolve to a valid current Head Revision (dangling
//!   or mismatched head, i.e. corruption), the port returns a typed
//!   [`MemoryError::Backend`] — it never drops the row and never reports it as
//!   "no matches". Both the in-memory and SQLite implementations must behave
//!   equivalently.

use super::content::MemoryContent;
use super::error::MemoryResult;
use super::ids::MemoryId;
use super::ids::RevisionId;
use super::revision::LogicalSeq;
use super::scope::CharacterMemoryScope;

/// A neutral, authoritative read of one `Active` Memory's current Head (§4).
///
/// The minimal fields a lexical (or future semantic) retrieval layer needs: the
/// stable [`MemoryId`], the current head [`RevisionId`], the owning
/// [`CharacterMemoryScope`], the authoritative head [`MemoryContent`] (the
/// model-visible body source), and the [`LogicalSeq`] used as a deterministic
/// tie-break. No embedding, score, or provenance is present here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveMemoryHead {
    /// The stable memory id (survives revisions).
    pub memory: MemoryId,
    /// The current head revision id.
    pub head: RevisionId,
    /// The owning scope (one character inside one Session fact space).
    pub scope: CharacterMemoryScope,
    /// The authoritative current head content (complete, never truncated).
    pub content: MemoryContent,
    /// Logical creation order of the head revision — deterministic tie-break
    /// only, never interpreted as freshness/relevance/importance.
    pub seq: LogicalSeq,
}

/// The neutral, authoritative Active-Head read port (§4).
///
/// See the module docs for the full contract. Implemented by both the in-memory
/// reference repository (in this crate) and the SQLite store (in `haremcore_store`).
pub trait ActiveMemoryHeadSource {
    /// Read every `Active` Memory and its current Head for `scope`, in the
    /// deterministic read order `(seq asc, memory asc)`.
    ///
    /// Returns [`MemoryError::Backend`] on a head-integrity violation (§4.1);
    /// an empty `Vec` is the normal "no Active Memories" result, never an error.
    fn active_memory_heads_for(
        &self,
        scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>>;
}
