//! Ordered publication and deletion across the two stores (Slice 2C, D-G).
//!
//! The SQLite mapping and the external payload file are two durable artifacts
//! that must be created and destroyed in **opposite** orders, because only one
//! of the two possible failure states is safe:
//!
//! | Order | Failure leaves | Safe? |
//! |---|---|---|
//! | payload, then mapping | an unreferenced file | yes -- no read consults it |
//! | mapping, then payload | a mapping with no bytes | no -- every read fails |
//! | mapping delete, then file delete | an unreferenced file | yes |
//! | file delete, then mapping delete | a mapping with no bytes | no |
//!
//! Publication therefore writes the file first; deletion removes the database
//! reference first. Both directions converge on the same acceptable residue: a
//! safe, later-reclaimable orphan file.

use dio_core::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{
    MappingStoreError, MappingWriteOutcome, PayloadPublishOutcome, PayloadStoreError,
    SemanticMapping, SemanticMappingStore, VectorKey, VectorPayloadStore,
};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

use crate::sqlite::SqliteCharacterMemoryRepository;

/// The combined result of an ordered publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishOutcome {
    /// What happened to the external payload file.
    pub payload: PayloadPublishOutcome,
    /// What happened to the SQLite semantic mapping.
    pub mapping: MappingWriteOutcome,
}

/// Why an ordered publication stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PublishError {
    /// The payload could not be published; **no mapping was written**.
    ///
    /// This is the guarantee that a committed mapping can never point at bytes
    /// that were never successfully published.
    Payload(PayloadStoreError),
    /// The payload was published but the mapping could not be written.
    ///
    /// The published file is left in place. It is unreferenced, invisible to
    /// every read path, and reclaimable later; the authoritative Memory and
    /// Revision are untouched.
    Mapping(MappingStoreError),
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Payload(e) => write!(f, "{e}"),
            Self::Mapping(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PublishError {}

/// What an ordered deletion actually achieved.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeletionOutcome {
    /// The database reference and then the file were both removed.
    Deleted,
    /// The database reference was removed and committed, but the file could not
    /// be unlinked.
    ///
    /// The mapping is **not** recreated: the database is authoritative and its
    /// commit already succeeded. What remains is a safe unreferenced file that
    /// no read consults, recorded here for later MVP-driven cleanup.
    DatabaseReferenceRemovedFileRetained {
        /// Diagnostic detail; not a stable programmatic contract.
        reason: String,
    },
}

impl SqliteCharacterMemoryRepository {
    /// The world a revision belongs to, resolved through its memory (#61).
    ///
    /// `semantic_mappings` has no session column of its own: a mapping points
    /// at a revision, a revision points at a memory, and the memory carries
    /// the session. So the world is two joins away, and both joins are on
    /// indexed columns (`revisions.id` is the primary key, `revisions.memory`
    /// is indexed).
    ///
    /// # Why not pass the session in
    ///
    /// `publish_vector_and_mapping` and `delete_mapping_and_payload` take a
    /// revision, and the revision already determines its world. Adding a
    /// session parameter would let the two disagree — a caller could publish
    /// world A's revision into world B's directory — and the layout would
    /// then be whatever the caller last said, not what the data says.
    ///
    /// # Errors
    ///
    /// A revision that does not exist is an error, not a default: publishing a
    /// vector for a revision nobody can read would put bytes in a directory
    /// chosen by a guess.
    fn session_of_revision(&self, revision: &RevisionId) -> Result<String, MappingStoreError> {
        let conn = self
            .pool
            .get()
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        let session: Option<String> = conn
            .query_row(
                "SELECT m.session
                   FROM revisions r
                   JOIN memories m ON m.id = r.memory
                  WHERE r.id = ?1",
                params![revision.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        session.ok_or_else(|| {
            MappingStoreError::Backend(format!(
                "revision {} has no owning world (no revisions row, or its memory is gone)",
                revision.as_str()
            ))
        })
    }

    /// Publish one vector and then persist its semantic mapping, in that order.
    ///
    /// 1. write a temporary payload;
    /// 2. validate it;
    /// 3. atomically publish it;
    /// 4. persist the SQLite semantic mapping.
    ///
    /// A failure at or before step 3 writes nothing to the database. A failure
    /// at step 4 leaves a published-but-unreferenced file, which is the accepted
    /// MVP residue.
    pub fn publish_vector_and_mapping(
        &self,
        mapping: &SemanticMapping,
        vector: &[f32],
        expected_current_head: Option<&RevisionId>,
    ) -> Result<PublishOutcome, PublishError> {
        // The world is resolved from the revision the mapping is for, so the
        // bytes land in that world's directory (#61) and not in a shared tree.
        let session = self
            .session_of_revision(mapping.revision())
            .map_err(PublishError::Mapping)?;
        let payload = self
            .payload_store_for(&session)
            .map_err(|e| PublishError::Payload(PayloadStoreError::Backend(e.to_string())))?
            .publish_payload(mapping, vector)
            .map_err(PublishError::Payload)?;

        let written = self
            .upsert_mapping_if_current(mapping, expected_current_head)
            .map_err(PublishError::Mapping)?;

        Ok(PublishOutcome {
            payload,
            mapping: written,
        })
    }

    /// Delete one semantic mapping and its payload in the mandated order.
    ///
    /// 1. enter the deletion gate;
    /// 2. new related reads, writes, rebuilds, and deletes are blocked by it;
    /// 3. active related operations have drained before it is granted;
    /// 4. delete the database mapping inside a transaction;
    /// 5. commit;
    /// 6. confirm the database no longer references the target;
    /// 7. delete the external file;
    /// 8. release the gate (on scope exit).
    ///
    /// Deleting an absent mapping or an absent file is idempotent and succeeds.
    /// This never touches authoritative Memory or Revision retention.
    pub fn delete_mapping_and_payload(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<DeletionOutcome, MappingStoreError> {
        // Steps 1-3. An exclusive gate both refuses new related operations and
        // waits for in-flight ones, because every reader and publisher holds it
        // shared for the duration of its own work.
        let _gate = self
            .gate
            .write()
            .map_err(|_| MappingStoreError::Backend("deletion gate poisoned".to_string()))?;

        let key = VectorKey::derive(revision, contract_id);

        // Steps 4-5. Immediate behavior so the write lock is taken up front and
        // the delete cannot interleave with a concurrent writer's snapshot.
        let mut conn = self
            .pool
            .get()
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        tx.execute(
            "DELETE FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2",
            params![revision.as_str(), &contract_id.0],
        )
        .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        tx.commit()
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;

        // Step 6. Confirm the reference is gone *after* the commit. Without this
        // read, a silently-zero-row delete would be indistinguishable from a
        // successful one, and the file would be unlinked while the row survived.
        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2",
                params![revision.as_str(), &contract_id.0],
                |row| row.get(0),
            )
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        if remaining != 0 {
            return Err(MappingStoreError::Backend(
                "semantic mapping still referenced after committed delete".to_string(),
            ));
        }

        // Step 7. Only now may the bytes go.
        //
        // The world is resolved from the revision, which is the same revision
        // the mapping row named — so this deletes from the directory the
        // publication wrote to (#61). If the revision is gone by now the gate
        // already serialised this against publication, and the error below is
        // reported rather than silently deleting from a guessed directory.
        let session = self
            .session_of_revision(revision)
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?;
        match self
            .payload_store_for(&session)
            .map_err(|e| MappingStoreError::Backend(e.to_string()))?
            .delete_payload(&key)
        {
            Ok(()) => Ok(DeletionOutcome::Deleted),
            Err(PayloadStoreError::Backend(reason)) => {
                Ok(DeletionOutcome::DatabaseReferenceRemovedFileRetained { reason })
            }
            Err(other) => Ok(DeletionOutcome::DatabaseReferenceRemovedFileRetained {
                reason: other.to_string(),
            }),
        }
    }
}
