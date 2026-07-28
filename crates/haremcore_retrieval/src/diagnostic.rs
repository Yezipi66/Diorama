//! Typed retrieval degradation diagnostics (§12).
//!
//! Deliberately **separate** from `haremcore_core`'s projection / attribution /
//! B5b diagnostics: a retrieval degradation must never be confused with a
//! projection outcome or a render error. A no-match result carries **no**
//! diagnostic (it is normal); a diagnostic is emitted only for a recoverable
//! backend/retrieval failure that degraded the result to empty candidates while
//! rendering continued.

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
}
