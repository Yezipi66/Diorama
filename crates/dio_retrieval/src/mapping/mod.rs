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
//! Dependency direction: this lives in `dio_retrieval`, which depends only
//! on `dio_core` (+ `sha2`). The [`SemanticMappingStore`] trait is defined
//! here without a normal dependency on `dio_store`.
//!
//! The SQLite implementation of this contract lives in `dio_store`
//! (B6c2-beta Persistence Slice 2B), so the approved production edge is
//! `dio_store -> dio_retrieval -> dio_core`. This crate keeps
//! only a *dev*-dependency back onto `dio_store` for contract-level
//! integration tests. There is no `persistence` feature, adapter newtype, or
//! SQLite type anywhere in this module.

pub mod payload;
pub mod payload_store;
pub mod vector_key;

pub use payload::{
    decode_payload, encode_payload, PayloadError, PayloadIdentity, VectorPayload, ELEMENT_TYPE_F32,
    PAYLOAD_DOMAIN_TAG, PAYLOAD_LAYOUT_VERSION, SHA256_LEN,
};
pub use payload_store::{
    shard_components, user_facing_publish_message, PayloadPublishOutcome, PayloadStoreError,
    VectorPayloadStore, USER_MESSAGE_CACHE_CLEANUP, USER_MESSAGE_INCOMPLETE_SAVE,
};
pub use vector_key::{VectorKey, VECKEY_DOMAIN_TAG, VECKEY_SCHEMA_VERSION};

use dio_core::RevisionId;
use sha2::{Digest, Sha256};

use crate::embedding::metadata::ContractId;

/// SHA-256 of the **assembled document text** a vector was produced from.
///
/// This binds a stored vector to the exact input it embeds. Callers must pass
/// `MemoryContent::embedding_text()` — the category anchor plus the body — not
/// the bare `content_body`.
///
/// # Why not `content_body` (payload layout v1 semantics)
///
/// The hash exists to detect a vector that no longer matches its input. Hashing
/// only the body would break that guarantee the moment anchors exist:
/// re-categorizing a memory changes the embedded text and therefore the vector,
/// while leaving the body — and thus the old hash — untouched. The integrity
/// check would then pass on a stale vector, which is worse than no check.
///
/// For an uncategorized memory both definitions agree, because an empty anchor
/// prefix is the empty string.
///
/// The backend's own internal `query_prefix` / `document_prefix` remain outside
/// this hash: they belong to the *contract*, and the contract is already part of
/// `VectorKey` identity.
pub fn content_sha256(embedding_text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(embedding_text.as_bytes()));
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
    /// The requested persisted state was successfully established.
    ///
    /// `Applied` describes the **resulting state**, not a physical write. When a
    /// valid record with byte-for-byte identical values already exists, the
    /// store performs no physical write and still returns `Applied`, because the
    /// requested state already holds. Stored records are immutable.
    Applied,
    /// The authoritative head expectation did not match and no write occurred.
    Stale,
}

/// A typed failure from a [`SemanticMappingStore`] operation.
///
/// The variants are deliberately minimal and programmatically distinguishable
/// (Slice 2B decisions D-B / D-C). Note what is **not** here:
///
/// * [`MappingWriteOutcome::Stale`] is a *successful* no-write outcome, not an
///   error. A stale head is an ordinary concurrent-write result.
/// * A uniqueness collision is **not** an infrastructure failure and never maps
///   to [`Self::Backend`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MappingStoreError {
    /// The referenced Revision does not exist in the authoritative store.
    ///
    /// This is kept strictly distinct from [`MappingWriteOutcome::Stale`]: a
    /// missing Revision means the caller referenced something that never
    /// existed (or was removed), whereas `Stale` means the Revision exists but
    /// is no longer the authoritative head.
    RevisionNotFound {
        /// The Revision that could not be resolved.
        revision: RevisionId,
    },
    /// A different, immutable persisted state already occupies this identity.
    ///
    /// Raised when the stored row for the same composite identity declares a
    /// different `dimension`, or when the derived [`VectorKey`] is already owned
    /// by a *different* `(RevisionId, ContractId)` pair. The existing row is
    /// always preserved.
    Conflict {
        /// Revision of the write that was rejected.
        revision: RevisionId,
        /// Contract of the write that was rejected.
        contract_id: ContractId,
    },
    /// A stored row is internally inconsistent and cannot be trusted.
    ///
    /// Examples: a non-canonical `contract_id`/`vector_key`, a content hash that
    /// is not a 32-byte BLOB, a `dimension` outside `u32`, a stored key that
    /// disagrees with `VectorKey::derive` of its own stored identity, or a
    /// stored content hash that disagrees with the authoritative immutable
    /// Revision body. Corruption is surfaced, never silently repaired.
    CorruptStoredMapping {
        /// Diagnostic detail; not a stable programmatic contract.
        reason: String,
    },
    /// The *incoming* request violates a frozen contract invariant.
    ///
    /// Examples: a supplied key that disagrees with `VectorKey::derive` of the
    /// supplied identity, an `expected_current_head` that is not the mapping's
    /// own Revision, a content hash that does not bind to the authoritative
    /// Revision body, or a Revision whose Memory relation is missing.
    InvariantViolation {
        /// Diagnostic detail; not a stable programmatic contract.
        reason: String,
    },
    /// The underlying storage backend failed; the message is diagnostic only.
    Backend(String),
}

impl std::fmt::Display for MappingStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RevisionNotFound { revision } => {
                write!(
                    f,
                    "semantic mapping store: unknown revision {}",
                    revision.as_str()
                )
            }
            Self::Conflict {
                revision,
                contract_id,
            } => write!(
                f,
                "semantic mapping store: conflicting immutable mapping for revision {} contract {}",
                revision.as_str(),
                contract_id.0
            ),
            Self::CorruptStoredMapping { reason } => {
                write!(
                    f,
                    "semantic mapping store: corrupt stored mapping: {reason}"
                )
            }
            Self::InvariantViolation { reason } => {
                write!(f, "semantic mapping store: invariant violation: {reason}")
            }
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
/// visibility remains authoritative in the owning Memory's head; this trait
/// stores no duplicated active flag.
pub trait SemanticMappingStore {
    /// Fetch the mapping for one `(RevisionId, ContractId)` identity, if present.
    ///
    /// `contract_id` is required because the same immutable Revision may have a
    /// distinct vector artifact under each embedding Contract.
    ///
    /// An implementation **must validate the raw stored row before constructing
    /// a [`SemanticMapping`]**, in this order: canonical `ContractId`, canonical
    /// [`VectorKey`], 32-byte content hash, `u32` dimension, then compare the
    /// stored key against `VectorKey::derive(stored_revision, stored_contract)`.
    /// Any malformed field or derivation mismatch returns
    /// [`MappingStoreError::CorruptStoredMapping`].
    ///
    /// "Malformed" includes a field whose *stored type* is not the one the
    /// contract requires (for example a numeric value where canonical text is
    /// expected). Such a value is untrustworthy persisted state, so it is
    /// [`MappingStoreError::CorruptStoredMapping`] and never
    /// [`MappingStoreError::Backend`], which is reserved for infrastructure
    /// failures such as connection or I/O errors.
    ///
    /// This ordering is mandatory because [`SemanticMapping::new`] derives the
    /// key internally: constructing first would silently "repair" a corrupt
    /// stored key and hide the corruption. A corrupt existing row must never be
    /// reported as `Ok(None)`.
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

    /// Conditionally create a mapping against the authoritative head.
    ///
    /// An implementation must resolve the authority chain
    /// `RevisionId -> owning Memory -> that Memory's active head`, and perform
    /// every authority read *and* the write decision inside **one** atomic unit
    /// that serializes concurrent writers, so that no authority fact can change
    /// between being read and being acted upon. The semantic mapping does not
    /// duplicate Memory or ownership fields for this lookup.
    ///
    /// # Head semantics
    ///
    /// - `Some(expected_head)`: the frozen invariant is
    ///   `expected_head == mapping.revision()` **and**
    ///   `memories.head == expected_head`. A mismatch of the first is an
    ///   [`MappingStoreError::InvariantViolation`]; a mismatch of the second is
    ///   [`MappingWriteOutcome::Stale`] with no write.
    /// - `None`: historical rebuild/backfill. This removes **only** the
    ///   head-equality requirement. Revision existence, the Memory relation,
    ///   content-hash binding, identity, and conflict validation all still apply.
    ///
    /// # Immutable existing-row policy
    ///
    /// Stored rows are immutable: once written, a record for a given composite
    /// identity is never rewritten in place, replaced, or deleted-and-reinserted
    /// by this operation. An implementation must reach
    /// [`MappingWriteOutcome::Applied`] for an already-identical record without
    /// performing any physical write.
    ///
    /// | Situation | Result |
    /// |---|---|
    /// | no record, key unowned | create it, [`MappingWriteOutcome::Applied`] |
    /// | valid identical record | no physical write, [`MappingWriteOutcome::Applied`] |
    /// | stored `dimension` differs | [`MappingStoreError::Conflict`] |
    /// | stored field has the wrong storage type | [`MappingStoreError::CorruptStoredMapping`] |
    /// | key owned by another composite identity | [`MappingStoreError::Conflict`] |
    /// | stored hash differs from authoritative body | [`MappingStoreError::CorruptStoredMapping`] |
    /// | stored canonical field malformed | [`MappingStoreError::CorruptStoredMapping`] |
    /// | stored key differs from derivation | [`MappingStoreError::CorruptStoredMapping`] |
    /// | incoming hash differs from authoritative body | [`MappingStoreError::InvariantViolation`] |
    /// | incoming key differs from derivation | [`MappingStoreError::InvariantViolation`] |
    ///
    /// Because Revision content is immutable and the incoming content binding is
    /// validated *before* existing-row classification, a valid stored row and a
    /// valid incoming mapping cannot legitimately disagree on `content_sha256`;
    /// such a disagreement is stored corruption, never a business conflict.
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
}
