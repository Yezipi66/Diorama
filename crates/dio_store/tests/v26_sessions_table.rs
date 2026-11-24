//! v26: the `sessions` table — world name + two wall-clock timestamps.
//!
//! # What is being tested
//!
//! v26 adds the `sessions` table and the writer/reader pair over it
//! (`ensure_session`, `session_rows`, and the wall-clock updates inside
//! `append_turn`). The questions storage can answer:
//!
//! - Does a fresh database carry the table with the right shape?
//! - Does a v25 database migrate forward, backfilling one row per existing
//!   session with a default name in creation order?
//! - Does the backfill leave the two wall-clock columns NULL (nothing was
//!   recorded before v26, so there is nothing honest to write)?
//! - Is the migration idempotent (a second open does not duplicate rows)?
//! - Does `ensure_session` create a row, and does a second call update the
//!   title without moving `created_at`?
//! - Does `append_turn` stamp `last_user_message_at` for a user turn and
//!   `last_reply_at` for a character reply, in the same transaction?
//! - Does a turn of any other kind (Narration) leave both columns alone?
//! - Are the timestamps millisecond epoch `i64`, not RFC3339 strings?
//!
//! # Why the NULL backfill is the test that matters
//!
//! The two columns name "the last time X happened". Before v26 nothing
//! recorded that fact, so the only honest value is NULL — a backfill that
//! wrote the migration instant into them would be claiming "the last reply
//! was at the moment the database was upgraded", which is a lie the frontend
//! would render as fact. The migration writes rows for the *name*; the
//! timestamps start empty and grow forward from real turns.

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("raw connection")
}

fn s1() -> SessionId {
    SessionId::new("story_00000001")
}

#[allow(dead_code)]
fn s2() -> SessionId {
    SessionId::new("story_00000002")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000001")
}

fn table_names(path: &Path) -> Vec<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .expect("prepare");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query");
    rows.map(|r| r.expect("row")).collect()
}

fn columns(path: &Path, table: &str) -> Vec<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .expect("prepare");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query");
    rows.map(|r| r.expect("row")).collect()
}

/// Append one turn and return its id.
fn say(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    speaker: &CharacterId,
    kind: SourceType,
    body: &str,
) -> String {
    let turn = NewTurn::new(session.clone(), speaker.clone(), kind, body).expect("a turn is valid");
    repo.append_turn(turn)
        .expect("appended")
        .as_str()
        .to_string()
}

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn the_schema_carries_the_sessions_table() {
    // A lower bound, for the reason the v13 guard is written that way: an
    // equality here would have to be *deleted* the day the schema moves on,
    // and deleting it loses the ordering claim it made.
    const _: () = assert!(SCHEMA_VERSION >= 26, "SCHEMA_VERSION must be at least 26");
}

#[test]
fn a_fresh_database_has_the_sessions_table_with_the_expected_shape() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let _repo = open(&path);

    assert!(
        table_names(&path).contains(&"sessions".to_string()),
        "the sessions table must exist"
    );
    let cols = columns(&path, "sessions");
    assert!(cols.contains(&"session".to_string()), "session column");
    assert!(cols.contains(&"title".to_string()), "title column");
    assert!(
        cols.contains(&"created_at".to_string()),
        "created_at column"
    );
    assert!(
        cols.contains(&"last_user_message_at".to_string()),
        "last_user_message_at column"
    );
    assert!(
        cols.contains(&"last_reply_at".to_string()),
        "last_reply_at column"
    );
    assert_eq!(cols.len(), 5, "exactly five columns, got {cols:?}");
}

#[test]
fn a_v25_database_backfills_one_row_per_session_with_default_names_in_creation_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    // Build a current (v26) database, then rewind to v25 and insert turns
    // for two sessions in a known order.
    {
        let repo = open(&path);
        drop(repo);
        let conn = raw(&path);
        // Remove the sessions table and rewind the version to 25.
        conn.execute_batch("DROP TABLE IF EXISTS sessions;")
            .unwrap();
        conn.pragma_update(None, "user_version", 25).unwrap();
        // Insert turns: s2 first (lower seq), then s1 — so s2 is created
        // first and must get 「世界1」, s1 gets 「世界2」.
        say_via_conn(
            &conn,
            "story_00000002",
            "user_00000001",
            "UserMessage",
            "二",
        );
        say_via_conn(
            &conn,
            "story_00000002",
            "char_00000001",
            "CharacterMessage",
            "答二",
        );
        say_via_conn(
            &conn,
            "story_00000001",
            "user_00000001",
            "UserMessage",
            "一",
        );
        say_via_conn(
            &conn,
            "story_00000001",
            "char_00000001",
            "CharacterMessage",
            "答一",
        );
    }

    // Opening runs the migration; the backfill must have run.
    let repo = open(&path);
    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 2, "one row per session");

    // s2 was created first (lower MIN(seq)) → 「世界1」; s1 second → 「世界2」.
    let s2_row = rows
        .iter()
        .find(|(sid, _, _, _, _)| sid.as_str() == "story_00000002")
        .expect("s2 row");
    assert_eq!(s2_row.1, "世界1", "first-created session gets 世界1");
    let s1_row = rows
        .iter()
        .find(|(sid, _, _, _, _)| sid.as_str() == "story_00000001")
        .expect("s1 row");
    assert_eq!(s1_row.1, "世界2", "second-created session gets 世界2");
}

#[test]
fn a_v25_database_migration_leaves_wall_clock_timestamps_null() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    {
        let repo = open(&path);
        drop(repo);
        let conn = raw(&path);
        conn.execute_batch("DROP TABLE IF EXISTS sessions;")
            .unwrap();
        conn.pragma_update(None, "user_version", 25).unwrap();
        say_via_conn(
            &conn,
            "story_00000001",
            "user_00000001",
            "UserMessage",
            "一",
        );
        say_via_conn(
            &conn,
            "story_00000001",
            "char_00000001",
            "CharacterMessage",
            "答一",
        );
    }

    let repo = open(&path);
    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 1);
    // The migration backfills the name but not the timestamps — nothing was
    // recorded before v26, so NULL is the only honest value.
    assert_eq!(rows[0].3, None, "last_user_message_at must be NULL");
    assert_eq!(rows[0].4, None, "last_reply_at must be NULL");
}

#[test]
fn opening_twice_does_not_duplicate_session_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    let mut repo = open(&path);
    say(&mut repo, &s1(), &user(), SourceType::UserMessage, "一");
    drop(repo);

    // Second open: the migration must not re-insert.
    let repo2 = open(&path);
    let rows = repo2.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 1, "the second open must not duplicate the row");
}

#[test]
fn a_v9_database_without_seq_column_migrates_without_crashing() {
    // v9's `turns` table has no `seq` column (that arrived in v5's current
    // schema). The backfill's ordering relies on MIN(seq), so on a database
    // that predates the column the migration must create the table but skip
    // the backfill rather than crash.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    {
        let conn = raw(&path);
        // Minimal v9-shaped database. v18_objects_present checks
        // character_states, so a bare turns table alone won't pass the guard.
        conn.execute_batch(
            "CREATE TABLE turns (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session TEXT NOT NULL,
                speaker TEXT NOT NULL,
                text TEXT NOT NULL,
                recorded_at TEXT NOT NULL DEFAULT (datetime('now'))
            ) STRICT;
            CREATE TABLE character_states (
                session TEXT NOT NULL,
                character TEXT NOT NULL,
                health TEXT NOT NULL DEFAULT 'Normal',
                realm TEXT NOT NULL DEFAULT '',
                zone TEXT NOT NULL DEFAULT '',
                scene TEXT NOT NULL DEFAULT '',
                detail TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (session, character)
            ) STRICT;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (session, speaker, text) VALUES ('s1', 'user_00000001', '一')",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 9).unwrap();
    }

    let repo = open(&path);
    // The sessions table exists but no rows were backfilled (no seq to order by).
    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(
        rows.len(),
        0,
        "pre-v5 database: no backfill without seq, but the table must exist"
    );
    let names = table_names(&path);
    assert!(names.contains(&"sessions".to_string()));
}

// ---------------------------------------------------------------------------
// Writer: ensure_session
// ---------------------------------------------------------------------------

#[test]
fn ensure_session_creates_a_row_with_the_given_title() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    repo.ensure_session(&s1(), "云隐剑冢")
        .expect("ensure_session");

    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "云隐剑冢");
    assert!(rows[0].2 > 0, "created_at must be a millisecond timestamp");
}

#[test]
fn ensure_session_updates_the_title_on_a_second_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    repo.ensure_session(&s1(), "原名").expect("first ensure");
    repo.ensure_session(&s1(), "新名").expect("second ensure");

    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 1, "still one row, not two");
    assert_eq!(rows[0].1, "新名", "the latest title wins");
}

#[test]
fn ensure_session_does_not_move_created_at_on_a_second_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    repo.ensure_session(&s1(), "原名").expect("first ensure");
    let first_created = repo.session_rows().expect("rows").first().expect("row").2;

    // Small delay so a real clock difference would be visible.
    std::thread::sleep(std::time::Duration::from_millis(5));

    repo.ensure_session(&s1(), "新名").expect("second ensure");
    let second_created = repo.session_rows().expect("rows").first().expect("row").2;

    assert_eq!(
        first_created, second_created,
        "created_at names the moment the session was first recorded; \
         a rename must not move it"
    );
}

// ---------------------------------------------------------------------------
// Writer: append_turn wall-clock timestamps
// ---------------------------------------------------------------------------

#[test]
fn a_user_turn_stamps_last_user_message_at() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);
    repo.ensure_session(&s1(), "世界1").expect("ensure");

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;

    say(&mut repo, &s1(), &user(), SourceType::UserMessage, "一");

    let rows = repo.session_rows().expect("session rows read");
    let ts = rows[0].3.expect("last_user_message_at must be set");
    assert!(
        ts >= before && ts < before + 60_000,
        "timestamp {ts} should be a millisecond epoch near now ({before})"
    );
}

#[test]
fn a_character_turn_stamps_last_reply_at() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);
    repo.ensure_session(&s1(), "世界1").expect("ensure");

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;

    say(
        &mut repo,
        &s1(),
        &character(),
        SourceType::CharacterMessage,
        "答一",
    );

    let rows = repo.session_rows().expect("session rows read");
    let ts = rows[0].4.expect("last_reply_at must be set");
    assert!(
        ts >= before && ts < before + 60_000,
        "timestamp {ts} should be a millisecond epoch near now ({before})"
    );
}

#[test]
fn a_narration_turn_leaves_both_timestamps_null() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);
    repo.ensure_session(&s1(), "世界1").expect("ensure");

    say(
        &mut repo,
        &s1(),
        &character(),
        SourceType::Narration,
        "（场景描述）",
    );

    let rows = repo.session_rows().expect("session rows read");
    assert_eq!(rows[0].3, None, "narration is not a user message");
    assert_eq!(rows[0].4, None, "narration is not a character reply");
}

#[test]
fn user_and_reply_timestamps_are_independent() {
    // A user turn must not touch last_reply_at, and a character turn must
    // not touch last_user_message_at. The two columns name two different
    // facts; writing one from the other's turn would make the frontend's
    // "last active" lie.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);
    repo.ensure_session(&s1(), "世界1").expect("ensure");

    say(&mut repo, &s1(), &user(), SourceType::UserMessage, "一");
    let rows = repo.session_rows().expect("session rows read");
    assert!(rows[0].3.is_some(), "user message stamps user column");
    assert_eq!(rows[0].4, None, "user message must not stamp reply column");

    say(
        &mut repo,
        &s1(),
        &character(),
        SourceType::CharacterMessage,
        "答一",
    );
    let rows = repo.session_rows().expect("session rows read");
    assert!(rows[0].3.is_some(), "user column still set");
    assert!(rows[0].4.is_some(), "character reply stamps reply column");
}

// ---------------------------------------------------------------------------
// Reader: session_rows
// ---------------------------------------------------------------------------

#[test]
fn session_rows_returns_empty_for_an_empty_database() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let rows = repo.session_rows().expect("session rows read");
    assert!(rows.is_empty(), "no sessions means no rows");
}

#[test]
fn session_rows_survives_a_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        repo.ensure_session(&s1(), "世界1").expect("ensure");
    }
    let repo2 = open(&path);
    let rows = repo2.session_rows().expect("session rows read");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "世界1");
}

// ---------------------------------------------------------------------------
// Helper
// ---------------------------------------------------------------------------

/// Insert a turn directly via raw SQL, bypassing the repo, so tests can
/// build databases that predate v26 without going through the migration.
fn say_via_conn(conn: &rusqlite::Connection, session: &str, speaker: &str, kind: &str, body: &str) {
    let seq: i64 = conn
        .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns", [], |r| {
            r.get(0)
        })
        .unwrap();
    conn.execute(
        "INSERT INTO turns (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls) \
         VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, '', '[]')",
        rusqlite::params![
            format!("turn_{:08}", seq),
            session,
            speaker,
            kind,
            body,
            seq,
        ],
    )
    .unwrap();
}
