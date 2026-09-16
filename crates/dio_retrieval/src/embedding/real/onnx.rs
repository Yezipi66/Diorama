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

use crate::embedding::contract_v2::{
    ContractDescriptorV2, ContractProvenance, EffectiveEmbeddingContractV2,
    EmbeddingContractProvider, OutputCompatibilityProfile, PreprocessingDescriptorV2,
    VerifiedModelAssets,
};
use crate::embedding::metadata::{
    BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata, MaxSequencePolicy, Normalization,
    OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
};
use crate::embedding::pooling::{pool_normalize_validate, PoolError};
use crate::embedding::{Embedding, EmbeddingAdapter, EmbeddingError};

/// Caller-supplied model directory for the e5-small spike (§8). Configuration,
/// not identity — the path is never printed in diagnostics.
pub const E5_SMALL_MODEL_ENV: &str = "DIORAMA_E5_SMALL_MODEL_DIR";

/// Caller-supplied local ONNX Runtime dynamic library (`load-dynamic`). Kept
/// deliberately separate from the model directory: it locates the runtime, not
/// the model, and it is configuration — never identity, never logged.
pub const ONNXRUNTIME_DYLIB_ENV: &str = "DIORAMA_ONNXRUNTIME_DYLIB";

const E5_QUERY_PREFIX: &str = "query: ";
const E5_PASSAGE_PREFIX: &str = "passage: ";

/// Immutable HuggingFace commit revision of the accepted
/// `intfloat/multilingual-e5-small` snapshot (model + tokenizer ship in one
/// repo commit). Verified in the B6c2-β contract freeze against every
/// per-file SHA-256 and the repository's LFS `oid`s. This is **identity** — a
/// fixed 40-hex commit, never a mutable branch name, never read from disk.
const E5_SMALL_MODEL_REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";
/// Tokenizer revision — the same repository commit as the model.
const E5_SMALL_TOKENIZER_REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";
/// Provisional hidden dimension for `multilingual-e5-small`.
///
/// **VERIFIED (B6c2-β freeze): 384 confirmed against the real exported model**
/// (the contract-verification step). Every produced vector is validated against
/// this value at runtime ([`pool_normalize_validate`]); a genuine mismatch
/// surfaces as [`EmbeddingError::DimensionMismatch`] rather than a silent wrong
/// vector. It is never used to *shape* a tensor — output shapes are discovered
/// from the real model, never hardcoded.
const E5_SMALL_DIMENSION: u32 = 384;

/// Canonical BERT-family input tensor names. Used **only** to bind a discovered
/// input name to the tensor this backend can supply; the set of inputs a run
/// actually receives is driven by [`ModelIoContract::input_names`] discovered
/// from the real session — never assumed. An input the model requires that is
/// not one of these is a narrowly-defined, typed blocker (`RuntimeInit`), not a
/// guess.
const INPUT_IDS_NAMES: &[&str] = &["input_ids"];
const ATTENTION_MASK_NAMES: &[&str] = &["attention_mask"];
const TOKEN_TYPE_NAMES: &[&str] = &["token_type_ids"];

/// A best-effort description of one ONNX Session input/output tensor.
///
/// Names are always available; element type and dimensions are captured where
/// the runtime exposes them and are otherwise `None`. This type carries **no**
/// filesystem path and is the safe surface Hermes prints during WSL inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TensorSpec {
    pub name: String,
    /// Element type as reported by the runtime (e.g. `"i64"`, `"f32"`), when
    /// available.
    pub element_type: Option<String>,
    /// Declared dimensions; `None` entries are dynamic/unknown axes.
    pub dimensions: Option<Vec<Option<i64>>>,
}

/// The discovered input/output contract of the loaded ONNX model.
///
/// Produced by [`OnnxE5SmallBackend::inspect_io`] from the real session — it is
/// how the backend adapts to the actual export instead of hardcoding tensor
/// names, arities, or shapes (Plan §C). Hermes reports this verbatim during WSL
/// inspection; the run path binds tensors by the discovered input names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelIoContract {
    pub inputs: Vec<TensorSpec>,
    pub outputs: Vec<TensorSpec>,
}

impl ModelIoContract {
    /// The discovered input tensor names, in model order.
    pub fn input_names(&self) -> Vec<&str> {
        self.inputs.iter().map(|t| t.name.as_str()).collect()
    }

    /// The discovered output tensor names, in model order.
    pub fn output_names(&self) -> Vec<&str> {
        self.outputs.iter().map(|t| t.name.as_str()).collect()
    }

    /// A path-free, human-readable summary for the WSL inspection report.
    pub fn describe(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let _ = writeln!(s, "inputs:");
        for t in &self.inputs {
            let _ = writeln!(
                s,
                "  - {} type={:?} dims={:?}",
                t.name, t.element_type, t.dimensions
            );
        }
        let _ = writeln!(s, "outputs:");
        for t in &self.outputs {
            let _ = writeln!(
                s,
                "  - {} type={:?} dims={:?}",
                t.name, t.element_type, t.dimensions
            );
        }
        s
    }
}

/// Which known role a discovered input name plays.
enum InputRole {
    Ids,
    Mask,
    TokenType,
    Unknown,
}

fn classify_input(name: &str) -> InputRole {
    if INPUT_IDS_NAMES.contains(&name) {
        InputRole::Ids
    } else if ATTENTION_MASK_NAMES.contains(&name) {
        InputRole::Mask
    } else if TOKEN_TYPE_NAMES.contains(&name) {
        InputRole::TokenType
    } else {
        InputRole::Unknown
    }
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

/// An offline ONNX-Runtime e5-small backend (spike).
pub struct OnnxE5SmallBackend {
    metadata: EmbeddingMetadata,
    /// The normalized effective Contract v2 this load satisfies (Slice 2C).
    contract: EffectiveEmbeddingContractV2,
    tokenizer: tokenizers::Tokenizer,
    session: std::sync::Mutex<ort::session::Session>,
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
    ///
    /// Deliberately **private**: this hands back an owned instance, and dropping
    /// an owned instance is precisely the teardown SIGSEGV the singleton exists
    /// to prevent. The only legitimate caller is [`Self::shared_from_env`],
    /// which leaks the value and therefore never drops it. Everything outside
    /// this module goes through the singleton.
    fn from_env() -> Result<Self, EmbeddingError> {
        let dir =
            std::env::var(E5_SMALL_MODEL_ENV).map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        let dylib = std::env::var(ONNXRUNTIME_DYLIB_ENV)
            .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        Self::from_dir(Path::new(&dir), Path::new(&dylib))
    }

    /// The single definition of *what bytes constitute this model's identity*
    /// (O-3), as `(logical_role, path)` pairs.
    ///
    /// This is the one and only manifest. Both the loading path
    /// ([`Self::from_dir`], which seals a `VerifiedModelAssets` from it) and the
    /// guard path ([`Self::assets_fingerprint`], which only hashes) read it, so
    /// the two can never drift apart and start disagreeing about whether two
    /// directories hold the same model. Adding a file here changes every
    /// `ContractId` this backend has ever issued -- that is the intended,
    /// reviewable consequence, and the reason the list lives in exactly one
    /// place.
    ///
    /// `config.json` is optional and included only when present, matching the
    /// original fingerprint definition; `model.onnx` and `tokenizer.json` are
    /// mandatory and their absence is [`EmbeddingError::ArtifactUnavailable`].
    fn identity_assets(dir: &Path) -> Result<Vec<(String, PathBuf)>, EmbeddingError> {
        let model_path = dir.join("model.onnx");
        let tokenizer_path = dir.join("tokenizer.json");
        let config_path = dir.join("config.json");
        for p in [&model_path, &tokenizer_path] {
            if !p.exists() {
                return Err(EmbeddingError::ArtifactUnavailable);
            }
        }
        let mut asset_files: Vec<(String, PathBuf)> = vec![
            ("model.onnx".to_string(), model_path),
            ("tokenizer.json".to_string(), tokenizer_path),
        ];
        if config_path.exists() {
            asset_files.push(("config.json".to_string(), config_path));
        }
        Ok(asset_files)
    }

    /// Recompute the content fingerprint of the model assets in `dir` without
    /// building a session. Used only by the singleton identity guard, and only
    /// when the environment names a directory other than the initializing one.
    fn assets_fingerprint(dir: &Path) -> Result<String, EmbeddingError> {
        let asset_files = Self::identity_assets(dir)?;
        let verified = VerifiedModelAssets::from_files(&asset_files)
            .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        Ok(verified.fingerprint().0.clone())
    }

    /// The process-level shared instance of the real backend.
    ///
    /// # Why a leaked singleton
    ///
    /// The ONNX Runtime `Session` and the global ORT `Environment` have a
    /// destruction-order conflict that SIGSEGVs at process teardown. Holding
    /// exactly one intentionally leaked instance for the whole process removes
    /// the `Session` drop entirely, which closes that crash class at the root
    /// rather than papering over it. This also matches production reality: the
    /// backend is inherently long-lived, and rebuilding it per call would
    /// re-read and re-hash the weights every time.
    ///
    /// # Identity guard
    ///
    /// A `OnceLock` keyed on nothing would silently hand back the *first*
    /// model even after the environment is repointed at a different one. That
    /// would tag vectors with a frozen `ContractId` derived from the wrong
    /// assets -- silently wrong data, which is strictly worse than a crash.
    /// So every call re-checks identity and returns a typed
    /// [`EmbeddingError::RuntimeInit`] on mismatch. It never falls back and
    /// never rebuilds.
    ///
    /// Identity is **content**, not path (O-3): the check compares the
    /// `ArtifactFingerprint` sealed from the asset bytes, so two different
    /// paths holding byte-identical assets are correctly accepted as the same
    /// model.
    ///
    /// # Cost
    ///
    /// When the environment still names the directory that initialized the
    /// singleton, the guard is one string comparison and costs nothing. Only a
    /// *changed* directory triggers a re-hash of the assets. Callers should
    /// nonetheless hold the returned reference for the lifetime of a session
    /// rather than re-resolving it on every query.
    ///
    /// # Known limit, accepted deliberately
    ///
    /// Because an unchanged directory string skips the re-hash, swapping the
    /// asset *files* in place at the same path mid-process is not detected: the
    /// already-loaded weights keep serving under the original `ContractId`.
    /// That is the intended trade. The guard's job is to stop the environment
    /// from being *repointed* at a different model, which is the reachable
    /// mistake -- test harnesses and callers set the variable, they do not
    /// rewrite model files underneath a live process. Re-hashing hundreds of
    /// megabytes on every call to close a hole nobody can fall into would make
    /// the singleton useless. If in-place mutation ever becomes real, the fix
    /// is to compare cheap `(len, mtime)` stats first and only then re-hash --
    /// not to drop the fast path.
    pub fn shared_from_env() -> Result<&'static OnnxE5SmallBackend, EmbeddingError> {
        struct Shared {
            backend: &'static OnnxE5SmallBackend,
            init_fingerprint: String,
            init_dir: String,
        }

        static E5_BACKEND: std::sync::OnceLock<Result<Shared, EmbeddingError>> =
            std::sync::OnceLock::new();

        let cur_dir =
            std::env::var(E5_SMALL_MODEL_ENV).map_err(|_| EmbeddingError::ArtifactUnavailable)?;

        let entry = E5_BACKEND.get_or_init(|| {
            let backend = OnnxE5SmallBackend::from_env()?;
            let init_fingerprint = backend.metadata.artifact_fingerprint.0.clone();
            let init_dir = std::env::var(E5_SMALL_MODEL_ENV)
                .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
            // Deliberate, exactly-once-per-process leak: see the note above.
            // `Box::leak` yields `&'static mut`, which coerces to a shared
            // `&'static` here; no mutable alias is ever handed out.
            let backend: &'static OnnxE5SmallBackend = Box::leak(Box::new(backend));
            Ok(Shared {
                backend,
                init_fingerprint,
                init_dir,
            })
        });

        match entry {
            Err(e) => Err(e.clone()),
            Ok(shared) => {
                if cur_dir != shared.init_dir {
                    let cur_fingerprint = Self::assets_fingerprint(Path::new(&cur_dir))?;
                    if cur_fingerprint != shared.init_fingerprint {
                        return Err(EmbeddingError::RuntimeInit(
                            "singleton model identity mismatch: the environment names a \
                             different model than the one this process already loaded"
                                .to_string(),
                        ));
                    }
                }
                Ok(shared.backend)
            }
        }
    }

    /// Load the backend from an explicit caller-provided model directory and a
    /// caller-provided local ONNX Runtime dynamic library.
    ///
    /// Fully offline: the runtime is bound from `runtime_dylib` via `ort`'s
    /// `load-dynamic` feature before any session is created. A missing or invalid
    /// runtime library maps to [`EmbeddingError::ArtifactUnavailable`] /
    /// [`EmbeddingError::RuntimeInit`] — both degrade to `BackendUnavailable`.
    /// Nothing is ever downloaded.
    ///
    /// Crate-private for the same reason as [`Self::from_env`]: it yields an
    /// owned, droppable instance. Reaching a real backend from outside this
    /// crate is [`Self::shared_from_env`] and nothing else.
    pub(crate) fn from_dir(dir: &Path, runtime_dylib: &Path) -> Result<Self, EmbeddingError> {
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

        // Content-based artifact fingerprint (O-3): logical role names, not paths.
        // The runtime dylib is deliberately excluded — it is the runtime, not the
        // model artifact, and its location is not part of model identity.
        //
        // Slice 2C: the same read seals a `VerifiedModelAssets` token, which is
        // the only way to reach the *production* Contract v2 constructor. Reusing
        // one read keeps the v1 fingerprint bit-identical (both sides hash the
        // same `(logical_name, hex)` pairs) and avoids re-reading the weights.
        //
        // The manifest itself lives in `identity_assets` so the loading path and
        // the guard path cannot drift apart; that call also performs the
        // mandatory-asset existence check.
        let asset_files = Self::identity_assets(dir)?;
        let verified_assets = VerifiedModelAssets::from_files(&asset_files)
            .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        let artifact_fingerprint = verified_assets.fingerprint().clone();

        // VERIFIED (Hermes 2026-08-21): these exact ort/tokenizers constructors
        // executed in the real-model eval (`evaluation_real` with env), producing
        // EVIDENCE for three fixtures at dim=384. See the module doc for the
        // residual teardown-SIGSEGV risk.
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
            tokenizer_revision: E5_SMALL_TOKENIZER_REVISION.to_string(),
            tokenizer_artifact_id: "tokenizer.json".to_string(),
            // Model-native limit, recorded honestly as model behavior (§3.3),
            // not a Diorama product limit.
            max_sequence: MaxSequencePolicy::Fixed(512),
            truncation: TruncationBehavior::ModelDefault,
            padding: PaddingBehavior::LongestInBatch,
            output_element: OutputElement::F32,
            backend_options: Vec::new(),
        };
        let metadata = EmbeddingMetadata::new(
            BackendKind::Onnx,
            "intfloat/multilingual-e5-small",
            E5_SMALL_MODEL_REVISION,
            artifact_fingerprint,
            config,
            E5_SMALL_DIMENSION,
        );

        // Contract v2. Note what is *not* here: the runtime dylib hash, the dylib
        // path, the ort crate version, the OS, the execution provider. Those are
        // provenance, so an ONNX Runtime patch bump does not invalidate a single
        // cached vector. The compatibility profile is a registered repository
        // type, so another implementation can share this identity only after
        // review moves it to the same profile.
        let contract = EffectiveEmbeddingContractV2::production(
            &verified_assets,
            ContractDescriptorV2 {
                model_asset_identity: format!(
                    "intfloat/multilingual-e5-small@{E5_SMALL_MODEL_REVISION}"
                ),
                model_contract_version: "1".to_string(),
                output_dimension: E5_SMALL_DIMENSION,
                tokenizer_compatibility_id: format!(
                    "intfloat/multilingual-e5-small@{E5_SMALL_TOKENIZER_REVISION}"
                ),
                preprocessing: PreprocessingDescriptorV2 {
                    pooling: Pooling::Mean,
                    normalization: Normalization::L2,
                    query_prefix: E5_QUERY_PREFIX.to_string(),
                    document_prefix: E5_PASSAGE_PREFIX.to_string(),
                    max_sequence: MaxSequencePolicy::Fixed(512),
                    truncation: TruncationBehavior::ModelDefault,
                    padding: PaddingBehavior::LongestInBatch,
                },
            },
            OutputCompatibilityProfile::E5DenseF32V1,
        )
        .map_err(|e| EmbeddingError::RuntimeInit(safe_msg(&e.to_string())))?;

        Ok(Self {
            metadata,
            contract,
            tokenizer,
            session: std::sync::Mutex::new(session),
            runtime_version,
        })
    }

    /// The loaded ONNX Runtime version, when the runtime exposes it — recorded as
    /// evaluation evidence. `None` until the execution spike wires the query.
    pub fn runtime_version(&self) -> Option<&str> {
        self.runtime_version.as_deref()
    }

    /// Inspect the loaded model's real input/output contract (Plan §C.1).
    ///
    /// This is the **safe inspection path**: it reports discovered tensor names
    /// (and, where the runtime exposes them, element types and dimensions) from
    /// the actual session so the run path can bind tensors by discovered name
    /// instead of hardcoding them. Hermes prints [`ModelIoContract::describe`]
    /// during WSL inspection and reconciles the discovered hidden dimension with
    /// the metadata dimension.
    ///
    /// U1 RESOLVED (testbed CR 2026-07-30, `semantic-onnx` compiles): the pinned
    /// `ort` 2.x Session exposes `inputs()` / `outputs()` accessors whose items
    /// expose `name()`. Element type / dimension capture stays best-effort `None`
    /// (still to be enriched in WSL) rather than guessing. Tensor **names** are the
    /// guaranteed, load-bearing part used to bind tensors by discovered name.
    pub fn inspect_io(&self) -> ModelIoContract {
        // `Session` lives behind a `Mutex` (its `run` is `&mut self` in
        // `ort` 2.0.0-rc.13). Introspection only needs shared access; recover from
        // a poisoned lock rather than panicking, since a prior inference panic must
        // not make inspection itself unusable.
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let inputs = session
            .inputs()
            .iter()
            .map(|i| TensorSpec {
                name: i.name().to_string(),
                element_type: None,
                dimensions: None,
            })
            .collect();
        let outputs = session
            .outputs()
            .iter()
            .map(|o| TensorSpec {
                name: o.name().to_string(),
                element_type: None,
                dimensions: None,
            })
            .collect();
        ModelIoContract { inputs, outputs }
    }

    /// Tokenize `prefix + text` for every input and build **batched**, longest-in-
    /// batch-padded `input_ids` and `attention_mask` matrices (row-major
    /// `[batch, seq]`, `i64`). Deterministic and model-agnostic — no `ort` needed.
    ///
    /// Returns `(ids, mask, batch, seq)`. Determinism holds regardless of batch
    /// size (padding is to the longest member; masked positions never contribute
    /// downstream, see [`crate::embedding::pooling::mean_pool`]).
    fn build_batch_inputs(
        &self,
        prefix: &str,
        texts: &[&str],
    ) -> Result<(Vec<i64>, Vec<i64>, usize, usize), EmbeddingError> {
        let batch = texts.len();
        let mut per_ids: Vec<Vec<i64>> = Vec::with_capacity(batch);
        let mut per_mask: Vec<Vec<i64>> = Vec::with_capacity(batch);
        let mut seq = 0usize;
        for t in texts {
            let input = format!("{prefix}{t}");
            let enc = self
                .tokenizer
                .encode(input, true)
                .map_err(|e| EmbeddingError::DocumentEmbedFailed(safe_msg(&e.to_string())))?;
            let ids: Vec<i64> = enc.get_ids().iter().map(|&x| x as i64).collect();
            let mask: Vec<i64> = enc.get_attention_mask().iter().map(|&x| x as i64).collect();
            seq = seq.max(ids.len());
            per_ids.push(ids);
            per_mask.push(mask);
        }
        // Longest-in-batch right padding (PaddingBehavior::LongestInBatch).
        let mut ids = vec![0i64; batch * seq];
        let mut mask = vec![0i64; batch * seq];
        for (b, (row_ids, row_mask)) in per_ids.iter().zip(per_mask.iter()).enumerate() {
            for (s, &v) in row_ids.iter().enumerate() {
                ids[b * seq + s] = v;
            }
            for (s, &v) in row_mask.iter().enumerate() {
                mask[b * seq + s] = v;
            }
        }
        Ok((ids, mask, batch, seq))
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
    fn encode_batch(&self, prefix: &str, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let (ids, mask, batch, seq) = self.build_batch_inputs(prefix, texts)?;
        // `run_session` binds tensors by DISCOVERED input name and refuses an
        // unrecognized input contract rather than guessing (the narrow blocker).
        let io = self.inspect_io();
        let (last_hidden, hidden) = self.run_session(&io, &ids, &mask, batch, seq)?;
        pool_normalize_validate(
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
    ///
    /// **Compile-pending (Hermes):** three `ort` 2.x API points remain to be
    /// confirmed on the pinned crate — (a) `Tensor::from_array(([usize; 2], Vec<i64>))`;
    /// (b) `Session::run` accepting a by-name feed map; (c) `try_extract_tensor`
    /// returning `(&Shape, &[f32])` with `Shape: Deref<[i64]>`. Element type i64
    /// and rank-3 output are the model's standard contract; a genuine mismatch
    /// surfaces as a typed `RuntimeInit`/`DimensionMismatch`, never a wrong vector.
    fn run_session(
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

impl EmbeddingContractProvider for OnnxE5SmallBackend {
    fn effective_contract(&self) -> &EffectiveEmbeddingContractV2 {
        &self.contract
    }

    fn provenance(&self) -> ContractProvenance {
        // Everything excluded from identity lives here, and only here. Changing
        // any of it leaves the ContractId — and therefore every cached vector —
        // bit-identical.
        let mut provenance = ContractProvenance::new()
            .with("backend_kind", "onnx")
            .with("ort_crate_version", env!("CARGO_PKG_VERSION"));
        if let Some(version) = self.runtime_version.as_deref() {
            provenance = provenance.with("engine_version", version);
        }
        provenance
    }
}

impl EmbeddingAdapter for OnnxE5SmallBackend {
    fn metadata(&self) -> &EmbeddingMetadata {
        &self.metadata
    }

    fn embed_query(&self, text: &str) -> Result<Embedding, EmbeddingError> {
        let mut rows = self
            .encode_batch(E5_QUERY_PREFIX, &[text])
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
        let rows = self.encode_batch(E5_PASSAGE_PREFIX, texts)?;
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

// `file_sha256` was removed in Slice 2C: `VerifiedModelAssets::from_files` now
// performs the one content read that both the v1 artifact fingerprint and the
// v2 production seal are derived from, so a second hashing helper would be a
// duplicate derivation of the same identity.

/// Re-categorize a batch-encode error into the query-embed category for the
/// single-query path (the batch path labels failures document-side by default).
fn map_query_err(e: EmbeddingError) -> EmbeddingError {
    match e {
        EmbeddingError::DocumentEmbedFailed(m) => EmbeddingError::QueryEmbedFailed(m),
        other => other,
    }
}

/// Reduce a backend error string to a user-safe, path-free token.
fn safe_msg(_raw: &str) -> String {
    // Never surface raw backend text (may contain paths/model detail).
    "backend error".to_string()
}
