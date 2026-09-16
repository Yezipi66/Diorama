//! The external **vector payload store** contract (Persistence Slice 2C).
//!
//! Deliberately separate from [`super::SemanticMappingStore`]: SQLite stays
//! authoritative for Memory/Revision state and for semantic *mapping metadata*,
//! while vector *bytes* live in external files. The frozen mapping contract is
//! not expanded or repurposed to carry bytes.
//!
//! ## Payload identity and layout
//!
//! A payload is addressed by its [`VectorKey`] only, with deterministic
//! two-level prefix sharding:
//!
//! ```text
//! <payload_root>/<hex[0..2]>/<hex[2..4]>/<hex>
//! ```
//!
//! `SessionId`, `CharacterId`, and `MemoryId` never participate. The path is
//! derived internally from a validated key, never assembled by a caller.
//!
//! ## Write ordering
//!
//! The publication order is **payload first, mapping second**:
//!
//! 1. write a temporary payload in a staging location;
//! 2. validate the bytes that were actually written;
//! 3. publish atomically (rename);
//! 4. persist the SQLite semantic mapping.
//!
//! A crash after step 3 leaves a *safe, unreferenced* file that no read path
//! consults; a crash before step 3 leaves nothing. The reverse order would allow
//! a committed mapping pointing at bytes that were never published, which every
//! subsequent read would hit as [`PayloadStoreError::PayloadMissing`].
//!
//! This ordering is not merely "more careful": the store opens every pooled
//! connection with `PRAGMA synchronous = NORMAL` under WAL, so a commit is not
//! guaranteed to have reached stable storage. Under mapping-first, a failure
//! window therefore produces a *dangling* mapping, which is the failure mode a
//! read cannot recover from. Under payload-first it produces an orphan file,
//! which no read consults.
//!
//! ## Deletion ordering
//!
//! Deletion runs the other way: the database reference is removed and committed
//! **before** the file, so a failure can only ever leave an unreferenced file
//! (safe, later reclaimable) and never a mapping whose bytes are already gone.
//!
//! ## What this contract does not do
//!
//! No garbage collection, no startup scan, no speculative deletion, no deletion
//! based on age or filename. Orphan reclamation is deferred until the working
//! MVP shows which orphan types actually occur.

use super::payload::{PayloadError, VectorPayload};
use super::vector_key::VectorKey;
use super::SemanticMapping;

/// The calm, user-facing message for **every** publication failure.
///
/// Deliberately says nothing about payloads, vectors, keys, contracts,
/// quarantine, or corruption: a user is told what happened to their data, not
/// how the store is built. Enforced by
/// [`user_facing_publish_message`] and a banned-term test.
pub const USER_MESSAGE_INCOMPLETE_SAVE: &str = "This memory was not saved completely. \
Existing data was protected, and no saved memory was deleted or overwritten. You may retry later.";

/// The calm, user-facing description of cache cleanup.
///
/// Cleanup removes **rebuildable auxiliary data**. It is never described as
/// deleting old memories, because it never does.
pub const USER_MESSAGE_CACHE_CLEANUP: &str = "Cleaning up rebuildable helper data. \
Your saved memories are not affected.";

/// The outcome of publishing one payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadPublishOutcome {
    /// The bytes were newly staged, validated, and atomically published.
    Published,
    /// A valid, byte-for-byte identical payload was already published.
    ///
    /// Idempotent success with **no physical rewrite**: the existing file is not
    /// touched, not re-created, and not re-timestamped.
    AlreadyPublished,
}

/// A typed vector-payload store failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PayloadStoreError {
    /// A semantic mapping exists but its payload file does not.
    ///
    /// This means only that a **rebuildable derived artifact** is absent. It is
    /// never a statement that the authoritative Memory or Revision is missing,
    /// and it must never trigger deletion of Memory or Revision content: the
    /// correct response is to re-derive the vector.
    PayloadMissing {
        /// Canonical hex of the key whose payload was absent.
        key: String,
    },
    /// A different payload already occupies this identity.
    ///
    /// The published result is preserved untouched, the incoming bytes are
    /// retained in an isolated internal diagnostic area, and the authoritative
    /// mapping is **not** updated.
    Conflict {
        /// Canonical hex of the contested key.
        key: String,
    },
    /// The bytes failed the frozen payload codec's validation.
    Invalid(PayloadError),
    /// The underlying filesystem failed; the message is diagnostic only.
    Backend(String),
}

impl std::fmt::Display for PayloadStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PayloadMissing { key } => {
                write!(f, "vector payload store: no payload published for {key}")
            }
            Self::Conflict { key } => write!(
                f,
                "vector payload store: a different payload is already published for {key}"
            ),
            Self::Invalid(e) => write!(f, "vector payload store: invalid payload: {e}"),
            Self::Backend(m) => write!(f, "vector payload store backend error: {m}"),
        }
    }
}

impl std::error::Error for PayloadStoreError {}

impl From<PayloadError> for PayloadStoreError {
    fn from(e: PayloadError) -> Self {
        PayloadStoreError::Invalid(e)
    }
}

/// The single user-facing sentence for any publication failure.
///
/// One message for every variant on purpose: the difference between a conflict,
/// a codec rejection, and a disk error is an operator concern. The user is told
/// the same true, calm thing in all three cases — nothing was lost.
pub fn user_facing_publish_message(_error: &PayloadStoreError) -> &'static str {
    USER_MESSAGE_INCOMPLETE_SAVE
}

/// The minimal external vector-payload persistence contract.
///
/// Kept separate from the frozen [`super::SemanticMappingStore`]: mapping
/// metadata and vector bytes are different responsibilities with different
/// durability characteristics.
pub trait VectorPayloadStore {
    /// Stage, validate, and atomically publish the vector for `mapping`.
    ///
    /// Encodes through the frozen payload codec, so a non-finite element or a
    /// length that disagrees with `mapping.dimension()` is refused before any
    /// file is created.
    ///
    /// | Situation | Result |
    /// |---|---|
    /// | nothing published | stage, validate, rename, [`PayloadPublishOutcome::Published`] |
    /// | valid identical payload published | no physical write, [`PayloadPublishOutcome::AlreadyPublished`] |
    /// | different or unreadable payload published | existing preserved, incoming isolated, [`PayloadStoreError::Conflict`] |
    fn publish_payload(
        &self,
        mapping: &SemanticMapping,
        vector: &[f32],
    ) -> Result<PayloadPublishOutcome, PayloadStoreError>;

    /// Load and fully validate the payload for `mapping`.
    ///
    /// Returns [`PayloadStoreError::PayloadMissing`] when the mapping exists but
    /// its file does not.
    fn load_payload(&self, mapping: &SemanticMapping) -> Result<VectorPayload, PayloadStoreError>;

    /// Whether a published payload file exists for `key`.
    ///
    /// A pure existence probe: it does not decode, validate, or repair.
    fn has_payload(&self, key: &VectorKey) -> Result<bool, PayloadStoreError>;

    /// Delete the published payload for `key`.
    ///
    /// Idempotent: deleting an absent payload succeeds. Callers must have
    /// already removed and committed the database reference (see the module
    /// header on deletion ordering).
    fn delete_payload(&self, key: &VectorKey) -> Result<(), PayloadStoreError>;
}

/// The deterministic two-level shard components for one key.
///
/// Returned as owned strings rather than a `Path` so this stays a pure identity
/// function with no filesystem knowledge; the store joins them onto its own
/// root. Both shards are lowercase hex by construction, since [`VectorKey`]
/// only ever renders canonical lowercase hex.
pub fn shard_components(key: &VectorKey) -> (String, String, String) {
    let hex = key.to_hex();
    (hex[0..2].to_string(), hex[2..4].to_string(), hex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::metadata::ContractId;
    use dio_core::memory::RevisionId;

    const FROZEN_CONTRACT_ID: &str =
        "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";

    fn key() -> VectorKey {
        VectorKey::derive(
            &RevisionId::new("rev-0001"),
            &ContractId(FROZEN_CONTRACT_ID.to_string()),
        )
    }

    ///   old (HAREMCORE domain tag): bda3d13f... -> shards "bd" / "a3"
    #[test]
    fn shard_components_are_a_deterministic_two_level_prefix() {
        let (a, b, full) = shard_components(&key());
        assert_eq!(
            full,
            "2a76233b150bc634bf5ca583d1c2ca2268d07586ad14ea35676b49a48e82851f"
        );
        assert_eq!(a, "2a");
        assert_eq!(b, "76");
        assert!(full.starts_with(&format!("{a}{b}")));
    }

    #[test]
    fn payload_missing_is_distinct_from_every_other_variant() {
        let missing = PayloadStoreError::PayloadMissing {
            key: "abc".to_string(),
        };
        assert!(matches!(missing, PayloadStoreError::PayloadMissing { .. }));
        assert_ne!(
            missing,
            PayloadStoreError::Conflict {
                key: "abc".to_string()
            }
        );
        assert_ne!(missing, PayloadStoreError::Backend("abc".to_string()));
        assert_ne!(
            missing,
            PayloadStoreError::Invalid(PayloadError::ChecksumMismatch)
        );
    }

    /// The user-facing sentence must never leak internal vocabulary.
    #[test]
    fn user_facing_message_uses_no_internal_terms() {
        let banned = [
            "payload",
            "vector",
            "vectorkey",
            "contractid",
            "contract",
            "quarantine",
            "corrupt",
            "corruption",
            "checksum",
            "sqlite",
            "orphan",
            "sha",
        ];
        for message in [USER_MESSAGE_INCOMPLETE_SAVE, USER_MESSAGE_CACHE_CLEANUP] {
            let lowered = message.to_lowercase();
            for term in banned {
                assert!(
                    !lowered.contains(term),
                    "user-facing message leaked the internal term {term:?}: {message}"
                );
            }
        }
    }

    #[test]
    fn every_error_variant_maps_to_the_same_calm_sentence() {
        let errors = [
            PayloadStoreError::PayloadMissing {
                key: "k".to_string(),
            },
            PayloadStoreError::Conflict {
                key: "k".to_string(),
            },
            PayloadStoreError::Invalid(PayloadError::ChecksumMismatch),
            PayloadStoreError::Backend("disk full".to_string()),
        ];
        for error in &errors {
            assert_eq!(
                user_facing_publish_message(error),
                USER_MESSAGE_INCOMPLETE_SAVE
            );
        }
    }

    #[test]
    fn cleanup_message_never_claims_memories_are_deleted() {
        let lowered = USER_MESSAGE_CACHE_CLEANUP.to_lowercase();
        assert!(lowered.contains("rebuildable"));
        assert!(!lowered.contains("delete old memories"));
        assert!(lowered.contains("not affected"));
    }

    #[test]
    fn store_trait_is_object_safe() {
        let _: Option<&dyn VectorPayloadStore> = None;
    }
}
