//! Embedding adapter seam (B6c2-α, SD-5).
//!
//! The **only** abstraction B6c2-β later swaps behind: a minimal, honest seam
//! limited to **metadata + `embed_query` + `embed_documents`**. It lives entirely
//! in `haremcore_retrieval` — no vector/embedding type ever enters
//! `haremcore_core`.
//!
//! The seam is deliberately asymmetric (`embed_query` vs `embed_documents`)
//! because real Chinese-capable models (e.g. e5) apply different `query:` /
//! `passage:` prefixes. Any such prefixing/templating is **backend-internal** and
//! is part of the backend's configuration identity ([`metadata::ConfigId`]), not
//! a mutation of caller text (JI-2: input text is read-only).

pub mod contract_v2;
pub mod metadata;
pub mod pooling;
pub mod stub;

#[cfg(feature = "semantic-onnx")]
pub mod real;

use std::fmt;

pub use metadata::EmbeddingMetadata;

/// A single embedding vector — a retrieval-local newtype over `f32` elements.
///
/// Carries its own dimension so callers can assert contract compatibility
/// without consulting the model. Guaranteed **finite** at construction through
/// [`Embedding::new_finite`]; a non-finite element is an integrity failure the
/// adapter surfaces as [`EmbeddingError::NonFiniteOutput`] rather than emitting a
/// silently-poisoned vector.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedding {
    values: Box<[f32]>,
}

impl Embedding {
    /// Build an embedding, rejecting any non-finite (`NaN`/`±∞`) element.
    pub fn new_finite(values: impl Into<Box<[f32]>>) -> Result<Self, EmbeddingError> {
        let values = values.into();
        if values.iter().any(|v| !v.is_finite()) {
            return Err(EmbeddingError::NonFiniteOutput);
        }
        Ok(Self { values })
    }

    /// The vector elements (all finite).
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// The embedding dimension.
    pub fn dimension(&self) -> usize {
        self.values.len()
    }
}

/// A typed, user-safe embedding-backend failure.
///
/// Every variant is a **degradable** semantic-branch failure (B6c2-α §6): the
/// orchestrator invalidates the semantic branch, keeps the lexical branch, emits
/// a typed diagnostic, and continues rendering. String payloads are user-safe —
/// they never carry raw filesystem paths, model bytes, or stack traces.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EmbeddingError {
    /// Model weights / tokenizer / config missing or unreadable.
    ArtifactUnavailable,
    /// Runtime or tokenizer initialization failed (opaque, user-safe).
    RuntimeInit(String),
    /// Embedding the query failed inside the backend.
    QueryEmbedFailed(String),
    /// Embedding a document batch failed inside the backend.
    DocumentEmbedFailed(String),
    /// A produced vector contained `NaN` or `±∞`.
    NonFiniteOutput,
    /// A produced vector's dimension disagreed with the contract.
    DimensionMismatch { expected: u32, actual: u32 },
    /// `embed_documents` returned a vector count ≠ the input count.
    OutputCountMismatch { expected: usize, actual: usize },
    /// The active backend metadata does not match a required contract tuple.
    ContractMismatch,
}

impl fmt::Display for EmbeddingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmbeddingError::ArtifactUnavailable => write!(f, "embedding artifact unavailable"),
            EmbeddingError::RuntimeInit(m) => write!(f, "embedding runtime init failed: {m}"),
            EmbeddingError::QueryEmbedFailed(m) => write!(f, "query embedding failed: {m}"),
            EmbeddingError::DocumentEmbedFailed(m) => write!(f, "document embedding failed: {m}"),
            EmbeddingError::NonFiniteOutput => write!(f, "embedding contained a non-finite value"),
            EmbeddingError::DimensionMismatch { expected, actual } => write!(
                f,
                "embedding dimension mismatch: expected {expected}, got {actual}"
            ),
            EmbeddingError::OutputCountMismatch { expected, actual } => write!(
                f,
                "embedding output count mismatch: expected {expected}, got {actual}"
            ),
            EmbeddingError::ContractMismatch => write!(f, "embedding contract mismatch"),
        }
    }
}

impl std::error::Error for EmbeddingError {}

/// The minimal embedding capability (SD-5).
///
/// Conceptually limited to three operations. Implementations are constructed by
/// the **caller** with a locally-configured model path (D-2): the trait never
/// opens, downloads, or hardcodes a model.
pub trait EmbeddingAdapter {
    /// Machine-checkable identity + configuration of this backend (O-3).
    ///
    /// Two backends are contract-compatible iff their metadata identity tuples
    /// are equal (see [`EmbeddingMetadata::contract_key`]). Filesystem paths are
    /// **never** part of identity.
    fn metadata(&self) -> &EmbeddingMetadata;

    /// Embed one query string (may apply a backend-internal query template).
    fn embed_query(&self, text: &str) -> Result<Embedding, EmbeddingError>;

    /// Embed a batch of document strings, returning **exactly one** vector per
    /// input, in input order.
    ///
    /// A count mismatch is an integrity failure ([`EmbeddingError::OutputCountMismatch`]).
    /// Determinism must hold regardless of batch size.
    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Embedding>, EmbeddingError>;
}
