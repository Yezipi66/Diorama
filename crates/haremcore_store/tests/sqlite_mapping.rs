//! B6c2-beta Persistence Slice 2B: SQLite `SemanticMappingStore` behavior.
//!
//! These tests exercise the approved decision table directly against SQLite:
//! immutable existing rows, the `RevisionNotFound` / `Stale` distinction, typed
//! uniqueness conflicts, and stored-corruption detection on both the read and
//! the write path.
//!
//! Two deliberate techniques are used:
//!
//! * an `AFTER UPDATE` / `AFTER DELETE` trigger pair on `semantic_mappings`
//!   proves that the "already identical" path performs **no physical write**.
//!   `ON CONFLICT DO UPDATE` would fire the update trigger and
//!   `INSERT OR REPLACE` would fire the delete trigger, so the assertion fails
//!   loudly if either is ever reintroduced;
//! * `PRAGMA ignore_check_constraints` lets the fixture write rows that the v2
//!   `CHECK` constraints would normally reject, which is the only way to test
//!   that corrupt data already on disk is detected rather than trusted.

use haremcore_core::memory::RevisionId;
use haremcore_retrieval::embedding::metadata::ContractId;
use haremcore_retrieval::mapping::{
    content_sha256, MappingStoreError, MappingWriteOutcome, SemanticMapping, SemanticMappingStore,
    VectorKey,
};
use haremcore_store::SqliteCharacterMemoryRepository;
use rusqlite::{params, Connection};

const CONTRACT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CONTRACT_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// `M-1` head is `R-1`; `R-2` is a historical (non-head) revision of the same
/// Memory. `R-9` is deliberately absent from the database.
const BODY_R1: &str = "Alice promised to return the borrowed book next week.";
const BODY_R2: &str = "Alice returned the book on Tuesday.";

fn contract(id: &str) -> ContractId {
    ContractId(id.to_string())
}

fn rev(id: &str) -> RevisionId {
    RevisionId::new(id)
}

fn mapping(revision: &str, contract_id: &str, body: &str, dimension: u32) -> SemanticMapping {
    SemanticMapping::new(
        rev(revision),
        contract(contract_id),
        content_sha256(body),
        dimension,
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    repo: SqliteCharacterMemoryRepository,
    raw: Connection,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        // Open through the repository so the v2 migration runs.
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

        let raw = Connection::open(&path).unwrap();
        raw.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        raw.execute(
            "INSERT INTO memories VALUES (
                'M-1', 's1', 'alice', 'Active', 'R-1', 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k1', '[]'
            )",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-1', 'M-1', 1, NULL, NULL, ?1, 1, 1, 'SlashCommand')",
            params![BODY_R1],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-2', 'M-1', NULL, 'a', 'R-1', ?1, 1, 2, 'SlashCommand')",
            params![BODY_R2],
        )
        .unwrap();

        // Physical-write detector.
        raw.execute_batch(
            "CREATE TABLE write_probe (kind TEXT NOT NULL);
             CREATE TRIGGER tr_map_update AFTER UPDATE ON semantic_mappings
                 BEGIN INSERT INTO write_probe VALUES ('update'); END;
             CREATE TRIGGER tr_map_delete AFTER DELETE ON semantic_mappings
                 BEGIN INSERT INTO write_probe VALUES ('delete'); END;",
        )
        .unwrap();

        Self {
            _dir: dir,
            path,
            repo,
            raw,
        }
    }

    /// Rewrite the `semantic_mappings` DDL to drop `STRICT` and the `CHECK`s.
    ///
    /// This is the only way to place a value of the *wrong storage class* on
    /// disk: `STRICT` refuses `TEXT` in the `BLOB`/`INTEGER` columns outright,
    /// and losslessly coerces an integer written to a `TEXT` column. Such a row
    /// can therefore only originate from a database rewritten outside these code
    /// paths — and `PRAGMA integrity_check` still reports `ok` for it, so the
    /// database will not catch it either. Detecting it is the read path's job.
    fn relax_schema(&self) {
        let version: i64 = self
            .raw
            .query_row("PRAGMA schema_version", [], |r| r.get(0))
            .unwrap();
        self.raw
            .execute_batch("PRAGMA writable_schema = ON;")
            .unwrap();
        self.raw
            .execute(
                "UPDATE sqlite_master SET sql = ?1
                 WHERE type = 'table' AND name = 'semantic_mappings'",
                params![
                    "CREATE TABLE semantic_mappings (
                         revision_id    TEXT    NOT NULL,
                         contract_id    TEXT    NOT NULL,
                         vector_key     TEXT    NOT NULL UNIQUE,
                         content_sha256 BLOB    NOT NULL,
                         dimension      INTEGER NOT NULL,
                         PRIMARY KEY (revision_id, contract_id)
                     )"
                ],
            )
            .unwrap();
        self.raw
            .execute_batch(&format!("PRAGMA schema_version = {};", version + 1))
            .unwrap();
        self.raw
            .execute_batch("PRAGMA writable_schema = OFF;")
            .unwrap();
    }

    /// Point `memories.head` somewhere else, simulating a concurrent write.
    fn set_head(&self, head: &str) {
        self.raw
            .execute(
                "UPDATE memories SET head = ?1 WHERE id = 'M-1'",
                params![head],
            )
            .unwrap();
    }

    /// Insert a `semantic_mappings` row directly, bypassing the v2 `CHECK`
    /// constraints so that corrupt on-disk state can be simulated.
    fn force_row(
        &self,
        revision: &str,
        contract_id: &str,
        vector_key: &str,
        hash: &[u8],
        dimension: i64,
    ) {
        self.raw
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        self.raw
            .execute(
                "INSERT INTO semantic_mappings
                 (revision_id, contract_id, vector_key, content_sha256, dimension)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![revision, contract_id, vector_key, hash, dimension],
            )
            .unwrap();
        self.raw
            .execute_batch("PRAGMA ignore_check_constraints = OFF;")
            .unwrap();
    }

    /// Read `memories.head` back, to confirm a competing change survived.
    fn head(&self) -> String {
        self.raw
            .query_row("SELECT head FROM memories WHERE id = 'M-1'", [], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn physical_writes(&self) -> Vec<String> {
        let mut stmt = self.raw.prepare("SELECT kind FROM write_probe").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn stored_dimension(&self, revision: &str, contract_id: &str) -> i64 {
        self.raw
            .query_row(
                "SELECT dimension FROM semantic_mappings
                 WHERE revision_id = ?1 AND contract_id = ?2",
                params![revision, contract_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn row_count(&self) -> i64 {
        self.raw
            .query_row("SELECT COUNT(*) FROM semantic_mappings", [], |r| r.get(0))
            .unwrap()
    }
}

// --------------------------------------------------------------------------
// Happy path
// --------------------------------------------------------------------------

#[test]
fn absent_mapping_reads_as_none() {
    let f = Fixture::new();
    assert_eq!(
        f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Ok(None)
    );
}

#[test]
fn insert_then_read_roundtrips_the_frozen_contract() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A, BODY_R1, 384);

    assert_eq!(
        f.repo.upsert_mapping_if_current(&m, Some(&rev("R-1"))),
        Ok(MappingWriteOutcome::Applied)
    );

    let read = f
        .repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap()
        .expect("mapping must be present");
    assert_eq!(read, m);
    assert_eq!(
        read.key(),
        &VectorKey::derive(&rev("R-1"), &contract(CONTRACT_A))
    );
    assert_eq!(read.dimension(), 384);
    assert_eq!(read.content_sha256(), &content_sha256(BODY_R1));
}

#[test]
fn same_revision_under_two_contracts_coexists() {
    let f = Fixture::new();
    for c in [CONTRACT_A, CONTRACT_B] {
        assert_eq!(
            f.repo
                .upsert_mapping_if_current(&mapping("R-1", c, BODY_R1, 384), Some(&rev("R-1"))),
            Ok(MappingWriteOutcome::Applied)
        );
    }
    assert_eq!(f.row_count(), 2);
    assert!(f
        .repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap()
        .is_some());
    assert!(f
        .repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_B))
        .unwrap()
        .is_some());
}

// --------------------------------------------------------------------------
// Immutable existing-row policy
// --------------------------------------------------------------------------

#[test]
fn identical_row_is_applied_with_no_physical_write() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A, BODY_R1, 384);
    assert_eq!(
        f.repo.upsert_mapping_if_current(&m, Some(&rev("R-1"))),
        Ok(MappingWriteOutcome::Applied)
    );
    assert!(
        f.physical_writes().is_empty(),
        "the initial INSERT must not fire update/delete triggers"
    );

    // Re-applying the exact same state succeeds and rewrites nothing.
    assert_eq!(
        f.repo.upsert_mapping_if_current(&m, Some(&rev("R-1"))),
        Ok(MappingWriteOutcome::Applied)
    );
    assert_eq!(
        f.physical_writes(),
        Vec::<String>::new(),
        "an identical row must not be rewritten: no ON CONFLICT DO UPDATE, \
         no INSERT OR REPLACE, no forced no-op UPDATE"
    );
    assert_eq!(f.row_count(), 1);
}

#[test]
fn different_dimension_is_conflict_and_preserves_the_original_row() {
    let f = Fixture::new();
    f.repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap();

    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 768), Some(&rev("R-1")))
        .unwrap_err();
    assert_eq!(
        err,
        MappingStoreError::Conflict {
            revision: rev("R-1"),
            contract_id: contract(CONTRACT_A),
        }
    );
    assert_eq!(
        f.stored_dimension("R-1", CONTRACT_A),
        384,
        "the immutable original row must survive a rejected write"
    );
    assert!(f.physical_writes().is_empty());
}

#[test]
fn vector_key_owned_by_another_identity_is_conflict_not_backend() {
    let f = Fixture::new();
    // Park R-2/CONTRACT_A's derived key under a different composite identity.
    let squatted = VectorKey::derive(&rev("R-2"), &contract(CONTRACT_A)).to_hex();
    f.force_row("R-1", CONTRACT_B, &squatted, &content_sha256(BODY_R1), 384);

    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-2", CONTRACT_A, BODY_R2, 384), None)
        .unwrap_err();
    assert_eq!(
        err,
        MappingStoreError::Conflict {
            revision: rev("R-2"),
            contract_id: contract(CONTRACT_A),
        },
        "a uniqueness collision is a domain conflict, never a Backend error"
    );
    assert_eq!(f.row_count(), 1);
}

// --------------------------------------------------------------------------
// D-B: RevisionNotFound is distinct from Stale
// --------------------------------------------------------------------------

#[test]
fn missing_revision_is_revision_not_found() {
    let f = Fixture::new();
    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-9", CONTRACT_A, BODY_R1, 384), Some(&rev("R-9")))
        .unwrap_err();
    assert_eq!(
        err,
        MappingStoreError::RevisionNotFound {
            revision: rev("R-9")
        }
    );
}

#[test]
fn stale_head_returns_stale_outcome_without_writing() {
    let f = Fixture::new();
    f.set_head("R-2");

    let outcome = f
        .repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap();
    assert_eq!(outcome, MappingWriteOutcome::Stale);
    assert_eq!(f.row_count(), 0, "Stale must perform no write");
}

#[test]
fn missing_revision_and_stale_are_not_interchangeable() {
    let f = Fixture::new();

    // Existing revision, head moved on -> Stale (a successful outcome).
    f.set_head("R-2");
    let stale = f
        .repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")));
    assert_eq!(stale, Ok(MappingWriteOutcome::Stale));

    // Revision that never existed -> a typed error, not Stale, not Backend.
    let ghost = mapping("R-9", CONTRACT_A, BODY_R1, 384);
    let missing = f.repo.upsert_mapping_if_current(&ghost, Some(&rev("R-9")));
    assert!(matches!(
        missing,
        Err(MappingStoreError::RevisionNotFound { .. })
    ));
}

#[test]
fn revision_with_dangling_memory_is_not_revision_not_found() {
    let f = Fixture::new();
    f.raw.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    f.raw
        .execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-8', 'M-GONE', 1, NULL, NULL, ?1, 1, 1, 'SlashCommand')",
            params![BODY_R1],
        )
        .unwrap();

    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-8", CONTRACT_A, BODY_R1, 384), None)
        .unwrap_err();
    assert!(
        matches!(err, MappingStoreError::InvariantViolation { .. }),
        "a dangling Memory relation is a store-integrity failure, \
         distinct from RevisionNotFound: {err:?}"
    );
}

// --------------------------------------------------------------------------
// Head semantics
// --------------------------------------------------------------------------

#[test]
fn expected_head_must_equal_the_mapping_revision() {
    let f = Fixture::new();
    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-2", CONTRACT_A, BODY_R2, 384), Some(&rev("R-1")))
        .unwrap_err();
    assert!(
        matches!(err, MappingStoreError::InvariantViolation { .. }),
        "frozen invariant expected_head == mapping.revision(): {err:?}"
    );
    assert_eq!(f.row_count(), 0);
}

#[test]
fn none_head_backfills_a_historical_revision() {
    let f = Fixture::new();
    // R-2 is not the head; with `None` the head requirement is lifted.
    assert_eq!(
        f.repo
            .upsert_mapping_if_current(&mapping("R-2", CONTRACT_A, BODY_R2, 384), None),
        Ok(MappingWriteOutcome::Applied)
    );
    assert!(f
        .repo
        .get_mapping(&rev("R-2"), &contract(CONTRACT_A))
        .unwrap()
        .is_some());
}

#[test]
fn none_head_still_enforces_every_other_validation() {
    let f = Fixture::new();

    // Revision existence still applies.
    assert!(matches!(
        f.repo
            .upsert_mapping_if_current(&mapping("R-9", CONTRACT_A, BODY_R1, 384), None),
        Err(MappingStoreError::RevisionNotFound { .. })
    ));

    // Content binding still applies: R-1's hash under R-2's identity.
    let wrong_binding = SemanticMapping::new(
        rev("R-2"),
        contract(CONTRACT_A),
        content_sha256(BODY_R1),
        384,
    );
    assert!(matches!(
        f.repo.upsert_mapping_if_current(&wrong_binding, None),
        Err(MappingStoreError::InvariantViolation { .. })
    ));
    assert_eq!(f.row_count(), 0);
}

#[test]
fn incoming_hash_not_bound_to_authoritative_body_is_invariant_violation() {
    let f = Fixture::new();
    let bogus = SemanticMapping::new(rev("R-1"), contract(CONTRACT_A), [0xAB; 32], 384);
    let err = f
        .repo
        .upsert_mapping_if_current(&bogus, Some(&rev("R-1")))
        .unwrap_err();
    assert!(
        matches!(err, MappingStoreError::InvariantViolation { .. }),
        "{err:?}"
    );
    assert_eq!(f.row_count(), 0);
}

// --------------------------------------------------------------------------
// O-1 / O-2: stored corruption
// --------------------------------------------------------------------------

#[test]
fn stored_hash_disagreeing_with_immutable_body_is_corruption_not_conflict() {
    let f = Fixture::new();
    let key = VectorKey::derive(&rev("R-1"), &contract(CONTRACT_A)).to_hex();
    // Well-formed row, but its hash does not bind to R-1's immutable body.
    f.force_row("R-1", CONTRACT_A, &key, &[0x11; 32], 384);

    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap_err();
    assert!(
        matches!(err, MappingStoreError::CorruptStoredMapping { .. }),
        "O-1: because Revision content is immutable and the incoming binding is \
         validated first, a stored-hash disagreement can only be corruption: {err:?}"
    );
}

#[test]
fn get_does_not_silently_repair_a_tampered_vector_key() {
    let f = Fixture::new();
    // A syntactically valid key that is NOT the derivation of its own identity.
    let wrong_key = VectorKey::derive(&rev("R-2"), &contract(CONTRACT_B)).to_hex();
    f.force_row("R-1", CONTRACT_A, &wrong_key, &content_sha256(BODY_R1), 384);

    let err = f
        .repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap_err();
    assert!(
        matches!(err, MappingStoreError::CorruptStoredMapping { .. }),
        "O-2: SemanticMapping::new would re-derive the key and hide the damage; \
         the row must be validated before construction: {err:?}"
    );
}

#[test]
fn get_never_reports_a_corrupt_row_as_absent() {
    let f = Fixture::new();
    let wrong_key = VectorKey::derive(&rev("R-2"), &contract(CONTRACT_B)).to_hex();
    f.force_row("R-1", CONTRACT_A, &wrong_key, &content_sha256(BODY_R1), 384);

    let result = f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A));
    assert!(
        result.is_err(),
        "a corrupt row must not degrade to Ok(None)"
    );
    assert_ne!(result, Ok(None));
}

#[test]
fn malformed_stored_fields_are_reported_as_corruption() {
    let key = VectorKey::derive(&rev("R-1"), &contract(CONTRACT_A)).to_hex();

    // Non-canonical contract_id.
    let f = Fixture::new();
    f.force_row("R-1", "NOT-HEX", &key, &content_sha256(BODY_R1), 384);
    assert!(matches!(
        f.repo.get_mapping(&rev("R-1"), &contract("NOT-HEX")),
        Err(MappingStoreError::CorruptStoredMapping { .. })
    ));

    // Short content hash.
    let f = Fixture::new();
    f.force_row("R-1", CONTRACT_A, &key, &[0u8; 31], 384);
    assert!(matches!(
        f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Err(MappingStoreError::CorruptStoredMapping { .. })
    ));

    // Dimension outside u32.
    let f = Fixture::new();
    f.force_row("R-1", CONTRACT_A, &key, &content_sha256(BODY_R1), -1);
    assert!(matches!(
        f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Err(MappingStoreError::CorruptStoredMapping { .. })
    ));

    // Non-canonical vector_key.
    let f = Fixture::new();
    f.force_row("R-1", CONTRACT_A, "short", &content_sha256(BODY_R1), 384);
    assert!(matches!(
        f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Err(MappingStoreError::CorruptStoredMapping { .. })
    ));
}

// --------------------------------------------------------------------------
// Delete
// --------------------------------------------------------------------------

#[test]
fn delete_is_idempotent_and_scoped_to_one_contract() {
    let f = Fixture::new();
    for c in [CONTRACT_A, CONTRACT_B] {
        f.repo
            .upsert_mapping_if_current(&mapping("R-1", c, BODY_R1, 384), Some(&rev("R-1")))
            .unwrap();
    }

    // Deleting an absent mapping succeeds.
    assert_eq!(
        f.repo.delete_mapping(&rev("R-9"), &contract(CONTRACT_A)),
        Ok(())
    );

    assert_eq!(
        f.repo.delete_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Ok(())
    );
    assert_eq!(
        f.repo.get_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Ok(None)
    );
    assert!(
        f.repo
            .get_mapping(&rev("R-1"), &contract(CONTRACT_B))
            .unwrap()
            .is_some(),
        "other contracts for the same revision must survive"
    );

    // Repeating the delete is still a success.
    assert_eq!(
        f.repo.delete_mapping(&rev("R-1"), &contract(CONTRACT_A)),
        Ok(())
    );
}

#[test]
fn mapping_state_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    {
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        let raw = Connection::open(&path).unwrap();
        raw.execute(
            "INSERT INTO memories VALUES (
                'M-1', 's1', 'alice', 'Active', 'R-1', 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k1', '[]'
            )",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-1', 'M-1', 1, NULL, NULL, ?1, 1, 1, 'SlashCommand')",
            params![BODY_R1],
        )
        .unwrap();
        repo.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 384),
            Some(&rev("R-1")),
        )
        .unwrap();
    }

    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let read = repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap()
        .expect("mapping must survive reopen");
    assert_eq!(read, mapping("R-1", CONTRACT_A, BODY_R1, 384));
}

// --------------------------------------------------------------------------
// Storage-class corruption
//
// A wrong storage class is *not* reachable through this crate: the v2 table is
// `STRICT`, which rejects TEXT in the BLOB/INTEGER columns and losslessly
// coerces an integer written to a TEXT column. It is reachable only from a
// database rewritten by something else -- and `PRAGMA integrity_check` reports
// `ok` for such a file, so SQLite will not flag it either.
//
// The decoder therefore reads raw `rusqlite::types::Value`s instead of relying
// on `FromSql`: `row.get::<_, String>()` would surface `InvalidColumnType`,
// which is indistinguishable from an infrastructure fault and would be reported
// as `Backend`. Persisted damage must be reported as `CorruptStoredMapping`.
// --------------------------------------------------------------------------

/// Replace one column of the single stored row with a value of the wrong
/// storage class, after `relax_schema` has removed `STRICT`.
fn corrupt_storage_class(f: &Fixture, column: &str, value: &str) {
    f.relax_schema();
    f.raw
        .execute(
            &format!("UPDATE semantic_mappings SET {column} = ?1"),
            params![value],
        )
        .unwrap();
    let class: String = f
        .raw
        .query_row(
            &format!("SELECT typeof({column}) FROM semantic_mappings"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        class, "text",
        "fixture failed to plant a {column} of the wrong storage class"
    );
    let integrity: String = f
        .raw
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        integrity, "ok",
        "the planted damage must be invisible to SQLite itself"
    );
    // Planting the damage is an UPDATE, so it fired the write probe itself.
    // Reset it here, otherwise `physical_writes()` would report fixture setup
    // rather than what the code under test did. That the trigger fired at all
    // confirms it survives `relax_schema`, which is what makes the assertion
    // meaningful on a corrupt row.
    f.raw.execute("DELETE FROM write_probe", []).unwrap();
}

#[test]
fn wrong_storage_class_on_read_is_corruption_not_backend() {
    for column in ["content_sha256", "dimension"] {
        let f = Fixture::new();
        f.repo
            .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
            .unwrap();
        corrupt_storage_class(&f, column, "definitely-not-the-right-type");

        let err = f
            .repo
            .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
            .expect_err("a wrong storage class must not read back as Ok");
        assert!(
            matches!(err, MappingStoreError::CorruptStoredMapping { .. }),
            "column {column} must be CorruptStoredMapping, got {err:?}"
        );
    }
}

#[test]
fn wrong_storage_class_on_write_is_corruption_not_conflict() {
    // The write path classifies the existing composite row before deciding
    // Applied/Conflict; a wrong storage class must abort that classification
    // rather than be mistaken for a dimension mismatch.
    let f = Fixture::new();
    f.repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap();
    corrupt_storage_class(&f, "dimension", "not-a-number");

    let err = f
        .repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .expect_err("upsert over a corrupt row must fail");
    assert!(
        matches!(err, MappingStoreError::CorruptStoredMapping { .. }),
        "expected CorruptStoredMapping, got {err:?}"
    );
    assert!(
        f.physical_writes().is_empty(),
        "a corrupt row must never be overwritten"
    );
}

// --------------------------------------------------------------------------
// Real two-connection concurrency
//
// Every test above shares one repository (one pool). These use two independent
// `SqliteCharacterMemoryRepository` instances over the same file, so the
// assertions cover cross-connection visibility and the serialization that
// `BEGIN IMMEDIATE` is supposed to provide, not just in-pool behavior.
//
// The last two are the real race: a competing connection *changes the head* and
// commits it only after the writer is already blocked on the write lock. They
// pin down that the authoritative head is resolved inside the writer's own
// transaction. An implementation that sampled the head before opening its
// transaction, or cached it, would pass every other test in this file and fail
// these two.
// --------------------------------------------------------------------------

#[test]
fn a_second_connection_sees_committed_mappings_and_still_classifies_them() {
    let f = Fixture::new();
    let other = SqliteCharacterMemoryRepository::open(&f.path).unwrap();

    f.repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap();

    // Visibility: the row committed by `f.repo` is readable on `other`.
    let read = other
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap()
        .expect("committed mapping must be visible to a second connection");
    assert_eq!(read, mapping("R-1", CONTRACT_A, BODY_R1, 384));

    // Idempotence holds across connections, and still performs no physical write.
    assert!(matches!(
        other.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 384),
            Some(&rev("R-1"))
        ),
        Ok(MappingWriteOutcome::Applied)
    ));
    assert!(f.physical_writes().is_empty());

    // Immutability holds across connections too.
    assert!(matches!(
        other.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 512),
            Some(&rev("R-1"))
        ),
        Err(MappingStoreError::Conflict { .. })
    ));
    assert_eq!(f.stored_dimension("R-1", CONTRACT_A), 384);
}

#[test]
fn concurrent_writers_are_serialized_rather_than_failing_busy() {
    let f = Fixture::new();
    let path = f.path.clone();

    // Hold a real write lock on an independent connection.
    let blocker = Connection::open(&f.path).unwrap();
    blocker
        .execute_batch("PRAGMA busy_timeout = 5000;")
        .unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let writer = std::thread::spawn(move || {
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        repo.upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
    });

    // Long enough that the writer must have queued on the lock, well inside the
    // 5s busy_timeout the pool configures.
    std::thread::sleep(std::time::Duration::from_millis(300));
    blocker.execute_batch("COMMIT;").unwrap();

    let outcome = writer.join().expect("writer thread panicked");
    assert!(
        matches!(outcome, Ok(MappingWriteOutcome::Applied)),
        "a blocked writer must wait for the lock, not surface Backend: {outcome:?}"
    );

    let read = f
        .repo
        .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
        .unwrap()
        .expect("the serialized write must be durable");
    assert_eq!(read, mapping("R-1", CONTRACT_A, BODY_R1, 384));
}

/// Run `upsert_mapping_if_current` on its own connection while a second
/// connection holds an uncommitted `head` change, and release that change only
/// after the writer is already contending for the write lock.
///
/// This is the actual race the `Stale` outcome exists for. The writer resolves
/// the authoritative head *inside* its own `BEGIN IMMEDIATE`, so it must observe
/// whatever the blocker committed, never a value sampled before the transaction
/// began. Returns the writer's outcome and how long it was blocked.
fn race_against_head_change(
    f: &Fixture,
    new_head: &'static str,
    expected_head: &'static str,
) -> (
    Result<MappingWriteOutcome, MappingStoreError>,
    std::time::Duration,
) {
    // Open the writer's own pool *before* the lock is taken: building it eagerly
    // creates connections, and each one runs the `journal_mode`/`busy_timeout`
    // pragmas, which should not have to contend with the blocker.
    let repo = SqliteCharacterMemoryRepository::open(&f.path).unwrap();

    let blocker = Connection::open(&f.path).unwrap();
    blocker
        .execute_batch("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE;")
        .unwrap();
    blocker
        .execute(
            "UPDATE memories SET head = ?1 WHERE id = 'M-1'",
            params![new_head],
        )
        .unwrap();

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        ready_tx.send(()).unwrap();
        let started = std::time::Instant::now();
        let outcome = repo.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 384),
            Some(&rev(expected_head)),
        );
        (outcome, started.elapsed())
    });

    ready_rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    // Only now does the new head become visible to anyone else.
    blocker.execute_batch("COMMIT;").unwrap();

    writer.join().expect("writer thread panicked")
}

#[test]
fn head_moved_by_another_connection_mid_flight_is_stale() {
    // Head starts at R-1, so a naive implementation that sampled the head before
    // opening its transaction would wrongly report Applied here.
    let f = Fixture::new();
    let (outcome, waited) = race_against_head_change(&f, "R-2", "R-1");

    assert!(
        waited >= std::time::Duration::from_millis(150),
        "the writer must have contended for the write lock, waited only {waited:?}"
    );
    assert!(
        matches!(outcome, Ok(MappingWriteOutcome::Stale)),
        "a head committed by another connection must be observed: {outcome:?}"
    );
    assert_eq!(f.row_count(), 0, "Stale must perform no write");
    assert_eq!(
        f.head(),
        "R-2",
        "the competing head change must have survived"
    );
}

#[test]
fn head_restored_by_another_connection_mid_flight_is_applied() {
    // The mirror direction, so the test above cannot pass merely by failing
    // conservatively: here the *committed* state becomes writable mid-flight.
    let f = Fixture::new();
    f.set_head("R-2");
    let (outcome, waited) = race_against_head_change(&f, "R-1", "R-1");

    assert!(
        waited >= std::time::Duration::from_millis(150),
        "the writer must have contended for the write lock, waited only {waited:?}"
    );
    assert!(
        matches!(outcome, Ok(MappingWriteOutcome::Applied)),
        "a head restored by another connection must also be observed: {outcome:?}"
    );
    assert_eq!(f.row_count(), 1);
    assert_eq!(
        f.repo
            .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
            .unwrap()
            .expect("the raced write must be durable"),
        mapping("R-1", CONTRACT_A, BODY_R1, 384)
    );
}

// --------------------------------------------------------------------------
// Backup round-trip
// --------------------------------------------------------------------------

#[test]
fn backup_preserves_mappings_and_they_read_back_from_the_copy() {
    let f = Fixture::new();
    f.repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_A, BODY_R1, 384), Some(&rev("R-1")))
        .unwrap();
    f.repo
        .upsert_mapping_if_current(&mapping("R-1", CONTRACT_B, BODY_R1, 512), Some(&rev("R-1")))
        .unwrap();

    let backup_path = f.path.with_file_name("backup.db");
    f.repo.backup_to(&backup_path).unwrap();

    let restored = SqliteCharacterMemoryRepository::open(&backup_path).unwrap();

    // Both rows survive, byte for byte, including the BLOB hash and dimension.
    assert_eq!(
        restored
            .get_mapping(&rev("R-1"), &contract(CONTRACT_A))
            .unwrap()
            .expect("mapping A must survive the backup"),
        mapping("R-1", CONTRACT_A, BODY_R1, 384)
    );
    assert_eq!(
        restored
            .get_mapping(&rev("R-1"), &contract(CONTRACT_B))
            .unwrap()
            .expect("mapping B must survive the backup"),
        mapping("R-1", CONTRACT_B, BODY_R1, 512)
    );

    // The restored copy is a working store, not just readable bytes: the same
    // immutability decisions still apply against it.
    assert!(matches!(
        restored.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 384),
            Some(&rev("R-1"))
        ),
        Ok(MappingWriteOutcome::Applied)
    ));
    assert!(matches!(
        restored.upsert_mapping_if_current(
            &mapping("R-1", CONTRACT_A, BODY_R1, 768),
            Some(&rev("R-1"))
        ),
        Err(MappingStoreError::Conflict { .. })
    ));
}
