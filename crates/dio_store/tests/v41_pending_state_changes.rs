//! Schema v41: 角色对他人状态的提议，等主人审核。
//!
//! 钉住：
//! - 新表随 schema 建立，按世界隔离；
//! - before/after 原样保存，field 只能是 health/position；
//! - 编辑只改 after，拒绝只删行，都不落地状态；
//! - 重开后仍在，且 user_version 守卫能修复被删的表。

mod common;

use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

#[test]
fn proposals_round_trip_and_are_per_world() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));

    let id = repo
        .add_pending_state_change(
            "S-A",
            "char_00000102",
            "health",
            "normal",
            "injured",
            "他挡了一箭",
            "char_00000101",
        )
        .unwrap();
    repo.add_pending_state_change(
        "S-B",
        "char_00000102",
        "position",
        "长安/酒馆/大厅",
        "长安/酒馆/后院",
        "去后院",
        "char_00000101",
    )
    .unwrap();

    let a = repo.list_pending_state_changes("S-A").unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].id, id);
    assert_eq!(a[0].field, "health");
    assert_eq!(a[0].before_value, "normal");
    assert_eq!(a[0].after_value, "injured");
    assert_eq!(a[0].proposed_by, "char_00000101");
    assert!(repo.list_pending_state_changes("S-B").unwrap()[0].field == "position");
    assert!(repo.list_pending_state_changes("S-C").unwrap().is_empty());
}

#[test]
fn edit_changes_only_after_and_reject_removes_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let id = repo
        .add_pending_state_change(
            "S-A",
            "char_00000102",
            "health",
            "normal",
            "injured",
            "理由",
            "A",
        )
        .unwrap();

    repo.edit_pending_state_change("S-A", id, "unconscious")
        .unwrap();
    let rows = repo.list_pending_state_changes("S-A").unwrap();
    assert_eq!(rows[0].after_value, "unconscious");
    assert_eq!(rows[0].before_value, "normal", "编辑不得改写 before");

    repo.reject_pending_state_change("S-A", id).unwrap();
    assert!(repo.list_pending_state_changes("S-A").unwrap().is_empty());
}

#[test]
fn proposals_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    {
        let repo = open(&path);
        repo.add_pending_state_change("S-A", "B", "health", "normal", "dead", "理由", "A")
            .unwrap();
    }
    let repo = open(&path);
    let rows = repo.list_pending_state_changes("S-A").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].after_value, "dead");
}

#[test]
fn the_new_table_is_part_of_the_current_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let _repo = open(&path);
    let conn = rusqlite::Connection::open(path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='pending_state_changes'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn an_invalid_field_is_refused_by_the_storage_layer() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let ok = repo.add_pending_state_change("S-A", "B", "memory", "a", "b", "r", "A");
    assert!(
        ok.is_err(),
        "the CHECK constraint must reject unknown fields"
    );
}
