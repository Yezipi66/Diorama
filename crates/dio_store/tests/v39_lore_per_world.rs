//! v39: the lorebook is per world.
//!
//! Two claims, and the second is the one a migration can silently get wrong:
//!
//! - Two worlds cannot read each other's chain or switches, and each hands out
//!   version numbers from 0. Before v39 there was one chain per store, so every
//!   test of a single chain passed while the page's world picker did nothing.
//! - A v38 store's one chain is given to **one** world on upgrade — the oldest —
//!   rather than being dropped or copied to all of them. Dropping loses the
//!   author's rules; copying invents a canon for worlds that never had one.

use dio_core::session::SessionId;
use dio_lorebook::lorebook::{Chapter, EnabledOverrideStore, LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

/// A one-entry world, the shape the page writes for a single rule.
fn lore(text: &str) -> Lorebook {
    Lorebook {
        chapters: vec![Chapter {
            id: "ch_world".to_owned(),
            title: "缘起".to_owned(),
            entries: vec![LoreEntry::new("e_1", "规则", text, Vec::new())],
        }],
    }
}

fn world() -> SessionId {
    SessionId::new("story_00000001")
}

fn other_world() -> SessionId {
    SessionId::new("story_00000002")
}

#[test]
fn two_worlds_have_separate_chains_and_switches() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));

    let first = repo
        .write_lorebook(&world(), &lore("甲世界的规则"), "甲", 1_000)
        .unwrap();
    let second = repo
        .write_lorebook(&other_world(), &lore("乙世界的规则"), "乙", 1_001)
        .unwrap();
    assert_eq!(first.version, 0);
    assert_eq!(
        second.version, 0,
        "each world numbers its own chain from 0; sharing the counter would let \
         one world's history claim another's version"
    );

    // 甲再写一版：只动甲的链。
    let third = repo
        .write_lorebook(&world(), &lore("甲世界改过"), "甲二", 1_002)
        .unwrap();
    assert_eq!(third.version, 1);

    let read = |session: &SessionId| {
        repo.read_lorebook(session)
            .unwrap()
            .entries()
            .next()
            .unwrap()
            .content
            .clone()
    };
    assert_eq!(read(&world()), "甲世界改过");
    assert_eq!(read(&other_world()), "乙世界的规则", "乙被甲的写入带走了");
    assert_eq!(repo.load_lore_revisions(&world()).unwrap().len(), 2);
    assert_eq!(repo.load_lore_revisions(&other_world()).unwrap().len(), 1);

    // 开关同样按世界分开：在甲关掉一条，乙读到的仍是「没动过」。
    repo.write_entry_enabled(&world(), "e_1", false).unwrap();
    assert_eq!(
        repo.read_entry_enabled(&world(), "e_1").unwrap(),
        Some(false)
    );
    assert_eq!(
        repo.read_entry_enabled(&other_world(), "e_1").unwrap(),
        None,
        "一个世界的开关不该出现在另一个世界"
    );
}

/// Build the smallest v38 database that has lore: sessions + the two lore
/// tables in their old, store-wide shape.
fn seed_v38(path: &Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let book = serde_json::to_string(&lore("旧库的唯一一条链")).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE sessions (
             session TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             last_user_message_at INTEGER,
             last_reply_at INTEGER
         ) STRICT;
         INSERT INTO sessions (session, title, created_at) VALUES
             ('story_00000007', '后来建的世界', 200),
             ('story_00000006', '最早建的世界', 100);

         CREATE TABLE lore_revisions (
             version INTEGER PRIMARY KEY,
             parent INTEGER,
             lore_json TEXT NOT NULL,
             reason TEXT NOT NULL,
             recorded_at INTEGER NOT NULL
         ) STRICT;
         CREATE INDEX lore_revisions_parent ON lore_revisions(parent);
         INSERT INTO lore_revisions (version, parent, lore_json, reason, recorded_at)
             VALUES (0, NULL, '{book}', '旧库写的', 50);

         CREATE TABLE lore_entry_enabled (
             entry_id TEXT NOT NULL PRIMARY KEY,
             enabled INTEGER NOT NULL
         ) STRICT;
         INSERT INTO lore_entry_enabled (entry_id, enabled) VALUES ('e_1', 0);

         PRAGMA user_version = 38;"
    ))
    .unwrap();
}

#[test]
fn v38_chain_belongs_to_the_oldest_world_after_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    seed_v38(&path);

    let repo = open(&path);
    let oldest = SessionId::new("story_00000006");
    let later = SessionId::new("story_00000007");

    assert_eq!(
        repo.read_lorebook(&oldest)
            .unwrap()
            .entries()
            .next()
            .unwrap()
            .content,
        "旧库的唯一一条链",
        "升级把旧链弄丢了"
    );
    assert!(
        matches!(
            repo.read_lorebook(&later),
            Err(dio_lorebook::lorebook::LoreError::NoLorebook)
        ),
        "旧链不该被复制给后来建的世界"
    );
    assert_eq!(
        repo.read_entry_enabled(&oldest, "e_1").unwrap(),
        Some(false),
        "旧开关也要跟着链走"
    );
    assert_eq!(repo.read_entry_enabled(&later, "e_1").unwrap(), None);

    // 旧链占的是最早世界的 v0；后来者自己的链仍从 0 开始。
    assert_eq!(repo.load_lore_revisions(&oldest).unwrap().len(), 1);
    let fresh = repo
        .write_lorebook(&later, &lore("后来者的规则"), "新", 300)
        .unwrap();
    assert_eq!(fresh.version, 0);
}
