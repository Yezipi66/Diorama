//! 失败后体检（`dio_store::diagnose`）能不能说出用户能处理的原因。
//!
//! 每一条都对应一个用户真能碰到的场景：库被删、被换成空库、被新版本
//! 写过、文件坏了、被别的进程锁着。

use dio_store::{diagnose, FailureKind, SqliteCharacterMemoryRepository, SCHEMA_VERSION};

#[test]
fn a_deleted_database_is_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    assert_eq!(diagnose(&path), Some(FailureKind::Missing));
}

#[test]
fn an_empty_database_was_replaced() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    rusqlite::Connection::open(&path)
        .expect("create")
        .execute_batch("CREATE TABLE t (x INTEGER);")
        .expect("touch");
    assert_eq!(diagnose(&path), Some(FailureKind::Replaced));
}

#[test]
fn a_database_from_a_newer_build_is_newer_schema() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    rusqlite::Connection::open(&path)
        .expect("create")
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .expect("bump");
    assert_eq!(diagnose(&path), Some(FailureKind::NewerSchema));
}

#[test]
fn a_file_that_is_not_a_database_is_corrupt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    std::fs::write(&path, vec![0x5au8; 8192]).expect("garbage");
    assert_eq!(diagnose(&path), Some(FailureKind::Corrupt));
}

#[test]
fn a_database_locked_by_another_connection_is_busy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    // Rollback-journal mode, not WAL: in WAL an exclusive writer does not
    // block readers, so the lock would not be observable.
    let holder = rusqlite::Connection::open(&path).expect("create");
    holder
        .pragma_update(None, "user_version", SCHEMA_VERSION)
        .expect("version");
    holder.execute_batch("BEGIN EXCLUSIVE;").expect("lock");
    assert_eq!(diagnose(&path), Some(FailureKind::Busy));
    holder.execute_batch("ROLLBACK;").expect("unlock");
}

#[test]
fn a_healthy_store_has_nothing_to_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    drop(SqliteCharacterMemoryRepository::open(&path).expect("store opens"));
    assert_eq!(diagnose(&path), None);
}

#[test]
fn a_classified_failure_keeps_its_tag_in_the_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).expect("store opens");
    // Drop the table behind the store's back, the way an older build or a
    // hand-edited file would leave it.
    rusqlite::Connection::open(&path)
        .expect("raw")
        .execute_batch("DROP TABLE character_states;")
        .expect("drop");

    let err = repo
        .all_character_states(&dio_core::session::SessionId::new("story_00000001"))
        .expect_err("the table is gone");

    assert_eq!(err.kind(), Some(FailureKind::SchemaMismatch));
    assert!(err.to_string().contains("E_STORE_SCHEMA"), "got: {err}");
}
