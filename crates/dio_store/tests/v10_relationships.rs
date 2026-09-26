//! Schema v10: the directed `character_relationships` table (debt-2 phase 5).
//!
//! This file covers the migration and the storage-level guarantees the
//! relationship contract depends on:
//!
//! - the table exists on a fresh database and on a v9 database migrated forward;
//! - `(session, owner, target)` is the primary key, so a relationship is one
//!   row per direction and re-reading replaces rather than accumulates;
//! - `CHECK (owner <> target)` makes a self-directed relationship
//!   unrepresentable at the storage layer, not merely rejected by callers;
//! - `load_relationships` is owner-scoped, so there is no query shape in this
//!   API that returns another character's row;
//! - a restart returns the same rows, because a relationship that evaporates
//!   when the process exits is not one the character has.
//!
//! What this file deliberately does *not* test: who is allowed to write. That
//! is enforced above the store — the tool has no owner parameter, the kernel
//! takes the owner as its first argument, and the State LLM has no
//! relationship variant at all (see `dio_app`'s
//! `directed_relationship_state.rs`).

mod common;

use dio_core::session::{CharacterId, SessionId};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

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

fn session() -> SessionId {
    SessionId::new("s1")
}

fn a() -> CharacterId {
    CharacterId::new("char_00000001")
}

fn b() -> CharacterId {
    CharacterId::new("char_00000002")
}

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn fresh_database_carries_all_tables_through_v10() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);
    repo.save_character_state(&session(), &a(), None, None)
        .unwrap();

    let conn = raw_conn(&path);
    // Every prior table survives.
    for table in [
        "id_counters",
        "memories",
        "revisions",
        "turns",
        "marked_memories",
        "state_history",
        "character_states",
        "map_states",
        "pending_map_changes",
    ] {
        assert_eq!(table_count(&conn, table), 1, "{table} must still exist");
    }
    // And v10's table is there.
    assert_eq!(table_count(&conn, "character_relationships"), 1);
}

/// A v9 database migrates forward without losing what it already held, and
/// gains the relationship table empty — an upgrade must not invent a feeling
/// nobody expressed.
#[test]
fn v9_to_v10_upgrade_preserves_data_and_adds_an_empty_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    {
        let conn = raw_conn(&path);
        conn.execute_batch(SCHEMA_V9_CUMULATIVE).unwrap();
        conn.pragma_update(None, "user_version", 9).unwrap();
        conn.execute(
            "INSERT INTO character_states (session, character, health, realm, zone, scene, detail, updated_at)
             VALUES ('s1', 'char_00000001', 'Injured', 'r', 'z', 's', '', '0')",
            [],
        )
        .unwrap();
    }

    let repo = open(&path);
    let conn = raw_conn(&path);
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    // ⭐ The version is the *current* one, not 10: migrations are cumulative,
    // so a v9 database opens all the way to the head (v13 as of debt-2 phase 1).
    // Asserting 10 here would pass while silently skipping the v11 through v14
    // stages — which is the failure this line exists to make loud.
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(version, 14, "debt-2 phase 2 bumped the head to v14");
    assert_eq!(table_count(&conn, "character_relationships"), 1);
    assert_eq!(
        table_count(&conn, "divergence_counters"),
        1,
        "and the v11 stage ran on the way"
    );
    assert_eq!(
        table_count(&conn, "card_revisions"),
        1,
        "and the v12 stage ran on the way too"
    );

    // v9 data preserved.
    let health: String = conn
        .query_row(
            "SELECT health FROM character_states WHERE character = 'char_00000001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(health, "Injured");

    // And the new table starts empty.
    assert!(repo
        .load_relationships(&session(), &a())
        .unwrap()
        .is_empty());
}

/// Cumulative schema up to v9 (idempotent). v10 is deliberately absent: opening
/// this through the repository is what applies it.
const SCHEMA_V9_CUMULATIVE: &str = r#"
CREATE TABLE IF NOT EXISTS id_counters (
    kind TEXT NOT NULL PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'committed',
    head_revision INTEGER,
    scope TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_memories_scope ON memories(session, character);

CREATE TABLE IF NOT EXISTS revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    memory INTEGER NOT NULL,
    content_body TEXT NOT NULL,
    content_categories TEXT NOT NULL DEFAULT '',
    subject_ref TEXT NOT NULL DEFAULT '',
    source_kind TEXT NOT NULL DEFAULT '',
    source_scope TEXT NOT NULL DEFAULT '',
    written_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_revisions_memory ON revisions(memory);

CREATE TABLE IF NOT EXISTS turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    speaker TEXT NOT NULL,
    text TEXT NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_turns_session ON turns(session);

CREATE TABLE IF NOT EXISTS marked_memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    body TEXT NOT NULL,
    reason TEXT NOT NULL,
    turn_seq INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS idx_marked_scope ON marked_memories(session, character, consumed);

CREATE TABLE IF NOT EXISTS state_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    health TEXT NOT NULL,
    realm TEXT NOT NULL,
    zone TEXT NOT NULL,
    scene TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    changed_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS idx_state_history_scope ON state_history(session, character);

CREATE TABLE IF NOT EXISTS character_states (
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    health TEXT NOT NULL DEFAULT 'Normal',
    realm TEXT NOT NULL DEFAULT '',
    zone TEXT NOT NULL DEFAULT '',
    scene TEXT NOT NULL DEFAULT '',
    detail TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (session, character)
) STRICT;

CREATE TABLE IF NOT EXISTS map_states (
    layer       INTEGER NOT NULL,
    id          TEXT PRIMARY KEY,
    parent_id   TEXT,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'active',
    source      TEXT NOT NULL DEFAULT 'tmpl',
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;

CREATE TABLE IF NOT EXISTS pending_map_changes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    layer       INTEGER NOT NULL,
    action      TEXT NOT NULL,
    parent_id   TEXT,
    name        TEXT NOT NULL,
    reason      TEXT,
    proposed_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
"#;

// ---------------------------------------------------------------------------
// Direction, at the storage layer
// ---------------------------------------------------------------------------

/// The core guarantee, proved against the file rather than the type system: A
/// and B each hold a row, the two rows are distinct, and reading one owner's
/// rows never returns the other's.
#[test]
fn both_directions_are_two_rows_and_load_is_owner_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);

    repo.save_relationship(&session(), &a(), &b(), "并肩同行")
        .unwrap();
    repo.save_relationship(&session(), &b(), &a(), "还欠他人情")
        .unwrap();

    let a_rows = repo.load_relationships(&session(), &a()).unwrap();
    let b_rows = repo.load_relationships(&session(), &b()).unwrap();

    assert_eq!(a_rows.len(), 1);
    assert_eq!(a_rows[0].summary, "并肩同行");
    assert_eq!(a_rows[0].owner_id, a());
    assert_eq!(a_rows[0].target_id, b());

    assert_eq!(b_rows.len(), 1);
    assert_eq!(b_rows[0].summary, "还欠他人情");
    assert_eq!(b_rows[0].owner_id, b());
    assert_eq!(b_rows[0].target_id, a());

    // Two rows on disk, not one mirrored.
    let conn = raw_conn(&path);
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM character_relationships", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 2, "A→B and B→A must be separate rows");
}

/// Re-reading a feeling replaces it. The primary key is what makes this true,
/// and a growing pile of near-duplicate rows is what it prevents.
#[test]
fn rereading_replaces_rather_than_accumulates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);

    repo.save_relationship(&session(), &a(), &b(), "并肩同行")
        .unwrap();
    repo.save_relationship(&session(), &a(), &b(), "过命交情")
        .unwrap();
    repo.save_relationship(&session(), &a(), &b(), "同生共死")
        .unwrap();

    let rows = repo.load_relationships(&session(), &a()).unwrap();
    assert_eq!(rows.len(), 1, "one row per (owner, target)");
    assert_eq!(rows[0].summary, "同生共死", "the latest reading wins");
}

/// One owner can hold several relationships — one per target — which is the
/// multi-level requirement. Restoring a second target must not disturb the
/// first.
#[test]
fn one_owner_holds_several_rows_for_different_targets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);
    let c = CharacterId::new("char_00000003");

    repo.save_relationship(&session(), &a(), &b(), "并肩同行")
        .unwrap();
    repo.save_relationship(&session(), &a(), &c, "尚有戒心")
        .unwrap();
    repo.save_relationship(&session(), &a(), &b(), "过命交情")
        .unwrap();

    let rows = repo.load_relationships(&session(), &a()).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .find(|r| r.target_id == b())
            .expect("b row")
            .summary,
        "过命交情"
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.target_id == c)
            .expect("c row")
            .summary,
        "尚有戒心"
    );
}

/// A self-directed relationship has no referent. The `CHECK` constraint makes
/// that true in the file itself, so it holds even for a writer this codebase
/// has never seen.
#[test]
fn a_self_directed_relationship_is_refused_by_the_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);

    // The repository refuses it.
    assert!(repo
        .save_relationship(&session(), &a(), &a(), "自怨自艾")
        .is_err());

    // And so does raw SQL, so the guarantee is not merely a convention in Rust.
    let conn = raw_conn(&path);
    let direct = conn.execute(
        "INSERT INTO character_relationships (session, owner, target, summary, updated_at)
         VALUES ('s1', 'char_00000001', 'char_00000001', 'x', '0')",
        [],
    );
    assert!(
        direct.is_err(),
        "the CHECK constraint must reject owner == target"
    );
    assert!(repo
        .load_relationships(&session(), &a())
        .unwrap()
        .is_empty());
}

/// Sessions are isolated: one story's relationships never surface in another's,
/// even for the same character ids.
#[test]
fn relationships_are_scoped_by_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);
    let other = SessionId::new("s2");

    repo.save_relationship(&session(), &a(), &b(), "并肩同行")
        .unwrap();
    repo.save_relationship(&other, &a(), &b(), "另一个故事")
        .unwrap();

    let here = repo.load_relationships(&session(), &a()).unwrap();
    let there = repo.load_relationships(&other, &a()).unwrap();
    assert_eq!(here[0].summary, "并肩同行");
    assert_eq!(there[0].summary, "另一个故事");
}

/// The whole point of the table: a restart must not erase a relationship.
#[test]
fn relationships_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    {
        let repo = open(&path);
        repo.save_relationship(&session(), &a(), &b(), "并肩同行")
            .unwrap();
        repo.save_relationship(&session(), &b(), &a(), "还欠他人情")
            .unwrap();
    }

    let reopened = open(&path);
    assert_eq!(
        reopened
            .load_relationships(&session(), &a())
            .unwrap()
            .first()
            .expect("a row survives")
            .summary,
        "并肩同行"
    );
    assert_eq!(
        reopened
            .load_relationships(&session(), &b())
            .unwrap()
            .first()
            .expect("a row survives")
            .summary,
        "还欠他人情"
    );
}

/// Clearing one owner's rows leaves the other's alone — a character leaving
/// does not erase how others felt about them.
#[test]
fn clearing_one_owner_leaves_the_other_direction_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);

    repo.save_relationship(&session(), &a(), &b(), "并肩同行")
        .unwrap();
    repo.save_relationship(&session(), &b(), &a(), "还欠他人情")
        .unwrap();

    repo.clear_relationships(&session(), &a()).unwrap();
    assert!(repo
        .load_relationships(&session(), &a())
        .unwrap()
        .is_empty());
    assert_eq!(
        repo.load_relationships(&session(), &b())
            .unwrap()
            .first()
            .expect("b keeps its own row")
            .summary,
        "还欠他人情"
    );
}

/// A character who has never recorded anything loads an empty list rather than
/// an error. The first turn of a story has no relationships, and that is a
/// normal state, not a missing row.
#[test]
fn an_owner_with_no_relationships_loads_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);
    assert!(repo
        .load_relationships(&session(), &a())
        .unwrap()
        .is_empty());
}
