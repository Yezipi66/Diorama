//! v24: the witness-visibility matrix — the record of a judgement that used
//! to leave no trace.
//!
//! # What is being tested
//!
//! v24 adds one table (`turn_visibility`) and two methods over it
//! (`record_visibility`, `visibility_map`). The questions storage can answer:
//!
//! - Does a v23 database migrate forward with the table present and nothing
//!   else disturbed?
//! - Does a recorded verdict come back as written, for the turns asked about?
//! - Does writing the same `(turn, observer)` twice leave one row rather than
//!   two, with the second verdict in it?
//! - Does a batch read return the turns that exist and stay silent about the
//!   ones that don't?
//! - Do one session's verdicts stay out of another's?
//!
//! # Why the duplicate write is the test that matters
//!
//! The verdict is re-derived on every render, and positions move. If a second
//! write appended instead of replacing, an ordinary conversation would
//! accumulate a pile of rows for one cell and a reader would have to guess
//! which is current — the exact guessing an audit surface exists to avoid.
//! Primary key plus upsert is the whole of that answer, so it is asserted
//! against the raw row count, not against a reader that might hide it.

use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("raw connection")
}

fn s1() -> SessionId {
    SessionId::new("s1")
}

fn s2() -> SessionId {
    SessionId::new("s2")
}

fn char_a() -> CharacterId {
    CharacterId::new("char_00000001")
}

fn char_b() -> CharacterId {
    CharacterId::new("char_00000002")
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

/// The verdicts this schema names, as a writer can actually emit them.
///
/// `dropped` and `unknown` are the two ways a line stays out of one character's
/// prompt: the two positions are known and apart, or one of them is not known
/// at all. There is no `filtered` any more — the cross-scene line is not
/// trimmed on the way in, it is not given, and a verdict that said otherwise
/// described work that no longer happened.
const VERDICTS: [&str; 4] = ["full", "dropped", "unknown", "own"];

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn the_schema_carries_the_visibility_table() {
    // A lower bound, for the reason the v13 guard is written that way: an
    // equality here would have to be *deleted* the day the schema moves on,
    // and deleting it loses the ordering claim it made.
    const _: () = assert!(
        SCHEMA_VERSION >= 24,
        "this slice added v24; anything above it also satisfies this"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    open(&db);

    let tables = table_names(&db);
    assert!(
        tables.iter().any(|t| t == "turn_visibility"),
        "turn_visibility is created by v24; present: {tables:?}"
    );
}

#[test]
fn a_v23_database_migrates_forward_and_gains_the_visibility_table() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");

    {
        // A v23 database: a real transcript written by a build that had no
        // visibility matrix, then rewound by dropping the table AND the
        // version. Dropping the table alone would make the cumulative
        // migration a no-op and prove nothing.
        let mut repo = open(&db);
        repo.append_turn(
            dio_core::transcript::NewTurn::new(
                s1(),
                char_a(),
                dio_core::memory::SourceType::CharacterMessage,
                "雪落下来了。",
            )
            .expect("a character turn is valid"),
        )
        .expect("appended");

        raw(&db)
            .execute_batch("DROP TABLE turn_visibility;")
            .expect("a v23 database is prepared");
        raw(&db)
            .pragma_update(None, "user_version", 23)
            .expect("a v23 database is prepared");
    }

    let _repo = open(&db); // opens, migrating 23 -> 24
    let version: i64 = raw(&db)
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(
        version, SCHEMA_VERSION,
        "the version is stamped after the table"
    );

    let tables = table_names(&db);
    assert!(
        tables.iter().any(|t| t == "turn_visibility"),
        "the migration creates turn_visibility; present: {tables:?}"
    );
}

#[test]
fn the_visibility_table_starts_empty_and_stays_silent() {
    // The table exists before any writer does. A store whose visibility table
    // appeared only once a verdict had been written would make "never judged"
    // indistinguishable from "no such store".
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let repo = open(&db);

    let n: i64 = raw(&db)
        .query_row("SELECT COUNT(*) FROM turn_visibility", [], |r| r.get(0))
        .expect("readable");
    assert_eq!(n, 0, "the table starts empty");

    assert!(
        repo.visibility_map(&s1(), &["turn_00000001".to_string()])
            .expect("readable")
            .is_empty(),
        "an unjudged turn reports nothing, not an error"
    );
}

#[test]
fn the_columns_are_exactly_the_four_the_contract_names() {
    // The contract fixes the shape; a column added later without a reader is
    // speculation, and a column *missing* is what this catches. Checked
    // against `pragma_table_info` rather than a writer's convenience, so the
    // declaration is what is asserted.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    open(&db);

    let mut columns: Vec<String> = raw(&db)
        .prepare("SELECT name FROM pragma_table_info('turn_visibility')")
        .expect("prepare")
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query")
        .map(|r| r.expect("row"))
        .collect();
    columns.sort();

    assert_eq!(
        columns,
        vec!["observer_character", "session", "turn_id", "verdict"],
        "the table holds exactly the four columns the contract names"
    );
}

// ---------------------------------------------------------------------------
// The round trip
// ---------------------------------------------------------------------------

#[test]
fn a_recorded_verdict_comes_back_as_written() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));
    let session = s1();

    repo.record_visibility(&session, "turn_00000001", &char_a(), "dropped")
        .expect("recorded");
    repo.record_visibility(&session, "turn_00000001", &char_b(), "full")
        .expect("recorded");

    let mut map = repo
        .visibility_map(&session, &["turn_00000001".to_string()])
        .expect("readable");
    // Ordered by observer, so the pair is a stable key.
    map.sort();
    assert_eq!(
        map,
        vec![
            (
                "turn_00000001".to_string(),
                char_a().as_str().to_string(),
                "dropped".to_string()
            ),
            (
                "turn_00000001".to_string(),
                char_b().as_str().to_string(),
                "full".to_string()
            ),
        ],
        "both observers' verdicts come back for the one turn"
    );
}

#[test]
fn every_verdict_the_schema_names_round_trips() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));
    let session = s1();
    let observers = [
        char_a(),
        char_b(),
        CharacterId::new("char_00000003"),
        CharacterId::new("char_00000004"),
    ];

    for (observer, verdict) in observers.iter().zip(VERDICTS) {
        repo.record_visibility(&session, "turn_00000002", observer, verdict)
            .expect("recorded");
    }

    let map = repo
        .visibility_map(&session, &["turn_00000002".to_string()])
        .expect("readable");
    let verdicts: Vec<&str> = map.iter().map(|(_, _, v)| v.as_str()).collect();
    assert_eq!(
        verdicts,
        VERDICTS.to_vec(),
        "every verdict the schema names survives the round trip"
    );
}

#[test]
fn a_batch_read_returns_the_turns_that_exist_and_stays_silent_about_the_rest() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));
    let session = s1();

    repo.record_visibility(&session, "turn_00000001", &char_a(), "full")
        .expect("recorded");
    repo.record_visibility(&session, "turn_00000003", &char_b(), "dropped")
        .expect("recorded");

    let map = repo
        .visibility_map(
            &session,
            &[
                "turn_00000001".to_string(),
                "turn_00000002".to_string(),
                "turn_00000003".to_string(),
                "turn_00000009".to_string(),
            ],
        )
        .expect("readable");

    let turn_ids: Vec<&str> = map.iter().map(|(t, _, _)| t.as_str()).collect();
    assert_eq!(
        turn_ids,
        vec!["turn_00000001", "turn_00000003"],
        "the two judged turns come back; the two nobody judged are absent"
    );
}

#[test]
fn an_empty_batch_is_empty_not_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));

    assert!(
        repo.visibility_map(&s1(), &[])
            .expect("readable")
            .is_empty(),
        "asking about nothing is answered with nothing"
    );
}

// ---------------------------------------------------------------------------
// The upsert
// ---------------------------------------------------------------------------

#[test]
fn writing_the_same_pair_twice_leaves_one_row() {
    // The whole reason the table is an upsert and not a log: a verdict is
    // re-derived on every render, and a second write that appended would leave
    // a reader guessing which row is current.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let repo = open(&db);
    let session = s1();

    repo.record_visibility(&session, "turn_00000001", &char_a(), "dropped")
        .expect("recorded");
    repo.record_visibility(&session, "turn_00000001", &char_a(), "full")
        .expect("recorded again");

    // Asserted against the raw row, not against the reader: a reader that
    // happened to dedupe would hide a duplicate this check exists to catch.
    let n: i64 = raw(&db)
        .query_row(
            "SELECT COUNT(*) FROM turn_visibility
             WHERE session = ?1 AND turn_id = ?2 AND observer_character = ?3",
            rusqlite::params![session.as_str(), "turn_00000001", char_a().as_str()],
            |r| r.get(0),
        )
        .expect("readable");
    assert_eq!(
        n, 1,
        "one cell, one row — the second write replaced the first"
    );

    let map = repo
        .visibility_map(&session, &["turn_00000001".to_string()])
        .expect("readable");
    assert_eq!(
        map.len(),
        1,
        "the reader sees one row, not two with conflicting verdicts"
    );
    assert_eq!(
        map[0].2, "full",
        "the latest verdict is the one that survives, not the first"
    );
}

#[test]
fn a_second_write_to_a_different_observer_is_a_second_row() {
    // The flip side of the upsert: the key is the *pair*, so two observers of
    // one turn are two cells. Collapsing them would mean one character seeing
    // another's verdict, which is exactly the omniscience the matrix exists
    // to remove.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let repo = open(&db);
    let session = s1();

    repo.record_visibility(&session, "turn_00000001", &char_a(), "full")
        .expect("recorded");
    repo.record_visibility(&session, "turn_00000001", &char_b(), "dropped")
        .expect("recorded");

    let n: i64 = raw(&db)
        .query_row(
            "SELECT COUNT(*) FROM turn_visibility WHERE session = ?1 AND turn_id = ?2",
            rusqlite::params![session.as_str(), "turn_00000001"],
            |r| r.get(0),
        )
        .expect("readable");
    assert_eq!(n, 2, "two observers of one turn are two rows");
}

#[test]
fn writing_the_same_turn_to_two_sessions_keeps_them_apart() {
    // The same turn id in two sessions is two different renders: a session is
    // a world, and the same line replayed in another is not the same event.
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));

    repo.record_visibility(&s1(), "turn_00000001", &char_a(), "full")
        .expect("recorded");
    repo.record_visibility(&s2(), "turn_00000001", &char_a(), "dropped")
        .expect("recorded");

    assert_eq!(
        repo.visibility_map(&s1(), &["turn_00000001".to_string()])
            .expect("readable"),
        vec![(
            "turn_00000001".to_string(),
            char_a().as_str().to_string(),
            "full".to_string()
        )],
        "s1 sees its own verdict"
    );
    assert_eq!(
        repo.visibility_map(&s2(), &["turn_00000001".to_string()])
            .expect("readable"),
        vec![(
            "turn_00000001".to_string(),
            char_a().as_str().to_string(),
            "dropped".to_string()
        )],
        "and s2 sees its own, not s1's"
    );
}

#[test]
fn the_visibility_matrix_survives_a_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let session = s1();

    {
        let repo = open(&db);
        repo.record_visibility(&session, "turn_00000001", &char_a(), "dropped")
            .expect("recorded");
        repo.record_visibility(&session, "turn_00000002", &char_b(), "own")
            .expect("recorded");
    }

    // A fresh handle, which for this store means a fresh pool over the same
    // file. A verdict that lived only in the process's memory would vanish
    // here, and the frontend would show an unhighlighted window on every
    // restart.
    let repo = open(&db);
    let map = repo
        .visibility_map(
            &session,
            &["turn_00000001".to_string(), "turn_00000002".to_string()],
        )
        .expect("readable");
    let verdicts: Vec<&str> = map.iter().map(|(_, _, v)| v.as_str()).collect();
    assert_eq!(verdicts, vec!["dropped", "own"], "the matrix is durable");
}

// ---------------------------------------------------------------------------
// The batch writer (v24's second half)
// ---------------------------------------------------------------------------

#[test]
fn a_batch_write_rows_each_of_its_verdicts() {
    // The chat loop produces its verdicts in one sweep of the window and
    // writes them in one call. What is being asserted is that the sweep does
    // not lose its tail — the obvious bug in a loop that forgets to commit
    // one of its statements, or that stops a row short.
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("vis.db"));
    let session = s1();

    let verdicts = vec![
        (
            "turn_00000001".to_string(),
            char_a().as_str().to_string(),
            "dropped",
        ),
        (
            "turn_00000001".to_string(),
            char_b().as_str().to_string(),
            "full",
        ),
        (
            "turn_00000002".to_string(),
            char_a().as_str().to_string(),
            "own",
        ),
    ];
    repo.record_visibility_batch(&session, &verdicts)
        .expect("batch recorded");

    let mut map = repo
        .visibility_map(
            &session,
            &["turn_00000001".to_string(), "turn_00000002".to_string()],
        )
        .expect("readable");
    map.sort();
    assert_eq!(
        map,
        vec![
            (
                "turn_00000001".to_string(),
                char_a().as_str().to_string(),
                "dropped".to_string()
            ),
            (
                "turn_00000001".to_string(),
                char_b().as_str().to_string(),
                "full".to_string()
            ),
            (
                "turn_00000002".to_string(),
                char_a().as_str().to_string(),
                "own".to_string()
            ),
        ],
        "every row of the batch landed, each with its own verdict"
    );
}

#[test]
fn an_empty_batch_writes_nothing_and_says_nothing() {
    // The chat loop calls this on every reply, including the first, when
    // nothing has been judged yet. An `Ok` for empty input is what lets the
    // caller skip its own emptiness check.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let repo = open(&db);
    let session = s1();

    repo.record_visibility_batch(&session, &[])
        .expect("an empty batch is a no-op, not an error");

    let n: i64 = raw(&db)
        .query_row("SELECT COUNT(*) FROM turn_visibility", [], |r| r.get(0))
        .expect("readable");
    assert_eq!(n, 0, "an empty batch created nothing");
}

#[test]
fn a_batch_write_upserts_exactly_as_the_single_write_does() {
    // The batch is the hot path and the single write is not, so the two have
    // to agree: a row written by one and then by the other must be one row
    // with the latest verdict, or re-rendering a turn would accumulate cells.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("vis.db");
    let repo = open(&db);
    let session = s1();

    repo.record_visibility(&session, "turn_00000001", &char_a(), "dropped")
        .expect("single write");
    repo.record_visibility_batch(
        &session,
        &[(
            "turn_00000001".to_string(),
            char_a().as_str().to_string(),
            "full",
        )],
    )
    .expect("batch write over the same cell");

    let n: i64 = raw(&db)
        .query_row(
            "SELECT COUNT(*) FROM turn_visibility
             WHERE session = ?1 AND turn_id = ?2 AND observer_character = ?3",
            rusqlite::params![session.as_str(), "turn_00000001", char_a().as_str()],
            |r| r.get(0),
        )
        .expect("readable");
    assert_eq!(n, 1, "the batch replaced the single write's row");

    let map = repo
        .visibility_map(&session, &["turn_00000001".to_string()])
        .expect("readable");
    assert_eq!(map[0].2, "full", "the batch's verdict is the surviving one");
}
