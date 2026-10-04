//! SQLite-specific guarantees: durability across restarts, WAL-safe backup,
//! schema versioning, persistent id sequence, and nested-scope serialization.

mod common;

use common::*;
use dio_core::memory::{
    ChangeCursor, CharacterMemoryRepository, MemoryError, MemoryStatus, NewProposal, NewRevision,
    WriteAuthority,
};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

#[test]
fn committed_state_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let (mem_id, rev_count) = {
        let mut repo = open(&path);
        let m = repo
            .force_write(
                force_write(scope("s1", "char_00000101"), "rev1"),
                fw_key("k"),
            )
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::new(content("rev2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        (m.clone(), repo.revision_history(&m).unwrap().len())
    }; // repo (and its pool) dropped here

    let repo = open(&path);
    let reread = repo.memories_for(&scope("s1", "char_00000101")).unwrap();
    assert_eq!(reread.len(), 1, "memory must persist across reopen");
    assert_eq!(reread[0].id, mem_id);
    assert_eq!(reread[0].status, MemoryStatus::Active);
    assert_eq!(repo.revision_history(&mem_id).unwrap().len(), rev_count);

    // The change log persists and is still drainable.
    let (events, _next) = repo.changes_since(ChangeCursor::start()).unwrap();
    assert!(!events.is_empty());
}

#[test]
fn proposal_and_promotion_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mem_id = {
        let mut repo = open(&path);
        let src = source("s1", "a1", "char_00000101");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["char_00000101"]))
            .unwrap();
        let pid = repo
            .insert_proposal(NewProposal::new(
                bid,
                scope("s1", "char_00000101"),
                content("durable fact"),
                vec![src],
            ))
            .unwrap();
        repo.promote_proposal(&pid).unwrap().memory
    };

    let repo = open(&path);
    let mem = repo.memory(&mem_id).unwrap();
    assert_eq!(mem.scope, scope("s1", "char_00000101"));
}

#[test]
fn ids_do_not_collide_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let first = {
        let mut repo = open(&path);
        repo.force_write(
            force_write(scope("s1", "char_00000101"), "one"),
            fw_key("k1"),
        )
        .unwrap()
        .memory
    };
    let second = {
        let mut repo = open(&path);
        repo.force_write(
            force_write(scope("s1", "char_00000101"), "two"),
            fw_key("k2"),
        )
        .unwrap()
        .memory
    };
    assert_ne!(first, second, "id counter must persist across restarts");

    let repo = open(&path);
    assert!(repo.memory(&first).is_ok());
    assert!(repo.memory(&second).is_ok());
    assert_eq!(
        repo.memories_for(&scope("s1", "char_00000101"))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn on_disk_schema_version_is_current() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let _repo = open(&path);

    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    // The literal is deliberate: bumping SCHEMA_VERSION without a migration
    // stage would pass the line above vacuously. This line forces the author
    // of v11 to touch this file and re-read the migration contract.
    //
    // ⭐ debt-2 phase 5 → v10: additive `character_relationships`.
    // ⭐ debt-2 phase 6 → v11: additive `divergence_counters`, keyed
    // (session, character, field) and holding a *current consecutive* count —
    // not an ever-incrementing total. Applied cumulatively after v10; no prior
    // stage was edited or removed.
    // ⭐ debt-2 phase 8 → v12: additive `card_revisions`, one row per version of
    // one character's card, keyed (character, version) with a `parent` naming
    // the version it replaced. Applied cumulatively after v11; again no prior
    // stage was edited or removed.
    // ⭐ debt-2 phase 1 → v13: two additive columns on `character_states`,
    // carrying the cold-start lifecycle runtime. Also applied cumulatively; no
    // prior stage was touched. Two columns and no new table, because the
    // lifecycle is per-(session, character) state, not a row of its own.
    // ⭐ debt-2 phase 2 → v14: the owner's own emotional state, persisted
    // beside the other per-(session, character) state it belongs to. Also
    // additive and cumulative; no prior stage was touched.
    // ⭐ v15: the three evolvable interior columns, so a character's own
    // account of its personality, principles and goals survives a restart
    // instead of being recomputed from the card. Additive and cumulative, like
    // every stage before it — a v14 database opens and gains three columns.
    // ⭐ feat/worldview slice 1 → v16: additive `lore_revisions`, one row per
    // version of the world's own rules. The one table in this schema with **no
    // character column**, because the lorebook is shared: two people in one
    // room are reading the same laws. Applied cumulatively after v15; a v15
    // database opens and gains an *empty* lorebook — migration must not invent
    // a world nobody wrote.
    // ⭐ feat/worldview slice 3 → v17: additive `role_worlds`, one row per
    // (session, character), holding what that character has worked out about
    // the world's rules. Keyed like `character_states` and deliberately not a
    // column on it: everything in that table is a fact an observer could check,
    // and a reading is not. Applied cumulatively after v16; a v16 database
    // opens and gains an *empty* role-world — a migration must not invent an
    // opinion the character never held.
    // ⭐ Not a version number. The literal used to be 18, and its job was to
    // catch a bump that came without a migration — a guard that now reads
    // "is this still 18", so the migration that added the fourth evolvable
    // column could only be made by deleting the check.
    //
    // What it has to assert is the thing itself: a version number rises, the
    // objects it promises have to exist.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    SqliteCharacterMemoryRepository::open(&path).expect("a fresh store opens");
    let conn = rusqlite::Connection::open(&path).expect("read back");
    let cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('character_states') \
             WHERE name = 'evolved_role_anchors'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        cols, 1,
        "SCHEMA_VERSION is {SCHEMA_VERSION} and that version promises the fourth \
         evolvable column, and the column is not there: a version number rose \
         without the migration that justifies it"
    );
}

#[test]
fn backup_preserves_the_whole_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let backup_path = dir.path().join("backup.db");

    let mem_id = {
        let mut repo = open(&path);
        let m = repo
            .force_write(
                force_write(scope("s1", "char_00000101"), "keep"),
                fw_key("k"),
            )
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::new(content("keep2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        repo.backup_to(&backup_path).unwrap();
        m
    };

    let restored = open(&backup_path);
    let mem = restored.memory(&mem_id).unwrap();
    assert_eq!(mem.scope, scope("s1", "char_00000101"));
    assert_eq!(restored.revision_history(&mem_id).unwrap().len(), 2);
    let (events, _) = restored.changes_since(ChangeCursor::start()).unwrap();
    assert!(!events.is_empty());
}

#[test]
fn notifications_carry_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let res = repo
        .force_write(force_write(scope("s7", "char_0000010B"), "hi"), fw_key("k"))
        .unwrap();
    match &res.notifications[0] {
        dio_core::memory::MemoryNotification::Written { scope: s, .. } => {
            assert_eq!(*s, scope("s7", "char_0000010B"));
        }
        _ => panic!("expected Written notification"),
    }
}

#[test]
fn memory_serializes_with_nested_scope_shape() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let m = repo
        .force_write(
            force_write(scope("sess", "char_0000010C"), "body"),
            fw_key("k"),
        )
        .unwrap()
        .memory;
    let record = repo.memory(&m).unwrap();
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value["scope"]["session"], "sess");
    assert_eq!(value["scope"]["character"], "char_0000010C");
    // Round-trips back to an equal record.
    let back: dio_core::memory::MemoryRecord = serde_json::from_value(value).unwrap();
    assert_eq!(back, record);
}

mod schema_migrations {
    use std::path::Path;

    use dio_store::{SqliteCharacterMemoryRepository, StoreError, SCHEMA_VERSION};
    use rusqlite::{params, Connection, OptionalExtension};

    const SCHEMA_V1: &str = "\
CREATE TABLE id_counters (kind TEXT NOT NULL PRIMARY KEY, value INTEGER NOT NULL) STRICT;
CREATE TABLE batches (
    id TEXT NOT NULL PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    input_json TEXT NOT NULL
) STRICT;
CREATE TABLE proposals (
    id TEXT NOT NULL PRIMARY KEY,
    batch TEXT NOT NULL REFERENCES batches(id) ON DELETE RESTRICT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    content_body TEXT NOT NULL,
    content_schema INTEGER NOT NULL,
    cites_json TEXT NOT NULL,
    status_kind TEXT NOT NULL,
    status_memory TEXT,
    status_reason TEXT
) STRICT;
CREATE INDEX idx_proposals_scope ON proposals(session, character);
CREATE INDEX idx_proposals_batch ON proposals(batch);
CREATE TABLE memories (
    id TEXT NOT NULL PRIMARY KEY,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    status TEXT NOT NULL,
    head TEXT NOT NULL,
    write_authority TEXT NOT NULL,
    recipient_authority TEXT NOT NULL,
    origin_kind TEXT NOT NULL,
    origin_ref TEXT NOT NULL,
    sources_json TEXT NOT NULL
) STRICT;
CREATE INDEX idx_memories_scope ON memories(session, character);
CREATE TABLE revisions (
    id TEXT NOT NULL PRIMARY KEY,
    memory TEXT NOT NULL REFERENCES memories(id) ON DELETE RESTRICT,
    effective_label INTEGER,
    archive_label TEXT,
    parent TEXT,
    content_body TEXT NOT NULL,
    content_schema INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    authority TEXT NOT NULL
) STRICT;
CREATE INDEX idx_revisions_memory ON revisions(memory);
CREATE TABLE force_keys (
    key TEXT NOT NULL PRIMARY KEY,
    request_json TEXT NOT NULL,
    result_json TEXT NOT NULL
) STRICT;
CREATE TABLE archive_counts (
    memory TEXT NOT NULL,
    label INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (memory, label)
) STRICT;
CREATE TABLE changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    event_json TEXT NOT NULL
) STRICT;
INSERT INTO id_counters(kind, value) VALUES
    ('batch', 0), ('proposal', 0), ('memory', 0), ('revision', 0), ('seq', 0);
";

    /// A local copy of the production v2 stage, mirroring `SCHEMA_V1` above.
    /// Held here (rather than exported) so these tests can build a database at
    /// a historical version that production code no longer creates directly.
    const SCHEMA_V2: &str = "\
CREATE TABLE semantic_mappings (
    revision_id    TEXT    NOT NULL,
    contract_id    TEXT    NOT NULL,
    vector_key     TEXT    NOT NULL UNIQUE,
    content_sha256 BLOB    NOT NULL,
    dimension      INTEGER NOT NULL,
    PRIMARY KEY (revision_id, contract_id),
    FOREIGN KEY (revision_id) REFERENCES revisions(id) ON DELETE RESTRICT,
    CHECK (length(contract_id) = 64 AND contract_id NOT GLOB '*[^0-9a-f]*'),
    CHECK (length(vector_key) = 64 AND vector_key NOT GLOB '*[^0-9a-f]*'),
    CHECK (typeof(content_sha256) = 'blob' AND length(content_sha256) = 32),
    CHECK (dimension >= 0 AND dimension <= 4294967295)
) STRICT;
";

    const CONTRACT_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const CONTRACT_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const KEY_A: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const KEY_B: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const KEY_C: &str = "3333333333333333333333333333333333333333333333333333333333333333";
    const HASH: [u8; 32] = [7; 32];

    fn user_version(conn: &Connection) -> i64 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        names.iter().any(|n| n == column)
    }

    fn object_type(conn: &Connection, name: &str) -> Option<String> {
        conn.query_row(
            "SELECT type FROM sqlite_master WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
    }

    fn create_v1(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn
    }

    /// Opens through the production entry point, so the database lands on
    /// whatever `SCHEMA_VERSION` currently is. Deliberately not named after a
    /// version number: it followed v1 -> v2 -> v3 without edits and must keep
    /// doing so.
    fn open_current(path: &Path) -> Connection {
        let _repo = SqliteCharacterMemoryRepository::open(path).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    fn insert_revision(conn: &Connection) {
        conn.execute(
            "INSERT INTO memories VALUES (
                'M-1', 's', 'c', 'Active', 'R-1', 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k', '[]'
            )",
            [],
        )
        .unwrap();
        // Columns are named explicitly rather than positionally: `ALTER TABLE
        // ADD COLUMN` appends, so a bare `VALUES (...)` list silently goes stale
        // — or starts failing — every time the schema grows.
        conn.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-1', 'M-1', 1, NULL, NULL, 'body', 1, 1, 'SlashCommand')",
            [],
        )
        .unwrap();
    }

    fn insert_mapping(
        conn: &Connection,
        revision: &str,
        contract: &str,
        key: &str,
        hash: &[u8],
        dimension: i64,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO semantic_mappings (
                revision_id, contract_id, vector_key, content_sha256, dimension
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![revision, contract, key, hash, dimension],
        )
    }

    #[test]
    fn fresh_database_initializes_to_current_version_and_has_expected_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);

        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        assert_eq!(
            object_type(&conn, "semantic_mappings").as_deref(),
            Some("table")
        );
        assert_eq!(
            object_type(&conn, "character_relationships").as_deref(),
            Some("table"),
            "v10 adds the directed relationship table"
        );
        assert_eq!(
            object_type(&conn, "divergence_counters").as_deref(),
            Some("table"),
            "v11 adds the per-character-per-field divergence counter table"
        );
        assert_eq!(
            object_type(&conn, "card_revisions").as_deref(),
            Some("table"),
            "v12 adds the character-card revision chain: one line of versions per \
             character, with no branches and no merge table"
        );
        assert!(
            has_column(&conn, "character_states", "cold_start_turns"),
            "v13 adds the cold-start round counter beside the state it belongs to"
        );
        assert!(
            has_column(&conn, "character_states", "cold_start_active"),
            "v13 adds the cold-start in-force flag: the lifecycle is a fact to be \
             read, not a threshold for a reader to recompute"
        );
        assert!(
            has_column(&conn, "character_states", "emotional_state"),
            "v14 adds the owner's own emotional state, so `get_own_state` returns \
             a fact that survives a restart instead of a runtime-only value"
        );
        assert!(
            has_column(&conn, "revisions", "content_categories"),
            "v3 must add the category anchor column to revisions"
        );
        assert!(
            has_column(&conn, "proposals", "content_categories"),
            "v3 must add the category anchor column to proposals"
        );

        let mut stmt = conn
            .prepare("PRAGMA table_info(semantic_mappings)")
            .unwrap();
        let columns = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            columns,
            vec![
                ("revision_id".into(), "TEXT".into(), 1, 1),
                ("contract_id".into(), "TEXT".into(), 1, 2),
                ("vector_key".into(), "TEXT".into(), 1, 0),
                ("content_sha256".into(), "BLOB".into(), 1, 0),
                ("dimension".into(), "INTEGER".into(), 1, 0),
            ]
        );
    }

    #[test]
    fn fresh_database_has_unique_key_foreign_key_and_strict_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);

        let foreign_key = conn
            .query_row("PRAGMA foreign_key_list(semantic_mappings)", [], |row| {
                Ok((
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .unwrap();
        assert_eq!(
            foreign_key,
            (
                "revisions".into(),
                "revision_id".into(),
                "id".into(),
                "RESTRICT".into()
            )
        );

        let strict: i64 = conn
            .query_row(
                "SELECT strict FROM pragma_table_list
                 WHERE name = 'semantic_mappings'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(strict, 1);

        let unique_vector_key: i64 = conn
            .query_row(
                "SELECT COUNT(*)
                 FROM pragma_index_list('semantic_mappings') AS il
                 JOIN pragma_index_info(il.name) AS ii
                 WHERE il.[unique] = 1 AND ii.name = 'vector_key'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unique_vector_key, 1);
    }

    #[test]
    fn existing_v1_migrates_to_current_preserves_data_and_reopen_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        {
            let conn = create_v1(&path);
            insert_revision(&conn);
            assert_eq!(user_version(&conn), 1);
            assert_eq!(object_type(&conn, "semantic_mappings"), None);
        }

        let conn = open_current(&path);
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        let (body, categories): (String, String) = conn
            .query_row(
                "SELECT content_body, content_categories FROM revisions WHERE id = 'R-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(body, "body");
        // The migration must be free: a pre-existing row becomes "no
        // categories" with no backfill, and because an empty anchor prefix is
        // the empty string, it also embeds exactly as it did before.
        assert_eq!(categories, "");
        drop(conn);

        drop(SqliteCharacterMemoryRepository::open(&path).unwrap());
        let conn = Connection::open(path).unwrap();
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
    }

    #[test]
    fn existing_v2_migrates_to_current_additively() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        {
            // A v2 database: v1 + the semantic mapping table, stamped as 2.
            let conn = create_v1(&path);
            insert_revision(&conn);
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
            assert!(!has_column(&conn, "revisions", "content_categories"));
        }

        let conn = open_current(&path);
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        assert!(has_column(&conn, "revisions", "content_categories"));
        assert!(has_column(&conn, "proposals", "content_categories"));
    }

    #[test]
    fn lowercase_hex_constraints_accept_canonical_and_reject_malformed_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);
        insert_revision(&conn);

        insert_mapping(&conn, "R-1", CONTRACT_A, KEY_A, &HASH, 0).unwrap();
        conn.execute("DELETE FROM semantic_mappings", []).unwrap();

        for contract in [
            &CONTRACT_A[..63],
            "Aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg",
        ] {
            assert!(insert_mapping(&conn, "R-1", contract, KEY_A, &HASH, 0).is_err());
        }
        for key in [
            &KEY_A[..63],
            "A111111111111111111111111111111111111111111111111111111111111111",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            assert!(insert_mapping(&conn, "R-1", CONTRACT_A, key, &HASH, 0).is_err());
        }
    }

    #[test]
    fn hash_dimension_and_relational_constraints_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);
        insert_revision(&conn);

        insert_mapping(&conn, "R-1", CONTRACT_A, KEY_A, &HASH, 0).unwrap();
        insert_mapping(&conn, "R-1", CONTRACT_B, KEY_B, &HASH, u32::MAX.into()).unwrap();
        assert!(insert_mapping(&conn, "R-1", CONTRACT_A, KEY_C, &HASH, 4).is_err());
        assert!(insert_mapping(&conn, "R-1", CONTRACT_B, KEY_A, &HASH, 4).is_err());
        assert!(insert_mapping(&conn, "missing", CONTRACT_A, KEY_C, &HASH, 4).is_err());

        conn.execute("DELETE FROM semantic_mappings", []).unwrap();
        assert!(insert_mapping(&conn, "R-1", CONTRACT_A, KEY_A, &[0; 31], 0).is_err());
        assert!(conn
            .execute(
                "INSERT INTO semantic_mappings VALUES (?1, ?2, ?3, ?4, 0)",
                params!["R-1", CONTRACT_A, KEY_A, "not a blob"]
            )
            .is_err());
        assert!(insert_mapping(&conn, "R-1", CONTRACT_A, KEY_A, &HASH, -1).is_err());
        assert!(insert_mapping(
            &conn,
            "R-1",
            CONTRACT_A,
            KEY_A,
            &HASH,
            i64::from(u32::MAX) + 1
        )
        .is_err());
    }

    #[test]
    fn failed_v1_to_v2_migration_rolls_back_version_and_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        {
            let conn = create_v1(&path);
            conn.execute_batch("CREATE VIEW semantic_mappings AS SELECT 1 AS blocker;")
                .unwrap();
        }

        assert!(matches!(
            SqliteCharacterMemoryRepository::open(&path),
            Err(StoreError::Migration(_))
        ));

        let conn = Connection::open(path).unwrap();
        assert_eq!(user_version(&conn), 1);
        assert_eq!(
            object_type(&conn, "semantic_mappings").as_deref(),
            Some("view")
        );
        let table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'semantic_mappings'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 0);
    }

    /// A local copy of the production v3 stage, mirroring `SCHEMA_V1`/`SCHEMA_V2`
    /// above, so these tests can build a database at a version production code
    /// no longer creates directly.
    const SCHEMA_V3: &str = "\
ALTER TABLE proposals ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
";

    /// The eight v4 columns, in the order the migration adds them.
    const V4_COLUMNS: [&str; 8] = [
        "subject_ref",
        "source_excerpt",
        "source_type",
        "write_mode",
        "write_reason",
        "created_at",
        "vocab_version",
        "prompt_version",
    ];

    #[test]
    fn fresh_database_has_all_v4_columns_on_both_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);

        for table in ["revisions", "proposals"] {
            for column in V4_COLUMNS {
                assert!(
                    has_column(&conn, table, column),
                    "v4 must add {column} to {table}"
                );
            }
        }
    }

    #[test]
    fn existing_v3_migrates_to_v4_additively_and_old_rows_read_as_unrecorded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        {
            // A v3 database: v1 + v2 + the category columns, stamped as 3.
            let conn = create_v1(&path);
            insert_revision(&conn);
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.pragma_update(None, "user_version", 3).unwrap();
            for column in V4_COLUMNS {
                assert!(!has_column(&conn, "revisions", column));
            }
        }

        let conn = open_current(&path);
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        for table in ["revisions", "proposals"] {
            for column in V4_COLUMNS {
                assert!(has_column(&conn, table, column), "{table}.{column}");
            }
        }

        // ⭐ The migration is free: the pre-v4 row is still there, its body
        // untouched, and every new column reads back as the "not recorded"
        // sentinel rather than as something invented on its behalf.
        let (body, subject, source_type, created_at, vocab): (String, String, String, String, i64) =
            conn.query_row(
                "SELECT content_body, subject_ref, source_type, created_at, vocab_version \
                 FROM revisions WHERE id = 'R-1'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(body, "body");
        assert_eq!(subject, "");
        assert_eq!(source_type, "");
        // ⛔ `created_at` must stay empty. A migration that guessed a timestamp
        // here would be exactly the fabricated in-world time v4 forbids.
        assert_eq!(created_at, "");
        assert_eq!(vocab, 0);
    }

    #[test]
    fn v4_indexes_the_subject_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);
        assert_eq!(
            object_type(&conn, "idx_revisions_subject").as_deref(),
            Some("index")
        );
    }

    /// A local copy of the production v4 stage, for the same reason the v3 copy
    /// exists: these tests must be able to build a database at a version the
    /// production path no longer creates directly.
    const SCHEMA_V4: &str = "\
ALTER TABLE proposals ADD COLUMN subject_ref     TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN source_excerpt  TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN source_type     TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN write_mode      TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN write_reason    TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN created_at      TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN vocab_version   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE proposals ADD COLUMN prompt_version  INTEGER NOT NULL DEFAULT 0;

ALTER TABLE revisions ADD COLUMN subject_ref     TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN source_excerpt  TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN source_type     TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN write_mode      TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN write_reason    TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN created_at      TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN vocab_version   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE revisions ADD COLUMN prompt_version  INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_revisions_subject ON revisions(subject_ref);
";

    /// Build a database stamped at v4: v1 + v2 + v3 + v4, one pre-existing
    /// revision row inside it.
    fn create_v4(path: &Path) {
        let conn = create_v1(path);
        insert_revision(&conn);
        conn.execute_batch(SCHEMA_V2).unwrap();
        conn.execute_batch(SCHEMA_V3).unwrap();
        conn.execute_batch(SCHEMA_V4).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
    }

    #[test]
    fn fresh_database_has_the_turns_table_its_index_and_its_counter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);

        assert_eq!(object_type(&conn, "turns").as_deref(), Some("table"));
        assert_eq!(
            object_type(&conn, "idx_turns_session").as_deref(),
            Some("index"),
            "recent_turns walks (session, seq); without the index it scans"
        );
        for column in [
            "id",
            "session",
            "speaker",
            "kind",
            "body",
            "attempt",
            "seq",
            "created_at",
        ] {
            assert!(has_column(&conn, "turns", column), "turns.{column}");
        }

        // Ids come from a counter row, not from MAX() over the table.
        let counter: i64 = conn
            .query_row(
                "SELECT value FROM id_counters WHERE kind = 'turn'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(counter, 0);

        // `turns` is STRICT like every other table here.
        let strict: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'table' AND name = 'turns' AND sql LIKE '%STRICT%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(strict, 1);
    }

    #[test]
    fn fresh_database_has_the_source_turn_link_on_both_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_current(&path);

        for table in ["revisions", "proposals"] {
            assert!(
                has_column(&conn, table, "source_turn"),
                "v5 must add source_turn to {table}; a Lazy write learns it at \
                 intake and must carry it across the pending-gate hop"
            );
        }
    }

    #[test]
    fn existing_v4_migrates_to_v5_additively_and_old_rows_read_as_unrecorded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        {
            create_v4(&path);
            let conn = Connection::open(&path).unwrap();
            assert_eq!(user_version(&conn), 4);
            assert_eq!(object_type(&conn, "turns"), None);
            assert!(!has_column(&conn, "revisions", "source_turn"));
        }

        let conn = open_current(&path);
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        assert_eq!(object_type(&conn, "turns").as_deref(), Some("table"));

        // ⭐ Free migration: the pre-v5 row survives untouched and its new link
        // column reads back as the "not recorded" sentinel — the truth about a
        // row written before there were turns to point at.
        let (body, source_turn): (String, String) = conn
            .query_row(
                "SELECT content_body, source_turn FROM revisions WHERE id = 'R-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(body, "body");
        assert_eq!(source_turn, "");

        // The counter row must be seeded by the migration too, or the first
        // append on an upgraded database has nothing to increment.
        let counter: i64 = conn
            .query_row(
                "SELECT value FROM id_counters WHERE kind = 'turn'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(counter, 0);
    }

    #[test]
    fn migrating_v4_to_v5_is_idempotent_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        create_v4(&path);

        drop(SqliteCharacterMemoryRepository::open(&path).unwrap());
        drop(SqliteCharacterMemoryRepository::open(&path).unwrap());

        let conn = Connection::open(&path).unwrap();
        assert_eq!(user_version(&conn), SCHEMA_VERSION);
        // A second run of the stage would have tried to INSERT the counter row
        // again; one row, not two, is the proof it did not.
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM id_counters WHERE kind = 'turn'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn unsupported_future_version_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);

        assert!(matches!(
            SqliteCharacterMemoryRepository::open(&path),
            Err(StoreError::Migration(_))
        ));
        let conn = Connection::open(path).unwrap();
        assert_eq!(user_version(&conn), 99);
    }
}

#[test]
fn a_corrupt_character_column_is_reported_not_fatal() {
    // The only way to produce what a pre-spec database would hold: write a
    // clean row through the store, then edit it behind the store's back.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(
            force_write(scope("s1", "char_00000101"), "rev1"),
            fw_key("k"),
        )
        .unwrap()
        .memory
    };

    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE memories SET character = 'CH-SUWAN'", [])
            .unwrap();
    }

    // `memory()` looks a row up by id, so unlike the scope-filtered reads it
    // actually reaches the corrupt value instead of just not matching it.
    let repo = open(&path);
    let err = repo
        .memory(&mem_id)
        .expect_err("a stored id that no constructor would accept must not be returned");

    match err {
        MemoryError::Backend(message) => assert!(
            message.contains("CH-SUWAN"),
            "the failure must name the offending value so the bad row can be \
             found; got: {message}"
        ),
        other => panic!("expected a Backend failure, got {other:?}"),
    }
}
