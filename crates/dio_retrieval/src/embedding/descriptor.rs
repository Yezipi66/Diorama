//! The output-affecting text preparation rules and the effective embedding contract.

use super::compatibility::OutputCompatibilityProfile;
use super::contract_id::{
    ContractClass, ContractIdV2, CONTRACT_SCHEMA_VERSION_V2, CONTRACT_V2_DOMAIN_TAG,
    DOCUMENT_ASSEMBLY_VERSION, PREPROCESSING_SCHEMA_VERSION_V2, PREPROCESSING_V2_DOMAIN_TAG,
};
use super::contract_v2::ContractV2Error;
use super::metadata::{
    hex_sha256, put_str, put_u16, ArtifactFingerprint, MaxSequencePolicy, Normalization,
    PaddingBehavior, Pooling, TruncationBehavior,
};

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

impl EffectiveEmbeddingContractV2 {
    /// Build a **production** contract from verified on-disk model assets.
    ///
    /// Requires a [`super::assets::VerifiedModelAssets`] token, so a backend that
    /// never read real weights cannot reach this constructor.
    pub fn production(
        assets: &super::assets::VerifiedModelAssets,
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

    fn frozen_assets() -> super::super::assets::VerifiedModelAssets {
        super::super::assets::VerifiedModelAssets::sealed_for_tests(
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
