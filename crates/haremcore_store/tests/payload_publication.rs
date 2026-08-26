//! B6c2-beta Persistence Slice 2C: external payload publication.
//!
//! Covers the required verifications for publication:
//!
//! * identical publication is *physically* idempotent (no file rewrite, no
//!   database write);
//! * conflicting publication never overwrites the published result, and the
//!   incoming bytes are retained in the isolated internal area;
//! * a mapping is never committed for a payload that was not published;
//! * a mapping whose file is absent reports the payload-missing state and does
//!   not implicate Memory or Revision.
//!
//! The physical-write detectors are deliberate: an `AFTER UPDATE`/`AFTER DELETE`
//! trigger pair catches any reintroduced `ON CONFLICT DO UPDATE` on the database
//! side, and the file mtime plus inode catches any rewrite on the filesystem
//! side.

use std::os::unix::fs::MetadataExt as _;

use haremcore_core::memory::RevisionId;
use haremcore_retrieval::embedding::metadata::ContractId;
use haremcore_retrieval::mapping::{
    content_sha256, MappingWriteOutcome, PayloadPublishOutcome, PayloadStoreError, SemanticMapping,
    VectorKey, VectorPayloadStore, USER_MESSAGE_INCOMPLETE_SAVE,
};
use haremcore_store::payload::{CONFLICT_DIR, STAGING_DIR};
use haremcore_store::{PublishError, SqliteCharacterMemoryRepository};
use rusqlite::{params, Connection};

const CONTRACT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BODY_R1: &str = "Alice promised to return the borrowed book next week.";
const DIM: u32 = 4;

fn rev(id: &str) -> RevisionId {
    RevisionId::new(id)
}

fn mapping(revision: &str, contract_id: &str) -> SemanticMapping {
    SemanticMapping::new(
        rev(revision),
        ContractId(contract_id.to_string()),
        content_sha256(BODY_R1),
        DIM,
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    raw: Connection,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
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
            repo,
            raw,
        }
    }

    fn mapping_rows(&self) -> i64 {
        self.raw
            .query_row("SELECT COUNT(*) FROM semantic_mappings", [], |r| r.get(0))
            .unwrap()
    }

    fn physical_db_writes(&self) -> i64 {
        self.raw
            .query_row("SELECT COUNT(*) FROM write_probe", [], |r| r.get(0))
            .unwrap()
    }
}

/// Every published file identity: (inode, mtime nanoseconds, length).
fn file_identity(path: &std::path::Path) -> (u64, i64, u64) {
    let meta = std::fs::metadata(path).unwrap();
    (meta.ino(), meta.mtime_nsec(), meta.len())
}

fn count_files(dir: &std::path::Path) -> usize {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(Result::ok).count(),
        Err(_) => 0,
    }
}

#[test]
fn publication_lands_on_the_deterministic_two_level_shard_path() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);
    let out = f
        .repo
        .publish_vector_and_mapping(&m, &[0.25, -0.5, 0.75, 1.0], Some(&rev("R-1")))
        .unwrap();

    assert_eq!(out.payload, PayloadPublishOutcome::Published);
    assert_eq!(out.mapping, MappingWriteOutcome::Applied);

    let hex = m.key().to_hex();
    let expected = f
        .repo
        .payload_root()
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(&hex);
    assert!(expected.is_file(), "payload missing at {expected:?}");
    assert_eq!(f.repo.payload_store().payload_path(m.key()), expected);
    assert!(f.repo.payload_store().has_payload(m.key()).unwrap());

    // Nothing was left behind in the staging area.
    assert_eq!(count_files(&f.repo.payload_root().join(STAGING_DIR)), 0);
}

#[test]
fn republishing_identical_content_rewrites_nothing() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);
    let vector = [0.25, -0.5, 0.75, 1.0];

    f.repo
        .publish_vector_and_mapping(&m, &vector, Some(&rev("R-1")))
        .unwrap();
    let before = file_identity(&f.repo.payload_store().payload_path(m.key()));

    // Sleep so a rewrite would be visible even on a coarse clock.
    std::thread::sleep(std::time::Duration::from_millis(20));

    let out = f
        .repo
        .publish_vector_and_mapping(&m, &vector, Some(&rev("R-1")))
        .unwrap();
    assert_eq!(out.payload, PayloadPublishOutcome::AlreadyPublished);
    assert_eq!(out.mapping, MappingWriteOutcome::Applied);

    let after = file_identity(&f.repo.payload_store().payload_path(m.key()));
    assert_eq!(before, after, "the published file was physically rewritten");
    assert_eq!(f.physical_db_writes(), 0, "the database row was rewritten");
    assert_eq!(f.mapping_rows(), 1);
    assert_eq!(count_files(&f.repo.payload_root().join(STAGING_DIR)), 0);
}

#[test]
fn conflicting_content_preserves_the_published_result_and_isolates_the_incoming_one() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);

    f.repo
        .publish_vector_and_mapping(&m, &[0.25, -0.5, 0.75, 1.0], Some(&rev("R-1")))
        .unwrap();
    let published = f.repo.payload_store().payload_path(m.key());
    let original_bytes = std::fs::read(&published).unwrap();
    let before = file_identity(&published);

    std::thread::sleep(std::time::Duration::from_millis(20));

    // Same identity, different vector: same VectorKey, different bytes.
    let err = f
        .repo
        .publish_vector_and_mapping(&m, &[9.0, 9.0, 9.0, 9.0], Some(&rev("R-1")))
        .unwrap_err();
    assert!(matches!(
        err,
        PublishError::Payload(PayloadStoreError::Conflict { .. })
    ));

    // The existing published result is untouched, byte for byte.
    assert_eq!(std::fs::read(&published).unwrap(), original_bytes);
    assert_eq!(file_identity(&published), before);

    // The conflicting incoming result is retained, isolated, out of the way.
    assert_eq!(
        count_files(&f.repo.payload_root().join(CONFLICT_DIR)),
        1,
        "the incoming result was not retained for diagnosis"
    );

    // The authoritative mapping still describes the preserved result.
    assert_eq!(f.mapping_rows(), 1);
    assert_eq!(f.physical_db_writes(), 0);
}

#[test]
fn the_user_facing_conflict_message_names_nothing_internal() {
    let message = USER_MESSAGE_INCOMPLETE_SAVE;
    for banned in [
        "payload",
        "vector",
        "vectorkey",
        "contractid",
        "quarantine",
        "corrupt",
        "sqlite",
    ] {
        assert!(
            !message.to_lowercase().contains(banned),
            "user-facing message leaks the internal term {banned}"
        );
    }
    assert!(message.contains("was not saved completely"));
    assert!(message.contains("no saved memory was deleted or overwritten"));
}

#[test]
fn a_payload_that_cannot_be_published_never_commits_a_mapping() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);

    // Length disagrees with the mapping's dimension: refused during encoding,
    // before any file is created.
    let err = f
        .repo
        .publish_vector_and_mapping(&m, &[1.0, 2.0], Some(&rev("R-1")))
        .unwrap_err();
    assert!(matches!(err, PublishError::Payload(_)));
    assert_eq!(f.mapping_rows(), 0, "a mapping was committed without bytes");
    assert!(!f.repo.payload_store().payload_path(m.key()).exists());
    assert_eq!(count_files(&f.repo.payload_root().join(STAGING_DIR)), 0);

    // A non-finite element is refused the same way.
    let err = f
        .repo
        .publish_vector_and_mapping(&m, &[1.0, f32::NAN, 2.0, 3.0], Some(&rev("R-1")))
        .unwrap_err();
    assert!(matches!(err, PublishError::Payload(_)));
    assert_eq!(f.mapping_rows(), 0);
}

#[test]
fn a_mapping_without_its_file_reports_the_missing_state_and_nothing_worse() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);
    f.repo
        .publish_vector_and_mapping(&m, &[0.25, -0.5, 0.75, 1.0], Some(&rev("R-1")))
        .unwrap();

    // Simulate the "database moved without its companion directory" case.
    std::fs::remove_file(f.repo.payload_store().payload_path(m.key())).unwrap();

    let err = f.repo.payload_store().load_payload(&m).unwrap_err();
    assert!(matches!(err, PayloadStoreError::PayloadMissing { .. }));

    // The authoritative Memory and Revision are untouched, and so is the
    // mapping: a missing derived file is not a reason to delete anything.
    assert_eq!(f.mapping_rows(), 1);
    let body: String = f
        .raw
        .query_row(
            // `revisions` keys on `id`; `revision_id` exists only on the
            // additive `semantic_mappings` table.
            "SELECT content_body FROM revisions WHERE id = 'R-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(body, BODY_R1);
    assert_eq!(f.physical_db_writes(), 0);
}

#[test]
fn a_published_payload_round_trips_through_the_frozen_codec() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);
    let vector = [0.25f32, -0.5, 0.75, 1.0];
    f.repo
        .publish_vector_and_mapping(&m, &vector, Some(&rev("R-1")))
        .unwrap();

    let payload = f.repo.payload_store().load_payload(&m).unwrap();
    assert_eq!(payload.vector, vector.to_vec());
    assert_eq!(payload.contract_id, CONTRACT_A);
    assert_eq!(payload.revision_id, "R-1");
    assert_eq!(payload.dimension, DIM);
}

#[test]
fn absent_payloads_are_reported_absent_without_creating_anything() {
    let f = Fixture::new();
    let key = VectorKey::derive(&rev("R-404"), &ContractId(CONTRACT_A.to_string()));
    assert!(!f.repo.payload_store().has_payload(&key).unwrap());
    // Deleting something that is not there is idempotent, never an error.
    f.repo.payload_store().delete_payload(&key).unwrap();
    assert!(!f.repo.payload_store().payload_path(&key).exists());
}
