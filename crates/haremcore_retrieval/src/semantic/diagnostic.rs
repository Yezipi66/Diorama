//! Typed, user-safe semantic degradation diagnostics (B6c2-α §6).
//!
//! Every semantic backend/integrity fault degrades the **whole** semantic branch
//! (never a single candidate) while the lexical branch and rendering continue.
//! Diagnostics never expose raw paths, model contents, stack traces, or sensitive
//! backend errors. A backend failure is **never** reported as "no semantic
//! result".

use crate::embedding::EmbeddingError;

/// A typed, user-safe semantic diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticDiagnostic {
    /// The backend could not be used at all (artifact missing/unreadable, runtime
    /// or tokenizer init failed).
    BackendUnavailable,
    /// The backend produced invalid output (non-finite vector/similarity, output
    /// count ≠ input count, query/document embed failure).
    BackendInvalidOutput,
    /// The backend/produced vectors violate the embedding contract (dimension or
    /// identity mismatch).
    ContractMismatch,
    /// One or more candidates changed between the two authoritative reads and were
    /// safely omitted (never injected as stale text).
    StaleCandidate,
}

impl SemanticDiagnostic {
    /// Classify an [`EmbeddingError`] into a user-safe branch diagnostic (§6).
    ///
    /// Detail-bearing variants are collapsed to a category; the raw message is
    /// dropped so no backend/path text can escape.
    pub fn from_embedding_error(e: &EmbeddingError) -> Self {
        match e {
            EmbeddingError::ArtifactUnavailable | EmbeddingError::RuntimeInit(_) => {
                SemanticDiagnostic::BackendUnavailable
            }
            EmbeddingError::QueryEmbedFailed(_)
            | EmbeddingError::DocumentEmbedFailed(_)
            | EmbeddingError::NonFiniteOutput
            | EmbeddingError::OutputCountMismatch { .. } => {
                SemanticDiagnostic::BackendInvalidOutput
            }
            EmbeddingError::DimensionMismatch { .. } | EmbeddingError::ContractMismatch => {
                SemanticDiagnostic::ContractMismatch
            }
        }
    }
}
