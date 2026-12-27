//! Schema v40: StateLLM 的静默触发计数器。
//!
//! 钉住三条契约：
//! - 新表随 schema 建立，按世界存一行；
//! - 状态变更把计数清零，无变更的回合把计数 +1；
//! - 计数按世界隔离，一个世界发生变更不影响另一个世界的等待。
//!
//! 计数器不复用 `state_history`：情绪、关系、内在字段改状态却不写那张表，
//! 而「开场位置」种子行在表里却不是变更。用行数当事件会既漏又多。

mod common;

use dio_core::session::SessionId;
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

#[test]
fn a_change_clears_and_a_quiet_round_bumps() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let world = SessionId::new("S-WORLD");

    assert_eq!(
        repo.quiet_rounds(&world).unwrap(),
        0,
        "absent row reads as zero"
    );
    assert_eq!(repo.bump_quiet_rounds(&world).unwrap(), 1);
    assert_eq!(repo.bump_quiet_rounds(&world).unwrap(), 2);
    assert_eq!(
        repo.quiet_rounds(&world).unwrap(),
        2,
        "reading does not advance"
    );

    repo.note_state_change(&world).unwrap();
    assert_eq!(
        repo.quiet_rounds(&world).unwrap(),
        0,
        "a state change clears"
    );
    assert_eq!(
        repo.bump_quiet_rounds(&world).unwrap(),
        1,
        "counting restarts at one"
    );
}

#[test]
fn quiet_rounds_are_per_world() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let a = SessionId::new("S-A");
    let b = SessionId::new("S-B");

    repo.bump_quiet_rounds(&a).unwrap();
    repo.bump_quiet_rounds(&a).unwrap();
    repo.note_state_change(&b).unwrap();

    assert_eq!(repo.quiet_rounds(&a).unwrap(), 2);
    assert_eq!(repo.quiet_rounds(&b).unwrap(), 0);
}

#[test]
fn the_counter_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let world = SessionId::new("S-WORLD");
    {
        let repo = open(&path);
        repo.bump_quiet_rounds(&world).unwrap();
        repo.bump_quiet_rounds(&world).unwrap();
        repo.bump_quiet_rounds(&world).unwrap();
    }
    let repo = open(&path);
    assert_eq!(repo.quiet_rounds(&world).unwrap(), 3);
}

#[test]
fn the_new_table_is_part_of_the_current_schema() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let conn = rusqlite::Connection::open(dir.path().join("story.db")).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='state_llm_quiet_rounds'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "v40 must create the quiet-round table");
    drop(repo);
}
