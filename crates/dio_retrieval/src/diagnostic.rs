//! Typed retrieval degradation diagnostics (§12).
//!
//! Deliberately **separate** from `dio_core`'s projection / attribution /
//! B5b diagnostics: a retrieval degradation must never be confused with a
//! projection outcome or a render error. A no-match result carries **no**
//! diagnostic (it is normal); a diagnostic is emitted only for a recoverable
//! backend/retrieval failure that degraded the result to empty candidates while
//! rendering continued.

use dio_core::memory::{MemoryId, RevisionId};
use dio_core::PlaceholderError;

/// A typed, user-safe retrieval diagnostic.
///
/// Values here never expose raw backend errors, SQL, or filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RetrievalDiagnostic {
    /// A recoverable backend/retrieval read failure occurred; retrieval degraded
    /// to empty candidates and rendering proceeded. This is **not** a "no
    /// matches" result — matches were simply not readable this turn.
    BackendUnavailable,
    /// One matched Memory's stored body could not be rendered into names, so
    /// the candidate was **omitted** rather than injected with its machinery
    /// showing.
    ///
    /// This is a per-candidate omission, not a branch failure: every other
    /// match still renders, and the attribution positions stay dense because
    /// the omission happens before they are assigned.
    ///
    /// The payload is the minimum a caller needs to point a user at the
    /// memory that needs fixing: which Memory, which revision, and what is
    /// wrong with which placeholder. It carries no prose from the body.
    UnrenderableCandidate {
        /// The Memory whose body could not be rendered.
        memory: MemoryId,
        /// The head revision that was read.
        revision: RevisionId,
        /// Why rendering refused, including the byte offset of the offender.
        reason: PlaceholderError,
    },
}
