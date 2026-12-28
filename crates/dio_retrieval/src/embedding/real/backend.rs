//! ONNX backends: model specs, construction, and session lifecycle.
//!
//! The struct originally carried e5-small's numbers inline. They now live in an
//! [`OnnxModelSpec`], and both the e5 and bge entry points construct the very
//! same metadata/contract shape from their own spec. e5 keeps byte-identical
//! values; bge is a distinct, unverified output profile so its vectors can
//! never be confused with cached e5 vectors.

use std::path::{Path, PathBuf};

use crate::embedding::contract_v2::{
    ContractDescriptorV2, ContractV2Error, EffectiveEmbeddingContractV2,
    OutputCompatibilityProfile, PreprocessingDescriptorV2, UnverifiedRegistration,
    VerifiedModelAssets,
};
use crate::embedding::metadata::{
    ArtifactFingerprint, BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata,
    MaxSequencePolicy, Normalization, OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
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

/// Caller-supplied local directory for the bge-small-zh-v1.5 model.
///
/// Deliberately distinct from [`E5_SMALL_MODEL_ENV`]: repointing one backend
/// must never repoint the other.
pub const BGE_SMALL_ZH_MODEL_ENV: &str = "DIORAMA_BGE_SMALL_ZH_MODEL_DIR";

/// Placeholder wire-identity revision for the locally supplied bge model.
///
/// **The local directory is identified by the content fingerprint of its
/// assets, not by a fixed upstream commit** — this model was not pulled from a
/// pinned HuggingFace commit. This revision exists only so the v2 contract has
/// a stable `model@revision` wire identity; it is never read from disk and
/// must not be mistaken for a commit hash.
pub const BGE_SMALL_ZH_MODEL_REVISION: &str = "local-bge-small-zh-v1.5-unpinned";

/// Hidden dimension of `bge-small-zh-v1.5` (from its local `config.json`).
pub const BGE_SMALL_ZH_DIMENSION: u32 = 512;

/// Reserved unverified-registration slot for the bge implementation.
///
/// Slots 1 and 2 appear only in tests; slot 3 is free. bge must never reuse
/// [`OutputCompatibilityProfile::E5DenseF32V1`], otherwise its vectors would
/// share a cache identity with already-cached e5 vectors.
pub const BGE_SMALL_ZH_UNVERIFIED_SLOT: u16 = 3;

/// The frozen, output-affecting specification of one ONNX model.
///
/// Every field here participates in metadata and/or the v2 contract identity.
/// Adding a model means supplying one of these and nothing else changes in the
/// loading path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnnxModelSpec {
    pub model_id: &'static str,
    pub revision: &'static str,
    pub dimension: u32,
    pub pooling: Pooling,
    pub query_prefix: &'static str,
    pub document_prefix: &'static str,
    pub tokenizer_id: &'static str,
    pub tokenizer_revision: &'static str,
    pub compatibility: OutputCompatibilityProfile,
}

/// Exactly the e5 values this module shipped before the spec was extracted.
const E5_SMALL_SPEC: OnnxModelSpec = OnnxModelSpec {
    model_id: "intfloat/multilingual-e5-small",
    revision: E5_SMALL_MODEL_REVISION,
    dimension: E5_SMALL_DIMENSION,
    pooling: Pooling::Mean,
    query_prefix: E5_QUERY_PREFIX,
    document_prefix: E5_PASSAGE_PREFIX,
    tokenizer_id: "intfloat/multilingual-e5-small",
    tokenizer_revision: E5_SMALL_TOKENIZER_REVISION,
    compatibility: OutputCompatibilityProfile::E5DenseF32V1,
};

/// bge-small-zh-v1.5: 512-dim, CLS pooling, no asymmetric query/passage prefix.
/// Built at runtime because `UnverifiedRegistration::new` is not a const fn.
fn bge_small_zh_spec() -> OnnxModelSpec {
    OnnxModelSpec {
        model_id: "BAAI/bge-small-zh-v1.5",
        revision: BGE_SMALL_ZH_MODEL_REVISION,
        dimension: BGE_SMALL_ZH_DIMENSION,
        pooling: Pooling::Cls,
        // BGE's official retrieval instruction. Measured upstream to improve
        // recall noticeably; without it the query embedding is not in the same
        // space the model was trained to retrieve with.
        query_prefix: "为这个句子生成表示以用于检索相关文章:",
        document_prefix: "",
        tokenizer_id: "BAAI/bge-small-zh-v1.5",
        tokenizer_revision: BGE_SMALL_ZH_MODEL_REVISION,
        compatibility: OutputCompatibilityProfile::Unverified(
            UnverifiedRegistration::new(BGE_SMALL_ZH_UNVERIFIED_SLOT)
                .expect("slot 3 must be reserved in source"),
        ),
    }
}

/// An offline ONNX-Runtime backend (e5-small spike, also hosts bge).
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

/// The bge-small-zh-v1.5 entry point.
///
/// An alias, not a second struct: the session lifecycle, tensor binding, and
/// embedding path are identical; only the [`OnnxModelSpec`] differs. Use
/// [`OnnxE5SmallBackend::shared_bge_from_env`] to obtain the shared instance.
pub type OnnxBgeSmallZhBackend = OnnxE5SmallBackend;

/// State held by one process-level singleton (one per model spec).
struct SharedBackend {
    backend: &'static OnnxE5SmallBackend,
    init_fingerprint: String,
    init_dir: String,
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
        Self::from_env_with_loader(E5_SMALL_MODEL_ENV, Self::from_dir)
    }

    /// bge counterpart of [`Self::from_env`], reading
    /// [`BGE_SMALL_ZH_MODEL_ENV`] instead. Private for the same leak-safety
    /// reason; the public entry is [`Self::shared_bge_from_env`].
    fn from_bge_env() -> Result<Self, EmbeddingError> {
        Self::from_env_with_loader(BGE_SMALL_ZH_MODEL_ENV, Self::from_bge_dir)
    }

    fn from_env_with_loader(
        model_env: &str,
        load: fn(&Path, &Path) -> Result<Self, EmbeddingError>,
    ) -> Result<Self, EmbeddingError> {
        let dir = std::env::var(model_env).map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        let dylib = std::env::var(ONNXRUNTIME_DYLIB_ENV)
            .map_err(|_| EmbeddingError::ArtifactUnavailable)?;
        load(Path::new(&dir), Path::new(&dylib))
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
        static E5_BACKEND: std::sync::OnceLock<Result<SharedBackend, EmbeddingError>> =
            std::sync::OnceLock::new();
        Self::shared_from_env_with(&E5_BACKEND, Self::from_env, E5_SMALL_MODEL_ENV)
    }

    /// The bge counterpart of [`Self::shared_from_env`], with its **own**
    /// singleton and its own directory variable. Sharing the e5 `OnceLock`
    /// would hand back an e5 session under a bge contract -- precisely the
    /// cross-model vector mixing the unverified profile exists to prevent.
    pub fn shared_bge_from_env() -> Result<&'static OnnxBgeSmallZhBackend, EmbeddingError> {
        static BGE_BACKEND: std::sync::OnceLock<Result<SharedBackend, EmbeddingError>> =
            std::sync::OnceLock::new();
        Self::shared_from_env_with(&BGE_BACKEND, Self::from_bge_env, BGE_SMALL_ZH_MODEL_ENV)
    }

    /// The singleton + content-identity guard, shared by both specs.
    /// See [`Self::shared_from_env`] for the full rationale.
    fn shared_from_env_with(
        slot: &'static std::sync::OnceLock<Result<SharedBackend, EmbeddingError>>,
        load: fn() -> Result<Self, EmbeddingError>,
        model_env: &str,
    ) -> Result<&'static OnnxE5SmallBackend, EmbeddingError> {
        let cur_dir = std::env::var(model_env).map_err(|_| EmbeddingError::ArtifactUnavailable)?;

        let entry = slot.get_or_init(|| {
            let backend = load()?;
            let init_fingerprint = backend.metadata.artifact_fingerprint.0.clone();
            let init_dir =
                std::env::var(model_env).map_err(|_| EmbeddingError::ArtifactUnavailable)?;
            // Deliberate, exactly-once-per-process leak: see the note above.
            // `Box::leak` yields `&'static mut`, which coerces to a shared
            // `&'static` here; no mutable alias is ever handed out.
            let backend: &'static OnnxE5SmallBackend = Box::leak(Box::new(backend));
            Ok(SharedBackend {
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
        Self::from_dir_with_spec(dir, runtime_dylib, E5_SMALL_SPEC)
    }

    /// bge counterpart of [`Self::from_dir`]: same loader, different spec.
    pub(crate) fn from_bge_dir(dir: &Path, runtime_dylib: &Path) -> Result<Self, EmbeddingError> {
        Self::from_dir_with_spec(dir, runtime_dylib, bge_small_zh_spec())
    }

    fn from_dir_with_spec(
        dir: &Path,
        runtime_dylib: &Path,
        spec: OnnxModelSpec,
    ) -> Result<Self, EmbeddingError> {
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
        #[allow(unused_mut)]
        let mut builder = ort::session::Session::builder()
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;
        // 手机上默认会按核数开满线程，后台消化时会抢大核、发热。两条足够：
        // bge-small 一次只编码几句短文本。
        #[cfg(target_os = "android")]
        let mut builder = builder
            .with_intra_threads(2)
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;
        let session = builder
            .commit_from_file(&model_path)
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;

        // Best-effort ONNX Runtime version capture for evaluation evidence. The
        // concrete query is wired during the execution spike; honest `None` until
        // then rather than a fabricated value.
        let runtime_version: Option<String> = None;

        let metadata = build_metadata(spec, artifact_fingerprint);
        let contract = build_contract(spec, &verified_assets)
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

/// Build the v1 metadata from a spec. Kept pure so the e5 values can be
/// asserted without loading a real model in unit tests.
fn build_metadata(
    spec: OnnxModelSpec,
    artifact_fingerprint: ArtifactFingerprint,
) -> EmbeddingMetadata {
    let config = EmbeddingConfigDescriptorV1 {
        pooling: spec.pooling,
        normalization: Normalization::L2,
        query_prefix: spec.query_prefix.to_string(),
        document_prefix: spec.document_prefix.to_string(),
        tokenizer_id: spec.tokenizer_id.to_string(),
        tokenizer_revision: spec.tokenizer_revision.to_string(),
        tokenizer_artifact_id: "tokenizer.json".to_string(),
        // Model-native limit, recorded honestly as model behavior (§3.3),
        // not a Diorama product limit.
        max_sequence: MaxSequencePolicy::Fixed(512),
        truncation: TruncationBehavior::ModelDefault,
        padding: PaddingBehavior::LongestInBatch,
        output_element: OutputElement::F32,
        backend_options: Vec::new(),
    };
    EmbeddingMetadata::new(
        BackendKind::Onnx,
        spec.model_id,
        spec.revision,
        artifact_fingerprint,
        config,
        spec.dimension,
    )
}

/// Build the v2 contract from a spec and the sealed asset proof.
///
/// Contract v2 intentionally excludes the runtime dylib hash, its path, the ort
/// crate version, the OS, and the execution provider: they are provenance, so
/// an ONNX Runtime patch bump cannot invalidate a cached vector. The profile is
/// the registered repository type selected by the spec, which is what keeps
/// bge's unverified output out of e5's verified cache identity.
fn build_contract(
    spec: OnnxModelSpec,
    verified_assets: &VerifiedModelAssets,
) -> Result<EffectiveEmbeddingContractV2, ContractV2Error> {
    EffectiveEmbeddingContractV2::production(
        verified_assets,
        ContractDescriptorV2 {
            model_asset_identity: format!("{}@{}", spec.model_id, spec.revision),
            model_contract_version: "1".to_string(),
            output_dimension: spec.dimension,
            tokenizer_compatibility_id: format!(
                "{}@{}",
                spec.tokenizer_id, spec.tokenizer_revision
            ),
            preprocessing: PreprocessingDescriptorV2 {
                pooling: spec.pooling,
                normalization: Normalization::L2,
                query_prefix: spec.query_prefix.to_string(),
                document_prefix: spec.document_prefix.to_string(),
                max_sequence: MaxSequencePolicy::Fixed(512),
                truncation: TruncationBehavior::ModelDefault,
                padding: PaddingBehavior::LongestInBatch,
            },
        },
        spec.compatibility,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same content fingerprint for both specs: any ContractId difference
    /// is then caused by the spec, not by the assets.
    fn fixture_assets() -> VerifiedModelAssets {
        VerifiedModelAssets::sealed_for_tests(
            ArtifactFingerprint(
                "aa523705556811ad95adc956fa18fc0f5e60d725ee3a3f1a1aa101a9d5e83dec".to_string(),
            ),
            3,
        )
    }

    #[test]
    fn e5_and_bge_contract_ids_differ() {
        let assets = fixture_assets();
        let e5 = build_contract(E5_SMALL_SPEC, &assets).expect("e5 contract must build");
        let bge = build_contract(bge_small_zh_spec(), &assets).expect("bge contract must build");

        assert_ne!(e5.contract_id(), bge.contract_id());
        assert_eq!(
            e5.output_compatibility_profile(),
            OutputCompatibilityProfile::E5DenseF32V1
        );
        assert!(matches!(
            bge.output_compatibility_profile(),
            OutputCompatibilityProfile::Unverified(r)
                if r.slot() == BGE_SMALL_ZH_UNVERIFIED_SLOT
        ));
    }

    #[test]
    fn bge_spec_dimension_512_and_pooling_cls() {
        let spec = bge_small_zh_spec();
        assert_eq!(spec.dimension, 512);
        assert_eq!(BGE_SMALL_ZH_DIMENSION, 512);
        assert_eq!(spec.pooling, Pooling::Cls);
        // BGE's official query instruction is part of its retrieval contract.
        // Empty would put the query outside the space the model was trained
        // to retrieve with (measured recall loss upstream).
        assert_eq!(spec.query_prefix, "为这个句子生成表示以用于检索相关文章:");
        assert_eq!(spec.document_prefix, "");

        let contract = build_contract(spec, &fixture_assets()).expect("bge contract must build");
        assert_eq!(contract.output_dimension(), 512);
        assert_eq!(contract.preprocessing().pooling, Pooling::Cls);
        assert_eq!(
            contract.preprocessing().query_prefix,
            "为这个句子生成表示以用于检索相关文章:"
        );
        assert_eq!(contract.preprocessing().document_prefix, "");
    }

    #[test]
    fn e5_spec_unchanged_by_bge_support() {
        let spec = E5_SMALL_SPEC;
        assert_eq!(spec.model_id, "intfloat/multilingual-e5-small");
        assert_eq!(spec.revision, E5_SMALL_MODEL_REVISION);
        assert_eq!(spec.dimension, E5_SMALL_DIMENSION);
        assert_eq!(spec.dimension, 384);
        assert_eq!(spec.pooling, Pooling::Mean);
        assert_eq!(spec.query_prefix, "query: ");
        assert_eq!(spec.document_prefix, "passage: ");
        assert_eq!(spec.tokenizer_id, "intfloat/multilingual-e5-small");
        assert_eq!(spec.tokenizer_revision, E5_SMALL_TOKENIZER_REVISION);
        assert_eq!(spec.compatibility, OutputCompatibilityProfile::E5DenseF32V1);

        let metadata = build_metadata(spec, fixture_assets().fingerprint().clone());
        assert_eq!(metadata.dimension, 384);
        assert_eq!(metadata.config.pooling, Pooling::Mean);
        assert_eq!(metadata.config.query_prefix, "query: ");
        assert_eq!(metadata.config.document_prefix, "passage: ");
        assert_eq!(
            metadata.config.tokenizer_id,
            "intfloat/multilingual-e5-small"
        );
        assert_eq!(
            metadata.config.tokenizer_revision,
            E5_SMALL_TOKENIZER_REVISION
        );
    }
}
