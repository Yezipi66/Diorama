//! B6c2-beta Persistence Slice 2C: deletion gating and ordering (D-G).
//!
//! The required ordering is *database reference first, file second*. Two tests
//! prove it from opposite directions:
//!
//! * make the file physically undeletable -- the database reference is still
//!   gone and the mapping is **not** recreated, which is only possible if the
//!   commit happened first;
//! * hold the gate from another thread -- the deletion blocks until the active
//!   related operation finishes, and only then removes anything.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc;
use std::time::Duration;

use dio_core::memory::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{content_sha256, SemanticMapping};
use dio_store::{DeletionOutcome, SqliteCharacterMemoryRepository};
use rusqlite::{params, Connection};

const CONTRACT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BODY_R1: &str = "Alice promised to return the borrowed book next week.";
const DIM: u32 = 4;
const VECTOR: [f32; 4] = [0.25, -0.5, 0.75, 1.0];

fn rev(id: &str) -> RevisionId {
    RevisionId::new(id)
}

fn contract() -> ContractId {
    ContractId(CONTRACT_A.to_string())
}

fn mapping() -> SemanticMapping {
    SemanticMapping::new(rev("R-1"), contract(), content_sha256(BODY_R1), DIM)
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
        Self {
            _dir: dir,
            repo,
            raw,
        }
    }

    /// The per-world payload store for this fixture's world (#61).
    fn store(&self) -> dio_store::FilesystemVectorPayloadStore {
        self.repo.payload_store_for("s1").unwrap()
    }

    /// The per-world payload root, for staging/conflict counts (#61).
    fn root(&self) -> std::path::PathBuf {
        self.repo.session_payload_root("s1").unwrap()
    }

    fn mapping_rows(&self) -> i64 {
        self.raw
            .query_row("SELECT COUNT(*) FROM semantic_mappings", [], |r| r.get(0))
            .unwrap()
    }
}

/// Whether this process can write into a directory it has stripped write
/// permission from. A privileged user bypasses the mode bits entirely, which
/// would make the "undeletable file" technique silently vacuous.
fn permission_bits_are_enforced(dir: &std::path::Path) -> bool {
    let probe = dir.join("probe");
    std::fs::create_dir_all(&probe).unwrap();
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o555)).unwrap();
    let enforced = std::fs::write(probe.join("x"), b"x").is_err();
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&probe).unwrap();
    enforced
}

#[test]
fn deletion_removes_both_the_database_reference_and_the_file() {
    let f = Fixture::new();
    let m = mapping();
    f.repo
        .publish_vector_and_mapping(&m, &VECTOR, Some(&rev("R-1")))
        .unwrap();
    let path = f.store().payload_path(m.key());
    assert!(path.is_file());
    assert_eq!(f.mapping_rows(), 1);

    let outcome = f
        .repo
        .delete_mapping_and_payload(&rev("R-1"), &contract())
        .unwrap();

    assert_eq!(outcome, DeletionOutcome::Deleted);
    assert_eq!(f.mapping_rows(), 0);
    assert!(!path.exists());

    // Idempotent: deleting again is a success, not an error.
    assert_eq!(
        f.repo
            .delete_mapping_and_payload(&rev("R-1"), &contract())
            .unwrap(),
        DeletionOutcome::Deleted
    );
}

#[test]
fn the_database_reference_is_removed_before_the_file() {
    let f = Fixture::new();
    let m = mapping();
    f.repo
        .publish_vector_and_mapping(&m, &VECTOR, Some(&rev("R-1")))
        .unwrap();
    let path = f.store().payload_path(m.key());
    let shard = path.parent().unwrap().to_path_buf();

    if !permission_bits_are_enforced(&f.root()) {
        // Running with privileges that ignore directory permissions. Skipping
        // is reported honestly rather than passing vacuously.
        eprintln!(
            "SKIPPED the_database_reference_is_removed_before_the_file: \
             this process bypasses directory permission bits"
        );
        return;
    }

    // Make the unlink fail *after* the commit would have happened.
    std::fs::set_permissions(&shard, std::fs::Permissions::from_mode(0o555)).unwrap();
    let outcome = f.repo.delete_mapping_and_payload(&rev("R-1"), &contract());
    std::fs::set_permissions(&shard, std::fs::Permissions::from_mode(0o755)).unwrap();

    let outcome = outcome.unwrap();
    assert!(
        matches!(
            outcome,
            DeletionOutcome::DatabaseReferenceRemovedFileRetained { .. }
        ),
        "expected a retained file, got {outcome:?}"
    );

    // The commit happened first and is not rolled back: what remains is a safe
    // unreferenced file, never a mapping pointing at bytes that are about to go.
    assert_eq!(f.mapping_rows(), 0, "the mapping was recreated");
    assert!(path.is_file(), "the file should have been retained");

    // The retained file is unreferenced: no read path can reach it, because the
    // database no longer mentions it at all.
    let referenced: i64 = f
        .raw
        .query_row(
            "SELECT COUNT(*) FROM semantic_mappings WHERE revision_id = 'R-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(referenced, 0);
}

#[test]
fn deletion_waits_for_an_active_related_operation() {
    let f = Fixture::new();
    let m = mapping();
    f.repo
        .publish_vector_and_mapping(&m, &VECTOR, Some(&rev("R-1")))
        .unwrap();

    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let repo = &f.repo;
    std::thread::scope(|scope| {
        // An active related operation: holds the shared gate.
        scope.spawn(move || {
            let _held = repo.deletion_gate().read().unwrap();
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });

        started_rx.recv().unwrap();

        // While it is held, the deletion cannot have completed.
        let (done_tx, done_rx) = mpsc::channel::<DeletionOutcome>();
        scope.spawn(move || {
            let outcome = repo
                .delete_mapping_and_payload(&rev("R-1"), &contract())
                .unwrap();
            done_tx.send(outcome).unwrap();
        });

        assert!(
            done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "the deletion did not wait for the active operation"
        );

        release_tx.send(()).unwrap();
        let outcome = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(outcome, DeletionOutcome::Deleted);
    });

    assert_eq!(f.mapping_rows(), 0);
}
