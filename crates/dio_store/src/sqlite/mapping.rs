//! SQLite implementation of the frozen [`SemanticMappingStore`] contract
//! (B6c2-beta Persistence Slice 2B).
//!
//! Slice 1 froze the identity/payload contract in `dio_retrieval`; Slice
//! 2A added the additive `semantic_mappings` table; this module is the first and
//! only read/write implementation. The approved dependency edge is
//! `dio_store -> dio_retrieval -> dio_core`: the trait is
//! implemented directly on [`SqliteCharacterMemoryRepository`], with no adapter
//! newtype, no `persistence` feature, no relocated trait, and no new crate.
//!
//! ## Immutability
//!
//! A `semantic_mappings` row is **immutable** once written. This module never
//! emits `ON CONFLICT ... DO UPDATE`, `INSERT OR REPLACE`, or a forced no-op
//! `UPDATE`. [`MappingWriteOutcome::Applied`] describes the resulting *state*,
//! not a physical write: when a valid byte-for-byte identical row already
//! exists, the requested state already holds and no SQL write is issued.
//!
//! ## Error classification (D-B / D-C)
//!
//! * A missing Revision is [`MappingStoreError::RevisionNotFound`], never a
//!   [`MappingWriteOutcome::Stale`] and never a `Backend` error. A zero-row
//!   conditional `INSERT` would conflate the two, so this module performs the
//!   authority query explicitly.
//! * A uniqueness collision is a domain outcome, never infrastructure. The key
//!   owner is resolved with an explicit `SELECT` **before** the bare `INSERT`;
//!   SQLite error-message text and column-name strings are never parsed.
//! * Stored-row inconsistency is [`MappingStoreError::CorruptStoredMapping`] and
//!   is surfaced, never silently repaired. This includes a column whose *storage
//!   class* is wrong (an INTEGER where canonical TEXT is required, a NULL, and so
//!   on). Such rows are therefore decoded through [`rusqlite::types::Value`]
//!   rather than through `FromSql`: `row.get::<_, String>()` would raise
//!   `InvalidColumnType`, an infrastructure-shaped error that would be
//!   misclassified as `Backend` even though the fault is persisted corruption.
//!   The v2 schema is `STRICT`, so SQLite itself rejects such writes; this guard
//!   exists for databases corrupted or rewritten outside these code paths.
//!
//! Because a Revision's `content_body` is immutable and the incoming content
//! binding is validated *before* existing-row classification, a valid stored row
//! and a valid incoming mapping cannot legitimately disagree on
//! `content_sha256`. Such a disagreement is stored corruption, so there is no
//! nominal `content_sha256 -> Conflict` branch here.
//!
//! ## Out of scope (unchanged)
//!
//! External payload files, vector bytes, retrieval policy, batch replay,
//! cursors, change-log entries for mappings, background synchronization,
//! generation/health state, and Memory Migration identity semantics.

use dio_core::memory::{Categories, MemoryContent, RevisionId};
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{
    content_sha256, MappingStoreError, MappingWriteOutcome, SemanticMapping, SemanticMappingStore,
    VectorKey,
};
use rusqlite::types::Value;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::SqliteCharacterMemoryRepository;

/// Map an infrastructure failure to the diagnostic `Backend` variant.
///
/// Only genuine infrastructure faults reach this helper. Domain classifications
/// (missing revision, conflict, corruption, invariant violation) are decided
/// from explicit queries, never from a `rusqlite` error.
fn backend<E: std::fmt::Display>(e: E) -> MappingStoreError {
    MappingStoreError::Backend(e.to_string())
}

fn invariant(reason: impl Into<String>) -> MappingStoreError {
    MappingStoreError::InvariantViolation {
        reason: reason.into(),
    }
}

fn corrupt(reason: impl Into<String>) -> MappingStoreError {
    MappingStoreError::CorruptStoredMapping {
        reason: reason.into(),
    }
}

/// Canonical form shared by `contract_id` and `vector_key`: exactly 64
/// lowercase hex characters, mirroring the v2 schema `CHECK` constraints.
fn is_canonical_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A `semantic_mappings` row exactly as SQLite returned it, before any
/// interpretation. Kept separate from [`SemanticMapping`] so that corruption is
/// detectable: [`SemanticMapping::new`] derives its own key and therefore cannot
/// represent a row whose stored key disagrees with its identity.
struct RawMappingRow {
    revision_id: Value,
    contract_id: Value,
    vector_key: Value,
    content_sha256: Value,
    dimension: Value,
}

/// SQLite storage class of a raw value, for corruption diagnostics.
fn storage_class(value: &Value) -> &'static str {
    match value {
        Value::Null => "NULL",
        Value::Integer(_) => "INTEGER",
        Value::Real(_) => "REAL",
        Value::Text(_) => "TEXT",
        Value::Blob(_) => "BLOB",
    }
}

/// Require a TEXT value, classifying any other storage class as corruption.
fn stored_text<'a>(value: &'a Value, column: &str) -> Result<&'a str, MappingStoreError> {
    match value {
        Value::Text(s) => Ok(s.as_str()),
        other => Err(corrupt(format!(
            "stored {column} has storage class {}, expected TEXT",
            storage_class(other)
        ))),
    }
}

impl RawMappingRow {
    /// Column list shared by every read, so ordinal decoding stays consistent.
    const COLUMNS: &str = "revision_id, contract_id, vector_key, content_sha256, dimension";

    /// Decode the row as raw SQLite values.
    ///
    /// Deliberately *not* `row.get::<_, String>()`: `FromSql` would turn a wrong
    /// storage class into `rusqlite::Error::InvalidColumnType`, which this
    /// module could only report as `Backend`. A value of the wrong type in a
    /// persisted row is corruption, not an infrastructure fault, so the storage
    /// class is preserved here and classified in [`Self::validate`].
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            revision_id: row.get_ref(0)?.into(),
            contract_id: row.get_ref(1)?.into(),
            vector_key: row.get_ref(2)?.into(),
            content_sha256: row.get_ref(3)?.into(),
            dimension: row.get_ref(4)?.into(),
        })
    }

    /// Validate a stored row and only then construct the domain value (O-2).
    ///
    /// The order is mandatory: canonical `ContractId`, canonical `VectorKey`,
    /// 32-byte hash, `u32` dimension, key derivation comparison, and *finally*
    /// construction. Constructing first would let `SemanticMapping::new` re-derive
    /// the key and silently mask a tampered `vector_key`.
    fn validate(&self) -> Result<SemanticMapping, MappingStoreError> {
        // Step 0: every field must have the storage class the contract requires.
        // A wrong class is untrustworthy persisted state, never a Backend fault.
        let revision_id = stored_text(&self.revision_id, "revision_id")?;

        let contract_text = stored_text(&self.contract_id, "contract_id")?;
        if !is_canonical_hex64(contract_text) {
            return Err(corrupt(format!(
                "stored contract_id is not 64 lowercase hex characters (revision {revision_id})"
            )));
        }
        let contract_id = ContractId(contract_text.to_string());

        let key_text = stored_text(&self.vector_key, "vector_key")?;
        let stored_key = VectorKey::from_hex(key_text).ok_or_else(|| {
            corrupt(format!(
                "stored vector_key is not 64 lowercase hex characters (revision {revision_id})"
            ))
        })?;

        let hash_blob = match &self.content_sha256 {
            Value::Blob(b) => b.as_slice(),
            other => {
                return Err(corrupt(format!(
                    "stored content_sha256 has storage class {}, expected BLOB \
                     (revision {revision_id})",
                    storage_class(other)
                )))
            }
        };
        let hash: [u8; 32] = hash_blob.try_into().map_err(|_| {
            corrupt(format!(
                "stored content_sha256 is {} bytes, expected 32 (revision {revision_id})",
                hash_blob.len()
            ))
        })?;

        let stored_dimension = match &self.dimension {
            Value::Integer(i) => *i,
            other => {
                return Err(corrupt(format!(
                    "stored dimension has storage class {}, expected INTEGER \
                     (revision {revision_id})",
                    storage_class(other)
                )))
            }
        };
        let dimension = u32::try_from(stored_dimension).map_err(|_| {
            corrupt(format!(
                "stored dimension {stored_dimension} is outside u32 (revision {revision_id})"
            ))
        })?;

        let revision = RevisionId::new(revision_id.to_string());
        let derived = VectorKey::derive(&revision, &contract_id);
        if stored_key != derived {
            return Err(corrupt(format!(
                "stored vector_key {} does not match derivation {} for revision {} \
                 under its own stored contract",
                stored_key.to_hex(),
                derived.to_hex(),
                revision_id
            )));
        }

        Ok(SemanticMapping::new(revision, contract_id, hash, dimension))
    }
}

/// The authoritative facts a mapping write is validated against, all read inside
/// the same transaction as the write decision.
struct Authority {
    /// The immutable Revision content, the sole source of truth for
    /// `content_sha256`.
    ///
    /// Both the body and its category anchors are held, because the hash is
    /// taken over the **assembled** embedding text. Reading the body alone would
    /// recompute a hash for text that was never embedded, and every incoming
    /// mapping for a categorized memory would be rejected as corrupt.
    content: MemoryContent,
    /// Active head of the Memory that owns the Revision.
    head: String,
}

impl SqliteCharacterMemoryRepository {
    /// Resolve `RevisionId -> revisions.memory -> memories.head`.
    ///
    /// A `LEFT JOIN` is required rather than an `INNER JOIN`: an inner join would
    /// collapse "the Revision does not exist" and "the Revision references a
    /// missing Memory" into the same empty result, and D-B requires those two to
    /// be programmatically distinct.
    fn load_authority(
        tx: &rusqlite::Transaction<'_>,
        revision: &RevisionId,
    ) -> Result<Authority, MappingStoreError> {
        let row: Option<(String, u32, String, String, Option<String>)> = tx
            .query_row(
                "SELECT r.content_body, r.content_schema, r.content_categories, r.memory, m.head \
                 FROM revisions r \
                 LEFT JOIN memories m ON m.id = r.memory \
                 WHERE r.id = ?1",
                params![revision.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(backend)?;

        let Some((content_body, content_schema, content_categories, memory, head)) = row else {
            return Err(MappingStoreError::RevisionNotFound {
                revision: revision.clone(),
            });
        };

        // The Revision row exists but its Memory relation is dangling. That is a
        // store-integrity failure, not a missing Revision.
        let Some(head) = head else {
            return Err(invariant(format!(
                "revision {} references missing memory {}",
                revision.as_str(),
                memory
            )));
        };

        let categories = Categories::from_storage(&content_categories).map_err(|e| {
            invariant(format!(
                "revision {} has an invalid content_categories column: {e}",
                revision.as_str()
            ))
        })?;

        // ⭐ v4 note: `subject_ref` is deliberately **not** selected or set here.
        // This content exists only to be fed to `embedding_text()`, and the
        // 20-question bench (2026-08-29, e5 + bge, both `NO_EFFECT`) settled that
        // the subject stays out of the embedded text. Leaving it `None` is what
        // keeps this file — the vector-identity authority — unchanged by v4, and
        // therefore keeps every existing vector valid.
        Ok(Authority {
            content: MemoryContent::with_categories(content_body, content_schema, categories),
            head,
        })
    }

    /// Resolve the current owner of `vector_key`, if any.
    ///
    /// This replaces classifying a `UNIQUE(vector_key)` violation by parsing
    /// SQLite error text. `UNIQUE(vector_key)` remains in the schema as defense
    /// in depth.
    fn vector_key_owner(
        tx: &rusqlite::Transaction<'_>,
        key_hex: &str,
    ) -> Result<Option<(String, String)>, MappingStoreError> {
        tx.query_row(
            "SELECT revision_id, contract_id FROM semantic_mappings WHERE vector_key = ?1",
            params![key_hex],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(backend)
    }
}

impl SemanticMappingStore for SqliteCharacterMemoryRepository {
    fn get_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<Option<SemanticMapping>, MappingStoreError> {
        let conn = self.pool.get().map_err(backend)?;
        let raw: Option<RawMappingRow> = conn
            .query_row(
                &format!(
                    "SELECT {} FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2",
                    RawMappingRow::COLUMNS
                ),
                params![revision.as_str(), contract_id.0],
                RawMappingRow::from_row,
            )
            .optional()
            .map_err(backend)?;

        // O-2: validate the raw row *before* constructing, and never downgrade a
        // corrupt existing row to `Ok(None)`.
        match raw {
            None => Ok(None),
            Some(raw) => raw.validate().map(Some),
        }
    }

    fn delete_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<(), MappingStoreError> {
        let conn = self.pool.get().map_err(backend)?;
        // Idempotent by contract: deleting an absent mapping succeeds, and
        // mappings for the same Revision under other Contracts are untouched.
        conn.execute(
            "DELETE FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2",
            params![revision.as_str(), contract_id.0],
        )
        .map_err(backend)?;
        Ok(())
    }

    fn upsert_mapping_if_current(
        &self,
        mapping: &SemanticMapping,
        expected_current_head: Option<&RevisionId>,
    ) -> Result<MappingWriteOutcome, MappingStoreError> {
        // --- Step 1: validate incoming canonical identity ----------------------
        if !is_canonical_hex64(&mapping.contract_id().0) {
            return Err(invariant(
                "incoming contract_id is not 64 lowercase hex characters",
            ));
        }
        if mapping.revision().as_str().is_empty() {
            return Err(invariant("incoming revision id is empty"));
        }
        // Frozen `Some(expected_head)` invariant, part one. This is a pure
        // argument check, so it is classified before any authority read.
        if let Some(expected) = expected_current_head {
            if expected != mapping.revision() {
                return Err(invariant(format!(
                    "expected_current_head {} must equal the mapping revision {}",
                    expected.as_str(),
                    mapping.revision().as_str()
                )));
            }
        }

        // --- Step 2: verify key == derive(revision, contract) ------------------
        let derived = VectorKey::derive(mapping.revision(), mapping.contract_id());
        if mapping.key() != &derived {
            return Err(invariant(format!(
                "incoming vector_key {} does not match derivation {}",
                mapping.key().to_hex(),
                derived.to_hex()
            )));
        }
        let key_hex = derived.to_hex();

        let mut conn = self.pool.get().map_err(backend)?;
        // Every authority read and the write decision share one immediate
        // transaction, so no concurrent writer can move the head between the
        // check and the insert.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(backend)?;

        // --- Steps 3 & 4: authority load, missing Revision / Memory ------------
        let authority = Self::load_authority(&tx, mapping.revision())?;

        // --- Steps 5 & 6: recompute and validate the content binding -----------
        // Hashed over the assembled embedding text (anchor + body), matching
        // payload layout v2 — the vector was computed from that exact string, so
        // that is what the binding must cover.
        let authoritative_hash = content_sha256(&authority.content.embedding_text());
        if mapping.content_sha256() != &authoritative_hash {
            return Err(invariant(format!(
                "incoming content_sha256 does not bind to the authoritative embedding text of \
                 revision {}",
                mapping.revision().as_str()
            )));
        }

        // --- Step 7: Some/None head semantics ----------------------------------
        // `None` removes ONLY the head-equality requirement; every other check in
        // this function still applies to a historical rebuild/backfill.
        if let Some(expected) = expected_current_head {
            if authority.head != expected.as_str() {
                // Stale is a successful no-write outcome, not an error.
                tx.rollback().map_err(backend)?;
                return Ok(MappingWriteOutcome::Stale);
            }
        }

        // --- Steps 8 & 9: load and classify the existing composite row ---------
        let existing: Option<RawMappingRow> = tx
            .query_row(
                &format!(
                    "SELECT {} FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2",
                    RawMappingRow::COLUMNS
                ),
                params![mapping.revision().as_str(), mapping.contract_id().0],
                RawMappingRow::from_row,
            )
            .optional()
            .map_err(backend)?;

        if let Some(raw) = existing {
            // Corruption of the stored row is reported before any comparison
            // against the incoming request.
            let stored = raw.validate()?;

            // The stored hash is checked against the immutable authoritative
            // body, not against the incoming hash. At this point the incoming
            // hash is already proven equal to the authoritative hash, so a stored
            // hash that differs can only be corruption (O-1).
            if stored.content_sha256() != &authoritative_hash {
                return Err(corrupt(format!(
                    "stored content_sha256 for revision {} does not match its immutable body",
                    mapping.revision().as_str()
                )));
            }

            // `dimension` has no authoritative source to be checked against, so a
            // disagreement here is a genuine immutable-value conflict.
            if stored.dimension() != mapping.dimension() {
                return Err(MappingStoreError::Conflict {
                    revision: mapping.revision().clone(),
                    contract_id: mapping.contract_id().clone(),
                });
            }

            // Valid and byte-for-byte identical: the requested state already
            // holds. No physical write is performed.
            tx.rollback().map_err(backend)?;
            return Ok(MappingWriteOutcome::Applied);
        }

        // --- Step 10: key ownership, then a bare INSERT ------------------------
        if let Some((owner_revision, owner_contract)) = Self::vector_key_owner(&tx, &key_hex)? {
            if owner_revision == mapping.revision().as_str()
                && owner_contract == mapping.contract_id().0
            {
                // Unreachable through the primary key: the composite lookup above
                // found nothing, so the same identity cannot own the key.
                return Err(corrupt(format!(
                    "vector_key {key_hex} is owned by composite identity \
                     ({owner_revision}, {owner_contract}) but no such row was found"
                )));
            }
            return Err(MappingStoreError::Conflict {
                revision: mapping.revision().clone(),
                contract_id: mapping.contract_id().clone(),
            });
        }

        tx.execute(
            "INSERT INTO semantic_mappings \
             (revision_id, contract_id, vector_key, content_sha256, dimension) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                mapping.revision().as_str(),
                mapping.contract_id().0,
                key_hex,
                mapping.content_sha256().as_slice(),
                i64::from(mapping.dimension()),
            ],
        )
        .map_err(backend)?;

        // --- Step 11 ------------------------------------------------------------
        tx.commit().map_err(backend)?;
        Ok(MappingWriteOutcome::Applied)
    }
}
