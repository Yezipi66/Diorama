//! Debt-2 phase 1: the cold-start lifecycle survives a restart.
//!
//! # Scope
//!
//! The kernel's rules — who counts, when the threshold flips — are
//! `dio_core`'s tests. This file asks the only question storage can answer: does
//! the fact come back?
//!
//! - Does a row written at the end of a round read back after a restart?
//! - Does writing one character's counter touch another's? `character_states`
//!   is keyed `(session, character)`, and a lifecycle leak between two
//!   characters would retire one of them on the other's schedule.
//! - Does a v12 database migrate forward with the two new columns landing on
//!   their declared defaults?
//!
//! That last one is the one a user would meet first. A story already in progress
//! has rows in `character_states` and no cold-start columns. The migration must
//! add the columns without inventing a value for them: the honest state of a row
//! written before this feature existed is "no lifecycle recorded", which is what
//! the column default says. Backfilling `cold_start_rounds` from the turns table
//! would be a guess about how many of those rounds *this character* spoke, and
//! `cold_start_active` set from the card would be a second source of truth about
//! a runtime that the kernel owns.

use dio_core::session::{CharacterId, SessionId};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn raw(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("raw connection")
}

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn healer() -> CharacterId {
    CharacterId::new(HEALER)
}

fn s1() -> SessionId {
    SessionId::new("s1")
}

fn column_names(path: &std::path::Path) -> Vec<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('character_states')")
        .expect("prepare");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query");
    rows.map(|r| r.expect("row")).collect()
}

fn raw_runtime(path: &std::path::Path, session: &SessionId, character: &CharacterId) -> (i64, i64) {
    raw(path)
        .query_row(
            "SELECT cold_start_rounds, cold_start_active FROM character_states \
             WHERE session = ?1 AND character = ?2",
            rusqlite::params![session.as_str(), character.as_str()],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .expect("the row is on disk")
}

/// Rebuild `character_states` without v13's two columns, leaving the row data.
///
/// The only honest way to have a pre-v13 database in a test: the store migrates
/// on the way in, so there is no longer any way to *produce* one through the
/// public API. And the rewrite must be complete — a fixture that dropped the
/// later tables and re-stamped `user_version` while leaving the columns in place
/// would make the stage it claims to test impossible to run.
fn rewind_character_states_to_pre_v12(conn: &rusqlite::Connection) {
    conn.execute_batch(
        "CREATE TABLE v12_states (\
            session TEXT NOT NULL, character TEXT NOT NULL,\
            health TEXT NOT NULL DEFAULT 'Normal',\
            realm TEXT NOT NULL DEFAULT '', zone TEXT NOT NULL DEFAULT '',\
            scene TEXT NOT NULL DEFAULT '', detail TEXT NOT NULL DEFAULT '',\
            updated_at TEXT NOT NULL DEFAULT '',\
            PRIMARY KEY (session, character)) STRICT;\
         INSERT INTO v12_states SELECT session, character, health, realm, zone, scene, \
            detail, updated_at FROM character_states;\
         DROP TABLE character_states;\
         ALTER TABLE v12_states RENAME TO character_states;",
    )
    .expect("the pre-v13 character_states is restored");
}

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn the_schema_carries_the_cold_start_columns() {
    // A lower bound rather than a version number, for the reason the v12
    // guard was changed: an equality here is only ever satisfied by deleting
    // it when the schema moves on, and deleting it loses the ordering claim.
    const _: () = assert!(
        SCHEMA_VERSION > 13,
        "this phase added v13; anything above it also satisfies this"
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    open(&db);
    let columns = column_names(&db);
    assert!(
        columns.iter().any(|c| c == "cold_start_rounds"),
        "{columns:?}"
    );
    assert!(
        columns.iter().any(|c| c == "cold_start_active"),
        "{columns:?}"
    );
}

#[test]
fn a_v12_database_migrates_forward_and_leaves_old_rows_at_the_declared_defaults() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        // A v12 database: a real state row written by a build that had no
        // cold-start columns, then rolled back to v12 so the migration runs.
        let repo = open(&db);
        repo.save_character_state(
            &s1(),
            &painter(),
            Some(&dio_core::session::position::CharacterPosition::new(
                "旧界", "旧区", "旧景",
            )),
            Some(dio_core::session::position::HealthStatus::Injured),
        )
        .expect("a pre-existing state row");
        // SQLite cannot drop a column a later migration needs, so a v12 database
        // is simulated by rebuilding the table without the v13 columns.
        rewind_character_states_to_pre_v12(&raw(&db));
        // `lore_revisions` (v16) and `role_worlds` (v17) must go for the same
        // reason as the
        // rewind above: a database stamped v12 is re-stamped by subtraction,
        // so leaving a post-v12 table behind makes the cumulative migration
        // CREATE it a second time and aborts.
        raw(&db)
            .execute_batch("DROP TABLE lore_replay_flags; DROP TABLE IF EXISTS lore_revisions; DROP TABLE IF EXISTS role_worlds;")
            .expect("a v12 database is prepared");
        raw(&db)
            .pragma_update(None, "user_version", 12)
            .expect("a v12 database is prepared");
    }

    let repo = open(&db); // opens, migrating 12 -> 13
    let version: i64 = raw(&db)
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);

    // The old row kept everything it held ...
    let (health, pos) = repo
        .load_character_state(&s1(), &painter())
        .expect("reads")
        .expect("the row survived the migration");
    assert_eq!(
        health,
        dio_core::session::position::HealthStatus::Injured,
        "a migration must not drop what v12 held"
    );
    assert_eq!(pos.realm.as_str(), "旧界");
    assert_eq!(pos.zone.as_str(), "旧区");
    assert_eq!(pos.scene.as_str(), "旧景");

    // ... and gained a lifecycle nobody recorded, at the declared defaults.
    assert_eq!(
        raw_runtime(&db, &s1(), &painter()),
        (0, 1),
        "an old row keeps the column defaults: no turns recorded, and the \
         lifecycle is left active because a retired cold start that was never \
         persisted must not be invented on upgrade"
    );
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((0, true)),
        "the default is the same fact read through the API"
    );
}

#[test]
fn a_migration_does_not_rewrite_the_card_files_it_reads() {
    // The migration touches one table. A character card is a file the author
    // owns; nothing here may rewrite it, because a card whose bytes change on
    // upgrade cannot be diffed against the version the author shipped.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let cards = dir.path().join("cards");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let card = cards.join("char_00000101.json");
    let body = r#"{"schema_version":"v1","character_id":"char_00000101"}"#;
    std::fs::write(&card, body).expect("write card");
    let before = std::fs::read(&card).expect("read card");

    {
        let repo = open(&db);
        repo.save_character_state(&s1(), &painter(), None, None)
            .ok();
        rewind_character_states_to_pre_v12(&raw(&db));
        // `lore_revisions` (v16) and `role_worlds` (v17) must go for the same
        // reason as the
        // rewind above: a database stamped v12 is re-stamped by subtraction,
        // so leaving a post-v12 table behind makes the cumulative migration
        // CREATE it a second time and aborts.
        raw(&db)
            .execute_batch("DROP TABLE lore_replay_flags; DROP TABLE IF EXISTS lore_revisions; DROP TABLE IF EXISTS role_worlds;")
            .expect("a v12 database is prepared");
        raw(&db)
            .pragma_update(None, "user_version", 12)
            .expect("a v12 database is prepared");
    }
    open(&db); // migrates

    assert_eq!(
        std::fs::read(&card).expect("card is still there"),
        before,
        "the card file is untouched by the schema move"
    );
}

// ---------------------------------------------------------------------------
// Survival
// ---------------------------------------------------------------------------

#[test]
fn a_counter_and_a_flag_survive_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        let repo = open(&db);
        repo.save_cold_start_runtime(&s1(), &painter(), 3, true)
            .expect("written");
    }
    let reopened = open(&db);
    assert_eq!(
        reopened
            .load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((3, true))
    );
}

#[test]
fn a_retirement_survives_a_restart() {
    // The restart that motivated the feature: an `AfterTurns(2)` cold start that
    // expired two rounds in must not be re-armed by relaunching the process.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        let repo = open(&db);
        repo.save_cold_start_runtime(&s1(), &painter(), 2, false)
            .expect("written");
    }
    let reopened = open(&db);
    assert_eq!(
        reopened
            .load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((2, false))
    );
}

#[test]
fn writing_one_character_leaves_another_untouched() {
    // `save_character_state` merges partial updates by reading the row first;
    // this one must not do the same dance and clobber what it did not read. A
    // character's lifecycle retired on another's schedule is the worst failure
    // this table could have.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.save_cold_start_runtime(&s1(), &painter(), 5, false)
        .expect("painter written");
    repo.save_cold_start_runtime(&s1(), &healer(), 0, true)
        .expect("healer written");

    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((5, false))
    );
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &healer())
            .expect("reads"),
        Some((0, true))
    );
}

#[test]
fn a_state_write_does_not_erase_a_lifecycle() {
    // The two writers share a table. A `/move` or a heal after a round must not
    // reset the cold-start columns back to their defaults, and a lifecycle write
    // must not reset the position. A single `ON CONFLICT DO UPDATE SET` naming
    // both column sets is the only shape that gets this right.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let place = dio_core::session::position::CharacterPosition::new("界", "区", "景");
    repo.save_cold_start_runtime(&s1(), &painter(), 4, false)
        .expect("lifecycle first");
    repo.save_character_state(
        &s1(),
        &painter(),
        Some(&place),
        Some(dio_core::session::position::HealthStatus::Dead),
    )
    .expect("state after");

    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((4, false)),
        "a heal must not re-arm a retired cold start"
    );
    repo.save_cold_start_runtime(&s1(), &painter(), 5, false)
        .expect("lifecycle again");
    let (_, pos) = repo
        .load_character_state(&s1(), &painter())
        .expect("reads")
        .expect("a row");
    assert_eq!(pos.realm.as_str(), "界");
    assert_eq!(
        repo.load_character_state(&s1(), &painter())
            .expect("reads")
            .expect("a row")
            .0,
        dio_core::session::position::HealthStatus::Dead,
        "a lifecycle write must not resurrect a dead character"
    );
}

#[test]
fn a_character_with_no_row_reads_as_none_rather_than_as_a_fresh_lifecycle() {
    // "No row" and "row at the defaults" are different facts. The first means
    // this session never recorded anything about the character; the second means
    // it recorded that they are at the start. Collapsing them would make a
    // caller unable to tell a fresh session from a restored one.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        None
    );
    repo.save_cold_start_runtime(&s1(), &painter(), 0, true)
        .expect("written");
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((0, true)),
        "zero turns is a recorded fact, distinct from no record"
    );
}

#[test]
fn two_sessions_keep_separate_lifecycles() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let other = SessionId::new("s2");
    repo.save_cold_start_runtime(&s1(), &painter(), 9, false)
        .expect("s1");
    repo.save_cold_start_runtime(&other, &painter(), 0, true)
        .expect("s2");
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((9, false))
    );
    assert_eq!(
        repo.load_cold_start_runtime(&other, &painter())
            .expect("reads"),
        Some((0, true)),
        "a new story in the same database is a new character"
    );
}

#[test]
fn a_round_trip_keeps_the_flag_exactly_as_written() {
    // A flag stored as a boolean is stored as an integer somewhere. The
    // directions that matter are both exercised: 1 -> true and 0 -> false, and
    // neither may read back as the other.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    for (turns, active) in [(0u32, true), (1, false), (17, true), (18, false)] {
        repo.save_cold_start_runtime(&s1(), &painter(), turns, active)
            .expect("written");
        assert_eq!(
            repo.load_cold_start_runtime(&s1(), &painter())
                .expect("reads"),
            Some((turns, active)),
            "turns={turns} active={active} did not round-trip"
        );
        assert_eq!(
            raw_runtime(&db, &s1(), &painter()),
            (turns as i64, i64::from(active))
        );
    }
}

#[test]
fn a_lifecycle_write_creates_the_row_when_the_state_row_is_absent() {
    // The end-of-round write is not preceded by a state write in a session that
    // never healed or moved anybody. If this inserted nothing, the very first
    // round would be the round nothing was recorded.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    assert_eq!(
        repo.load_character_state(&s1(), &painter()).expect("reads"),
        None
    );
    repo.save_cold_start_runtime(&s1(), &painter(), 1, true)
        .expect("written");
    assert_eq!(
        repo.load_cold_start_runtime(&s1(), &painter())
            .expect("reads"),
        Some((1, true))
    );
}
