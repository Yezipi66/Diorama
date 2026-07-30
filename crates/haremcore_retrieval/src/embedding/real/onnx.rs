//! ONNX Runtime backend spike for `multilingual-e5-small` (feature `semantic-onnx`).
//!
//! **UNVERIFIED**: written for the WSL runtime-selection spike (C-1); it is not
//! compiled by default and has never been executed in this sandbox. Exact `ort`
//! 2.x session/tensor calls are marked and must be validated against the pinned
//! crate version during the spike. The design contract, however, is fixed:
//!
//! - **fully offline**: the ONNX Runtime is bound from a caller-supplied local
//!   dynamic library ([`ONNXRUNTIME_DYLIB_ENV`]) via `ort`'s `load-dynamic`
//!   feature — nothing is ever downloaded at build or run time;
//! - the **caller** supplies the local model directory via
//!   [`E5_SMALL_MODEL_ENV`], kept separate from the runtime-library path; no path
//!   is ever hardcoded, downloaded, or logged;
//! - identity comes from **content** fingerprints of `model.onnx`,
//!   `tokenizer.json`, and `config.json` — never the path (O-3);
//! - e5 asymmetric prefixes: `query:` for queries, `passage:` for documents;
//! - mean pooling over the last hidden state, then **L2** normalization;
//! - every failure maps to a typed, user-safe [`EmbeddingError`] (§6) — raw
//!   backend/path detail never escapes.

use std::path::{Path, PathBuf};

use crate::embedding::metadata::{
    hex_sha256, ArtifactFingerprint, BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata,
    MaxSequencePolicy, Normalization, OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
};
use crate::embedding::{Embedding, EmbeddingAdapter, EmbeddingError};

/// Caller-supplied model directory for the e5-small spike (§8). Configuration,
/// not identity — the path is never printed in diagnostics.
pub const E5_SMALL_MODEL_ENV: &str = "HAREMCORE_E5_SMALL_MODEL_DIR";

/// Caller-supplied local ONNX Runtime dynamic library (`load-dynamic`). Kept
/// deliberately separate from the model directory: it locates the runtime, not
/// the model, and it is configuration — never identity, never logged.
pub const ONNXRUNTIME_DYLIB_ENV: &str = "HAREMCORE_ONNXRUNTIME_DYLIB";

const E5_QUERY_PREFIX: &str = "query: ";
const E5_PASSAGE_PREFIX: &str = "passage: ";
const E5_SMALL_DIMENSION: u32 = 384;

/// An offline ONNX-Runtime e5-small backend (spike).
pub struct OnnxE5SmallBackend {
    metadata: EmbeddingMetadata,
    tokenizer: tokenizers::Tokenizer,
    session: ort::session::Session,
    /// Loaded ONNX Runtime version, recorded as evaluation evidence where the
    /// runtime exposes it. `None` until the execution spike wires the query.
    runtime_version: Option<String>,
}

impl OnnxE5SmallBackend {
    /// Load the backend from the caller's environment: the model directory named
    /// by [`E5_SMALL_MODEL_ENV`] and the local ONNX Runtime dynamic library named
    /// by [`ONNXRUNTIME_DYLIB_ENV`].
    ///
    /// Returns [`EmbeddingError::ArtifactUnavailable`] when either variable is
    /// unset or its target is missing — the optional real-model tests turn this
    /// into an explicit *skip* notice rather than a failure, and the semantic
    /// orchestrator maps it to the `BackendUnavailable` degradation branch.
    pub fn from_env() -> Result<Self, EmbeddingError> {
        let dir =
            std::env::var(E5_SMALL_MODEL_ENV).map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        let dylib = std::env::var(ONNXRUNTIME_DYLIB_ENV)
            .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        Self::from_dir(Path::new(&dir), Path::new(&dylib))
    }

    /// Load the backend from an explicit caller-provided model directory and a
    /// caller-provided local ONNX Runtime dynamic library.
    ///
    /// Fully offline: the runtime is bound from `runtime_dylib` via `ort`'s
    /// `load-dynamic` feature before any session is created. A missing or invalid
    /// runtime library maps to [`EmbeddingError::ArtifactUnavailable`] /
    /// [`EmbeddingError::RuntimeInit`] — both degrade to `BackendUnavailable`.
    /// Nothing is ever downloaded.
    pub fn from_dir(dir: &Path, runtime_dylib: &Path) -> Result<Self, EmbeddingError> {
        // Offline runtime binding: fail as backend-unavailable if the caller's
        // ONNX Runtime library is absent — never attempt any download fallback.
        if !runtime_dylib.exists() {
            return Err(EmbeddingError::ArtifactUnavailable);
        }
        // Initialize ort from the caller-supplied dynamic library BEFORE creating
        // any Session (required by `load-dynamic`). The path is configuration, not
        // identity, and is never surfaced in diagnostics. `init_from` returns a
        // `Result<EnvironmentBuilder, _>` (the dylib bind can fail), so error-map
        // then `?`, then `.commit()` (which returns `bool`, not a `Result`).
        ort::init_from(runtime_dylib.to_string_lossy().as_ref())
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?
            .commit();

        let model_path = dir.join("model.onnx");
        let tokenizer_path = dir.join("tokenizer.json");
        let config_path = dir.join("config.json");
        for p in [&model_path, &tokenizer_path] {
            if !p.exists() {
                return Err(EmbeddingError::ArtifactUnavailable);
            }
        }

        // Content-based artifact fingerprint (O-3): logical role names, not paths.
        // The runtime dylib is deliberately excluded — it is the runtime, not the
        // model artifact, and its location is not part of model identity.
        let mut files = vec![
            ("model.onnx".to_string(), file_sha256(&model_path)?),
            ("tokenizer.json".to_string(), file_sha256(&tokenizer_path)?),
        ];
        if config_path.exists() {
            files.push(("config.json".to_string(), file_sha256(&config_path)?));
        }
        let artifact_fingerprint = ArtifactFingerprint::from_files(&files);

        // UNVERIFIED: exact ort/tokenizers constructors to confirm during spike.
        let tokenizer = tokenizers::Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;
        let session = ort::session::Session::builder()
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?
            .commit_from_file(&model_path)
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;

        // Best-effort ONNX Runtime version capture for evaluation evidence. The
        // concrete query is wired during the execution spike; honest `None` until
        // then rather than a fabricated value.
        let runtime_version: Option<String> = None;

        let config = EmbeddingConfigDescriptorV1 {
            pooling: Pooling::Mean,
            normalization: Normalization::L2,
            query_prefix: E5_QUERY_PREFIX.to_string(),
            document_prefix: E5_PASSAGE_PREFIX.to_string(),
            tokenizer_id: "intfloat/multilingual-e5-small".to_string(),
            tokenizer_revision: "unverified-spike".to_string(),
            tokenizer_artifact_id: "tokenizer.json".to_string(),
            // Model-native limit, recorded honestly as model behavior (§3.3),
            // not a HaremCore product limit.
            max_sequence: MaxSequencePolicy::Fixed(512),
            truncation: TruncationBehavior::ModelDefault,
            padding: PaddingBehavior::LongestInBatch,
            output_element: OutputElement::F32,
            backend_options: Vec::new(),
        };
        let metadata = EmbeddingMetadata::new(
            BackendKind::Onnx,
            "intfloat/multilingual-e5-small",
            "unverified-spike",
            artifact_fingerprint,
            config,
            E5_SMALL_DIMENSION,
        );

        Ok(Self {
            metadata,
            tokenizer,
            session,
            runtime_version,
        })
    }

    /// The loaded ONNX Runtime version, when the runtime exposes it — recorded as
    /// evaluation evidence. `None` until the execution spike wires the query.
    pub fn runtime_version(&self) -> Option<&str> {
        self.runtime_version.as_deref()
    }

    /// Encode `prefix + text` → mean-pooled, L2-normalized vector.
    ///
    /// UNVERIFIED: tensor plumbing must be confirmed against the pinned `ort`
    /// version during the WSL spike.
    fn encode(&self, prefix: &str, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        let input = format!("{prefix}{text}");
        let enc = self
            .tokenizer
            .encode(input, true)
            .map_err(|e| EmbeddingError::QueryEmbedFailed(safe_msg(&e.to_string())))?;
        let _ids = enc.get_ids();
        let _mask = enc.get_attention_mask();

        // UNVERIFIED spike region — run the session, mean-pool the last hidden
        // state using the attention mask, then L2-normalize. Left as an explicit
        // integrity failure until the WSL spike wires the concrete ort tensors.
        let _ = &self.session;
        Err(EmbeddingError::RuntimeInit(
            "onnx spike not yet wired (run in WSL)".into(),
        ))
    }

    /// The directory-relative artifact roles this backend fingerprints.
    pub fn artifact_paths(dir: &Path) -> Vec<PathBuf> {
        vec![
            dir.join("model.onnx"),
            dir.join("tokenizer.json"),
            dir.join("config.json"),
        ]
    }
}

impl EmbeddingAdapter for OnnxE5SmallBackend {
    fn metadata(&self) -> &EmbeddingMetadata {
        &self.metadata
    }

    fn embed_query(&self, text: &str) -> Result<Embedding, EmbeddingError> {
        let v = self.encode(E5_QUERY_PREFIX, text)?;
        if v.len() as u32 != self.metadata.dimension {
            return Err(EmbeddingError::DimensionMismatch {
                expected: self.metadata.dimension,
                actual: v.len() as u32,
            });
        }
        Embedding::new_finite(v)
    }

    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Embedding>, EmbeddingError> {
        let mut out = Vec::with_capacity(texts.len());
        for t in texts {
            let v = self.encode(E5_PASSAGE_PREFIX, t)?;
            if v.len() as u32 != self.metadata.dimension {
                return Err(EmbeddingError::DimensionMismatch {
                    expected: self.metadata.dimension,
                    actual: v.len() as u32,
                });
            }
            out.push(Embedding::new_finite(v)?);
        }
        if out.len() != texts.len() {
            return Err(EmbeddingError::OutputCountMismatch {
                expected: texts.len(),
                actual: out.len(),
            });
        }
        Ok(out)
    }
}

/// SHA-256 of a file's content (identity), mapping IO errors to a user-safe type.
fn file_sha256(path: &Path) -> Result<String, EmbeddingError> {
    let bytes = std::fs::read(path).map_err(|_| EmbeddingError::ArtifactUnavailable)?;
    Ok(hex_sha256(&bytes))
}

/// Reduce a backend error string to a user-safe, path-free token.
fn safe_msg(_raw: &str) -> String {
    // Never surface raw backend text (may contain paths/model detail).
    "backend error".to_string()
}
