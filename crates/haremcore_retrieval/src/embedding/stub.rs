//! Deterministic **stub** embedding backend (B6c2-α, JI-8).
//!
//! A test double for structural verification of the whole semantic pipeline
//! (adapter seam, two-read gate, degradation, provisional order, eval runner)
//! **without** a model or runtime. It is **never** a semantic claim: its
//! [`BackendKind`] is [`BackendKind::Stub`] and the completion gate (§10) refuses
//! to treat any stub result as real-model evidence.
//!
//! ## Determinism
//!
//! The vector is a fixed-dimension bag built from Unicode character bigrams,
//! each hashed (FNV-1a, no `HashMap` iteration, no randomness) into a bucket,
//! then **L2-normalized**. Identical text always yields identical bytes,
//! independent of batch size or call order (JI-3). Query and document use
//! distinct prefixes, exercising the asymmetric seam.
//!
//! A [`StubMode`] lets tests deterministically force each degradation-matrix
//! fault so §6 handling can be verified without a real backend.

use super::contract_v2::{
    ContractDescriptorV2, ContractProvenance, EffectiveEmbeddingContractV2,
    EmbeddingContractProvider, PreprocessingDescriptorV2,
};
use super::metadata::{
    ArtifactFingerprint, BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata,
    MaxSequencePolicy, Normalization, OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
};
use super::{Embedding, EmbeddingAdapter, EmbeddingError};

/// Stub embedding dimension (small, fixed).
pub const STUB_DIMENSION: u32 = 64;

const STUB_QUERY_PREFIX: &str = "query: ";
const STUB_DOCUMENT_PREFIX: &str = "passage: ";

/// Deterministic fault injection for exercising the §6 degradation matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StubMode {
    /// Normal deterministic embeddings.
    Healthy,
    /// Simulate a missing/unreadable artifact.
    ArtifactUnavailable,
    /// Simulate a runtime/tokenizer init failure.
    RuntimeInit,
    /// Fail query embedding only.
    QueryEmbedFailed,
    /// Fail document-batch embedding only.
    DocumentEmbedFailed,
    /// Emit a non-finite element (integrity failure).
    NonFinite,
    /// Emit a vector of the wrong dimension.
    WrongDimension,
    /// `embed_documents` drops one output (count mismatch).
    DropOneDocument,
}

/// A deterministic stub [`EmbeddingAdapter`].
#[derive(Debug, Clone)]
pub struct StubEmbeddingBackend {
    metadata: EmbeddingMetadata,
    contract: EffectiveEmbeddingContractV2,
    mode: StubMode,
}

impl Default for StubEmbeddingBackend {
    fn default() -> Self {
        Self::new(StubMode::Healthy)
    }
}

impl StubEmbeddingBackend {
    /// Build a stub backend in the given [`StubMode`].
    pub fn new(mode: StubMode) -> Self {
        let config = EmbeddingConfigDescriptorV1 {
            pooling: Pooling::Mean,
            normalization: Normalization::L2,
            query_prefix: STUB_QUERY_PREFIX.to_string(),
            document_prefix: STUB_DOCUMENT_PREFIX.to_string(),
            tokenizer_id: "stub-char-bigram".to_string(),
            tokenizer_revision: "v1".to_string(),
            tokenizer_artifact_id: "stub".to_string(),
            max_sequence: MaxSequencePolicy::ModelNative,
            truncation: TruncationBehavior::None,
            padding: PaddingBehavior::None,
            output_element: OutputElement::F32,
            backend_options: Vec::new(),
        };
        // Stub identity is content-free: fixed synthetic fingerprint, never a path.
        let artifact_fingerprint =
            ArtifactFingerprint::from_files(&[("stub".to_string(), "stub".to_string())]);
        let metadata = EmbeddingMetadata::new(
            BackendKind::Stub,
            "haremcore-stub",
            "v1",
            artifact_fingerprint,
            config,
            STUB_DIMENSION,
        );
        // Contract v2: the stub reaches its identity through `test_only`, which
        // hard-wires `ContractClass::TestOnly` and the test-only compatibility
        // profile. There is no argument by which this call site could select a
        // production class or profile, so no stub identity can ever collide with
        // a production one -- even if every model-describing field above were
        // replaced with a real model's values.
        let contract = EffectiveEmbeddingContractV2::test_only(
            ArtifactFingerprint::from_files(&[("stub".to_string(), "stub".to_string())]),
            ContractDescriptorV2 {
                model_asset_identity: "haremcore-stub".to_string(),
                model_contract_version: "v1".to_string(),
                output_dimension: STUB_DIMENSION,
                tokenizer_compatibility_id: "stub-char-bigram@v1".to_string(),
                preprocessing: PreprocessingDescriptorV2 {
                    pooling: Pooling::Mean,
                    normalization: Normalization::L2,
                    query_prefix: STUB_QUERY_PREFIX.to_string(),
                    document_prefix: STUB_DOCUMENT_PREFIX.to_string(),
                    max_sequence: MaxSequencePolicy::ModelNative,
                    truncation: TruncationBehavior::None,
                    padding: PaddingBehavior::None,
                },
            },
        )
        .expect("the stub's fixed test-only contract is always valid");
        Self {
            metadata,
            contract,
            mode,
        }
    }

    /// Deterministic bag-of-bigrams embedding for `prefix + text`, L2-normalized.
    fn embed_text(&self, prefix: &str, text: &str, dim: usize) -> Vec<f32> {
        let mut acc = vec![0f32; dim];
        let combined: Vec<char> = prefix.chars().chain(text.chars()).collect();
        if combined.len() >= 2 {
            for w in combined.windows(2) {
                let mut s = String::new();
                s.push(w[0]);
                s.push(w[1]);
                let h = fnv1a(s.as_bytes());
                let idx = (h % dim as u64) as usize;
                acc[idx] += 1.0;
            }
        } else if let Some(&c) = combined.first() {
            let mut s = String::new();
            s.push(c);
            let idx = (fnv1a(s.as_bytes()) % dim as u64) as usize;
            acc[idx] += 1.0;
        }
        l2_normalize(&mut acc);
        acc
    }
}

impl EmbeddingContractProvider for StubEmbeddingBackend {
    fn effective_contract(&self) -> &EffectiveEmbeddingContractV2 {
        &self.contract
    }

    fn provenance(&self) -> ContractProvenance {
        // Diagnostics only -- never hashed into the identity.
        ContractProvenance::new().with("backend_kind", "stub")
    }
}

impl EmbeddingAdapter for StubEmbeddingBackend {
    fn metadata(&self) -> &EmbeddingMetadata {
        &self.metadata
    }

    fn embed_query(&self, text: &str) -> Result<Embedding, EmbeddingError> {
        match self.mode {
            StubMode::ArtifactUnavailable => return Err(EmbeddingError::ArtifactUnavailable),
            StubMode::RuntimeInit => {
                return Err(EmbeddingError::RuntimeInit("stub runtime init".into()))
            }
            StubMode::QueryEmbedFailed => {
                return Err(EmbeddingError::QueryEmbedFailed("stub query fault".into()))
            }
            _ => {}
        }
        let dim = self.metadata.dimension as usize;
        if self.mode == StubMode::WrongDimension {
            return Embedding::new_finite(vec![0f32; dim + 1]);
        }
        let mut v = self.embed_text(STUB_QUERY_PREFIX, text, dim);
        if self.mode == StubMode::NonFinite && !v.is_empty() {
            v[0] = f32::NAN;
        }
        Embedding::new_finite(v)
    }

    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Embedding>, EmbeddingError> {
        match self.mode {
            StubMode::ArtifactUnavailable => return Err(EmbeddingError::ArtifactUnavailable),
            StubMode::RuntimeInit => {
                return Err(EmbeddingError::RuntimeInit("stub runtime init".into()))
            }
            StubMode::DocumentEmbedFailed => {
                return Err(EmbeddingError::DocumentEmbedFailed("stub doc fault".into()))
            }
            _ => {}
        }
        let dim = self.metadata.dimension as usize;
        let mut out = Vec::with_capacity(texts.len());
        for (i, t) in texts.iter().enumerate() {
            if self.mode == StubMode::DropOneDocument && i + 1 == texts.len() && !texts.is_empty() {
                // Deterministically drop the final output to force a count mismatch.
                break;
            }
            if self.mode == StubMode::WrongDimension {
                out.push(Embedding::new_finite(vec![0f32; dim + 1])?);
                continue;
            }
            let mut v = self.embed_text(STUB_DOCUMENT_PREFIX, t, dim);
            if self.mode == StubMode::NonFinite && !v.is_empty() {
                v[0] = f32::INFINITY;
            }
            out.push(Embedding::new_finite(v)?);
        }
        Ok(out)
    }
}

/// FNV-1a 64-bit hash (deterministic, no randomness, no `HashMap`).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// L2-normalize in place; leaves an all-zero vector unchanged (still finite).
fn l2_normalize(v: &mut [f32]) {
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}
