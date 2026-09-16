//! Golden tests for the C-2 canonical config encoding and derived identities.
//!
//! The canonical bytes and `ConfigId` are frozen goldens computed independently
//! (a Python reference implementation of the same length-prefixed big-endian
//! encoding). Any drift in field order/encoding must break these tests and
//! requires bumping `DESCRIPTOR_SCHEMA_VERSION`.

use dio_retrieval::embedding::metadata::{
    ArtifactFingerprint, BackendKind, EmbeddingConfigDescriptorV1, EmbeddingMetadata,
    MaxSequencePolicy, Normalization, OutputElement, PaddingBehavior, Pooling, TruncationBehavior,
};
use dio_retrieval::EmbeddingAdapter;
use dio_retrieval::StubEmbeddingBackend;

/// A fixed descriptor whose canonical encoding is pinned as a golden.
fn golden_descriptor() -> EmbeddingConfigDescriptorV1 {
    EmbeddingConfigDescriptorV1 {
        pooling: Pooling::Mean,
        normalization: Normalization::L2,
        query_prefix: "q:".to_string(),
        document_prefix: "d:".to_string(),
        tokenizer_id: "tok".to_string(),
        tokenizer_revision: "r1".to_string(),
        tokenizer_artifact_id: "art".to_string(),
        max_sequence: MaxSequencePolicy::Fixed(128),
        truncation: TruncationBehavior::ModelDefault,
        padding: PaddingBehavior::None,
        // Intentionally unsorted to prove canonicalization sorts by key.
        output_element: OutputElement::F32,
        backend_options: vec![
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
        ],
    }
}

// old (HAREMCORE domain tag): the same bytes prefixed with 484152454d434f5245 ("HAREMCORE") instead of 44494f52414d41 ("DIORAMA");
// nothing after the tag changed.
const GOLDEN_BYTES_HEX: &str = "44494f52414d412f454d425f4346472f76310000010001000100000002713a00000002643a00000003746f6b00000002723100000003617274000100000080000100000001000000020000000161000000013100000001620000000132";
// old (HAREMCORE domain tag): 2f0e367a2a027ac170cef2dea13144da75891ea4fe3ce24795d999d29288ef5b
const GOLDEN_CONFIG_ID: &str = "16fb0b9986ee6a3f59990775521b8d36cd7932cb2c36ffead7c9e34c44f588e2";

fn hex(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[test]
fn canonical_bytes_match_golden() {
    let d = golden_descriptor();
    assert_eq!(hex(&d.canonical_bytes()), GOLDEN_BYTES_HEX);
}

#[test]
fn config_id_matches_golden() {
    let d = golden_descriptor();
    assert_eq!(d.config_id().0, GOLDEN_CONFIG_ID);
}

#[test]
fn backend_options_order_does_not_affect_config_id() {
    let mut d1 = golden_descriptor();
    let mut d2 = golden_descriptor();
    d1.backend_options = vec![("a".into(), "1".into()), ("b".into(), "2".into())];
    d2.backend_options = vec![("b".into(), "2".into()), ("a".into(), "1".into())];
    assert_eq!(d1.config_id(), d2.config_id());
}

#[test]
fn changing_any_field_changes_config_id() {
    let base = golden_descriptor().config_id();
    let mut changed = golden_descriptor();
    changed.query_prefix = "query:".into();
    assert_ne!(base, changed.config_id());

    let mut changed2 = golden_descriptor();
    changed2.normalization = Normalization::None;
    assert_ne!(base, changed2.config_id());
}

///   old (HAREMCORE domain tag): 8de3a696048fa37e77e39805fe01a9f0629aa50c1a9d5492090d9f71db5d552e
#[test]
fn stub_artifact_fingerprint_is_content_based_and_stable() {
    let fp = ArtifactFingerprint::from_files(&[("stub".into(), "stub".into())]);
    assert_eq!(
        fp.0,
        "3be711927ca8e888906e25f604c9f5ce1377440e362bf3667294d5219b724b0a"
    );
}

#[test]
fn artifact_fingerprint_is_order_independent() {
    let a = ArtifactFingerprint::from_files(&[
        ("model.onnx".into(), "aaa".into()),
        ("tokenizer.json".into(), "bbb".into()),
    ]);
    let b = ArtifactFingerprint::from_files(&[
        ("tokenizer.json".into(), "bbb".into()),
        ("model.onnx".into(), "aaa".into()),
    ]);
    assert_eq!(a, b);
}

#[test]
fn metadata_constructor_derives_config_id() {
    let d = golden_descriptor();
    let meta = EmbeddingMetadata::new(
        BackendKind::Onnx,
        "m",
        "rev",
        ArtifactFingerprint::from_files(&[("f".into(), "h".into())]),
        d.clone(),
        384,
    );
    assert_eq!(meta.config_id, d.config_id());
    assert_eq!(meta.dimension, 384);
}

#[test]
fn contract_compat_ignores_backend_kind_but_requires_identity_tuple() {
    let stub = StubEmbeddingBackend::default();
    let key = stub.metadata().contract_key();
    // Same backend => compatible.
    assert!(stub.metadata().is_compatible_with(&key));

    // A different dimension breaks the contract.
    let mut other = key.clone();
    other.dimension += 1;
    assert!(!stub.metadata().is_compatible_with(&other));
}
