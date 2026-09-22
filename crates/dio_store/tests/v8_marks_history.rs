//! v8: Chat→Memory marks and the state-history audit trail (feat/llm-tools).
//!
//! Three properties are load-bearing here:
//!
//! * **The upgrade path is cumulative.** A v7 database (character_states, no
//!   v8 tables) must gain both v8 tables without losing anything v6/v7 put
//!   there. BUG-15 was exactly this class of failure: a schema bump that
//!   forgot an older table and silently stranded every write job.
//! * **Marks are delivered exactly once.** `pending_marks_for` returns only
//!   unconsumed rows; `mark_consumed` flips them. A mark that reappeared
//!   after consumption would nag the write LLM forever; one that vanished
//!   before its pass ran would lose the chat LLM's only channel into memory.
//! * **History is append-only and replayable.** `state_history_for` returns
//!   newest-first so the state LLM can see the trajectory (injured → healed),
//!   and rows never change once written.

mod common;

use common::*;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

/// Open a raw connection over the same file for schema assertions.
/// The repository's own `conn()` is `pub(crate)`; a second connection over the
/// same SQLite file is safe for read-only schema queries.
fn raw_conn(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

fn table_count(conn: &rusqlite::Connection, table: &str) -> i64 {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='{table}'"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

#[test]
fn fresh_database_carries_all_tables_through_v8() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let _repo = open(&path);

    let conn = raw_conn(&path);
    for table in [
        "extraction_watermarks",
        "character_states",
        "marked_memories",
        "state_history",
    ] {
        assert_eq!(
            table_count(&conn, table),
            1,
            "v8 database must have table {table}"
        );
    }
}

#[test]
fn a_v7_database_upgrades_to_v8_without_losing_v6_or_v7_tables() {
    // BUG-15 regression guard: the v7 bump once forgot extraction_watermarks
    // and stranded every write job. Build a real v7 database by hand, then
    // open it through the store and require every table to survive.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v7.db");

    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE extraction_watermarks (
                session   TEXT    NOT NULL,
                character TEXT    NOT NULL,
                through   INTEGER NOT NULL,
                PRIMARY KEY (session, character)
            ) STRICT;
            INSERT INTO extraction_watermarks VALUES ('s1', 'char_00000002', 42);
            CREATE TABLE character_states (
                session    TEXT NOT NULL,
                character  TEXT NOT NULL,
                health     TEXT NOT NULL DEFAULT 'Normal',
                realm      TEXT NOT NULL DEFAULT '',
                zone       TEXT NOT NULL DEFAULT '',
                scene      TEXT NOT NULL DEFAULT '',
                detail     TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (session, character)
            ) STRICT;
            INSERT INTO character_states VALUES ('s1', 'char_00000002', 'Injured', 'r', 'z', 's', '', 'x');
            PRAGMA user_version = 7;",
        )
        .unwrap();
    }

    let _repo = open(&path);
    let conn = raw_conn(&path);

    // The v6 row is still readable — the watermark did not regress.
    let through: i64 = conn
        .query_row(
            "SELECT through FROM extraction_watermarks WHERE session='s1' AND character='char_00000002'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(through, 42);

    // The v7 row is still readable.
    let health: String = conn
        .query_row(
            "SELECT health FROM character_states WHERE session='s1' AND character='char_00000002'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(health, "Injured");

    // Both v8 tables exist on the upgraded database.
    for table in ["marked_memories", "state_history"] {
        assert_eq!(
            table_count(&conn, table),
            1,
            "upgraded database must gain table {table}"
        );
    }

    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, dio_store::SCHEMA_VERSION);
}

#[test]
fn marks_are_saved_pending_and_consumed_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let s = scope("s1", su_wan().as_str());

    repo.save_marked_memory(
        &s.session,
        &s.character,
        "那把刀是父亲的遗物",
        "画师亲口承认",
        5,
    )
    .unwrap();
    repo.save_marked_memory(&s.session, &s.character, "药师救了乞丐", "亲眼所见", 8)
        .unwrap();

    let pending = repo.pending_marks_for(&s.session, &s.character, 8).unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].body, "那把刀是父亲的遗物", "oldest first");
    assert_eq!(pending[0].turn_seq, 5);

    // Consume the first only.
    repo.mark_consumed(&[pending[0].id]).unwrap();
    let after = repo.pending_marks_for(&s.session, &s.character, 8).unwrap();
    assert_eq!(after.len(), 1, "the consumed mark must not come back");
    assert_eq!(after[0].body, "药师救了乞丐");

    // Scopes are isolated.
    let other = scope("s1", "char_00000003");
    assert!(repo
        .pending_marks_for(&other.session, &other.character, 8)
        .unwrap()
        .is_empty());
}

#[test]
fn state_history_appends_and_reads_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let s = scope("s1", su_wan().as_str());
    let pos = CharacterPosition::new("长安", "酒馆", "大厅");

    repo.append_state_history(
        &s.session,
        &s.character,
        HealthStatus::Normal,
        &pos,
        "初始状态",
    )
    .unwrap();
    repo.append_state_history(
        &s.session,
        &s.character,
        HealthStatus::Injured,
        &pos,
        "关键词触发：一刀捅向他",
    )
    .unwrap();
    repo.append_state_history(
        &s.session,
        &s.character,
        HealthStatus::Normal,
        &pos,
        "Chat 提议：药师包扎",
    )
    .unwrap();

    let history = repo
        .state_history_for(&s.session, &s.character, 10)
        .unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].health, "Normal", "newest first");
    assert_eq!(history[0].reason, "Chat 提议：药师包扎");
    assert_eq!(history[2].health, "Normal");
    assert_eq!(history[2].reason, "初始状态");

    // Limit is honoured.
    let top = repo.state_history_for(&s.session, &s.character, 1).unwrap();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].reason, "Chat 提议：药师包扎");

    // Scopes are isolated.
    let other = scope("s1", "char_00000003");
    assert!(repo
        .state_history_for(&other.session, &other.character, 10)
        .unwrap()
        .is_empty());
}
