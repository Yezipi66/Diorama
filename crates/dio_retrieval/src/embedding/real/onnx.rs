//! ONNX Runtime backend spike for `multilingual-e5-small` (feature `semantic-onnx`).
//!
//! **VERIFIED (Hermes, 2026-08-21):** the ort 2.x tensor construction, session
//! run, and `f32` output extraction in [`Self::run_session`] executed against the
//! pinned crate (`ort = "=2.0.0-rc.13"`) and the real exported model
//! (`intfloat/multilingual-e5-small`, dim 384). Three fixtures (E1 chinese,
//! E2 paraphrase, E3 contamination) all produced `EVIDENCE` with the expected
//! `dim=384` — so the constructors and API points below are exercised, not
//! merely compiled. The design contract is fixed:
//!
//! - **fully offline**: the ONNX Runtime is bound from a caller-supplied local
//!   dynamic library ([`E5_SMALL_MODEL_ENV`]) via `ort`'s `load-dynamic`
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

// Re-export from sibling modules for backward compatibility.
pub use super::backend::{
    OnnxBgeSmallZhBackend, OnnxE5SmallBackend, OnnxModelSpec, BGE_SMALL_ZH_DIMENSION,
    BGE_SMALL_ZH_MODEL_ENV, BGE_SMALL_ZH_MODEL_REVISION, BGE_SMALL_ZH_UNVERIFIED_SLOT,
    E5_SMALL_DIMENSION, E5_SMALL_MODEL_ENV, E5_SMALL_MODEL_REVISION, E5_SMALL_TOKENIZER_REVISION,
    ONNXRUNTIME_DYLIB_ENV,
};
pub use super::tensor_io::{ModelIoContract, TensorSpec};

use crate::embedding::pooling::{pool_normalize_validate_with, PoolError};
use crate::embedding::real::tensor_io::{classify_input, InputRole};
use crate::embedding::{Embedding, EmbeddingAdapter, EmbeddingError};

/// Reduce a backend error string to a user-safe, path-free token.
pub(crate) fn safe_msg(_raw: &str) -> String {
    // Never surface raw backend text (may contain paths/model detail).
    "backend error".to_string()
}

/// Map a model-free [`PoolError`] onto a typed, user-safe [`EmbeddingError`].
fn map_pool_err(e: PoolError) -> EmbeddingError {
    match e {
        PoolError::NonFinite => EmbeddingError::NonFiniteOutput,
        PoolError::DimensionMismatch { expected, actual } => EmbeddingError::DimensionMismatch {
            expected: expected as u32,
            actual: actual as u32,
        },
        PoolError::CountMismatch { expected, actual } => {
            EmbeddingError::OutputCountMismatch { expected, actual }
        }
        PoolError::ShapeMismatch { .. } | PoolError::EmptyShape | PoolError::ZeroMaskRow { .. } => {
            EmbeddingError::DocumentEmbedFailed("invalid model output shape".to_string())
        }
    }
}

/// Re-categorize a batch-encode error into the query-embed category for the
/// single-query path (the batch path labels failures document-side by default).
fn map_query_err(e: EmbeddingError) -> EmbeddingError {
    match e {
        EmbeddingError::DocumentEmbedFailed(m) => EmbeddingError::QueryEmbedFailed(m),
        other => other,
    }
}

// --- Embedding computation methods on OnnxE5SmallBackend ---

impl OnnxE5SmallBackend {
    /// Tokenize `prefix + text` for every input and build **batched**, longest-
    /// in-batch-padded `input_ids` and `attention_mask` matrices (row-major
    /// `[batch, seq]`, `i64`).
    ///
    /// Delegates to [`tokenizer::TokenizerWrapper::build_batch_inputs`].
    pub(super) fn build_batch_inputs(
        &self,
        prefix: &str,
        texts: &[&str],
    ) -> Result<(Vec<i64>, Vec<i64>, usize, usize), EmbeddingError> {
        self.tokenizer.build_batch_inputs(prefix, texts)
    }

    /// Encode a batch of `prefix + text` → mean-pooled, L2-normalized, validated
    /// row vectors, in input order (Plan §C).
    ///
    /// The deterministic reduction (mask-aware mean pooling → L2 normalization →
    /// finite/dimension/count validation) is the model-free
    /// [`crate::embedding::pooling`] path, unit-tested under default CI. Tensors
    /// are bound by **discovered** input names (`inspect_io`), never hardcoded.
    ///
    /// VERIFIED (Hermes 2026-08-21, `evaluation_real` with env): the `ort` 2.x
    /// tensor construction, session run, and `f32` output extraction executed on
    /// the real exported model (dim 384) across three fixtures.
    ///
    /// Known residual risk, NOW CLOSED by the process-level singleton below:
    /// the test process used to SIGSEGV (signal 11) during teardown. The root
    /// cause is ORT object *destruction order* (a per-test `Session` drop racing
    /// the global ORT `Environment` teardown) -- it is NOT a dylib version
    /// mismatch and NOT repeated loading, and it is NOT the `api-*` feature
    /// (that earlier attribution was wrong and is retracted).
    ///
    /// Evidence: `docs/Hermes/Notes/probe_ortload_v2_2026-08-22.txt` shows the
    /// runtime is loaded exactly once (`calling init` = 1) and never unloaded
    /// (`calling fini` = 0), which rules out both alternatives; and
    /// `docs/Hermes/Notes/probe_forget_2026-08-22.txt` shows that suppressing the
    /// drop via `std::mem::forget` makes teardown exit 0. See
    /// [`OnnxE5SmallBackend::shared_from_env`] for the fix.
    pub(super) fn encode_batch(
        &self,
        prefix: &str,
        texts: &[&str],
    ) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let (ids, mask, batch, seq) = self.build_batch_inputs(prefix, texts)?;
        // `run_session` binds tensors by DISCOVERED input name and refuses an
        // unrecognized input contract rather than guessing (the narrow blocker).
        let io = self.inspect_io();
        let (last_hidden, hidden) = self.run_session(&io, &ids, &mask, batch, seq)?;
        // The pooling strategy is part of the model contract, not a property of
        // the runtime: e5 exports mean-pool, bge exports CLS-pool. Reading it
        // from metadata is what lets one backend serve both without silently
        // producing wrong vectors.
        pool_normalize_validate_with(
            self.metadata.config.pooling,
            &last_hidden,
            &mask,
            batch,
            seq,
            hidden,
            self.metadata.dimension as usize,
        )
        .map_err(map_pool_err)
    }

    /// Bind discovered inputs, run the ONNX Session, and extract the last-hidden
    /// `f32` output as `(flat_values, hidden)`.
    ///
    /// Implemented against the pinned `ort` 2.0.0-rc.13 API and the **real
    /// inspected export** (U2): 3 int64 inputs `input_ids` / `attention_mask` /
    /// `token_type_ids`, one rank-3 `last_hidden_state` output of hidden size 384.
    /// Tensors are built with `Tensor::from_array((shape, vec))`, fed by
    /// **discovered** input name, run via `Session::run`, and the output is read
    /// with `try_extract_tensor::<f32>()` → `(&Shape, &[f32])`. The hidden size
    /// is taken from the **real** output shape (never hardcoded) and validated
    /// upstream against the contract dimension in `pool_normalize_validate`.
    pub(super) fn run_session(
        &self,
        io: &ModelIoContract,
        ids: &[i64],
        mask: &[i64],
        batch: usize,
        seq: usize,
    ) -> Result<(Vec<f32>, usize), EmbeddingError> {
        // token_type_ids, when the model declares it, is all-zero for single-
        // segment inputs (standard for e5 / sentence encoders). It is bound only
        // if the *real* model declares it (discovered via `inspect_io`), never
        // assumed.
        let token_type = vec![0i64; batch * seq];

        // Build one owned i64 tensor per DISCOVERED input, bound by role. The set
        // of inputs is driven entirely by inspection (Plan §C): a model needing
        // only (ids, mask) and one also needing token_type_ids are both handled
        // without hardcoding arity. An unrecognized required input is a typed,
        // narrowly-scoped blocker rather than a guess.
        let mut feeds: std::collections::HashMap<String, ort::value::Tensor<i64>> =
            std::collections::HashMap::with_capacity(io.inputs.len());
        for spec in &io.inputs {
            let data: &[i64] = match classify_input(&spec.name) {
                InputRole::Ids => ids,
                InputRole::Mask => mask,
                InputRole::TokenType => &token_type,
                InputRole::Unknown => {
                    return Err(EmbeddingError::RuntimeInit(format!(
                        "unrecognized ONNX input '{}': inspect the real model in WSL",
                        spec.name
                    )));
                }
            };
            // Row-major [batch, seq] i64 matrix; shape axes are `usize`, values are
            // the tokenizer ids/mask (int64 — the declared element type of this
            // export). Owned so the feed map's lifetime is independent of the loop
            // borrows.
            let tensor = ort::value::Tensor::from_array(([batch, seq], data.to_vec()))
                .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;
            feeds.insert(spec.name.clone(), tensor);
        }

        // Run the real ONNX Session. `Session::run` is `&mut self` in
        // `ort` 2.0.0-rc.13, so the session is held behind a `Mutex` and locked for
        // the duration of one inference; the feed map is keyed by discovered input
        // name. ONNX Runtime's `Run` is internally thread-safe at the C level, so
        // the lock only serializes calls through this one backend instance — a few
        // ns of overhead against the model's inference cost.
        let mut session = self
            .session
            .lock()
            .map_err(|e| EmbeddingError::RuntimeInit(format!("session lock poisoned: {e}")))?;
        let outputs = session
            .run(feeds)
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;

        // Extract the last-hidden output by DISCOVERED name (never hardcoded).
        let out_name = io.outputs.first().map(|o| o.name.as_str()).ok_or_else(|| {
            EmbeddingError::RuntimeInit("real model exposes no outputs".to_string())
        })?;
        let (shape, values) = outputs[out_name]
            .try_extract_tensor::<f32>()
            .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;

        // `last_hidden_state` is rank-3 `[batch, seq, hidden]`. The hidden size is
        // read from the REAL output shape — never hardcoded — and validated
        // upstream against the contract dimension in `pool_normalize_validate`.
        let dims: &[i64] = shape;
        if dims.len() != 3 {
            return Err(EmbeddingError::RuntimeInit(format!(
                "unexpected output rank {} (expected 3: [batch, seq, hidden])",
                dims.len()
            )));
        }
        let out_batch = dims[0] as usize;
        let out_seq = dims[1] as usize;
        let hidden = dims[2] as usize;
        if out_batch != batch || out_seq != seq {
            return Err(EmbeddingError::RuntimeInit(format!(
                "output shape [{out_batch}, {out_seq}, {hidden}] disagrees with input [{batch}, {seq}]"
            )));
        }

        Ok((values.to_vec(), hidden))
    }
}

// --- Trait implementations ---

impl crate::embedding::contract_v2::EmbeddingContractProvider for OnnxE5SmallBackend {
    fn effective_contract(&self) -> &crate::embedding::contract_v2::EffectiveEmbeddingContractV2 {
        &self.contract
    }

    fn provenance(&self) -> crate::embedding::contract_v2::ContractProvenance {
        // Everything excluded from identity lives here, and only here. Changing
        // any of it leaves the ContractId — and therefore every cached vector —
        // bit-identical.
        let mut provenance = crate::embedding::contract_v2::ContractProvenance::new()
            .with("backend_kind", "onnx")
            .with("ort_crate_version", env!("CARGO_PKG_VERSION"));
        if let Some(version) = self.runtime_version.as_deref() {
            provenance = provenance.with("engine_version", version);
        }
        provenance
    }
}

impl EmbeddingAdapter for OnnxE5SmallBackend {
    fn metadata(&self) -> &crate::embedding::metadata::EmbeddingMetadata {
        &self.metadata
    }

    fn embed_query(&self, text: &str) -> Result<Embedding, EmbeddingError> {
        // Prefixes are part of the loaded model spec, not of this call site:
        // e5 supplies "query: " / "passage: ", bge supplies empty strings.
        let mut rows = self
            .encode_batch(self.metadata.config.query_prefix.as_str(), &[text])
            .map_err(map_query_err)?;
        let v = rows.pop().ok_or(EmbeddingError::OutputCountMismatch {
            expected: 1,
            actual: 0,
        })?;
        if v.len() as u32 != self.metadata.dimension {
            return Err(EmbeddingError::DimensionMismatch {
                expected: self.metadata.dimension,
                actual: v.len() as u32,
            });
        }
        Embedding::new_finite(v)
    }

    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Embedding>, EmbeddingError> {
        let rows = self
            .encode_batch(self.metadata.config.document_prefix.as_str(), texts)?;
        if rows.len() != texts.len() {
            return Err(EmbeddingError::OutputCountMismatch {
                expected: texts.len(),
                actual: rows.len(),
            });
        }
        let mut out = Vec::with_capacity(rows.len());
        for v in rows {
            if v.len() as u32 != self.metadata.dimension {
                return Err(EmbeddingError::DimensionMismatch {
                    expected: self.metadata.dimension,
                    actual: v.len() as u32,
                });
            }
            out.push(Embedding::new_finite(v)?);
        }
        Ok(out)
    }
}
