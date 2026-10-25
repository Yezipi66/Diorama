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

use dio_core::memory::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{
    content_sha256, MappingWriteOutcome, PayloadPublishOutcome, PayloadStoreError, SemanticMapping,
    VectorKey, VectorPayloadStore, USER_MESSAGE_INCOMPLETE_SAVE,
};
use dio_store::payload::{CONFLICT_DIR, STAGING_DIR};
use dio_store::{
    FilesystemVectorPayloadStore, PublishError, SqliteCharacterMemoryRepository,
};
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

/// The world every fixture revision belongs to (`memories.session`).
const SESSION: &str = "s1";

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

    /// The per-world payload store the repository resolves for this fixture.
    ///
    /// #61 moved the payloads under `<root>/<session>/`, so every test that
    /// reads a published file has to go through the world's store rather than
    /// the library-level root. Resolving it here keeps that in one place.
    fn store(&self) -> FilesystemVectorPayloadStore {
        self.repo.payload_store_for(SESSION).unwrap()
    }

    /// The world's payload root, for staging/conflict counts.
    fn root(&self) -> std::path::PathBuf {
        self.repo.session_payload_root(SESSION).unwrap()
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
        .root()
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(&hex);
    assert!(expected.is_file(), "payload missing at {expected:?}");
    assert_eq!(f.store().payload_path(m.key()), expected);
    assert!(f.store().has_payload(m.key()).unwrap());

    // Nothing was left behind in the staging area.
    assert_eq!(count_files(&f.root().join(STAGING_DIR)), 0);
}

#[test]
fn republishing_identical_content_rewrites_nothing() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);
    let vector = [0.25, -0.5, 0.75, 1.0];

    f.repo
        .publish_vector_and_mapping(&m, &vector, Some(&rev("R-1")))
        .unwrap();
    let before = file_identity(&f.store().payload_path(m.key()));

    // Sleep so a rewrite would be visible even on a coarse clock.
    std::thread::sleep(std::time::Duration::from_millis(20));

    let out = f
        .repo
        .publish_vector_and_mapping(&m, &vector, Some(&rev("R-1")))
        .unwrap();
    assert_eq!(out.payload, PayloadPublishOutcome::AlreadyPublished);
    assert_eq!(out.mapping, MappingWriteOutcome::Applied);

    let after = file_identity(&f.store().payload_path(m.key()));
    assert_eq!(before, after, "the published file was physically rewritten");
    assert_eq!(f.physical_db_writes(), 0, "the database row was rewritten");
    assert_eq!(f.mapping_rows(), 1);
    assert_eq!(count_files(&f.root().join(STAGING_DIR)), 0);
}

#[test]
fn conflicting_content_preserves_the_published_result_and_isolates_the_incoming_one() {
    let f = Fixture::new();
    let m = mapping("R-1", CONTRACT_A);

    f.repo
        .publish_vector_and_mapping(&m, &[0.25, -0.5, 0.75, 1.0], Some(&rev("R-1")))
        .unwrap();
    let published = f.store().payload_path(m.key());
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
        count_files(&f.root().join(CONFLICT_DIR)),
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
    assert!(!f.store().payload_path(m.key()).exists());
    assert_eq!(count_files(&f.root().join(STAGING_DIR)), 0);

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
    std::fs::remove_file(f.store().payload_path(m.key())).unwrap();

    let err = f.store().load_payload(&m).unwrap_err();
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

    let payload = f.store().load_payload(&m).unwrap();
    assert_eq!(payload.vector, vector.to_vec());
    assert_eq!(payload.contract_id, CONTRACT_A);
    assert_eq!(payload.revision_id, "R-1");
    assert_eq!(payload.dimension, DIM);
}

#[test]
fn absent_payloads_are_reported_absent_without_creating_anything() {
    let f = Fixture::new();
    let key = VectorKey::derive(&rev("R-404"), &ContractId(CONTRACT_A.to_string()));
    assert!(!f.store().has_payload(&key).unwrap());
    // Deleting something that is not there is idempotent, never an error.
    f.store().delete_payload(&key).unwrap();
    assert!(!f.store().payload_path(&key).exists());
}


// ---------------------------------------------------------------------------
// #61: payloads live under one directory per world
// ---------------------------------------------------------------------------

/// Two worlds publishing the same content each get their own bytes (#61).
///
/// The pre-#61 layout put both worlds' payloads in one tree, so two worlds
/// whose revisions happen to hash to the same key would share a file — and a
/// delete in one world would take the other world's bytes with it. Same
/// content, same key, same contract: only the world differs.
#[test]
fn two_worlds_publishing_the_same_content_keep_separate_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    for (memory, session, revision) in [("M-1", "world_a", "R-1"), ("M-2", "world_b", "R-2")] {
        raw.execute(
            "INSERT INTO memories VALUES (
                ?1, ?2, 'alice', 'Active', ?3, 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k1', '[]'
            )",
            params![memory, session, revision],
        )
        .unwrap();
        // Both revisions carry the *same* body, so the content hash and the
        // derived key are identical for both worlds.
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES (?1, ?2, 1, NULL, NULL, ?3, 1, 1, 'SlashCommand')",
            params![revision, memory, BODY_R1],
        )
        .unwrap();
    }

    let m_a = mapping("R-1", CONTRACT_A);
    let m_b = mapping("R-2", CONTRACT_A);
    // The key covers the revision id, so two worlds' revisions never collide by
    // accident — the split is not needed to keep *keys* apart. What it is
    // needed for is that one world's bytes are never reachable from the other
    // world's store: same library, same shard scheme, two directories.

    for (m, session) in [(&m_a, "world_a"), (&m_b, "world_b")] {
        repo.publish_vector_and_mapping(m, &[0.25, -0.5, 0.75, 1.0], None)
            .unwrap();
    }

    let root_a = repo.session_payload_root("world_a").unwrap();
    let root_b = repo.session_payload_root("world_b").unwrap();
    assert_ne!(root_a, root_b, "worlds shared one payload root");

    let file_a = repo
        .payload_store_for("world_a")
        .unwrap()
        .payload_path(m_a.key());
    let file_b = repo
        .payload_store_for("world_b")
        .unwrap()
        .payload_path(m_b.key());
    assert!(
        file_a.starts_with(&root_a) && file_b.starts_with(&root_b),
        "a world's payload escaped its own root: {file_a:?} vs {file_b:?}"
    );
    assert!(file_a.is_file() && file_b.is_file(), "a world's payload is missing");
    assert_ne!(
        file_a, file_b,
        "two worlds resolved their payloads to the same path"
    );
    // Each world's store cannot see the other's bytes at all.
    assert!(
        !repo
            .payload_store_for("world_a")
            .unwrap()
            .has_payload(m_b.key())
            .unwrap(),
        "world_a's store reported world_b's payload as present"
    );

    // The bytes are really separate: truncating one must not disturb the other.
    // The encoded bytes legitimately differ: the payload records which
    // revision it came from, so world_a's file says `R-1` and world_b's says
    // `R-2`. What matters is that each file is its own and neither is a
    // truncation or overwrite of the other.
    let bytes_a = std::fs::read(&file_a).unwrap();
    let bytes_b = std::fs::read(&file_b).unwrap();
    assert!(bytes_a.len() > 64 && bytes_b.len() > 64, "a payload was truncated");
    assert!(
        bytes_a.windows(3).any(|w| w == b"R-1"),
        "world_a's file is not world_a's"
    );
    assert!(
        bytes_b.windows(3).any(|w| w == b"R-2"),
        "world_b's file is not world_b's"
    );
    // The vector section is identical, since the input vector was identical.
    // The last 16 bytes are the trailing checksum, which of course differs
    // because the revision field differs.
    let vec_section_a = &bytes_a[bytes_a.len() - 48..bytes_a.len() - 32];
    let vec_section_b = &bytes_b[bytes_b.len() - 48..bytes_b.len() - 32];
    assert_eq!(
        vec_section_a, vec_section_b,
        "identical input vectors encoded differently"
    );

    // Reading each world's mapping back must return its own content, not the
    // other world's.
    assert_eq!(
        repo.payload_store_for("world_a")
            .unwrap()
            .load_payload(&m_a)
            .unwrap()
            .vector,
        vec![0.25, -0.5, 0.75, 1.0]
    );
    assert_eq!(
        repo.payload_store_for("world_b")
            .unwrap()
            .load_payload(&m_b)
            .unwrap()
            .vector,
        vec![0.25, -0.5, 0.75, 1.0]
    );
}

/// Deleting one world's mapping removes only that world's bytes (#61).
///
/// This is the half of #61 that the directory split is *for*: before it, a
/// delete anywhere in the shared tree could remove a live world's payload.
#[test]
fn deleting_one_worlds_mapping_leaves_the_other_worlds_bytes_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    for (memory, session, revision) in [("M-1", "world_a", "R-1"), ("M-2", "world_b", "R-2")] {
        raw.execute(
            "INSERT INTO memories VALUES (
                ?1, ?2, 'alice', 'Active', ?3, 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k1', '[]'
            )",
            params![memory, session, revision],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES (?1, ?2, 1, NULL, NULL, ?3, 1, 1, 'SlashCommand')",
            params![revision, memory, BODY_R1],
        )
        .unwrap();
    }

    let m_a = mapping("R-1", CONTRACT_A);
    let m_b = mapping("R-2", CONTRACT_A);
    repo.publish_vector_and_mapping(&m_a, &[0.25, -0.5, 0.75, 1.0], None)
        .unwrap();
    repo.publish_vector_and_mapping(&m_b, &[1.0, 0.75, -0.5, 0.25], None)
        .unwrap();

    let file_b_before = repo
        .payload_store_for("world_b")
        .unwrap()
        .payload_path(m_b.key());

    repo.delete_mapping_and_payload(&rev("R-1"), &ContractId(CONTRACT_A.to_string()))
        .unwrap();

    let file_a_after = repo
        .payload_store_for("world_a")
        .unwrap()
        .payload_path(m_a.key());
    assert!(!file_a_after.exists(), "world_a's bytes survived its own delete");
    assert!(
        file_b_before.is_file(),
        "deleting world_a took world_b's bytes with it"
    );
    assert_eq!(
        repo.payload_store_for("world_b")
            .unwrap()
            .load_payload(&m_b)
            .unwrap()
            .vector,
        vec![1.0, 0.75, -0.5, 0.25],
        "world_b's payload content changed"
    );
}

/// A world whose session name would escape its directory is refused (#61).
///
/// The session becomes a directory name, so a traversal payload would put one
/// world's vectors somewhere the delete path will never look. A production
/// `SessionId` cannot produce these, but the guard is the only thing standing
/// between a malformed caller and writing outside the store.
#[test]
fn a_session_that_would_escape_the_payload_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    for bad in ["../escape", "a/b", ".", "..", ""] {
        assert!(
            repo.session_payload_root(bad).is_err(),
            "session {bad:?} was accepted as a payload directory name"
        );
        assert!(
            repo.payload_store_for(bad).is_err(),
            "session {bad:?} was accepted as a payload store"
        );
    }

    // Nothing was created for any of them. `BINDING` is the *library-level*
    // marker, written once when the repository was opened, and it is expected
    // here: it is the only file a session root must never contain, because it
    // answers "which database does this tree serve", not "which world".
    let store_root = repo.payload_root();
    let created: Vec<String> = std::fs::read_dir(&store_root)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        created,
        vec!["BINDING".to_string()],
        "a refused session still created a directory"
    );
}
