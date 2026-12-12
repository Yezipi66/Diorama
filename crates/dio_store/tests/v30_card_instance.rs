//! v30: a session's card instance survives a restart, and old rows stay honest.
//!
//! # Scope
//!
//! The kernel's rules — write-once, what a replacement may touch — are
//! `dio_core`'s tests. This file asks the questions only storage can answer:
//!
//! - Does an instance written for one `(session, character)` read back equal,
//!   with its hash recomputed from the stored card rather than trusted?
//! - Does a row written without the instance columns — the shape every pre-v30
//!   row has — read as `None` rather than as an invented snapshot?
//! - Does a fresh database land on v30, and does a v29 database migrate forward
//!   with its rows intact and the new columns NULL?
//! - Does saving an instance leave the interior columns alone? The two live on
//!   one row, and a wide upsert would quietly rewrite a neighbour's state.

use dio_core::character_card::{CharacterCard, CharacterCore, CARD_SCHEMA_VERSION};
use dio_core::session::{CardInstance, CharacterId, EvolvedInterior, SessionId};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

const PAINTER: &str = "char_00000101";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn raw(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("raw connection")
}

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn s1() -> SessionId {
    SessionId::new("s1")
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

fn user_version(path: &std::path::Path) -> i64 {
    raw(path)
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version reads")
}

// ---------------------------------------------------------------------------
// Roundtrip
// ---------------------------------------------------------------------------

#[test]
fn an_instance_roundtrips_with_its_hash_recomputed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    let instance = CardInstance::new(3, card());
    repo.save_card_instance(&s1(), &painter(), &instance)
        .expect("save");
    let back = repo
        .load_card_instance(&s1(), &painter())
        .expect("load")
        .expect("the instance is there");
    assert_eq!(back, instance);
    assert_eq!(
        back.content_hash,
        dio_core::card_content_hash(&back.card),
        "the hash is derived from the stored card, not read off disk"
    );

    // A second save replaces the snapshot in place: one row, one instance.
    let mut moved = card();
    moved.core.core_personality = vec!["健谈".to_string()];
    let replacement = CardInstance::new(5, moved);
    repo.save_card_instance(&s1(), &painter(), &replacement)
        .expect("save again");
    let back = repo
        .load_card_instance(&s1(), &painter())
        .expect("load")
        .expect("the replacement is there");
    assert_eq!(back, replacement);
}

#[test]
fn an_instance_is_scoped_to_its_session_and_character() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    let instance = CardInstance::new(0, card());
    repo.save_card_instance(&s1(), &painter(), &instance)
        .expect("save");
    assert_eq!(
        repo.load_card_instance(&SessionId::new("s2"), &painter())
            .expect("load"),
        None,
        "another session's binding has no instance"
    );
    assert_eq!(
        repo.load_card_instance(&s1(), &CharacterId::new("char_00000102"))
            .expect("load"),
        None,
        "another character's binding has no instance"
    );
}

#[test]
fn saving_an_instance_leaves_the_interior_columns_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);

    let interior = EvolvedInterior {
        personality: vec!["健谈".to_string()],
        principles: vec!["不欠人情".to_string()],
        long_term_goals: vec!["离开长安".to_string()],
        role_anchors: vec!["旅人".to_string()],
    };
    repo.save_evolved_interior(&s1(), &painter(), &interior)
        .expect("save interior");
    repo.save_card_instance(&s1(), &painter(), &CardInstance::new(0, card()))
        .expect("save instance");
    assert_eq!(
        repo.load_evolved_interior(&s1(), &painter())
            .expect("load interior"),
        Some(interior),
        "the instance write must not rewrite the character's own interior"
    );
}

// ---------------------------------------------------------------------------
// Old rows and migration
// ---------------------------------------------------------------------------

#[test]
fn a_missing_row_loads_as_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    assert_eq!(
        repo.load_card_instance(&s1(), &painter()).expect("load"),
        None
    );
}

#[test]
fn a_row_written_without_the_instance_columns_loads_as_none() {
    // The pre-v30 shape: a row exists — health and position were recorded —
    // but no instance was ever taken. NULL is the truth about it, and the
    // reader must report "not yet", not invent a snapshot.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    raw(&db)
        .execute(
            "INSERT INTO character_states (session, character) VALUES (?1, ?2)",
            rusqlite::params![s1().as_str(), painter().as_str()],
        )
        .expect("minimal row");
    assert_eq!(
        repo.load_card_instance(&s1(), &painter()).expect("load"),
        None
    );
}

#[test]
fn a_fresh_database_migrates_to_v30_with_nullable_instance_columns() {
    const _: () = assert!(SCHEMA_VERSION >= 30, "this stage added v30");
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    open(&db);
    // Head, not 30: stages are cumulative and one open runs every one of them,
    // so a literal here would pass only while 30 happened to *be* head — and
    // then go on asserting a version the store stopped producing. Same trap the
    // v10 migration test calls out by name.
    assert_eq!(user_version(&db), SCHEMA_VERSION);

    let conn = raw(&db);
    let mut stmt = conn
        .prepare(
            "SELECT name, \"notnull\" FROM pragma_table_info('character_states') \
             WHERE name IN ('instance_card_json', 'instance_base_version')",
        )
        .expect("prepare");
    let columns: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("query")
        .map(|r| r.expect("row"))
        .collect();
    assert_eq!(columns.len(), 2, "{columns:?}");
    for (name, notnull) in columns {
        assert_eq!(
            notnull, 0,
            "{name} must be nullable: old rows have no instance"
        );
    }
}

#[test]
fn a_v29_database_migrates_forward_with_its_rows_null() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        let repo = open(&db);
        // Give the row real pre-existing state, so the migration has something
        // it must not lose.
        repo.save_evolved_interior(
            &s1(),
            &painter(),
            &EvolvedInterior {
                personality: vec!["寡言".to_string()],
                principles: Vec::new(),
                long_term_goals: Vec::new(),
                role_anchors: Vec::new(),
            },
        )
        .expect("save interior");
    }

    // Rewind to the v29 shape completely: the columns go and the stamp goes
    // with them. A fixture that only re-stamped would leave the columns in
    // place and make the stage it claims to test impossible to run.
    let conn = raw(&db);
    conn.execute_batch(
        "ALTER TABLE character_states DROP COLUMN instance_card_json;\
         ALTER TABLE character_states DROP COLUMN instance_base_version;",
    )
    .expect("drop the v30 columns");
    conn.pragma_update(None, "user_version", 29)
        .expect("rewind the stamp");
    drop(conn);

    let repo = open(&db);
    // The rewind is to 29; the open goes to head. See the note on the fresh
    // database case above.
    assert_eq!(user_version(&db), SCHEMA_VERSION);
    assert_eq!(
        repo.load_card_instance(&s1(), &painter()).expect("load"),
        None,
        "the migrated row has no instance: NULL is the truth about it"
    );
    assert_eq!(
        repo.load_evolved_interior(&s1(), &painter())
            .expect("load interior")
            .map(|i| i.personality),
        Some(vec!["寡言".to_string()]),
        "the migration must not lose what the row already held"
    );
    let nulls: (Option<String>, Option<i64>) = raw(&db)
        .query_row(
            "SELECT instance_card_json, instance_base_version FROM character_states \
             WHERE session = ?1 AND character = ?2",
            rusqlite::params![s1().as_str(), painter().as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the row survived");
    assert_eq!(nulls, (None, None));
}
