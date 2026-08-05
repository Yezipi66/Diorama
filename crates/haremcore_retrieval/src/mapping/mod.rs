//! Persistent semantic mapping -- **contract & codec foundation** (Slice 1).
//!
//! This module defines the *byte-frozen* identity and payload contracts that the
//! later persistence work (SQLite `semantic_mapping` table + provenance child
//! table in Slice 2, external payload file store + orchestration in Slice 3) will
//! build on. **It performs no persistence itself**: there is no SQLite, no
//! filesystem, no migration, no background work, and no retrieval policy (no
//! threshold, top-k, ceiling, ANN, token budget, or fusion).
//!
//! It reflects the Owner-ratified persistence architecture:
//!
//! * **[R1] Revision-keyed, migration-stable identity.** [`VectorKey`] is derived
//!   from `(revision_id, contract_id)` only. A stored embedding is a pure
//!   function of content + contract, so importing a Memory into another Session
//!   (warm-start migration) never changes a vector's identity or forces a
//!   re-embed.
//! * **[R2] Immutable-only payload.** The pure [`payload`] codec carries only
//!   immutable fields (identity + `content_sha256` + vector). The mutable
//!   `current_session` and any timestamp never enter the checksummed payload.
//! * **[R3] Provenance as a set.** Origin provenance is the Memory's
//!   [`SourceRef`] set (authoritative in the Slice-2 child table), never collapsed
//!   into a single origin field.
//! * **[R4] No duplicated active state.** No `is_active` flag is stored;
//!   `memories.head` remains the single source of truth for the active revision,
//!   consulted by Slice-3 retrieval.
//!
//! Dependency direction: this lives in `haremcore_retrieval`, which depends only
//! on `haremcore_core` (+ `sha2`). The [`SemanticMappingStore`] trait is defined
//! here without any dependency on `haremcore_store`, so the retrieval -> store
//! direction is never introduced.

pub mod payload;
pub mod vector_key;

pub use payload::{
    decode_payload, encode_payload, PayloadError, PayloadIdentity, VectorPayload, ELEMENT_TYPE_F32,
    PAYLOAD_DOMAIN_TAG, PAYLOAD_LAYOUT_VERSION, SHA256_LEN,
};
pub use vector_key::{VectorKey, VECKEY_DOMAIN_TAG, VECKEY_SCHEMA_VERSION};

use std::collections::BTreeSet;

use haremcore_core::{CharacterId, MemoryId, RevisionId, SessionId, SourceRef};
use sha2::{Digest, Sha256};

use crate::embedding::metadata::ContractId;

/// SHA-256 of a Revision `content_body`, the binding between a stored vector and
/// the exact content it embeds (Owner ratification: hash `content_body` only,
/// independent of any embedding prefix).
pub fn content_sha256(content_body: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(content_body.as_bytes()));
    out
}

/// One persisted mapping record: the stable identity of the embedding for a
/// single Memory Revision under a single contract, plus its provenance.
///
/// The `key`, `revision`, `memory`, `character`, `contract_id`, and
/// `content_sha256` are **immutable** and are exactly what a payload embeds.
/// `current_session` is **mutable** (it changes on warm-start migration) and is
/// persisted only in SQLite, never in the checksummed payload. `sources` is the
/// origin provenance set (Slice-2 child table). This record holds **no** vector
/// bytes, body text, local path, or timestamp; the vector bytes live in the
/// external payload (Slice 3), addressed by [`SemanticMapping::key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticMapping {
    /// The derived 32-byte / 64-hex identity `(revision, contract)`.
    pub key: VectorKey,
    /// The immutable Revision the embedding was produced from.
    pub revision: RevisionId,
    /// The Memory that owns the Revision.
    pub memory: MemoryId,
    /// The immutable owning character.
    pub character: CharacterId,
    /// The **mutable** current owning Session (updated on migration). SQLite-only.
    pub current_session: SessionId,
    /// The contract the embedding was produced under.
    pub contract_id: ContractId,
    /// SHA-256 of the exact Revision `content_body`.
    pub content_sha256: [u8; 32],
    /// The declared vector dimension (must match the payload).
    pub dimension: u32,
    /// Origin provenance: the Memory's source-Turn set (Slice-2 child table).
    pub sources: BTreeSet<SourceRef>,
}

impl SemanticMapping {
    /// Build a mapping, deriving [`SemanticMapping::key`] from `(revision,
    /// contract)` so the key can never drift from its identity.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        revision: RevisionId,
        memory: MemoryId,
        character: CharacterId,
        current_session: SessionId,
        contract_id: ContractId,
        content_sha256: [u8; 32],
        dimension: u32,
        sources: BTreeSet<SourceRef>,
    ) -> Self {
        let key = VectorKey::derive(&revision, &contract_id);
        Self {
            key,
            revision,
            memory,
            character,
            current_session,
            contract_id,
            content_sha256,
            dimension,
            sources,
        }
    }

    /// The **immutable** identity subset a payload embeds -- deliberately
    /// excluding the mutable `current_session` and the provenance set, making the
    /// R2 immutable/mutable split explicit at the encode call site.
    pub fn payload_identity(&self) -> PayloadIdentity<'_> {
        PayloadIdentity {
            contract_id: &self.contract_id.0,
            revision_id: self.revision.as_str(),
            memory_id: self.memory.as_str(),
            character_id: self.character.as_str(),
            content_sha256: &self.content_sha256,
        }
    }
}

/// Outcome of a conditional [`SemanticMappingStore::upsert_mapping_if_current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingWriteOutcome {
    /// The write was applied (the expectation matched the authoritative state).
    Applied,
    /// The write was skipped because the expectation no longer held (a concurrent
    /// head change won); no write was performed.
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
            MappingStoreError::Backend(msg) => {
                write!(f, "semantic mapping store backend error: {msg}")
            }
        }
    }
}

impl std::error::Error for MappingStoreError {}

/// The minimal persistence contract for semantic mappings.
///
/// Slice 1 only **defines** this contract (and its model-independent semantics);
/// the SQLite implementation lands in Slice 2. It is deliberately narrow -- no
/// cursor, change log, health state, generation, batch replay, or background
/// sync -- but it reserves a concurrency-safe conditional write so a stale
/// embedding can never become the active mapping for a superseded revision.
///
/// The store is **revision-keyed and append-only per `(revision, contract)`**:
/// historical revisions are retained (audit), and no revision's row overwrites
/// another. Retrieval-visibility (active revision only) is enforced by Slice-3
/// orchestration against `memories.head`; this trait stores **no** active flag
/// (R4).
pub trait SemanticMappingStore {
    /// Fetch the mapping for a specific `(Revision, Contract)` identity, if any.
    ///
    /// `contract_id` is required because one immutable Revision may have a
    /// distinct persisted embedding under each embedding contract.
    fn get_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<Option<SemanticMapping>, MappingStoreError>;

    /// List all mappings currently owned by a `(session, character)` scope
    /// (matched on the mutable `current_session`). Order is unspecified.
    fn list_mappings(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Vec<SemanticMapping>, MappingStoreError>;

    /// Remove the mapping for a specific `(Revision, Contract)` identity.
    /// Removing an absent mapping is not an error (idempotent delete). This does
    /// not remove mappings for the same Revision under other contracts.
    fn delete_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<(), MappingStoreError>;

    /// Conditionally create-or-replace a Revision's mapping under optimistic
    /// concurrency against the Memory's authoritative head.
    ///
    /// `expected_current_head` is the head Revision the caller observed from
    /// `memories.head` (the single source of truth, R4); the store re-validates
    /// it atomically:
    ///
    /// * `Some(head)` -- apply only if the Memory's current head is still `head`
    ///   (so a mapping computed against a now-superseded head is rejected);
    /// * `None` -- apply unconditionally (e.g. backfilling a historical
    ///   revision's row during rebuild).
    ///
    /// Returns [`MappingWriteOutcome::Applied`] on success, or
    /// [`MappingWriteOutcome::Stale`] if the expectation no longer held (no write
    /// performed). Slice 1 defines this contract; Slice 2 implements the atomic
    /// SQLite transaction.
    fn upsert_mapping_if_current(
        &self,
        mapping: &SemanticMapping,
        expected_current_head: Option<&RevisionId>,
    ) -> Result<MappingWriteOutcome, MappingStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use haremcore_core::OutputAttemptId;

    const FROZEN_CONTRACT_ID: &str =
        "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";

    const CONTENT_BODY: &str = "Alice promised to return the borrowed book next week.";

    fn sources() -> BTreeSet<SourceRef> {
        let mut s = BTreeSet::new();
        s.insert(SourceRef::new(
            SessionId::new("origin-session"),
            OutputAttemptId::new("attempt-1"),
            CharacterId::new("character-alice"),
        ));
        s
    }

    fn mapping(revision: &str) -> SemanticMapping {
        SemanticMapping::new(
            RevisionId::new(revision),
            MemoryId::new("mem-0001"),
            CharacterId::new("character-alice"),
            SessionId::new("current-session"),
            ContractId(FROZEN_CONTRACT_ID.to_string()),
            content_sha256(CONTENT_BODY),
            384,
            sources(),
        )
    }

    /// content_sha256 golden: SHA-256 of the fixed content body.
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
        let m = mapping("rev-0001");
        let expected = VectorKey::derive(&m.revision, &m.contract_id);
        assert_eq!(m.key, expected);
        // Matches the vector_key golden for the same (revision, contract).
        assert_eq!(
            m.key.to_hex(),
            "bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de"
        );
    }

    /// The payload identity is exactly the immutable subset -- it exposes no
    /// `current_session` and no provenance set (R2).
    #[test]
    fn payload_identity_is_immutable_subset() {
        let m = mapping("rev-0001");
        let id = m.payload_identity();
        assert_eq!(id.revision_id, "rev-0001");
        assert_eq!(id.memory_id, "mem-0001");
        assert_eq!(id.character_id, "character-alice");
        assert_eq!(id.contract_id, FROZEN_CONTRACT_ID);
        assert_eq!(id.content_sha256, &m.content_sha256);
        // Encoding a payload from a mapping round-trips its immutable identity.
        let bytes = encode_payload(&id, 0, &[]).unwrap();
        let decoded = decode_payload(&bytes, FROZEN_CONTRACT_ID, 0).unwrap();
        assert_eq!(decoded.revision_id, "rev-0001");
        assert_eq!(decoded.content_sha256, m.content_sha256);
    }

    #[test]
    fn different_revision_yields_different_mapping_key() {
        assert_ne!(mapping("rev-0001").key, mapping("rev-0002").key);
    }

    /// Migration changes only the mutable `current_session`; the immutable
    /// identity and the derived key are unchanged (R1).
    #[test]
    fn migration_preserves_key_and_immutable_identity() {
        let mut m = mapping("rev-0001");
        let before_key = m.key;
        let before_id_sha = m.content_sha256;
        m.current_session = SessionId::new("imported-into-session");
        assert_eq!(m.key, before_key);
        assert_eq!(m.content_sha256, before_id_sha);
        assert_eq!(m.payload_identity().revision_id, "rev-0001");
    }

    /// Owner R1 proof: `VectorKey` is a pure function of `(revision, contract)`.
    /// Session, character, and memory are absent from its constructor/API, so two
    /// mappings differing **only** in those ownership fields share one key.
    #[test]
    fn ownership_fields_do_not_affect_vector_key() {
        let base = mapping("rev-0001");
        let other = SemanticMapping::new(
            RevisionId::new("rev-0001"),
            MemoryId::new("mem-9999"),
            CharacterId::new("character-bob"),
            SessionId::new("another-session"),
            ContractId(FROZEN_CONTRACT_ID.to_string()),
            content_sha256(CONTENT_BODY),
            384,
            sources(),
        );
        assert_eq!(base.key, other.key);
        assert_eq!(
            base.key.to_hex(),
            "bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de"
        );
    }

    /// Same revision but a different contract yields a different key.
    #[test]
    fn contract_change_changes_vector_key() {
        let base = mapping("rev-0001");
        let other = SemanticMapping::new(
            RevisionId::new("rev-0001"),
            MemoryId::new("mem-0001"),
            CharacterId::new("character-alice"),
            SessionId::new("current-session"),
            ContractId("different-contract".to_string()),
            content_sha256(CONTENT_BODY),
            384,
            sources(),
        );
        assert_ne!(base.key, other.key);
    }

    #[test]
    fn store_error_display_is_stable() {
        assert_eq!(
            MappingStoreError::Backend("disk full".into()).to_string(),
            "semantic mapping store backend error: disk full"
        );
    }

    /// Compile-time proof the trait is object-safe (Slice 3 orchestration will
    /// hold a `&dyn SemanticMappingStore`).
    #[test]
    fn store_trait_is_object_safe() {
        let _: Option<&dyn SemanticMappingStore> = None;
    }
}
