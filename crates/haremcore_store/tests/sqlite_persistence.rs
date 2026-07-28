//! SQLite-specific guarantees: durability across restarts, WAL-safe backup,
//! schema versioning, persistent id sequence, and nested-scope serialization.

mod common;

use common::*;
use haremcore_core::memory::{
    ChangeCursor, CharacterMemoryRepository, MemoryStatus, NewProposal, NewRevision, WriteAuthority,
};
use haremcore_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

#[test]
fn committed_state_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let (mem_id, rev_count) = {
        let mut repo = open(&path);
        let m = repo
            .force_write(force_write(scope("s1", "alice"), "rev1"), fw_key("k"))
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::new(content("rev2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        (m.clone(), repo.revision_history(&m).unwrap().len())
    }; // repo (and its pool) dropped here

    let repo = open(&path);
    let reread = repo.memories_for(&scope("s1", "alice")).unwrap();
    assert_eq!(reread.len(), 1, "memory must persist across reopen");
    assert_eq!(reread[0].id, mem_id);
    assert_eq!(reread[0].status, MemoryStatus::Active);
    assert_eq!(repo.revision_history(&mem_id).unwrap().len(), rev_count);

    // The change log persists and is still drainable.
    let (events, _next) = repo.changes_since(ChangeCursor::start()).unwrap();
    assert!(!events.is_empty());
}

#[test]
fn proposal_and_promotion_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mem_id = {
        let mut repo = open(&path);
        let src = source("s1", "a1", "alice");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["alice"]))
            .unwrap();
        let pid = repo
            .insert_proposal(NewProposal::new(
                bid,
                scope("s1", "alice"),
                content("durable fact"),
                vec![src],
            ))
            .unwrap();
        repo.promote_proposal(&pid).unwrap().memory
    };

    let repo = open(&path);
    let mem = repo.memory(&mem_id).unwrap();
    assert_eq!(mem.scope, scope("s1", "alice"));
}

#[test]
fn ids_do_not_collide_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let first = {
        let mut repo = open(&path);
        repo.force_write(force_write(scope("s1", "alice"), "one"), fw_key("k1"))
            .unwrap()
            .memory
    };
    let second = {
        let mut repo = open(&path);
        repo.force_write(force_write(scope("s1", "alice"), "two"), fw_key("k2"))
            .unwrap()
            .memory
    };
    assert_ne!(first, second, "id counter must persist across restarts");

    let repo = open(&path);
    assert!(repo.memory(&first).is_ok());
    assert!(repo.memory(&second).is_ok());
    assert_eq!(repo.memories_for(&scope("s1", "alice")).unwrap().len(), 2);
}

#[test]
fn on_disk_schema_version_is_current() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let _repo = open(&path);

    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 1);
}

#[test]
fn backup_preserves_the_whole_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let backup_path = dir.path().join("backup.db");

    let mem_id = {
        let mut repo = open(&path);
        let m = repo
            .force_write(force_write(scope("s1", "alice"), "keep"), fw_key("k"))
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::new(content("keep2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        repo.backup_to(&backup_path).unwrap();
        m
    };

    let restored = open(&backup_path);
    let mem = restored.memory(&mem_id).unwrap();
    assert_eq!(mem.scope, scope("s1", "alice"));
    assert_eq!(restored.revision_history(&mem_id).unwrap().len(), 2);
    let (events, _) = restored.changes_since(ChangeCursor::start()).unwrap();
    assert!(!events.is_empty());
}

#[test]
fn notifications_carry_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let res = repo
        .force_write(force_write(scope("s7", "zoe"), "hi"), fw_key("k"))
        .unwrap();
    match &res.notifications[0] {
        haremcore_core::memory::MemoryNotification::Written { scope: s, .. } => {
            assert_eq!(*s, scope("s7", "zoe"));
        }
        _ => panic!("expected Written notification"),
    }
}

#[test]
fn memory_serializes_with_nested_scope_shape() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let m = repo
        .force_write(force_write(scope("sess", "char"), "body"), fw_key("k"))
        .unwrap()
        .memory;
    let record = repo.memory(&m).unwrap();
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value["scope"]["session"], "sess");
    assert_eq!(value["scope"]["character"], "char");
    // Round-trips back to an equal record.
    let back: haremcore_core::memory::MemoryRecord = serde_json::from_value(value).unwrap();
    assert_eq!(back, record);
}
