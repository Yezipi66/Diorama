//! Unit tests for the semantic mapping contract (frozen hashes, derived-key
//! identity, error-display stability, object safety).
//!
//! These lived inline in `src/mapping/mod.rs` and were moved here as
//! integration tests so the whole split module is exercised through its public
//! façade.

use dio_core::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{
    content_sha256, decode_payload, encode_payload, MappingStoreError, MappingWriteOutcome,
    SemanticMapping, SemanticMappingStore, VectorKey,
};

const FROZEN_CONTRACT_ID: &str = "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";
const CONTENT_BODY: &str = "Alice promised to return the borrowed book next week.";

fn mapping(revision: &str) -> SemanticMapping {
    SemanticMapping::new(
        RevisionId::new(revision),
        ContractId(FROZEN_CONTRACT_ID.to_string()),
        content_sha256(CONTENT_BODY),
        384,
    )
}

#[test]
fn golden_content_sha256() {
    assert_eq!(
        content_sha256(CONTENT_BODY),
        [
            0x2c, 0x24, 0x63, 0x44, 0x62, 0x11, 0x60, 0x43, 0xdb, 0xee, 0xb6, 0x88, 0x45, 0x08,
            0x9e, 0xec, 0x6c, 0xb3, 0xe1, 0xf2, 0x17, 0xa3, 0x86, 0x5f, 0xae, 0x18, 0x90, 0x41,
            0x42, 0x44, 0xfc, 0xd9,
        ]
    );
}

///   old (HAREMCORE domain tag): bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de
#[test]
fn new_derives_key_from_revision_and_contract() {
    let mapping = mapping("rev-0001");
    assert_eq!(
        mapping.key(),
        &VectorKey::derive(mapping.revision(), mapping.contract_id())
    );
    assert_eq!(
        mapping.key().to_hex(),
        "2a76233b150bc634bf5ca583d1c2ca2268d07586ad14ea35676b49a48e82851f"
    );
}

#[test]
fn semantic_mapping_exposes_minimal_persisted_contract() {
    let mapping = mapping("rev-0001");
    assert_eq!(mapping.revision().as_str(), "rev-0001");
    assert_eq!(mapping.contract_id().0, FROZEN_CONTRACT_ID);
    assert_eq!(mapping.content_sha256(), &content_sha256(CONTENT_BODY));
    assert_eq!(mapping.dimension(), 384);
}

#[test]
fn payload_identity_is_minimal_immutable_subset() {
    let mapping = mapping("rev-0001");
    let identity = mapping.payload_identity();
    assert_eq!(identity.revision_id, "rev-0001");
    assert_eq!(identity.contract_id, FROZEN_CONTRACT_ID);
    assert_eq!(identity.content_sha256, mapping.content_sha256());

    let bytes = encode_payload(&identity, 0, &[]).unwrap();
    let decoded = decode_payload(&bytes, FROZEN_CONTRACT_ID, 0).unwrap();
    assert_eq!(decoded.revision_id, "rev-0001");
    assert_eq!(decoded.content_sha256, *mapping.content_sha256());
}

#[test]
fn different_revision_yields_different_mapping_key() {
    assert_ne!(mapping("rev-0001").key(), mapping("rev-0002").key());
}

#[test]
fn contract_change_changes_vector_key() {
    let base = mapping("rev-0001");
    let other = SemanticMapping::new(
        RevisionId::new("rev-0001"),
        ContractId("different-contract".to_string()),
        content_sha256(CONTENT_BODY),
        384,
    );
    assert_ne!(base.key(), other.key());
}

#[test]
fn store_error_display_is_stable() {
    assert_eq!(
        MappingStoreError::Backend("disk full".into()).to_string(),
        "semantic mapping store backend error: disk full"
    );
    assert_eq!(
        MappingStoreError::RevisionNotFound {
            revision: RevisionId::new("rev-0001"),
        }
        .to_string(),
        "semantic mapping store: unknown revision rev-0001"
    );
    assert_eq!(
        MappingStoreError::Conflict {
            revision: RevisionId::new("rev-0001"),
            contract_id: ContractId(FROZEN_CONTRACT_ID.to_string()),
        }
        .to_string(),
        format!(
            "semantic mapping store: conflicting immutable mapping for \
             revision rev-0001 contract {FROZEN_CONTRACT_ID}"
        )
    );
    assert_eq!(
        MappingStoreError::CorruptStoredMapping {
            reason: "key mismatch".into(),
        }
        .to_string(),
        "semantic mapping store: corrupt stored mapping: key mismatch"
    );
    assert_eq!(
        MappingStoreError::InvariantViolation {
            reason: "hash mismatch".into(),
        }
        .to_string(),
        "semantic mapping store: invariant violation: hash mismatch"
    );
}

#[test]
fn store_error_variants_are_programmatically_distinct() {
    // D-B: a missing Revision must never be indistinguishable from a stale
    // head, and must never be folded into `Backend`.
    let missing = MappingStoreError::RevisionNotFound {
        revision: RevisionId::new("rev-0001"),
    };
    assert!(matches!(
        missing,
        MappingStoreError::RevisionNotFound { .. }
    ));
    assert_ne!(missing, MappingStoreError::Backend("rev-0001".into()));

    // D-C: a uniqueness collision is not an infrastructure failure.
    let conflict = MappingStoreError::Conflict {
        revision: RevisionId::new("rev-0001"),
        contract_id: ContractId(FROZEN_CONTRACT_ID.to_string()),
    };
    assert!(matches!(conflict, MappingStoreError::Conflict { .. }));
    assert_ne!(
        conflict,
        MappingStoreError::CorruptStoredMapping { reason: "x".into() }
    );
}

#[test]
fn stale_is_an_outcome_not_an_error() {
    // `Stale` deliberately lives on the success side of the result type.
    type Outcome = Result<MappingWriteOutcome, MappingStoreError>;
    // A consumer reaches `Stale` through the `Ok` arm, never through `Err`.
    let outcome: Outcome = Ok(MappingWriteOutcome::Stale);
    assert!(matches!(outcome, Ok(MappingWriteOutcome::Stale)));
    assert_ne!(MappingWriteOutcome::Stale, MappingWriteOutcome::Applied);
}

#[test]
fn store_trait_is_object_safe() {
    let _: Option<&dyn SemanticMappingStore> = None;
}
