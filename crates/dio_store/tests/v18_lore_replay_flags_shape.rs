//! A database whose `lore_replay_flags` predates v18 but whose `user_version`
//! is already current.
//!
//! This is not hypothetical: it is the state of the long-lived local store.
//! v18 widened `lore_replay_flags` from (session, armed_at) to
//! (session, character, armed_at, payload), but the stage guarded the create
//! with `IF NOT EXISTS` and the up-to-date check only asked whether the *table*
//! existed. A database that already had the narrow table therefore passed as
//! current, the migration short-circuited, and every turn printed
//!
//!   no such column: character in DELETE FROM lore_replay_flags
//!
//! while world replay silently stopped working.

use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use rusqlite::Connection;
use std::path::Path;

fn raw_conn(path: &Path) -> Connection {
    Connection::open(path).unwrap()
}

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .unwrap();
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
    rows.map(|r| r.unwrap()).collect()
}

/// The bug, reproduced: a narrow table at the current version gets widened.
#[test]
fn a_pre_v18_lore_replay_flags_is_rebuilt_even_at_the_current_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");

    {
        // Build a current database, then rewind just this one table to its
        // pre-v18 shape and leave `user_version` alone — which is exactly what
        // the real store looked like.
        let repo = open(&path);
        drop(repo);
        let conn = raw_conn(&path);
        conn.execute_batch(
            "DROP TABLE lore_replay_flags;
             CREATE TABLE lore_replay_flags (
                 session    TEXT PRIMARY KEY,
                 armed_at   INTEGER NOT NULL
             ) STRICT;",
        )
        .unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION, "the version is already current");
    }

    // Opening runs the migration; the table's shape is what makes it run.
    let _repo = open(&path);

    let conn = raw_conn(&path);
    let cols = columns(&conn, "lore_replay_flags");
    assert!(
        cols.contains(&"character".to_string()),
        "the widened column must exist, got {cols:?}"
    );
    assert!(
        cols.contains(&"payload".to_string()),
        "the widened column must exist, got {cols:?}"
    );

    // And the read path that used to fail now works: arming a replay for one
    // character writes and spends a row.
    let conn2 = raw_conn(&path);
    conn2
        .execute(
            "INSERT INTO lore_replay_flags (session, character, armed_at, payload)
             VALUES ('s1', 'char_1', 1, NULL)",
            [],
        )
        .expect("the widened table accepts a per-character flag");
    let spent: i64 = conn2
        .query_row(
            "DELETE FROM lore_replay_flags WHERE session = ?1 AND character = ?2
             RETURNING 1",
            rusqlite::params!["s1", "char_1"],
            |r| r.get(0),
        )
        .expect("the query the runtime runs must not error");
    assert_eq!(spent, 1);
}

/// A narrow table with a row in it: the row cannot be carried over, because it
/// names no character. Losing it is the honest outcome — an armed replay the
/// user can set again, rather than one spent on a character nobody chose.
#[test]
fn a_narrow_row_is_dropped_rather_than_attributed_to_a_guess() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");

    {
        let repo = open(&path);
        drop(repo);
        let conn = raw_conn(&path);
        conn.execute_batch(
            "DROP TABLE lore_replay_flags;
             CREATE TABLE lore_replay_flags (
                 session    TEXT PRIMARY KEY,
                 armed_at   INTEGER NOT NULL
             ) STRICT;
             INSERT INTO lore_replay_flags (session, armed_at) VALUES ('s1', 42);",
        )
        .unwrap();
    }

    let _repo = open(&path);
    let conn = raw_conn(&path);
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM lore_replay_flags", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "a flag with no character is not carried over");
}

/// The normal path is untouched: a fresh database gets the wide table and no
/// migration does anything surprising to it.
#[test]
fn a_fresh_database_gets_the_wide_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fresh.db");
    let _repo = open(&path);

    let conn = raw_conn(&path);
    let cols = columns(&conn, "lore_replay_flags");
    for want in ["session", "character", "armed_at", "payload"] {
        assert!(cols.contains(&want.to_string()), "missing {want}: {cols:?}");
    }
}
