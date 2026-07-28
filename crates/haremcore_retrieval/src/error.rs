//! Typed retrieval errors (B6c1).
//!
//! These are **execution-integrity** failures, distinct from a normal
//! no-match result (which is an empty candidate set, not an error) and distinct
//! from the soft, recoverable degradation reported through
//! [`crate::diagnostic::RetrievalDiagnostic`]. A `RetrievalError` is only for
//! conditions the layer genuinely cannot represent or recover from at this
//! boundary.

use std::fmt;

use haremcore_core::memory::MemoryError;
use haremcore_core::B5bError;

/// A typed retrieval-layer failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RetrievalError {
    /// A backend read (through the [`ActiveMemoryHeadSource`] port) failed.
    ///
    /// Carries the underlying domain error so orchestration can decide whether
    /// to degrade to empty candidates plus a diagnostic. The user-facing
    /// diagnostic never exposes raw backend detail (SQL/paths).
    ///
    /// [`ActiveMemoryHeadSource`]: haremcore_core::memory::ActiveMemoryHeadSource
    Backend(MemoryError),

    /// A count derived from complete, untruncated input could not be represented
    /// in the fixed-width evidence type via **checked** conversion.
    ///
    /// This is a genuine, explicit typed failure — never a wrap, saturation, or
    /// silent alteration of retrieval. It does not truncate any input; it refuses
    /// to misreport an unrepresentable count. In practice it is unreachable for
    /// any realistic corpus.
    CountUnrepresentable {
        /// A short label for which count overflowed (developer diagnostic only).
        what: &'static str,
    },
}

impl fmt::Display for RetrievalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RetrievalError::Backend(e) => write!(f, "retrieval backend read failed: {e}"),
            RetrievalError::CountUnrepresentable { what } => {
                write!(f, "gram count '{what}' exceeds the evidence representation")
            }
        }
    }
}

impl std::error::Error for RetrievalError {}

impl From<MemoryError> for RetrievalError {
    fn from(e: MemoryError) -> Self {
        RetrievalError::Backend(e)
    }
}

/// A hard failure of the whole retrieve-and-render turn.
///
/// A recoverable backend read failure is **not** here — it is degraded to empty
/// candidates plus a [`crate::diagnostic::RetrievalDiagnostic`] and rendering
/// continues. Only a genuine B5b render error, or an unrepresentable-count
/// integrity failure, aborts the turn. A retrieval degradation never hides a
/// real render failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum B6cError {
    /// The authoritative B5b render pipeline failed.
    Render(B5bError),
    /// A non-degradable retrieval integrity failure (e.g. an unrepresentable
    /// count). Never a normal no-match and never a recoverable backend outage.
    Retrieval(RetrievalError),
}

impl fmt::Display for B6cError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            B6cError::Render(e) => write!(f, "render failed: {e}"),
            B6cError::Retrieval(e) => write!(f, "retrieval failed: {e}"),
        }
    }
}

impl std::error::Error for B6cError {}

impl From<B5bError> for B6cError {
    fn from(e: B5bError) -> Self {
        B6cError::Render(e)
    }
}
