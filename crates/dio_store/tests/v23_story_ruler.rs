//! v23: the story ruler — where the story stands, and what storage refuses to
//! make up.
//!
//! # What is being tested
//!
//! v23 adds three tables (`story_acts`, `world_clock`, `world_settlements`)
//! and one reader over them, plus a reader that counts rounds out of
//! `turns`. The questions storage can answer:
//!
//! - Does a v22 database migrate forward with all three tables present and
//!   nothing else disturbed?
//! - Does an empty session report round 1, with every stored field absent?
//! - Does the round count follow user turns, and ignore the replies a director
//!   drove from them?
//! - Does a superseded user turn — what `/edit` and `/retry` leave behind — stop
//!   counting as a round?
//! - Do one session's rows stay out of another's ruler?
//! - When nothing has been written, does the reader say so instead of
//!   inventing act 1?
//! - Does the one production writer — `record_settlement` — round-trip
//!   through the reader, and does its upsert key hold?
//!
//! # The last one is the one this file is really about
//!
//! A story ruler that defaults an unstory to "Act 1 · Round 1" is worse than no
//! ruler: the header would show a fact nothing recorded, and the reader of the
//! screen could not tell a story that *is* in its first act from one nobody has
//! structured. Every absence here is asserted to stay an absence.

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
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

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

/// Append one user turn and return its id.
fn user_says(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    body: &str,
) -> TurnId {
    repo.append_turn(
        NewTurn::new(session.clone(), user(), SourceType::UserMessage, body)
            .expect("a user turn is valid"),
    )
    .expect("appended")
}

/// Append one character reply — the kind a director drives out of a user turn.
fn su_wan_says(repo: &mut SqliteCharacterMemoryRepository, session: &SessionId, body: &str) {
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            su_wan(),
            SourceType::CharacterMessage,
            body,
        )
        .expect("a character turn is valid"),
    )
    .expect("appended");
}

/// Write a row straight into a v23 table.
///
/// The act and clock helpers write by hand because they have no production
/// writer at all. `write_settlement` is different: `record_settlement` is now
/// a real production method (it has its own tests further down), and this
/// helper exists only so the *reader* tests below can exercise a shape the
/// writer never produces — an out-of-order timestamp on an earlier round, a
/// turn id that does not exist. Writing them through `rusqlite` is also the
/// honest way to test a reader: it fixes the columns as declared, and a reader
/// that quietly depended on a writer's convenience would fail here instead of
/// in the field.
fn write_act(path: &Path, session: &SessionId, index: i64, title: &str, started_at: &str) {
    raw(path)
        .execute(
            "INSERT OR REPLACE INTO story_acts (session, act_index, title, started_at_turn) \
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![session.as_str(), index, title, started_at],
        )
        .expect("an act is written");
}

fn write_clock(path: &Path, session: &SessionId, in_story_time: &str, updated_at: &str) {
    raw(path)
        .execute(
            "INSERT OR REPLACE INTO world_clock (session, in_story_time, updated_at_turn) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![session.as_str(), in_story_time, updated_at],
        )
        .expect("a clock is written");
}

fn write_settlement(path: &Path, session: &SessionId, round_index: i64, turn_id: &str, at_ms: i64) {
    raw(path)
        .execute(
            "INSERT OR REPLACE INTO world_settlements (session, round_index, turn_id, at_ms) \
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![session.as_str(), round_index, turn_id, at_ms],
        )
        .expect("a settlement is written");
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

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn the_schema_carries_the_story_ruler_tables() {
    // A lower bound rather than a version number, for the reason the v13 guard
    // is written that way: an equality here is satisfied only by deleting the
    // assertion when the schema moves on, and deleting it loses the ordering
    // claim it was making.
    const _: () = assert!(
        SCHEMA_VERSION >= 23,
        "this slice added v23; anything above it also satisfies this"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    open(&db);

    let tables = table_names(&db);
    for name in ["story_acts", "world_clock", "world_settlements"] {
        assert!(
            tables.iter().any(|t| t == name),
            "{name} is created by v23; present: {tables:?}"
        );
    }
}

#[test]
fn a_v22_database_migrates_forward_and_gains_the_three_tables() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");

    {
        // A v22 database: a real transcript written by a build that had no
        // story ruler, then rewound by subtraction.
        let mut repo = open(&db);
        user_says(&mut repo, &s1(), "你还记得终南的雪吗？");
        su_wan_says(&mut repo, &s1(), "记得。那年的雪下到三更才停。");

        // v23's tables are dropped rather than the version number alone
        // changed: a database stamped 22 that still holds them would make the
        // cumulative migration a no-op and prove nothing.
        raw(&db)
            .execute_batch(
                "DROP TABLE story_acts; DROP TABLE world_clock; DROP TABLE world_settlements;",
            )
            .expect("a v22 database is prepared");
        raw(&db)
            .pragma_update(None, "user_version", 22)
            .expect("a v22 database is prepared");
    }

    let repo = open(&db); // opens, migrating 22 -> 23
    let version: i64 = raw(&db)
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(
        version, SCHEMA_VERSION,
        "the version is stamped after the tables"
    );

    let tables = table_names(&db);
    for name in ["story_acts", "world_clock", "world_settlements"] {
        assert!(
            tables.iter().any(|t| t == name),
            "the migration creates {name}; present: {tables:?}"
        );
    }

    // And the migration did not touch the transcript it found.
    assert_eq!(
        repo.current_round_index(&s1()).expect("readable"),
        2,
        "a v22 story is still on its second round after migrating"
    );
}

#[test]
fn the_story_ruler_tables_are_created_against_a_session_that_has_no_story() {
    // The tables exist before any writer does, and are empty. A store whose
    // ruler tables appeared only once a beat had been written would make "no
    // act recorded" indistinguishable from "no such store", and a reader
    // would have to guess between them.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    open(&db);

    for (table, column) in [
        ("story_acts", "act_index"),
        ("world_clock", "in_story_time"),
        ("world_settlements", "round_index"),
    ] {
        let n: i64 = raw(&db)
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE {column} IS NOT NULL"),
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| panic!("{table} is readable: {e}"));
        assert_eq!(n, 0, "{table} starts empty");
    }
}

// ---------------------------------------------------------------------------
// The empty story
// ---------------------------------------------------------------------------

#[test]
fn an_empty_session_is_round_one_with_nothing_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("story.db"));
    let session = s1();

    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        1,
        "a session nobody has typed in is at the start of round 1, not past the end of round 0"
    );

    let ruler = repo.story_ruler(&session);
    assert_eq!(ruler.act, None, "no act has been written");
    assert_eq!(
        ruler.in_story_time, None,
        "no clock has been written, so there is no time to report"
    );
    assert_eq!(
        ruler.last_settlement, None,
        "no settlement has been recorded"
    );
}

#[test]
fn a_session_the_ruler_knows_nothing_about_invents_nothing() {
    // The failure this guards is the tempting one: defaulting to
    // `Some(StoryAct { index: 1, title: String::new() })` would make the header
    // read `ACT 1` on every story nobody has structured, and a user could not
    // tell that from a story genuinely in its first act.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));

    // A session with plenty of transcript and still no story structure: the
    // round is computable, the rest is not, and the two do not leak into
    // each other.
    user_says(&mut repo, &s1(), "起");
    su_wan_says(&mut repo, &s1(), "好。");

    let ruler = repo.story_ruler(&s1());
    assert_eq!(ruler.act, None, "a long story is still unact-ed");
    assert_eq!(ruler.in_story_time, None);
    assert_eq!(ruler.last_settlement, None);
    assert_eq!(
        repo.current_round_index(&s1()).expect("readable"),
        2,
        "the round is counted from the transcript regardless"
    );
}

// ---------------------------------------------------------------------------
// Round counting
// ---------------------------------------------------------------------------

#[test]
fn one_user_turn_is_round_two_after_one_reply() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = s1();

    user_says(&mut repo, &session, "你是谁？");
    su_wan_says(&mut repo, &session, "一个等你问完的人。");

    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        2,
        "one completed round, and the story is now in the second"
    );
}

#[test]
fn a_director_driven_chain_of_replies_is_still_one_round() {
    // This is the definition the frontend groups by: a round is one user input
    // plus the whole string of replies the director drove out of it. A count
    // that rose with every reply would call this conversation "round 5" after
    // one question, and the ruler's whole purpose is that a reader can trust
    // the number.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = s1();

    user_says(&mut repo, &session, "山门外是什么？");
    for line in ["渡口。", "旧船坞还停着船。", "天要黑了。", "该走了。"] {
        su_wan_says(&mut repo, &session, line);
    }

    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        2,
        "four replies and one question is one completed round"
    );
}

#[test]
fn each_user_turn_advances_the_round_by_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = s1();

    for (i, line) in ["第一句", "第二句", "第三句"].iter().enumerate() {
        user_says(&mut repo, &session, line);
        su_wan_says(&mut repo, &session, "回一句");
        assert_eq!(
            repo.current_round_index(&session).expect("readable"),
            i as u32 + 2,
            "after user message {} the story is in round {}",
            i + 1,
            i + 2
        );
    }
}

#[test]
fn a_superseded_user_turn_is_not_a_round() {
    // `/edit` appends a replacement and marks the original superseded; `/retry`
    // marks a row without appending. Neither leaves the story one round longer
    // than it was — a user who reworded a question three times has still asked
    // it once.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = s1();

    let original = user_says(&mut repo, &session, "你还记得吗");
    su_wan_says(&mut repo, &session, "记得。");

    let replacement = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                user(),
                SourceType::UserMessage,
                "你还记得终南的雪吗",
            )
            .expect("a user turn is valid"),
        )
        .expect("appended");
    repo.supersede_turn(&original, &replacement)
        .expect("the original is marked superseded");

    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        2,
        "an edit rewrites a round, it does not add one"
    );
}

#[test]
fn a_deleted_user_turn_stops_counting() {
    // `delete_turn` marks the row superseded with the literal marker
    // `deleted`, which is the same `superseded_by != ''` case as an edit. A
    // story where the user took a line back is not one round longer for it.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = s1();

    let retracted = user_says(&mut repo, &session, "我不问了。");
    su_wan_says(&mut repo, &session, "……");
    user_says(&mut repo, &session, "我还是问一句。");
    su_wan_says(&mut repo, &session, "你问。");

    // The marker `dio_app::chat::delete_turn` writes. Spelled out here rather
    // than calling it: `dio_app` depends on `dio_store`, so naming it from a
    // `dio_store` test would turn the dependency inside out. The literal is the
    // contract — anything non-empty means superseded, and this one also means
    // the transcript window skips the row.
    repo.supersede_turn(&retracted, &TurnId::new("deleted"))
        .expect("marked");

    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        2,
        "two user turns, one of them taken back, is one round"
    );
}

#[test]
fn one_session_rounds_do_not_move_with_another_sessions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));

    user_says(&mut repo, &s1(), "甲");
    user_says(&mut repo, &s1(), "乙");
    user_says(&mut repo, &s2(), "丙");

    assert_eq!(
        repo.current_round_index(&s1()).expect("readable"),
        3,
        "s1 has two completed rounds"
    );
    assert_eq!(
        repo.current_round_index(&s2()).expect("readable"),
        2,
        "s2 has one, and s1's turns are not in it"
    );
}

#[test]
fn a_session_with_no_turns_at_all_is_still_round_one() {
    // Not a session that has never been read — a session id nothing was ever
    // written under. The reader has to answer for it rather than erroring,
    // because the header renders before the first message of a new story.
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("story.db"));

    assert_eq!(
        repo.current_round_index(&SessionId::new("never-used"))
            .expect("readable"),
        1
    );
}

// ---------------------------------------------------------------------------
// The stored half
// ---------------------------------------------------------------------------

#[test]
fn a_written_act_clock_and_settlement_come_back_as_written() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    write_act(&db, &session, 2, "雪落山门", "T-00000003");
    write_clock(&db, &session, "景和三年 · 冬 · 十七日酉时", "T-00000009");
    write_settlement(&db, &session, 12, "T-00000020", 1_726_000_000_000);

    let ruler = repo.story_ruler(&session);
    assert_eq!(
        ruler.act.clone().map(|a| (a.index, a.title)),
        Some((2, "雪落山门".to_string())),
        "an act is reported as written"
    );
    assert_eq!(
        ruler.in_story_time.as_deref(),
        Some("景和三年 · 冬 · 十七日酉时"),
        "the clock's own reading is passed through, not reformatted"
    );
    let settlement = ruler.last_settlement.expect("a settlement was written");
    assert_eq!(settlement.round_index, 12);
    assert_eq!(settlement.turn_id, "T-00000020");
    assert_eq!(settlement.at_ms, 1_726_000_000_000);
}

#[test]
fn the_furthest_act_is_the_storys_act_not_the_last_one_written() {
    // Acts get written when a story is renumbered or back-filled, so insertion
    // order is not story order. A reader that took the newest row would put the
    // story back in act 1 after act 4 was recorded.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    write_act(&db, &session, 4, "渡口之约", "T-00000100");
    write_act(&db, &session, 1, "初见", "T-00000001");
    write_act(&db, &session, 3, "旧船坞", "T-00000060");

    let ruler = repo.story_ruler(&session);
    assert_eq!(
        ruler.act.map(|a| a.index),
        Some(4),
        "the story is as far as its highest act, whatever order they arrived in"
    );
}

#[test]
fn an_unnamed_act_reports_an_empty_title_not_a_placeholder() {
    // `ACT 3` and `ACT 3 ""` are different renderings, and only the first is
    // true. The empty string is how the column stores "nobody named this", and
    // it survives the read rather than being filled in with something a
    // renderer would then have to detect and undo.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    write_act(&db, &s1(), 3, "", "");

    let ruler = repo.story_ruler(&s1());
    assert_eq!(ruler.act.as_ref().map(|a| a.index), Some(3));
    assert_eq!(
        ruler.act.as_ref().map(|a| a.title.clone()),
        Some(String::new()),
        "an unnamed act keeps its empty title"
    );
}

#[test]
fn a_clock_that_says_nothing_reads_as_no_clock() {
    // `''` in `in_story_time` is "a writer claimed the clock without saying
    // what it reads". The header has nothing to draw either way, so it gets
    // `None` — but the empty string is not quietly promoted to a placeholder
    // like "unknown", which would be a timestamp nobody set.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    write_clock(&db, &s1(), "", "T-00000004");

    assert_eq!(
        repo.story_ruler(&s1()).in_story_time,
        None,
        "a blank clock is reported as no clock, not as a blank one"
    );
}

#[test]
fn the_latest_settlement_is_the_one_from_the_highest_round() {
    // Ordered by round, not by timestamp. The two disagree when a settlement
    // is written late — a back-fill, an import — and the round is what the
    // ruler measures, so a later timestamp on an earlier round must not win.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    write_settlement(&db, &session, 30, "T-00000090", 1_726_000_000_000);
    write_settlement(&db, &session, 22, "T-00000070", 1_726_999_999_999);

    let settlement = repo
        .story_ruler(&session)
        .last_settlement
        .expect("readable");
    assert_eq!(
        settlement.round_index, 30,
        "the highest round is the latest settlement, whatever its clock says"
    );
    assert_eq!(settlement.turn_id, "T-00000090");
}

#[test]
fn one_sessions_story_structure_stays_out_of_anothers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    write_act(&db, &s1(), 4, "渡口之约", "T-00000100");
    write_clock(&db, &s1(), "景和三年 · 冬", "T-00000101");
    write_settlement(&db, &s1(), 30, "T-00000090", 1_726_000_000_000);

    let other = repo.story_ruler(&s2());
    assert_eq!(other.act, None, "another session has no act");
    assert_eq!(other.in_story_time, None, "and no clock");
    assert_eq!(other.last_settlement, None, "and no settlement");
}

#[test]
fn the_ruler_survives_a_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let session = s1();

    {
        let mut repo = open(&db);
        user_says(&mut repo, &session, "第一句");
        write_act(&db, &session, 2, "雪落山门", "T-00000003");
        write_clock(&db, &session, "景和三年 · 冬", "T-00000009");
        write_settlement(&db, &session, 12, "T-00000020", 1_726_000_000_000);
    }

    let repo = open(&db);
    let ruler = repo.story_ruler(&session);
    assert_eq!(ruler.act.map(|a| a.index), Some(2));
    assert_eq!(ruler.in_story_time.as_deref(), Some("景和三年 · 冬"));
    assert_eq!(
        ruler.last_settlement.map(|s| s.round_index),
        Some(12),
        "a settlement is not in the process's memory"
    );
    assert_eq!(
        repo.current_round_index(&session).expect("readable"),
        2,
        "the round survives too"
    );
}

// ---------------------------------------------------------------------------
// The writer
// ---------------------------------------------------------------------------

#[test]
fn a_recorded_settlement_comes_back_exactly_as_recorded() {
    // The writer and the reader are two halves of one contract, and this is
    // the test that they meet. Before this pair existed, the only thing that
    // put a row in `world_settlements` was a test writing SQL by hand — so
    // the column list, the types, and the primary key were exercised against
    // a shape nothing in production ever produced.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    repo.record_settlement(&session, 12, "T-00000020", 1_726_000_000_000)
        .expect("the settlement is recorded");

    let settlement = repo
        .story_ruler(&session)
        .last_settlement
        .expect("readable");
    assert_eq!(settlement.round_index, 12, "the round is what was written");
    assert_eq!(
        settlement.turn_id, "T-00000020",
        "the anchor is what was written"
    );
    assert_eq!(
        settlement.at_ms, 1_726_000_000_000,
        "the timestamp is what was written, not rounded or reformatted"
    );
}

#[test]
fn a_recorded_settlement_survives_a_reopen() {
    // The writer goes through the same pooled connection the readers use, so
    // this is a transaction-boundary assertion more than a persistence one:
    // a write that was left in an uncommitted statement would read back
    // correctly inside the process that made it, and vanish outside it.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let session = s1();

    // The handle is dropped before the reopen, so the write is proven to be on
    // disk rather than sitting in a pooled connection's open transaction.
    {
        let repo = open(&db);
        repo.record_settlement(&session, 7, "T-00000011", 1_726_000_000_000)
            .expect("the settlement is recorded");
    }

    let reopened = open(&db);
    assert_eq!(
        reopened.story_ruler(&session).last_settlement,
        Some(dio_store::sqlite::SettlementPoint {
            round_index: 7,
            turn_id: "T-00000011".to_owned(),
            at_ms: 1_726_000_000_000,
        }),
        "the settlement did not leave the process that recorded it"
    );
}

#[test]
fn recording_the_same_round_twice_refreshes_the_row_instead_of_shadowing_it() {
    // A settlement is a fact about a *round*, so its key is
    // `(session, round_index)` and not the turn that carried it. A replay —
    // a re-run round, a manual re-evaluation, a queue job delivered twice —
    // arrives with the same round and a fresh anchor, and it has to refresh
    // the row rather than sit beside it. If it did not, `last_settlement`
    // would still resolve correctly while `COUNT(*)` drifted, and a later
    // reader that counted rows would report a story that settled twice.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    repo.record_settlement(&session, 3, "T-FIRST", 1_000)
        .expect("the first write lands");
    repo.record_settlement(&session, 3, "T-SECOND", 2_000)
        .expect("the second write lands too");

    let settlement = repo
        .story_ruler(&session)
        .last_settlement
        .expect("readable");
    assert_eq!(
        settlement.turn_id, "T-SECOND",
        "the second write is the one that stands, not the first"
    );
    assert_eq!(settlement.at_ms, 2_000, "and its timestamp with it");

    // Two writes, one row. The count is the assertion that catches a key
    // that forgot `round_index`: the row count climbs while every reader
    // keeps answering correctly.
    let rows: i64 = raw(&db)
        .query_row(
            "SELECT COUNT(*) FROM world_settlements WHERE session = ?1 AND round_index = 3",
            rusqlite::params![session.as_str()],
            |r| r.get(0),
        )
        .expect("counted");
    assert_eq!(rows, 1, "the same round is one settlement, not two: {rows}");
}

#[test]
fn a_later_round_is_the_latest_settlement_and_earlier_rounds_stay() {
    // The upsert documents what it does and does not own: it replaces a
    // round's row, it does not delete the rounds before it. A story that
    // settled at round 3 and then at round 9 reports round 9 — and still
    // holds round 3, because "the last settlement" is a question about the
    // newest one, not a claim that the earlier one was undone.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let session = s1();

    repo.record_settlement(&session, 3, "T-3", 1_000)
        .expect("round 3");
    repo.record_settlement(&session, 9, "T-9", 2_000)
        .expect("round 9");

    let settlement = repo
        .story_ruler(&session)
        .last_settlement
        .expect("readable");
    assert_eq!(settlement.round_index, 9, "the newest round is the latest");

    let rows: i64 = raw(&db)
        .query_row(
            "SELECT COUNT(*) FROM world_settlements WHERE session = ?1",
            rusqlite::params![session.as_str()],
            |r| r.get(0),
        )
        .expect("counted");
    assert_eq!(rows, 2, "both rounds are still on file: {rows}");
}

#[test]
fn one_sessions_recorded_settlement_stays_out_of_anothers() {
    // The primary key starts with `session`, and this is the assertion that
    // a writer scoped its parameters rather than relying on the key to save
    // it: a missing `session` filter would write one session's settlement
    // and let the other session's ruler answer about it.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    repo.record_settlement(&s1(), 12, "T-00000020", 1_726_000_000_000)
        .expect("the settlement is recorded");

    assert_eq!(repo.story_ruler(&s2()).last_settlement, None);
}
