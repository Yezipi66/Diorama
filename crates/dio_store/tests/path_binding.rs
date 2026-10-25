//! B6c2-beta Persistence Slice 2C: stable path binding (D-H).
//!
//! **This file is a separate test binary on purpose.** `set_current_dir` is a
//! process-global mutation, so a `chdir` test cannot share a process with tests
//! that resolve relative paths. Keeping it alone makes the outcome deterministic
//! regardless of the harness thread schedule.
//!
//! Only one behavior is asserted here, from several angles: once `open` returns,
//! nothing the process does to its working directory can separate the database
//! from its companion storage location.

use dio_core::memory::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{content_sha256, SemanticMapping};
use dio_store::payload::{
    bind_payload_root, companion_payload_root, resolve_absolute, BINDING_FILE,
};
use dio_store::{SqliteCharacterMemoryRepository, StoreError};
use rusqlite::{params, Connection};

const CONTRACT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BODY_R1: &str = "Alice promised to return the borrowed book next week.";

fn seed(path: &std::path::Path) {
    let raw = Connection::open(path).unwrap();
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
}

#[test]
fn a_later_chdir_cannot_separate_the_database_from_its_companion_storage() {
    let original = std::env::current_dir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();

    // Open using a *relative* path, from inside `home`. This is the only way the
    // two locations could ever drift apart.
    std::env::set_current_dir(home.path()).unwrap();
    let repo = SqliteCharacterMemoryRepository::open("store.db").unwrap();

    let db_path = repo.database_path().to_path_buf();
    let payload_root = repo.payload_root().to_path_buf();
    assert!(db_path.is_absolute(), "the database path stayed relative");
    assert!(
        payload_root.is_absolute(),
        "the storage root stayed relative"
    );
    assert_eq!(payload_root, companion_payload_root(&db_path));
    assert_eq!(payload_root.parent(), db_path.parent());

    seed(&db_path);

    // Now move the process somewhere completely unrelated.
    std::env::set_current_dir(elsewhere.path()).unwrap();

    // Every subsequent path is unchanged...
    assert_eq!(repo.database_path(), db_path);
    assert_eq!(repo.payload_root(), payload_root);

    // ...and real I/O still lands in the original pair, not the new directory.
    let mapping = SemanticMapping::new(
        RevisionId::new("R-1"),
        ContractId(CONTRACT_A.to_string()),
        content_sha256(BODY_R1),
        4,
    );
    repo.publish_vector_and_mapping(
        &mapping,
        &[0.25, -0.5, 0.75, 1.0],
        Some(&RevisionId::new("R-1")),
    )
    .unwrap();

    // #61: the published file is under the *world's* root now, which is one
    // level below the library root. The assertion that it stays under
    // `payload_root` is the one that carries the whole point of the test —
    // a chdir must not move either of them.
    let published = repo
        .payload_store_for("s1")
        .unwrap()
        .payload_path(mapping.key());
    assert!(
        published.starts_with(&payload_root),
        "the world's payload root escaped the library root: {published:?}"
    );
    assert!(published.is_file());
    assert!(
        !elsewhere.path().join("store.db").exists(),
        "a second database was created in the new working directory"
    );
    assert!(
        !elsewhere.path().join("store.db.vectors").exists(),
        "storage followed the working directory"
    );

    // The database was really opened and validated before `open` returned, so a
    // later read needs no repair.
    let count: i64 = Connection::open(&db_path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM semantic_mappings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);

    // Restore the harness working directory before the temporary ones are
    // removed, so nothing later runs from a deleted directory.
    std::env::set_current_dir(&original).unwrap();
}

#[test]
fn the_binding_gate_refuses_an_ambiguous_companion_directory() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.db");
    let second = dir.path().join("second.db");

    // Two live databases can never be pointed at one storage root.
    let root = dir.path().join("shared.vectors");
    bind_payload_root(&root, &resolve_absolute(&first).unwrap()).unwrap();
    std::fs::write(&first, b"").unwrap();
    std::fs::write(&second, b"").unwrap();

    let err = bind_payload_root(&root, &resolve_absolute(&second).unwrap()).unwrap_err();
    assert!(matches!(err, StoreError::PayloadBinding(_)));

    // Published data with no marker at all is equally ambiguous: it is refused,
    // never adopted, merged, or deleted.
    let orphan_root = dir.path().join("orphan.vectors");
    std::fs::create_dir_all(orphan_root.join("ab").join("cd")).unwrap();
    std::fs::write(orphan_root.join("ab").join("cd").join("x"), b"bytes").unwrap();
    let err = bind_payload_root(&orphan_root, &resolve_absolute(&first).unwrap()).unwrap_err();
    assert!(matches!(err, StoreError::PayloadBinding(_)));
    assert!(
        orphan_root.join("ab").join("cd").join("x").is_file(),
        "the refusal deleted data"
    );
}

#[test]
fn relocating_the_pair_together_is_repaired_because_it_is_unambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let old_db = dir.path().join("old").join("store.db");
    let new_db = dir.path().join("new").join("store.db");
    std::fs::create_dir_all(new_db.parent().unwrap()).unwrap();

    let root = dir.path().join("new").join("store.db.vectors");
    std::fs::create_dir_all(&root).unwrap();
    // The marker still names the pre-move location, which no longer exists.
    std::fs::write(root.join(BINDING_FILE), old_db.to_string_lossy().as_ref()).unwrap();

    bind_payload_root(&root, &resolve_absolute(&new_db).unwrap()).unwrap();

    let recorded = std::fs::read_to_string(root.join(BINDING_FILE)).unwrap();
    assert_eq!(
        recorded.trim(),
        resolve_absolute(&new_db).unwrap().to_string_lossy()
    );
}
