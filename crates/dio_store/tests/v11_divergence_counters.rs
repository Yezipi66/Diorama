//! Debt-2 phase 6: persistence of the divergence counter.
//!
//! # Scope
//!
//! This file is about **survival**, not semantics. What a divergence is, when a
//! streak increments, when it resets, and when it fires are covered in
//! `dio_core`; the pure logic does not belong in a store test, and a test that
//! drags in SQLite to assert arithmetic fails for the wrong reason when it
//! breaks.
//!
//! What is left is the question only storage can answer:
//!
//! - Does a streak survive a restart? Without this, "consecutive divergent
//!   observations" is a claim a launch can silently void, and a character could
//!   drift forever without ever reaching a threshold.
//! - Is one `(session, character, field)` key one row, or does a second write
//!   pile on top of the first?
//! - Are stories isolated from each other?
//! - Is an unrecorded key zero, or an error? Zero: a character on its first
//!   round has no row, and that is a normal state, not a missing record.
//! - Does a v10 database migrate forward into v11 without losing what it held?
//!
//! That last one is the one that would bite a user: an existing story must gain
//! the counter table empty. A migration that seeded rows would invent divergence
//! nobody observed.

use dio_core::divergence::{DivergenceConfig, DivergenceCounter, DivergenceStore};
use dio_core::session::{CharacterId, SessionId};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn raw_conn(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

/// Rewind the on-disk database to a pre-v13 `character_states`.
///
/// v13 added two **columns**, not a table, so a fixture that drops later tables
/// and re-stamps `user_version` is no longer enough: the columns are still there
/// and the stage fails with "duplicate column name". The fixtures below simulate
/// an old database, so the old shape has to be simulated completely — a fixture
/// that only pretends would make the very thing it claims to test untestable.
fn rewind_character_states_to_pre_v13(conn: &rusqlite::Connection) {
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

fn session() -> SessionId {
    SessionId::new("s1")
}

fn painter() -> CharacterId {
    CharacterId::new("char_00000101")
}

fn healer() -> CharacterId {
    CharacterId::new("char_00000102")
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

/// A v10 database migrates forward into v11 without losing what it held, and
/// gains the counter table **empty**. An upgrade must not invent divergence
/// nobody observed: a seeded streak would trigger a long-term evaluation for a
/// character that had merely been re-opened.
#[test]
fn a_v10_database_migrates_forward_and_gains_an_empty_counter_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    {
        // A v10 database: the current schema minus the v11 stage.
        let repo = open(&path);
        repo.save_relationship(&session(), &painter(), &healer(), "过命交情")
            .unwrap();
        let conn = raw_conn(&path);
        // Both stages after v10 are dropped, not just this phase's: the point
        // is a database that genuinely predates v11, and leaving v12's table in
        // place would make the v12 stage fail on a table that already exists.
        conn.execute_batch(
            "DROP TABLE card_revisions; \
             DROP TABLE lore_revisions; \
             DROP TABLE role_worlds; \
             DROP TABLE lore_replay_flags; \
             DROP TABLE divergence_counters;",
        )
        .unwrap();
        rewind_character_states_to_pre_v13(&conn);
        conn.pragma_update(None, "user_version", 10).unwrap();
    }

    let repo = open(&path); // opens, migrating 10 -> 11
    let conn = raw_conn(&path);
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    // ⭐ The constant, not a version number typed out here: a literal next to
    // this one goes stale on the next migration and fails for the wrong reason.
    assert_eq!(version, SCHEMA_VERSION);

    let counters: i64 = conn
        .query_row("SELECT COUNT(*) FROM divergence_counters", [], |r| r.get(0))
        .unwrap();
    assert_eq!(counters, 0, "the new table starts empty, not seeded");

    // And the v10 data is still there — a migration that rebuilt the file
    // would lose the relationship this character had.
    let rows = repo.load_relationships(&session(), &painter()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].summary, "过命交情");
}

/// A counter that only lives in memory is a counter that forgets. The whole
/// point of counting *consecutive* observations is defeated if a restart resets
/// the streak, so a counter survives being written out and read back.
#[test]
fn a_counter_survives_a_round_trip_through_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");

    {
        let repo = open(&path);
        let mut counter = DivergenceCounter::new(config(50));
        for _ in 0..7 {
            counter.observe(&painter(), "relationship_state", true);
        }
        counter
            .persist(&repo, &session())
            .expect("counters persist");
    }

    let reopened = open(&path);
    let restored = DivergenceCounter::restore(&reopened, &session(), Default::default());
    assert_eq!(
        restored.get(&painter(), "relationship_state"),
        7,
        "a restart must not erase a streak"
    );
}

/// The same key is a row, not a pile. Persisting twice does not double the
/// count, because the observation count is the current streak, not a total.
/// This is the assertion that would catch an accumulating `UPDATE` in the store.
#[test]
fn persisting_twice_updates_one_row_rather_than_accumulating() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..3 {
        counter.observe(&painter(), "relationship_state", true);
    }
    counter.persist(&repo, &session()).unwrap();
    counter.persist(&repo, &session()).unwrap();

    let conn = raw_conn(&path);
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM divergence_counters WHERE session = 's1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "one (session, character, field) key, one row");
    assert_eq!(
        DivergenceCounter::restore(&repo, &session(), Default::default())
            .get(&painter(), "relationship_state"),
        3
    );
}

/// Characters are separate rows under the same session, so two characters
/// drifting in the same story cannot overwrite each other's streak.
#[test]
fn two_characters_persist_as_two_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let mut counter = DivergenceCounter::new(config(50));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&healer(), "relationship_state", true);
    counter.persist(&repo, &session()).unwrap();

    let restored = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(restored.get(&painter(), "relationship_state"), 1);
    assert_eq!(restored.get(&healer(), "relationship_state"), 1);
}

/// Sessions are isolated: a streak in one story is not a streak in another,
/// even for the same character id. Otherwise a long story poisons a short one.
#[test]
fn counters_are_scoped_by_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let mut counter = DivergenceCounter::new(config(50));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "relationship_state", true);
    counter.persist(&repo, &session()).unwrap();

    let other = SessionId::new("s2");
    assert_eq!(
        DivergenceCounter::restore(&repo, &other, Default::default())
            .get(&painter(), "relationship_state"),
        0,
        "another story starts from zero"
    );
    assert_eq!(
        DivergenceCounter::restore(&repo, &session(), Default::default())
            .get(&painter(), "relationship_state"),
        2
    );
}

/// An unrecorded key reads as zero rather than erroring. A character on its
/// first round has no row, and that is a normal state, not a missing record.
#[test]
fn an_unrecorded_key_reads_zero() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let counter = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);
    assert!(counter.triggers().is_empty());
}

/// A streak that came back to the baseline is stored as `0`, not deleted. "No
/// divergence" and "never observed" are different facts, and a store that
/// dropped the row would collapse them.
#[test]
fn a_cleared_streak_is_stored_as_zero_rather_than_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let mut counter = DivergenceCounter::new(config(50));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "relationship_state", false);
    counter.persist(&repo, &session()).unwrap();

    let conn = raw_conn(&path);
    let stored: i64 = conn
        .query_row(
            "SELECT count FROM divergence_counters WHERE session = 's1' \
             AND character = ?1 AND field = 'relationship_state'",
            [painter().as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, 0, "the row survives, holding zero");
}

/// And an explicit delete really deletes, for the case where a character's card
/// was replaced and its old baseline is no longer the thing being measured.
#[test]
fn an_explicit_delete_removes_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let repo = open(&path);
    let mut counter = DivergenceCounter::new(config(50));
    counter.observe(&painter(), "relationship_state", true);
    counter.persist(&repo, &session()).unwrap();

    repo.delete_divergence_count(&session(), &painter(), "relationship_state")
        .unwrap();

    let conn = raw_conn(&path);
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM divergence_counters", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(
        DivergenceCounter::restore(&repo, &session(), Default::default())
            .get(&painter(), "relationship_state"),
        0
    );
}

/// ⭐ v18 has to survive a database that reports itself older than v18 while
/// already carrying v18's objects.
///
/// The failure this guards against is not hypothetical and not subtle: a
/// `duplicate column name` at open means the file cannot be read at all, so
/// every story in it is unreachable. Three shapes have to work —
///
/// 1. version rewound, column still there (a fixture, or a restored export);
/// 2. version rewound, tables dropped (the older fixtures' way of simulating);
/// 3. genuinely old, `turns` not created yet (a v7 database).
#[test]
fn v18_objects_are_added_at_most_once_whatever_the_version_says() {
    for version in [7i64, 10, 17] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("story.db");
        if version == 7 {
            // ⭐ Hand-written, not "current schema minus some tables". A v7
            // database genuinely has no `turns` table, and that is the shape
            // that made an unguarded `ALTER TABLE turns` fail on a table that
            // does not exist yet.
            let conn = raw_conn(&path);
            conn.execute_batch(
                "CREATE TABLE character_states (
                     session    TEXT NOT NULL,
                     character  TEXT NOT NULL,
                     PRIMARY KEY (session, character)
                 ) STRICT;
                 PRAGMA user_version = 7;",
            )
            .unwrap();
        } else {
            let repo = open(&path);
            repo.save_relationship(&session(), &painter(), &healer(), "过命交情")
                .unwrap();
            let conn = raw_conn(&path);
            conn.execute_batch(
                "DROP TABLE card_revisions; \
                 DROP TABLE lore_revisions; \
                 DROP TABLE role_worlds; \
                 DROP TABLE lore_replay_flags; \
                 DROP TABLE divergence_counters; \
                 DROP TABLE unanswered_user_turns;",
            )
            .unwrap();
            rewind_character_states_to_pre_v13(&conn);
            conn.pragma_update(None, "user_version", version).unwrap();
        }

        let repo = open(&path); // migrates forward
        let conn = raw_conn(&path);
        let now: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(now, SCHEMA_VERSION, "from v{version}");

        // Opening twice must be as safe as opening once.
        drop(repo);
        let _again = open(&path);

        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' \
                 AND name IN ('lore_replay_flags','unanswered_user_turns','turns')",
            )
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            tables.contains(&"unanswered_user_turns".to_owned()),
            "v{version}: the marker table is missing: {tables:?}"
        );
    }
}

/// ⭐ The version number is not proof that the objects are there.
///
/// ⭐ This is the defect that shipped into the test above it. That test
/// simulated old databases by rewinding `user_version` and dropping the v18
/// tables — so it exercised `[7, 10, 17]` and called itself coverage while
/// never touching the only version that was actually broken: a database that
/// says 18 and does not have v18's objects.
///
/// The shape is not exotic. Any build that ships objects into an
/// already-published version block produces it, and so does an export that was
/// restored with its version intact and a table missing. The consequence was
/// not a degraded feature: the file did not open at all, so every story in it
/// was unreachable, and `/retry` failed on the first use rather than on some
/// edge case.
#[test]
fn a_database_claiming_the_current_version_still_gets_what_it_is_missing() {
    for missing in ["unanswered_user_turns", "lore_replay_flags"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("story.db");
        {
            let repo = open(&path);
            repo.save_relationship(&session(), &painter(), &healer(), "过命交情")
                .unwrap();
            let conn = raw_conn(&path);
            conn.execute_batch(&format!("DROP TABLE {missing};"))
                .unwrap();
            // The version is left alone. That is the whole point.
        }

        let repo = open(&path);
        drop(repo);
        let conn = raw_conn(&path);
        let there: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                [missing],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            there, 1,
            "{missing} was not created on an open that claimed to be current"
        );

        // And a second open has to stay safe, not re-create what now exists.
        let _ = open(&path);
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                [missing],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1, "{missing} exists twice after a second open");
    }
}

/// ⭐ A `turns` table without `superseded_by`, at the current version.
///
/// The column case is separated from the table cases because the guard reads
/// `pragma_table_info('turns')` — a table that exists with a different shape is
/// a different question from a table that does not exist.
#[test]
fn a_current_version_database_with_an_old_turns_table_gains_the_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    {
        let _repo = open(&path);
        let conn = raw_conn(&path);
        // SQLite cannot drop a column, so the old shape is rebuilt by hand.
        conn.execute_batch(
            "ALTER TABLE turns RENAME TO turns_with_superseded_by;
             CREATE TABLE turns (
                 id         TEXT NOT NULL PRIMARY KEY,
                 session    TEXT NOT NULL,
                 speaker    TEXT NOT NULL,
                 kind       TEXT NOT NULL,
                 body       TEXT NOT NULL,
                 attempt    INTEGER,
                 seq        INTEGER NOT NULL,
                 created_at TEXT
             ) STRICT;",
        )
        .unwrap();
    }

    let repo = open(&path);
    drop(repo);
    let conn = raw_conn(&path);
    let cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = 'superseded_by'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cols, 1, "the column was not added to an old turns table");
}

/// ⭐ A restored counter carries the configuration it was given.
///
/// ⭐ This is what the third parameter is for. `restore` used to hand back a
/// counter built from `DivergenceConfig::default()` and trust the caller to
/// patch it on the next line — one step every caller has to remember, that no
/// compiler mentions, and whose omission resets a configured threshold to 10
/// without saying anything. The symptom would read as "the streak never
/// builds up" rather than as a mistake, so it survives review.
///
/// Passing the config in makes the wrong version uncallable rather than
/// merely unlikely.
#[test]
fn a_restored_counter_keeps_the_threshold_it_was_restored_with() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let session = session();
    let painter = painter();
    {
        let repo = open(&path);
        let mut counter =
            DivergenceCounter::new(DivergenceConfig::new(3).expect("a valid threshold"));
        counter.observe(&painter, "relationship_state", true);
        counter.persist(&repo, &session).unwrap();
    }

    let repo = open(&path);
    for threshold in [3u32, 7, 10] {
        let restored = DivergenceCounter::restore(
            &repo,
            &session,
            DivergenceConfig::new(threshold).expect("a valid threshold"),
        );
        assert_eq!(
            restored.config().threshold(),
            threshold,
            "restore handed back a counter with the default threshold instead of \
             the one it was given"
        );
        // The streaks survive too, which is the other half of the claim.
        assert_eq!(
            restored.get(&painter, "relationship_state"),
            1,
            "a streak was lost on restore"
        );
    }
}

/// ⭐ v19 — the role-anchors column, added at most once, whatever the version.
///
/// The failure is v18's and just as total: a `duplicate column name` at open
/// means the file cannot be read at all, so every story in it is unreachable.
///
/// The shapes are reached by opening a real database, dropping the column and
/// rewinding `user_version` — not by hand-writing a file. A hand-written v7 has
/// only the tables its author remembered, and the earlier migrations then try
/// to create the rest and fail, which measures the fixture rather than the
/// guard under test. What is being varied is the version, and the version is
/// the only thing that decides which path `ensure_schema` takes.
#[test]
fn the_role_anchors_column_is_added_at_most_once_whatever_the_version_says() {
    // ⭐ 17 and up. Below 17 the earlier stages re-run, and several of those
    // `CREATE TABLE` without a guard — a rewound database then fails on
    // `lore_revisions already exists`, which is a real fragility but a
    // pre-existing one, and fixing the v14-v17 migrations is not what this
    // column is about. The versions that matter for v19 are the ones where only
    // v18 and v19 can be the deciding path.
    for version in [17i64, 18, 19] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("story.db");

        // A real database, then rewound to look older than it is.
        open(&path);
        let conn = raw_conn(&path);
        // ⭐ Rewound by rebuilding the table rather than by dropping a column:
        // `DROP COLUMN` is not available on every SQLite this builds against,
        // and the v12 shape is what a genuinely older file has.
        rewind_character_states_to_pre_v13(&conn);
        conn.pragma_update(None, "user_version", version).unwrap();
        drop(conn);

        // Twice: the second open must find the column and do nothing.
        open(&path);
        open(&path);

        let n: i64 = raw_conn(&path)
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('character_states') \
                 WHERE name = 'evolved_role_anchors'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            n, 1,
            "declared version {version}: expected exactly one column, got {n}"
        );

        // And the stamped version moved forward regardless of where it started.
        let stamped: i64 = raw_conn(&path)
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(
            stamped, SCHEMA_VERSION,
            "declared version {version} stayed put"
        );
    }
}
