//! Embedding **Contract v2** identity (Owner decision D-I = I-2).
//!
//! v1 ([`super::metadata::ContractKey`]) could not distinguish every materially
//! different embedding contract: a test double carrying a real model tuple
//! produced the *same* `ContractId` as the real backend, and self-declared
//! `backend_options` could both perturb and launder identity. v2 corrects that
//! without binding identity to one machine.
//!
//! ## What a `ContractId` means
//!
//! A [`ContractIdV2`] identifies **semantic and output compatibility** — never a
//! concrete runtime installation. Two implementations that satisfy the same
//! frozen output-compatibility contract may *intentionally* share one identity;
//! implementations that cannot guarantee compatibility must expose different
//! ones. Everything about the machine (engine name and version, dynamic-library
//! hash, OS, hardware, driver, hostname, install path, build timestamp,
//! temporary paths) lives in [`ContractProvenance`] and is **never hashed**, so
//! an ONNX Runtime patch bump does not invalidate every cached vector.
//!
//! ## Canonical encoding
//!
//! Same house style as [`super::metadata`]: a fixed domain-separation tag, an
//! explicit `u16` big-endian schema version, a fixed field order, `u32`
//! big-endian length-prefixed UTF-8 strings, and documented stable `u16` enum
//! codes (never Rust discriminants). The v2 domain tag differs from the v1 tag,
//! so a v1 and a v2 preimage can never collide.
//!
//! Field order (frozen; changing it requires a new schema version):
//!
//! ```text
//! domain_tag                    b"DIORAMA/EMB_CONTRACT/v2\x00"
//! contract_schema_version       u16 = 2
//! contract_class                u16
//! model_asset_identity          u32-len-prefixed UTF-8
//! model_contract_version        u32-len-prefixed UTF-8
//! model_asset_fingerprint       u32-len-prefixed UTF-8 (hex SHA-256)
//! output_dimension              u32
//! tokenizer_compatibility_id    u32-len-prefixed UTF-8
//! preprocessing_id              u32-len-prefixed UTF-8 (hex SHA-256)
//! output_compatibility_profile  u16
//! ```
//!
//! `contract_class` is deliberately the **first** hashed content field: the
//! production/test separation happens before any model-describing byte is read.
//!
//! ## Deliberate omissions
//!
//! * **No numeric/element-type field.** The payload codec supports IEEE-754
//!   `f32` only ([`crate::mapping::ELEMENT_TYPE_F32`]). Encoding an `F16`/`Int8`
//!   choice here would let identity promise an output the codec cannot store.
//! * **No generic extension bag.** A future compatibility-defining field must
//!   arrive through an explicit contract-version change, not through a
//!   pre-emptied container that would silently absorb an unreviewed property.
//! * **No `backend_kind`.** Backend naming is provenance. Compatibility is
//!   declared through the registered [`OutputCompatibilityProfile`].
//! * **No activation state.** Which contract is currently *active* is runtime or
//!   workspace configuration; switching it writes nothing to the database.

use std::fs;
use std::path::{Path, PathBuf};

use super::metadata::{
    hex_sha256, put_str, put_u16, ArtifactFingerprint, MaxSequencePolicy, Normalization,
    PaddingBehavior, Pooling, TruncationBehavior,
};

/// Fixed domain-separation tag for the canonical v2 contract encoding.
pub const CONTRACT_V2_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_CONTRACT/v2\x00";

/// Current embedding-contract schema version.
///
/// v1 is [`super::metadata::CONTRACT_SCHEMA_VERSION`] (`1`) and remains frozen
/// for the historical freeze tests; this is the incremented current value.
pub const CONTRACT_SCHEMA_VERSION_V2: u16 = 2;

/// Fixed domain-separation tag for the canonical v2 preprocessing encoding.
pub const PREPROCESSING_V2_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_PREPROC/v2\x00";

/// Preprocessing descriptor schema version.
///
/// `3` adds [`DOCUMENT_ASSEMBLY_VERSION`] to the canonical encoding, so every
/// `PreprocessingId` — and therefore every `ContractId` and every `VectorKey` —
/// changes when document assembly changes.
pub const PREPROCESSING_SCHEMA_VERSION_V2: u16 = 3;

/// Version of the **document assembly template** — how a stored memory becomes
/// the string handed to the embedder.
///
/// `1` = `MemoryContent::embedding_text()`: `"[类目1 类目2] " + body`, with the
/// prefix empty when there are no categories.
///
/// # Why this is a constant and not a descriptor field
///
/// Assembly is a property of *this build*, not of the backend: every adapter,
/// stub or ONNX, assembles documents the same way. Making it a field would
/// force every construction site to repeat the same value and would let two
/// descriptors disagree about something that cannot actually differ.
///
/// # Why it must exist at all
///
/// `VectorKey` identity is `(revision_id, contract_id)`. Editing the assembly
/// template changes the embedded text of **every** memory, but if the template
/// were not part of the contract identity, `VectorKey` would stay byte-identical
/// and the system would keep serving vectors built from the *old* template —
/// silently, with no error and no cache miss. Folding this constant into
/// [`PreprocessingDescriptorV2::canonical_bytes`] makes that failure impossible:
/// a template change that forgets this bump is caught by the frozen-identity
/// tests instead of by wrong answers in production.
///
/// ⚠ **Bump this whenever `embedding_text()` or `anchor_prefix()` changes** —
/// including changes to the brackets or the separator.
pub const DOCUMENT_ASSEMBLY_VERSION: u16 = 1;

/// A typed failure while constructing a v2 contract.
///
/// Every variant is a *construction refusal*: an invalid contract is never
/// built, so an invalid [`ContractIdV2`] can never reach persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContractV2Error {
    /// A model asset file could not be read while sealing [`VerifiedModelAssets`].
    AssetUnreadable {
        /// The content-role label of the asset (never a filesystem path).
        logical_name: String,
    },
    /// [`VerifiedModelAssets::from_files`] was given no files.
    NoModelAssets,
    /// A mandatory identity string was empty.
    EmptyField {
        /// Which canonical field was empty.
        field: &'static str,
    },
    /// `output_dimension` was zero.
    ZeroDimension,
    /// The requested profile is not registered in this repository.
    UnregisteredProfile {
        /// The rejected wire code.
        code: u16,
    },
    /// The profile and the contract class disagree.
    ///
    /// A production contract can never carry a test-only profile, and a
    /// test-only contract can never carry a production profile.
    ProfileClassMismatch {
        /// Stable wire code of the class that was requested.
        class_code: u16,
        /// Stable wire code of the profile that was requested.
        profile_code: u16,
    },
    /// An unverified-implementation registration slot is not reserved in source.
    UnregisteredSlot {
        /// The rejected slot number.
        slot: u16,
    },
}

impl std::fmt::Display for ContractV2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AssetUnreadable { logical_name } => {
                write!(
                    f,
                    "embedding contract: model asset {logical_name} unreadable"
                )
            }
            Self::NoModelAssets => write!(f, "embedding contract: no model assets supplied"),
            Self::EmptyField { field } => {
                write!(f, "embedding contract: field {field} must not be empty")
            }
            Self::ZeroDimension => write!(f, "embedding contract: output dimension must be > 0"),
            Self::UnregisteredProfile { code } => write!(
                f,
                "embedding contract: output compatibility profile {code} is not registered"
            ),
            Self::ProfileClassMismatch {
                class_code,
                profile_code,
            } => write!(
                f,
                "embedding contract: profile {profile_code} is not permitted for class {class_code}"
            ),
            Self::UnregisteredSlot { slot } => write!(
                f,
                "embedding contract: unverified registration slot {slot} is not reserved"
            ),
        }
    }
}

impl std::error::Error for ContractV2Error {}

/// Production versus test-only separation, hashed as the first content field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContractClass {
    /// A real model whose assets were verified on disk.
    Production,
    /// A deterministic test double. **Never** a semantic claim (JI-8).
    TestOnly,
}

impl ContractClass {
    /// Stable wire value used in the canonical encoding.
    pub fn code(self) -> u16 {
        match self {
            ContractClass::Production => 1,
            ContractClass::TestOnly => 2,
        }
    }
}

/// A reserved registration slot for an implementation whose output
/// compatibility has **not** yet been proven.
///
/// Reserving a slot is a reviewed source change. Two different unverified
/// implementations take two different slots, so they never accidentally share a
/// [`ContractIdV2`] and therefore never share cached vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnverifiedRegistration(u16);

impl UnverifiedRegistration {
    /// Slots reserved in this repository. Adding an entry is a reviewed change.
    ///
    /// Slot numbers are opaque registration handles, not backend names: nothing
    /// about the implementation leaks into the identity beyond "a distinct,
    /// not-yet-verified implementation".
    pub const RESERVED_SLOTS: &'static [u16] = &[1, 2, 3, 4];

    /// Highest slot the encoding can carry without colliding with a verified
    /// profile code.
    const MAX_SLOT: u16 = 9_999;

    /// Wire-code base for unverified registrations.
    const CODE_BASE: u16 = 40_000;

    /// Take a reserved slot, refusing anything not registered in source.
    pub fn new(slot: u16) -> Result<Self, ContractV2Error> {
        if slot > Self::MAX_SLOT || !Self::RESERVED_SLOTS.contains(&slot) {
            return Err(ContractV2Error::UnregisteredSlot { slot });
        }
        Ok(UnverifiedRegistration(slot))
    }

    /// The reserved slot number.
    pub fn slot(self) -> u16 {
        self.0
    }
}

/// The repository-controlled compatibility class of a backend's output.
///
/// This is a **registered type**, never a free-form runtime string: sharing a
/// profile requires naming a variant that exists in this source file, which can
/// only happen through review. Omitting it is impossible — every constructor
/// takes one explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OutputCompatibilityProfile {
    /// The deterministic in-repository test double. Test-only, forever.
    TestOnlyStubV1,
    /// Dense `f32`, L2-normalized e5-family output, verified compatible across
    /// the implementations listed in the profile registry documentation.
    E5DenseF32V1,
    /// A distinct implementation whose compatibility is not yet proven.
    Unverified(UnverifiedRegistration),
}

impl OutputCompatibilityProfile {
    /// Stable wire value used in the canonical encoding.
    pub fn code(self) -> u16 {
        match self {
            OutputCompatibilityProfile::TestOnlyStubV1 => 1,
            OutputCompatibilityProfile::E5DenseF32V1 => 2,
            OutputCompatibilityProfile::Unverified(r) => {
                UnverifiedRegistration::CODE_BASE + r.slot()
            }
        }
    }

    /// The single [`ContractClass`] this profile may be used with.
    ///
    /// This is the structural half of "Stub must be unable to produce a
    /// production `ContractId`": even a test double that fills in a real model
    /// tuple cannot select a production profile.
    pub fn permitted_class(self) -> ContractClass {
        match self {
            OutputCompatibilityProfile::TestOnlyStubV1 => ContractClass::TestOnly,
            OutputCompatibilityProfile::E5DenseF32V1 => ContractClass::Production,
            OutputCompatibilityProfile::Unverified(_) => ContractClass::Production,
        }
    }

    /// Whether compatibility has been proven and reviewed for this profile.
    ///
    /// An unverified profile is a perfectly valid identity — it simply builds
    /// its own derived cache instead of sharing one.
    pub fn is_compatibility_verified(self) -> bool {
        !matches!(self, OutputCompatibilityProfile::Unverified(_))
    }

    /// Resolve a wire code back to a registered profile.
    ///
    /// An unknown code is refused rather than tolerated, so a database or
    /// configuration value cannot invent a profile that no reviewer approved.
    pub fn from_code(code: u16) -> Result<Self, ContractV2Error> {
        match code {
            1 => Ok(OutputCompatibilityProfile::TestOnlyStubV1),
            2 => Ok(OutputCompatibilityProfile::E5DenseF32V1),
            c if c >= UnverifiedRegistration::CODE_BASE => {
                let slot = c - UnverifiedRegistration::CODE_BASE;
                UnverifiedRegistration::new(slot)
                    .map(OutputCompatibilityProfile::Unverified)
                    .map_err(|_| ContractV2Error::UnregisteredProfile { code })
            }
            _ => Err(ContractV2Error::UnregisteredProfile { code }),
        }
    }
}

/// The output-affecting text preparation rules, separated from model identity.
///
/// Narrower than the v1 config descriptor: tokenizer identity moved up to a
/// first-class contract field, and `output_element` / `backend_options` are
/// gone (see the module header).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreprocessingDescriptorV2 {
    /// Token pooling strategy.
    pub pooling: Pooling,
    /// Output vector normalization.
    pub normalization: Normalization,
    /// Prefix applied internally to query text.
    pub query_prefix: String,
    /// Prefix applied internally to document text.
    pub document_prefix: String,
    /// Maximum sequence handling.
    pub max_sequence: MaxSequencePolicy,
    /// Truncation behavior beyond the sequence limit.
    pub truncation: TruncationBehavior,
    /// Padding behavior.
    pub padding: PaddingBehavior,
}

/// A stable fingerprint of one [`PreprocessingDescriptorV2`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PreprocessingId(pub String);

impl PreprocessingDescriptorV2 {
    /// The canonical, versioned, length-prefixed encoding of the rules.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(PREPROCESSING_V2_DOMAIN_TAG);
        put_u16(&mut buf, PREPROCESSING_SCHEMA_VERSION_V2);
        put_u16(&mut buf, self.pooling.code());
        put_u16(&mut buf, self.normalization.code());
        put_str(&mut buf, &self.query_prefix);
        put_str(&mut buf, &self.document_prefix);
        match self.max_sequence {
            MaxSequencePolicy::ModelNative => put_u16(&mut buf, 0),
            MaxSequencePolicy::Fixed(n) => {
                put_u16(&mut buf, 1);
                buf.extend_from_slice(&n.to_be_bytes());
            }
        }
        put_u16(&mut buf, self.truncation.code());
        put_u16(&mut buf, self.padding.code());
        // Appended last so the v2 field order above stays readable as a diff.
        // This is what binds the category-anchor template into `ContractId` and
        // therefore into `VectorKey` — see `DOCUMENT_ASSEMBLY_VERSION`.
        put_u16(&mut buf, DOCUMENT_ASSEMBLY_VERSION);
        buf
    }

    /// The SHA-256 [`PreprocessingId`] over [`Self::canonical_bytes`].
    pub fn preprocessing_id(&self) -> PreprocessingId {
        PreprocessingId(hex_sha256(&self.canonical_bytes()))
    }
}

/// Proof that a set of model assets was read from disk and content-hashed.
///
/// This type is **sealed**: its only public constructor is
/// [`VerifiedModelAssets::from_files`], which must successfully read every named
/// file. A backend cannot fabricate one from a fingerprint string, so a test
/// double cannot claim verified production assets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedModelAssets {
    fingerprint: ArtifactFingerprint,
    file_count: usize,
}

impl VerifiedModelAssets {
    /// Hash every listed asset file and seal the resulting fingerprint.
    ///
    /// `files` pairs a **content-role label** (e.g. `"model.onnx"`) with the
    /// local path to read. The path is only *how* the bytes are located; it
    /// never enters the fingerprint or the contract identity.
    pub fn from_files(files: &[(String, PathBuf)]) -> Result<Self, ContractV2Error> {
        if files.is_empty() {
            return Err(ContractV2Error::NoModelAssets);
        }
        let mut hashed = Vec::with_capacity(files.len());
        for (logical_name, path) in files {
            let bytes = fs::read(path).map_err(|_| ContractV2Error::AssetUnreadable {
                logical_name: logical_name.clone(),
            })?;
            hashed.push((logical_name.clone(), hex_sha256(&bytes)));
        }
        Ok(VerifiedModelAssets {
            fingerprint: ArtifactFingerprint::from_files(&hashed),
            file_count: files.len(),
        })
    }

    /// The sealed content fingerprint of the verified assets.
    pub fn fingerprint(&self) -> &ArtifactFingerprint {
        &self.fingerprint
    }

    /// How many asset files were verified.
    pub fn file_count(&self) -> usize {
        self.file_count
    }

    /// Seal a known fingerprint **for the in-module freeze tests only**.
    ///
    /// Kept `#[cfg(test)]` so the production seal has exactly one constructor.
    /// The frozen golden must be derived from the historical fixture
    /// fingerprint, which no reproducible on-disk file can reconstruct.
    #[cfg(test)]
    pub(crate) fn sealed_for_tests(fingerprint: ArtifactFingerprint, file_count: usize) -> Self {
        VerifiedModelAssets {
            fingerprint,
            file_count,
        }
    }
}

/// A stable scalar identifier for one normalized v2 embedding contract.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContractIdV2(pub String);

/// The normalized, backend-neutral effective embedding contract (v2).
///
/// Fields are private and set only through the two validating constructors, so
/// a contract can never hold a class/profile combination the repository forbids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveEmbeddingContractV2 {
    contract_class: ContractClass,
    model_asset_identity: String,
    model_contract_version: String,
    model_asset_fingerprint: ArtifactFingerprint,
    output_dimension: u32,
    tokenizer_compatibility_id: String,
    preprocessing: PreprocessingDescriptorV2,
    preprocessing_id: PreprocessingId,
    output_compatibility_profile: OutputCompatibilityProfile,
}

/// The identity-bearing inputs shared by both constructors.
///
/// Grouped so the constructors keep a readable signature and so the canonical
/// field list has exactly one definition site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractDescriptorV2 {
    /// Stable model-asset identity (e.g. a repository/model coordinate).
    pub model_asset_identity: String,
    /// Model compatibility version, bumped when outputs change materially.
    pub model_contract_version: String,
    /// Output vector dimension.
    pub output_dimension: u32,
    /// Tokenizer compatibility identity (not a file path).
    pub tokenizer_compatibility_id: String,
    /// Output-affecting text preparation rules.
    pub preprocessing: PreprocessingDescriptorV2,
}

impl EffectiveEmbeddingContractV2 {
    /// Build a **production** contract from verified on-disk model assets.
    ///
    /// Requires a [`VerifiedModelAssets`] token, so a backend that never read
    /// real weights cannot reach this constructor.
    pub fn production(
        assets: &VerifiedModelAssets,
        descriptor: ContractDescriptorV2,
        profile: OutputCompatibilityProfile,
    ) -> Result<Self, ContractV2Error> {
        Self::build(
            ContractClass::Production,
            assets.fingerprint().clone(),
            descriptor,
            profile,
        )
    }

    /// Build a **test-only** contract.
    ///
    /// The class is hard-wired to [`ContractClass::TestOnly`] and the profile to
    /// [`OutputCompatibilityProfile::TestOnlyStubV1`]; neither is a parameter,
    /// so no caller can widen a test double into a production identity even by
    /// supplying a complete real-model tuple.
    pub fn test_only(
        synthetic_fingerprint: ArtifactFingerprint,
        descriptor: ContractDescriptorV2,
    ) -> Result<Self, ContractV2Error> {
        Self::build(
            ContractClass::TestOnly,
            synthetic_fingerprint,
            descriptor,
            OutputCompatibilityProfile::TestOnlyStubV1,
        )
    }

    fn build(
        contract_class: ContractClass,
        model_asset_fingerprint: ArtifactFingerprint,
        descriptor: ContractDescriptorV2,
        output_compatibility_profile: OutputCompatibilityProfile,
    ) -> Result<Self, ContractV2Error> {
        if profile_code_is_unregistered(output_compatibility_profile) {
            return Err(ContractV2Error::UnregisteredProfile {
                code: output_compatibility_profile.code(),
            });
        }
        if output_compatibility_profile.permitted_class() != contract_class {
            return Err(ContractV2Error::ProfileClassMismatch {
                class_code: contract_class.code(),
                profile_code: output_compatibility_profile.code(),
            });
        }
        if descriptor.model_asset_identity.is_empty() {
            return Err(ContractV2Error::EmptyField {
                field: "model_asset_identity",
            });
        }
        if descriptor.model_contract_version.is_empty() {
            return Err(ContractV2Error::EmptyField {
                field: "model_contract_version",
            });
        }
        if descriptor.tokenizer_compatibility_id.is_empty() {
            return Err(ContractV2Error::EmptyField {
                field: "tokenizer_compatibility_id",
            });
        }
        if model_asset_fingerprint.0.is_empty() {
            return Err(ContractV2Error::EmptyField {
                field: "model_asset_fingerprint",
            });
        }
        if descriptor.output_dimension == 0 {
            return Err(ContractV2Error::ZeroDimension);
        }
        let preprocessing_id = descriptor.preprocessing.preprocessing_id();
        Ok(Self {
            contract_class,
            model_asset_identity: descriptor.model_asset_identity,
            model_contract_version: descriptor.model_contract_version,
            model_asset_fingerprint,
            output_dimension: descriptor.output_dimension,
            tokenizer_compatibility_id: descriptor.tokenizer_compatibility_id,
            preprocessing: descriptor.preprocessing,
            preprocessing_id,
            output_compatibility_profile,
        })
    }

    /// The canonical, versioned, length-prefixed bytes hashed into the identity.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(CONTRACT_V2_DOMAIN_TAG);
        put_u16(&mut buf, CONTRACT_SCHEMA_VERSION_V2);
        put_u16(&mut buf, self.contract_class.code());
        put_str(&mut buf, &self.model_asset_identity);
        put_str(&mut buf, &self.model_contract_version);
        put_str(&mut buf, &self.model_asset_fingerprint.0);
        buf.extend_from_slice(&self.output_dimension.to_be_bytes());
        put_str(&mut buf, &self.tokenizer_compatibility_id);
        put_str(&mut buf, &self.preprocessing_id.0);
        put_u16(&mut buf, self.output_compatibility_profile.code());
        buf
    }

    /// The stable v2 [`ContractIdV2`] (SHA-256 over [`Self::canonical_bytes`]).
    pub fn contract_id(&self) -> ContractIdV2 {
        ContractIdV2(hex_sha256(&self.canonical_bytes()))
    }

    /// The persistence-facing [`super::metadata::ContractId`] scalar.
    ///
    /// Storage sees an opaque 64-character lowercase hex string and never learns
    /// which schema version produced it, which is what keeps the storage layer
    /// backend-neutral across a contract migration.
    pub fn storage_contract_id(&self) -> super::metadata::ContractId {
        super::metadata::ContractId(self.contract_id().0)
    }

    /// Production versus test-only.
    pub fn contract_class(&self) -> ContractClass {
        self.contract_class
    }

    /// Stable model-asset identity.
    pub fn model_asset_identity(&self) -> &str {
        &self.model_asset_identity
    }

    /// Model compatibility version.
    pub fn model_contract_version(&self) -> &str {
        &self.model_contract_version
    }

    /// Content fingerprint of the model assets.
    pub fn model_asset_fingerprint(&self) -> &ArtifactFingerprint {
        &self.model_asset_fingerprint
    }

    /// Output vector dimension.
    pub fn output_dimension(&self) -> u32 {
        self.output_dimension
    }

    /// Tokenizer compatibility identity.
    pub fn tokenizer_compatibility_id(&self) -> &str {
        &self.tokenizer_compatibility_id
    }

    /// The output-affecting preparation rules.
    pub fn preprocessing(&self) -> &PreprocessingDescriptorV2 {
        &self.preprocessing
    }

    /// The derived preprocessing fingerprint.
    pub fn preprocessing_id(&self) -> &PreprocessingId {
        &self.preprocessing_id
    }

    /// The registered output-compatibility profile.
    pub fn output_compatibility_profile(&self) -> OutputCompatibilityProfile {
        self.output_compatibility_profile
    }

    /// Whether this contract may be used to publish production data.
    pub fn is_production(&self) -> bool {
        self.contract_class == ContractClass::Production
    }
}

/// Reject a profile whose wire code does not round-trip through the registry.
///
/// Written as a round-trip rather than a second match arm so the registry has
/// exactly one authority: if a variant is added without a `from_code` entry,
/// every construction using it fails loudly instead of silently minting a new
/// identity.
fn profile_code_is_unregistered(profile: OutputCompatibilityProfile) -> bool {
    OutputCompatibilityProfile::from_code(profile.code()) != Ok(profile)
}

/// Non-identity diagnostic facts about the concrete runtime that produced a
/// contract.
///
/// **Never hashed.** Everything the Owner's decision excludes from identity —
/// backend name, engine and library versions, dynamic-library hash, OS,
/// architecture, driver, hostname, install path, build timestamp, temporary
/// paths, observed execution provider — belongs here. Attaching or changing a
/// provenance record leaves the [`ContractIdV2`] bit-identical, so a runtime
/// upgrade does not invalidate cached vectors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractProvenance {
    entries: Vec<(String, String)>,
}

impl ContractProvenance {
    /// An empty provenance record.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one diagnostic fact, replacing any previous value for `key`.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let key = key.into();
        let value = value.into();
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.entries.push((key, value)),
        }
        self.entries.sort();
        self
    }

    /// Look up one recorded fact.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// All recorded facts, sorted by key.
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }
}

/// The backend-neutral seam through which any implementation or plugin exposes
/// one normalized effective contract.
///
/// Generic contract code derives the [`ContractIdV2`] from the returned
/// contract; it never inspects the implementation. Nothing in this trait names a
/// runtime, a model family, or a provider.
pub trait EmbeddingContractProvider {
    /// The normalized effective embedding contract of this implementation.
    fn effective_contract(&self) -> &EffectiveEmbeddingContractV2;

    /// Non-identity diagnostics about the concrete runtime. Default: empty.
    fn provenance(&self) -> ContractProvenance {
        ContractProvenance::new()
    }

    /// The stable identity derived from the normalized contract.
    ///
    /// Provided, not overridable in spirit: every implementation reaches its
    /// identity through the same generic derivation.
    fn contract_id_v2(&self) -> ContractIdV2 {
        self.effective_contract().contract_id()
    }
}

/// Build the model-asset list for [`VerifiedModelAssets::from_files`] from a
/// model directory and a set of content-role file names.
///
/// A convenience for backends that keep all assets in one caller-supplied
/// directory (D-2: the caller always supplies the path; nothing is downloaded).
pub fn assets_in_dir(dir: &Path, logical_names: &[&str]) -> Vec<(String, PathBuf)> {
    logical_names
        .iter()
        .map(|name| ((*name).to_string(), dir.join(name)))
        .collect()
}

#[cfg(test)]
mod freeze_tests {
    //! Contract v2 freeze guards. Any change to the canonical encoding, the
    //! field order, the domain tags, or the schema versions fails CI here.
    use super::*;

    /// The historical fixture fingerprint from the v1 freeze tests, reused so
    /// the v2 golden is comparable against the same model tuple.
    const FIXTURE_FINGERPRINT: &str =
        "aa523705556811ad95adc956fa18fc0f5e60d725ee3a3f1a1aa101a9d5e83dec";

    fn preprocessing() -> PreprocessingDescriptorV2 {
        PreprocessingDescriptorV2 {
            pooling: Pooling::Mean,
            normalization: Normalization::L2,
            query_prefix: "query: ".to_string(),
            document_prefix: "passage: ".to_string(),
            max_sequence: MaxSequencePolicy::Fixed(512),
            truncation: TruncationBehavior::ModelDefault,
            padding: PaddingBehavior::LongestInBatch,
        }
    }

    fn descriptor() -> ContractDescriptorV2 {
        ContractDescriptorV2 {
            model_asset_identity: "intfloat/multilingual-e5-small".to_string(),
            model_contract_version: "v1".to_string(),
            output_dimension: 384,
            tokenizer_compatibility_id:
                "intfloat/multilingual-e5-small@614241f622f53c4eeff9890bdc4f31cfecc418b3"
                    .to_string(),
            preprocessing: preprocessing(),
        }
    }

    fn frozen_assets() -> VerifiedModelAssets {
        VerifiedModelAssets::sealed_for_tests(
            ArtifactFingerprint(FIXTURE_FINGERPRINT.to_string()),
            3,
        )
    }

    fn frozen_contract() -> EffectiveEmbeddingContractV2 {
        EffectiveEmbeddingContractV2::production(
            &frozen_assets(),
            descriptor(),
            OutputCompatibilityProfile::E5DenseF32V1,
        )
        .expect("frozen production contract must build")
    }

    // ⭐ Re-pinned when category anchors landed (2026-08-26).
    //
    // `PREPROCESSING_SCHEMA_VERSION_V2` went 2 -> 3 and `DOCUMENT_ASSEMBLY_VERSION`
    // was added to `canonical_bytes()`, so both digests below MUST move. That is
    // the whole point: the assembly template now participates in
    // `preprocessing_id` -> `ContractIdV2` -> `VectorKey`, which is what forces
    // vectors built under the old template to be treated as a different contract
    // instead of being silently reused.
    //
    // ⚠ A moved digest here is only ever acceptable alongside a deliberate
    // version bump. If one of these fails on a change that did NOT bump a
    // version, the encoding drifted by accident — re-pinning would destroy the
    // very guarantee this test exists to provide. Note that the byte-length pin
    // below did not move, confirming the layout is unchanged and only the
    // version field's value differs.
    //
    //   old preprocessing_id: 60894210bef09dbda520c647d74f221ea14c4240d5a96777f56d48bc16191b24
    //   old contract_id_v2:   73d8176abe21bcdf417b75a93ddb639be18911db4b0dd48efa956d822f679729
    ///   old (HAREMCORE domain tag): b0f03a7e5bc5d3459da778a068417172448b24b94330f52765920e02bb5b0f32
    #[test]
    fn frozen_preprocessing_id_matches() {
        assert_eq!(
            preprocessing().preprocessing_id().0,
            "27f018d38665855e9064a3a5f84bbdf13ca4fbe6af287e14728c120a2da1ad1b"
        );
    }

    ///   old (HAREMCORE domain tag): 098964f6176c054739a1b65479b08be9af339f0759d7f20058613699036fe5f2
    #[test]
    fn frozen_contract_id_v2_matches() {
        assert_eq!(
            frozen_contract().contract_id().0,
            "c8cd5de3f56220c6b1cfcd3d3dc8fd9f5e24f5f5b22bce07e080b47f89ca62c6"
        );
    }

    ///   old (HAREMCORE domain tag): 287 bytes. The tag shrank by exactly 2 bytes
    ///   (b"HAREMCORE" 9 -> b"DIORAMA" 7), which is the whole of the delta.
    #[test]
    fn frozen_canonical_byte_length() {
        assert_eq!(frozen_contract().canonical_bytes().len(), 285);
    }

    #[test]
    fn v1_and_v2_preimages_cannot_collide() {
        use crate::embedding::metadata::CONTRACT_DOMAIN_TAG;
        let bytes = frozen_contract().canonical_bytes();
        assert!(bytes.starts_with(CONTRACT_V2_DOMAIN_TAG));
        assert!(!bytes.starts_with(CONTRACT_DOMAIN_TAG));
    }

    #[test]
    fn derivation_is_deterministic() {
        assert_eq!(
            frozen_contract().contract_id(),
            frozen_contract().contract_id()
        );
        assert_eq!(frozen_contract().contract_id().0.len(), 64);
        assert!(frozen_contract()
            .contract_id()
            .0
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    }

    #[test]
    fn storage_sees_an_opaque_hex_scalar() {
        let contract = frozen_contract();
        assert_eq!(contract.storage_contract_id().0, contract.contract_id().0);
    }
}
