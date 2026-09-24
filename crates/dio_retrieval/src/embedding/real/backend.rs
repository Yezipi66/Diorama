//! ONNX e5-small backend: struct definition, construction, and session lifecycle.

use std::path::{Path, PathBuf};

use crate::embedding::contract_v2::{
    ContractDescriptorV2, EffectiveEmbeddingContractV2, OutputCompatibilityProfile,
    PreprocessingDescriptorV2, VerifiedModelAssets,
};
use crate::embedding::metadata::{
    BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata, MaxSequencePolicy, Normalization,
    OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
};
use crate::embedding::real::tensor_io::ModelIoContract;
use crate::embedding::real::tokenizer::TokenizerWrapper;
use crate::embedding::EmbeddingError;

/// Caller-supplied model directory for the e5-small spike (§8). Configuration,
/// not identity — the path is never printed in diagnostics.
pub const E5_SMALL_MODEL_ENV: &str = "DIORAMA_E5_SMALL_MODEL_DIR";

/// Caller-supplied local ONNX Runtime dynamic library (`load-dynamic`). Kept
/// deliberately separate from the model directory: it locates the runtime, not
/// the model, and it is configuration — never identity, never logged.
pub const ONNXRUNTIME_DYLIB_ENV: &str = "DIORAMA_ONNXRUNTIME_DYLIB";

/// Immutable HuggingFace commit revision of the accepted
/// `intfloat/multilingual-e5-small` snapshot (model + tokenizer ship in one
/// repo commit). Verified in the B6c2-β contract freeze against every
/// per-file SHA-256 and the repository's LFS `oid`s. This is **identity** — a
/// fixed 40-hex commit, never a mutable branch name, never read from disk.
pub const E5_SMALL_MODEL_REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";

/// Tokenizer revision — the same repository commit as the model.
pub const E5_SMALL_TOKENIZER_REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";

/// Provisional hidden dimension for `multilingual-e5-small`.
///
/// **VERIFIED (B6c2-β freeze): 384 confirmed against the real exported model**
/// (the contract-verification step). Every produced vector is validated against
/// this value at runtime ([`crate::embedding::pooling::pool_normalize_validate`]);
/// a genuine mismatch surfaces as [`EmbeddingError::DimensionMismatch`] rather
/// than a silent wrong vector. It is never used to *shape* a tensor — output
/// shapes are discovered from the real model, never hardcoded.
pub const E5_SMALL_DIMENSION: u32 = 384;

const E5_QUERY_PREFIX: &str = "query: ";
const E5_PASSAGE_PREFIX: &str = "passage: ";

/// An offline ONNX-Runtime e5-small backend (spike).
pub struct OnnxE5SmallBackend {
    pub(super) metadata: EmbeddingMetadata,
    /// The normalized effective Contract v2 this load satisfies (Slice 2C).
    pub(super) contract: EffectiveEmbeddingContractV2,
    pub(super) tokenizer: TokenizerWrapper,
    pub(super) session: std::sync::Mutex<ort::session::Session>,
    /// Loaded ONNX Runtime version, recorded as evaluation evidence where the
    /// runtime exposes it. `None` until the execution spike wires the query.
    pub(super) runtime_version: Option<String>,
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
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?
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
        let tokenizer = TokenizerWrapper::from_file(&tokenizer_path)?;
        let session = ort::session::Session::builder()
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?
            .commit_from_file(&model_path)
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;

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
        .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;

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
        use crate::embedding::real::tensor_io::TensorSpec;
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
}
