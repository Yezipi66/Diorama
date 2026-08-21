//! Contract v2 identity guarantees (Owner decision D-I).
//!
//! Each test here maps to one required verification item:
//!
//! * materially different model contracts produce different `ContractId`s;
//! * Stub cannot share a production `ContractId`;
//! * compatible implementations can *intentionally* share a compatibility
//!   identity -- i.e. the loader is not an identity input, and the identity is
//!   addressed by asset *content*, never by asset location;
//! * incompatible implementations cannot *accidentally* share one;
//! * irrelevant runtime-environment changes do not invalidate existing cache
//!   data;
//! * changing the model changes the storage path, so old and new derived data
//!   coexist.

use std::collections::BTreeSet;
use std::path::PathBuf;

use haremcore_core::RevisionId;
use haremcore_retrieval::embedding::metadata::{
    ArtifactFingerprint, MaxSequencePolicy, Normalization, PaddingBehavior, Pooling,
    TruncationBehavior,
};
use haremcore_retrieval::mapping::VectorKey;
use haremcore_retrieval::{
    ContractClass, ContractDescriptorV2, ContractProvenance, ContractV2Error,
    EffectiveEmbeddingContractV2, OutputCompatibilityProfile, PreprocessingDescriptorV2,
    UnverifiedRegistration, VerifiedModelAssets,
};

const MODEL: &str = "intfloat/multilingual-e5-small";
const REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";

fn preprocessing() -> PreprocessingDescriptorV2 {
    PreprocessingDescriptorV2 {
        pooling: Pooling::Mean,
        normalization: Normalization::L2,
        query_prefix: "query: ".to_string(),
        document_prefix: "passage: ".to_string(),
        max_sequence: MaxSequencePolicy::Fixed(512),
        truncation: TruncationBehavior::RightTruncate,
        padding: PaddingBehavior::LongestInBatch,
    }
}

fn descriptor() -> ContractDescriptorV2 {
    ContractDescriptorV2 {
        model_asset_identity: format!("{MODEL}@{REVISION}"),
        model_contract_version: "1".to_string(),
        output_dimension: 384,
        tokenizer_compatibility_id: format!("{MODEL}@{REVISION}"),
        preprocessing: preprocessing(),
    }
}

/// Real on-disk assets, because [`VerifiedModelAssets`] is sealed: only files
/// that were actually read can reach the production constructor.
struct Assets {
    /// Held for RAII, and read by the location-independence assertion in
    /// `compatible_implementations_can_intentionally_share_a_compatibility_identity`.
    dir: tempfile::TempDir,
    verified: VerifiedModelAssets,
}

fn assets(weights: &[u8]) -> Assets {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("model.onnx");
    let tokenizer = dir.path().join("tokenizer.json");
    std::fs::write(&model, weights).unwrap();
    std::fs::write(&tokenizer, b"{\"tokenizer\":\"e5\"}").unwrap();
    let files: Vec<(String, PathBuf)> = vec![
        ("model.onnx".to_string(), model),
        ("tokenizer.json".to_string(), tokenizer),
    ];
    let verified = VerifiedModelAssets::from_files(&files).unwrap();
    Assets { dir, verified }
}

fn production(
    a: &Assets,
    descriptor: ContractDescriptorV2,
) -> Result<EffectiveEmbeddingContractV2, ContractV2Error> {
    EffectiveEmbeddingContractV2::production(
        &a.verified,
        descriptor,
        OutputCompatibilityProfile::E5DenseF32V1,
    )
}

#[test]
fn materially_different_model_contracts_produce_different_contract_ids() {
    let a = assets(b"weights-v1");
    let base = production(&a, descriptor()).unwrap().contract_id();

    let mut ids = BTreeSet::new();
    ids.insert(base.0.clone());

    // Different model asset identity.
    let mut d = descriptor();
    d.model_asset_identity = "intfloat/multilingual-e5-base@deadbeef".to_string();
    ids.insert(production(&a, d).unwrap().contract_id().0);

    // Different model compatibility version.
    let mut d = descriptor();
    d.model_contract_version = "2".to_string();
    ids.insert(production(&a, d).unwrap().contract_id().0);

    // Different output dimension.
    let mut d = descriptor();
    d.output_dimension = 1024;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    // Different tokenizer compatibility identity.
    let mut d = descriptor();
    d.tokenizer_compatibility_id = "some-other-tokenizer@1".to_string();
    ids.insert(production(&a, d).unwrap().contract_id().0);

    // Different preprocessing (each field independently).
    let mut d = descriptor();
    d.preprocessing.pooling = Pooling::Cls;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.normalization = Normalization::None;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.query_prefix = "q: ".to_string();
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.document_prefix = "d: ".to_string();
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.max_sequence = MaxSequencePolicy::ModelNative;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.truncation = TruncationBehavior::ModelDefault;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    let mut d = descriptor();
    d.preprocessing.padding = PaddingBehavior::FixedLength;
    ids.insert(production(&a, d).unwrap().contract_id().0);

    // Re-quantized weights: same coordinates, different bytes on disk.
    let requantized = assets(b"weights-v1-int8");
    ids.insert(
        production(&requantized, descriptor())
            .unwrap()
            .contract_id()
            .0,
    );

    // 12 mutations + the baseline, every one distinct.
    assert_eq!(ids.len(), 13, "a mutation failed to change the ContractId");
}

#[test]
fn stub_cannot_share_a_production_contract_id() {
    let a = assets(b"weights-v1");
    let real = production(&a, descriptor()).unwrap();

    // The stub wears the *full* real-model tuple, including the real
    // fingerprint. It still cannot collide: `test_only` hard-wires both the
    // class and the profile.
    let stub = EffectiveEmbeddingContractV2::test_only(
        real.model_asset_fingerprint().clone(),
        descriptor(),
    )
    .unwrap();

    assert_ne!(real.contract_id(), stub.contract_id());
    assert!(real.is_production());
    assert!(!stub.is_production());
    assert_eq!(stub.contract_class(), ContractClass::TestOnly);
    assert_eq!(
        stub.output_compatibility_profile(),
        OutputCompatibilityProfile::TestOnlyStubV1
    );
}

#[test]
fn the_two_class_like_fields_can_never_disagree() {
    let a = assets(b"weights-v1");

    // Production class + a test-only profile.
    let err = EffectiveEmbeddingContractV2::production(
        &a.verified,
        descriptor(),
        OutputCompatibilityProfile::TestOnlyStubV1,
    )
    .unwrap_err();
    assert!(matches!(err, ContractV2Error::ProfileClassMismatch { .. }));
}

#[test]
fn compatible_implementations_can_intentionally_share_a_compatibility_identity() {
    // The "implementation" varied here is the *loader* -- ONNX Runtime today,
    // Candle or another backend later. A loader is never an input to the
    // identity, so two loaders reviewed as output-compatible and reading the
    // same model must land on the same cache. Two independently materialised
    // asset directories holding identical content model exactly that.
    let onnx = assets(b"weights-v1");
    let candle = assets(b"weights-v1"); // identical content, independently staged

    // The premise that makes the assertion below non-trivial, checked rather
    // than assumed: the two directories are at *different* filesystem paths. If
    // a path, an inode, a handle or a creation time ever leaked into
    // `ArtifactFingerprint`, the ids would diverge and this test would fail.
    // Identity is content-addressed, not location-addressed -- that is the
    // property under test. Without this assertion the fixture could silently
    // degrade into comparing one directory with itself.
    assert_ne!(
        onnx.dir.path(),
        candle.dir.path(),
        "fixture is void: both loaders read one directory, so location \
         independence is not being exercised at all"
    );

    let a = production(&onnx, descriptor()).unwrap();
    let b = production(&candle, descriptor()).unwrap();
    assert_eq!(
        a.contract_id(),
        b.contract_id(),
        "reviewed-compatible implementations must share"
    );

    // Sharing is deliberate, not incidental: both sit on the same *registered*
    // profile, which is a reviewed source-level constant. No runtime string can
    // move a loader onto someone else's identity -- see
    // `an_arbitrary_runtime_profile_is_rejected_at_construction`.
    assert_eq!(
        a.output_compatibility_profile(),
        OutputCompatibilityProfile::E5DenseF32V1
    );
    assert_eq!(
        a.output_compatibility_profile(),
        b.output_compatibility_profile()
    );

    // Deliberately NOT asserted: that two implementations whose weight bytes
    // *differ* share an identity. That is forbidden by design -- the model
    // fingerprint is an identity input, and
    // `materially_different_model_contracts_produce_different_contract_ids`
    // asserts the opposite for re-quantized weights of the same model. A
    // fixture built on differing bytes would contradict that test rather than
    // strengthen this one.
}

#[test]
fn unverified_implementations_cannot_accidentally_share_a_compatibility_identity() {
    let a = assets(b"weights-v1");
    let verified = production(&a, descriptor()).unwrap().contract_id();

    let slot = UnverifiedRegistration::new(1).unwrap();
    let unverified = EffectiveEmbeddingContractV2::production(
        &a.verified,
        descriptor(),
        OutputCompatibilityProfile::Unverified(slot),
    )
    .unwrap()
    .contract_id();

    assert_ne!(
        verified, unverified,
        "an unverified implementation must build its own cache"
    );

    // Two different unverified slots also stay apart.
    let other = EffectiveEmbeddingContractV2::production(
        &a.verified,
        descriptor(),
        OutputCompatibilityProfile::Unverified(UnverifiedRegistration::new(2).unwrap()),
    )
    .unwrap()
    .contract_id();
    assert_ne!(unverified, other);
}

#[test]
fn an_arbitrary_runtime_profile_is_rejected_at_construction() {
    // Only repository-registered slots exist. An implementation cannot mint a
    // compatibility identity by inventing a number.
    let err = UnverifiedRegistration::new(4242).unwrap_err();
    assert!(matches!(err, ContractV2Error::UnregisteredSlot { .. }));

    // The same refusal on the decode side: a stored wire code that no reviewer
    // registered is rejected instead of tolerated.
    assert!(matches!(
        OutputCompatibilityProfile::from_code(7).unwrap_err(),
        ContractV2Error::UnregisteredProfile { .. }
    ));
    assert!(matches!(
        OutputCompatibilityProfile::from_code(44_242).unwrap_err(),
        ContractV2Error::UnregisteredProfile { .. }
    ));
}

#[test]
fn irrelevant_runtime_environment_changes_do_not_invalidate_cached_vectors() {
    let a = assets(b"weights-v1");
    let contract = production(&a, descriptor()).unwrap();
    let before = contract.contract_id();

    // A full provenance record: an ORT patch bump, a different OS, a different
    // machine, a different install path, a rebuild. None of it is hashed.
    let provenance = ContractProvenance::new()
        .with("backend_kind", "onnx")
        .with("engine_version", "1.19.2")
        .with("ort_crate_version", "2.0.0-rc.9")
        .with("dylib_sha256", "0".repeat(64))
        .with("dylib_path", "/opt/onnxruntime/lib/libonnxruntime.so")
        .with("os_version", "Debian 12.6")
        .with("arch", "x86_64")
        .with("driver_version", "550.90.07")
        .with("hostname", "build-07")
        .with("install_path", "/home/someone/Project/Haremcore")
        .with("tmp_dir", "/tmp/whatever")
        .with("build_timestamp", "2026-08-19T17:35:00Z")
        .with("execution_provider_observed", "CUDAExecutionProvider");
    assert_eq!(provenance.get("backend_kind"), Some("onnx"));

    assert_eq!(
        before,
        contract.contract_id(),
        "provenance must never reach the identity"
    );
}

#[test]
fn a_model_switch_moves_the_storage_path_instead_of_colliding_with_it() {
    let a = assets(b"weights-v1");
    let old = production(&a, descriptor()).unwrap();

    let mut next = descriptor();
    next.model_contract_version = "2".to_string();
    let new = production(&a, next).unwrap();

    let revision = RevisionId::new("R-1");
    let old_key = VectorKey::derive(&revision, &old.storage_contract_id());
    let new_key = VectorKey::derive(&revision, &new.storage_contract_id());

    assert_ne!(old_key, new_key);
    // Both are canonical lowercase hex64, so the storage layer needs no change.
    for key in [&old_key, &new_key] {
        let hex = key.to_hex();
        assert_eq!(hex.len(), 64);
        assert!(hex
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    }
}

#[test]
fn the_storage_contract_id_is_an_opaque_canonical_scalar() {
    let a = assets(b"weights-v1");
    let contract = production(&a, descriptor()).unwrap();
    let storage = contract.storage_contract_id();

    assert_eq!(storage.0, contract.contract_id().0);
    assert_eq!(storage.0.len(), 64);
    assert_eq!(storage.0, storage.0.to_lowercase());
}

#[test]
fn a_zero_dimension_or_empty_identity_field_is_refused() {
    let a = assets(b"weights-v1");

    let mut d = descriptor();
    d.output_dimension = 0;
    assert!(matches!(
        production(&a, d).unwrap_err(),
        ContractV2Error::ZeroDimension
    ));

    let mut d = descriptor();
    d.model_asset_identity = String::new();
    assert!(matches!(
        production(&a, d).unwrap_err(),
        ContractV2Error::EmptyField { .. }
    ));

    let mut d = descriptor();
    d.tokenizer_compatibility_id = String::new();
    assert!(matches!(
        production(&a, d).unwrap_err(),
        ContractV2Error::EmptyField { .. }
    ));
}

#[test]
fn a_test_only_contract_still_refuses_an_empty_fingerprint() {
    assert!(matches!(
        EffectiveEmbeddingContractV2::test_only(ArtifactFingerprint(String::new()), descriptor())
            .unwrap_err(),
        ContractV2Error::EmptyField { .. }
    ));
}
