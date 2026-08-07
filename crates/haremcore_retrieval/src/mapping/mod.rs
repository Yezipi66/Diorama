//! Persistent semantic mapping -- **contract & codec foundation** (Slice 1).
//!
//! This module defines the candidate first accepted v1 identity and payload
//! contracts that later persistence work may build on. It performs no persistence
//! itself: there is no SQLite, filesystem, migration, background work, or
//! retrieval policy.
//!
//! A semantic mapping describes exactly one immutable Revision under one
//! embedding Contract mapped to one vector artifact. [`VectorKey`] is derived
//! from `(revision_id, contract_id)` only. Session does not participate in that
//! identity; future Memory Migration identity semantics are outside Slice 1.
//!
//! Memory ownership, Character ownership, provenance, and active-head truth stay
//! authoritative in the existing Memory/Revision store. They are not duplicated
//! in [`SemanticMapping`] or the external [`payload`]. `memories.head` remains
//! the source of truth for the active Revision.
//!
//! Dependency direction: this lives in `haremcore_retrieval`, which depends only
//! on `haremcore_core` (+ `sha2`). The [`SemanticMappingStore`] trait is defined
//! here without a dependency on `haremcore_store`.

pub mod payload;
pub mod vector_key;

pub use payload::{
    decode_payload, encode_payload, PayloadError, PayloadIdentity, VectorPayload, ELEMENT_TYPE_F32,
    PAYLOAD_DOMAIN_TAG, PAYLOAD_LAYOUT_VERSION, SHA256_LEN,
};
pub use vector_key::{VectorKey, VECKEY_DOMAIN_TAG, VECKEY_SCHEMA_VERSION};

use haremcore_core::RevisionId;
use sha2::{Digest, Sha256};

use crate::embedding::metadata::ContractId;

/// SHA-256 of a Revision `content_body`.
///
/// This binds a stored vector to the exact authoritative content it embeds. The
/// hash covers `content_body` only and is independent of any embedding prefix.
pub fn content_sha256(content_body: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(content_body.as_bytes()));
    out
}

/// The persisted semantic mapping for one Revision under one embedding Contract.
///
/// The record contains only the derived vector key, Revision identity, Contract
/// identity, content binding, and vector dimension. Ownership, provenance,
/// migration state, active state, vector bytes, body text, local paths, and
/// timestamps remain outside this contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticMapping {
    /// Derived composite identity for `(revision, contract_id)`.
    key: VectorKey,
    /// Immutable Revision whose content was embedded.
    revision: RevisionId,
    /// Embedding Contract used to produce the vector artifact.
    contract_id: ContractId,
    /// SHA-256 binding to the exact Revision `content_body`.
    content_sha256: [u8; 32],
    /// Declared vector dimension, which must match the payload.
    dimension: u32,
}

impl SemanticMapping {
    /// Construct a mapping and derive its [`VectorKey`] from `(revision, contract)`.
    ///
    /// Deriving the key internally prevents it from drifting from the two fields
    /// that define its composite identity.
    pub fn new(
        revision: RevisionId,
        contract_id: ContractId,
        content_sha256: [u8; 32],
        dimension: u32,
    ) -> Self {
        let key = VectorKey::derive(&revision, &contract_id);
        Self {
            key,
            revision,
            contract_id,
            content_sha256,
            dimension,
        }
    }

    /// The derived `(RevisionId, ContractId)` vector identity.
    pub fn key(&self) -> &VectorKey {
        &self.key
    }

    /// The immutable Revision represented by this mapping.
    pub fn revision(&self) -> &RevisionId {
        &self.revision
    }

    /// The embedding Contract represented by this mapping.
    pub fn contract_id(&self) -> &ContractId {
        &self.contract_id
    }

    /// SHA-256 of the exact Revision `content_body`.
    pub fn content_sha256(&self) -> &[u8; 32] {
        &self.content_sha256
    }

    /// The declared vector dimension for this mapping.
    pub fn dimension(&self) -> u32 {
        self.dimension
    }

    /// The minimal immutable identity carried by the external payload.
    pub fn payload_identity(&self) -> PayloadIdentity<'_> {
        PayloadIdentity {
            contract_id: &self.contract_id.0,
            revision_id: self.revision.as_str(),
            content_sha256: &self.content_sha256,
        }
    }
}

/// Outcome of a conditional [`SemanticMappingStore::upsert_mapping_if_current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingWriteOutcome {
    /// The authoritative head expectation matched and the write occurred.
    Applied,
    /// The authoritative head expectation did not match and no write occurred.
    Stale,
}

/// A typed backend failure from a [`SemanticMappingStore`] operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MappingStoreError {
    /// The underlying storage backend failed; the message is diagnostic only.
    Backend(String),
}

impl std::fmt::Display for MappingStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backend(msg) => write!(f, "semantic mapping store backend error: {msg}"),
        }
    }
}

impl std::error::Error for MappingStoreError {}

/// The minimal persistence contract for semantic mappings.
///
/// Slice 1 defines only the model-independent contract. It does not implement a
/// persistence backend, ownership lookup, cursor, change log, health state,
/// generation, batch replay, or background synchronization.
///
/// The store is keyed by the composite `(RevisionId, ContractId)` identity.
/// Historical revisions may each have mappings under multiple Contracts. Active
/// visibility remains authoritative in `memories.head`; this trait stores no
/// duplicated active flag.
pub trait SemanticMappingStore {
    /// Fetch the mapping for one `(RevisionId, ContractId)` identity, if present.
    ///
    /// `contract_id` is required because the same immutable Revision may have a
    /// distinct vector artifact under each embedding Contract.
    fn get_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<Option<SemanticMapping>, MappingStoreError>;

    /// Delete one `(RevisionId, ContractId)` mapping.
    ///
    /// Deleting an absent mapping is idempotent and succeeds. Mappings for the
    /// same Revision under other Contracts are not removed.
    fn delete_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<(), MappingStoreError>;

    /// Conditionally create or replace a mapping against the authoritative head.
    ///
    /// A future store implementation must resolve the mapping through
    /// `RevisionId -> revisions.memory -> memories.head` and perform the head
    /// comparison atomically. The semantic mapping does not duplicate Memory or
    /// ownership fields for this lookup.
    ///
    /// - `Some(expected_head)`: apply only when the authoritative Memory head is
    ///   still `expected_head`. Return [`MappingWriteOutcome::Stale`] and perform
    ///   no write when it no longer matches.
    /// - `None`: apply unconditionally for a historical rebuild or backfill path.
    ///
    /// Return [`MappingWriteOutcome::Applied`] only when the write occurred.
    /// Slice 1 does not implement the authoritative lookup or persistence backend.
    fn upsert_mapping_if_current(
        &self,
        mapping: &SemanticMapping,
        expected_current_head: Option<&RevisionId>,
    ) -> Result<MappingWriteOutcome, MappingStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROZEN_CONTRACT_ID: &str =
        "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";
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

    #[test]
    fn new_derives_key_from_revision_and_contract() {
        let mapping = mapping("rev-0001");
        assert_eq!(
            mapping.key(),
            &VectorKey::derive(mapping.revision(), mapping.contract_id())
        );
        assert_eq!(
            mapping.key().to_hex(),
            "bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de"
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
    }

    #[test]
    fn store_trait_is_object_safe() {
        let _: Option<&dyn SemanticMappingStore> = None;
    }
}
