//! Slice 1 / v31: the lorebook's revision chain — persistence of the world's
//! rules, now chapters and entries.
//!
//! # Scope
//!
//! Survival and version identity, not semantics. Whether a lorebook edit may be
//! applied, and who is allowed to make one, belong to the authorization layer
//! above this; what a version *means* is decided alongside the card's own
//! version chain, which this mirrors field for field.
//!
//! What only storage can answer:
//!
//! - Does a lorebook version survive a restart?
//! - Is the chain append-only in practice? The rollback design depends on every
//!   version still being there afterwards.
//! - Are version numbers the store's to hand out, not a caller's?
//! - Is the lorebook *per world*? Each session has its own chain and its own
//!   switches, so two worlds cannot read each other's rules, and each hands out
//!   version numbers from 0. Within one world it is still shared by everyone
//!   standing in the room — that is what "not per character" means here.
//! - Does an entry keep its id across an edit, so a runtime toggle still
//!   addresses it?
//! - Does a pre-v31 database migrate forward without gaining a lorebook nobody
//!   wrote?
//!
//! That last one is the one that would bite a user: an existing story must gain
//! an *empty* lorebook table. Seeding a v0 row on migration would invent a
//! world's rules at a moment nobody asked about.

use dio_core::session::SessionId;
use dio_lorebook::lorebook::{
    Chapter, EnabledOverrideStore, LoreEntry, LoreError, Lorebook, LorebookStore,
};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

/// 这些用例大多只关心「一个世界里的链」，世界 id 只是一个键。
fn sid() -> SessionId {
    SessionId::new("story_00000001")
}

/// One entry under an untitled chapter — the shape `lore set` writes.
fn lore(text: &str) -> Lorebook {
    Lorebook {
        chapters: vec![Chapter {
            id: "ch_world".to_owned(),
            title: String::new(),
            entries: vec![LoreEntry::new("lore_0001", "设定", text, Vec::new())],
        }],
    }
}

/// A two-chapter book, for the tests that need structure.
fn structured() -> Lorebook {
    Lorebook {
        chapters: vec![
            Chapter {
                id: "ch_geo".to_owned(),
                title: "地理".to_owned(),
                entries: vec![LoreEntry::new(
                    "e_1",
                    "北境",
                    "北境多山。",
                    vec!["北境".to_owned()],
                )],
            },
            Chapter {
                id: "ch_power".to_owned(),
                title: "势力".to_owned(),
                entries: vec![LoreEntry::new(
                    "e_2",
                    "魏国",
                    "魏国危在旦夕。",
                    vec!["魏国".to_owned()],
                )],
            },
        ],
    }
}

#[test]
fn a_lorebook_version_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    {
        let repo = open(&path);
        repo.write_lorebook(&sid(), &lore("魏国危在旦夕。"), "as authored", 1_000)
            .unwrap();
    }

    let repo = open(&path);
    let head = repo.read_lorebook(&sid()).unwrap();
    assert_eq!(
        head.entries().next().unwrap().content,
        "魏国危在旦夕。",
        "the world's rules did not survive a restart"
    );
    let history = repo.load_lore_revisions(&sid()).unwrap();
    assert_eq!(history[0].version, 0, "the authored version is v0");
}

#[test]
fn chapters_and_entries_round_trip_through_the_store() {
    // The whole shape, not just one string: a page renders the outline, and a
    // round trip that flattened chapters into a list would lose the author's
    // organisation without any test noticing.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &structured(), "as authored", 1_000)
        .unwrap();

    let back = repo.read_lorebook(&sid()).unwrap();
    assert_eq!(back.chapters.len(), 2);
    assert_eq!(back.chapters[0].title, "地理");
    assert_eq!(back.chapters[0].entries[0].id, "e_1");
    assert_eq!(back.chapters[0].entries[0].keys, vec!["北境".to_owned()]);
    assert_eq!(back.chapters[1].entries[0].content, "魏国危在旦夕。");
}

#[test]
fn a_lorebook_has_one_chain_not_one_per_character() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    repo.write_lorebook(&sid(), &lore("v0"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&sid(), &lore("v1"), "蜀汉北伐", 2_000)
        .unwrap();

    // The point of the assertion is its *absence* of a character argument:
    // a shared world cannot have a version per character, so the read path
    // takes none. A chain keyed by character would let two people standing in
    // the same room read different laws, and every test above would still pass.
    let history = repo.load_lore_revisions(&sid()).unwrap();
    assert_eq!(history.len(), 2, "one shared chain holds both versions");
    assert_eq!(history[0].version, 0);
    assert_eq!(history[1].version, 1);
    assert_eq!(
        history[1].parent,
        Some(0),
        "a version descends from the one it replaced"
    );
}

#[test]
fn a_second_write_appends_rather_than_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    repo.write_lorebook(&sid(), &lore("原始设定"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&sid(), &lore("改过的设定"), "作者修订", 2_000)
        .unwrap();

    // The overwrite would satisfy "the head is right" while destroying the
    // history that makes an audit and a rollback possible. Reading version 0 is
    // the assertion that the chain is append-only *in practice*, not merely by
    // convention.
    let v0 = repo
        .read_lorebook_version(&sid(), 0)
        .unwrap()
        .expect("v0 still exists");
    assert_eq!(
        v0.entries().next().unwrap().content,
        "原始设定",
        "version 0 was overwritten by version 1"
    );
}

#[test]
fn an_entry_keeps_its_id_across_an_edit() {
    // The property the runtime toggle rests on. A rewrite that minted a fresh id
    // would leave every override pointing at an entry that no longer exists —
    // and the failure is silent: the toggle simply stops doing anything.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    repo.write_lorebook(&sid(), &lore("北境多山。"), "as authored", 1_000)
        .unwrap();
    let mut edited = lore("北境多山，且常年积雪。");
    edited.chapters[0].entries[0].id = "lore_0001".to_owned();
    repo.write_lorebook(&sid(), &edited, "细化", 2_000).unwrap();

    let v1 = repo.read_lorebook(&sid()).unwrap();
    assert_eq!(v1.entries().next().unwrap().id, "lore_0001");
}

#[test]
fn the_version_number_is_the_stores_to_hand_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    let first = repo
        .write_lorebook(&sid(), &lore("a"), "as authored", 1_000)
        .unwrap();
    let second = repo
        .write_lorebook(&sid(), &lore("b"), "revision", 2_000)
        .unwrap();

    assert_eq!(first.version, 0);
    assert_eq!(
        second.version, 1,
        "the store numbered the version, not the caller"
    );
    assert_eq!(second.parent, Some(0));
}

#[test]
fn a_rollback_appends_the_restored_text_and_keeps_the_version_it_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    repo.write_lorebook(&sid(), &lore("第一版"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&sid(), &lore("第二版"), "revision", 2_000)
        .unwrap();

    let rolled = repo
        .rollback_lorebook(&sid(), 0, "回到作者原稿", 3_000)
        .unwrap();
    assert_eq!(
        rolled.version, 2,
        "a rollback is a third version, not a deletion"
    );
    assert_eq!(
        rolled.lore.entries().next().unwrap().content,
        "第一版",
        "the restored text is the target's"
    );

    // Version 1 is what the rollback undid. It must still be there: a rollback
    // that removed the version it reverted would make "what did we change our
    // minds about" unanswerable.
    let v1 = repo
        .read_lorebook_version(&sid(), 1)
        .unwrap()
        .expect("v1 survives a rollback");
    assert_eq!(v1.entries().next().unwrap().content, "第二版");
}

#[test]
fn a_rollback_to_a_version_that_does_not_exist_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &lore("only"), "as authored", 1_000)
        .unwrap();

    assert!(
        repo.rollback_lorebook(&sid(), 99, "不存在的版本", 2_000)
            .is_err(),
        "a rollback must not invent a version it was not asked for"
    );
    assert_eq!(
        repo.load_lore_revisions(&sid()).unwrap().len(),
        1,
        "a refused rollback changes nothing"
    );
}

#[test]
fn an_empty_lorebook_is_absent_rather_than_blank() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    // A project that has written no world is a real state, not an error, and it
    // must be distinguishable from a world whose entries are blank —
    // "the author wrote nothing" and "the author wrote emptiness" are not the
    // same world.
    assert_eq!(
        repo.read_lorebook(&sid()).unwrap_err(),
        LoreError::NoLorebook,
        "an unwritten world reads as absent"
    );
    assert!(repo.load_lore_revisions(&sid()).unwrap().is_empty());
}

#[test]
fn a_book_of_blank_entries_is_refused_rather_than_stored() {
    // `Lorebook::is_empty` exists so a project with no world renders as no
    // world. A write that stored a blank book would put it on the chain and make
    // "the author wrote emptiness" a state the store claims happened.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    assert_eq!(
        repo.write_lorebook(&sid(), &lore("   "), "blank", 1_000)
            .unwrap_err(),
        LoreError::Empty,
        "a blank world is refused"
    );
    assert_eq!(
        repo.read_lorebook(&sid()).unwrap_err(),
        LoreError::NoLorebook,
        "a refused write leaves the chain empty"
    );
}

/// ── The runtime `enabled` override ──────────────────────────────────────────

#[test]
fn an_absent_override_reads_as_enabled() {
    // The migration path and the common case are the same: a book nobody has
    // touched is entirely on, and no row has to be invented to say so.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    assert_eq!(
        repo.read_entry_enabled(&sid(), "e_1").unwrap(),
        None,
        "an entry nobody toggled has no override"
    );
    assert!(
        repo.load_entry_enabled(&sid()).unwrap().is_empty(),
        "an untouched book has an empty override map"
    );
}

#[test]
fn a_toggle_survives_a_restart_and_a_rollback() {
    // The two properties the separate table exists for. A restart is the ordinary
    // case; the rollback is the one a chain-stored flag would fail, because a
    // restored version would carry the state of the version it restored — and
    // the author's switch is not a fact about a version.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &structured(), "as authored", 1_000)
        .unwrap();
    repo.write_entry_enabled(&sid(), "e_1", false).unwrap();

    let reopened = open(&path);
    assert_eq!(
        reopened.read_entry_enabled(&sid(), "e_1").unwrap(),
        Some(false)
    );

    reopened
        .rollback_lorebook(&sid(), 0, "回到作者原稿", 2_000)
        .unwrap();
    assert_eq!(
        reopened.read_entry_enabled(&sid(), "e_1").unwrap(),
        Some(false),
        "a rollback must not lose the author's switches"
    );
}

#[test]
fn a_toggle_does_not_move_the_version_number() {
    // The whole reason `enabled` is not in the chain: a switch is not an edit,
    // and a version recorded for it would put "author toggled 地理 off" beside
    // "author rewrote 地理" in the one list that answers what changed.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &structured(), "as authored", 1_000)
        .unwrap();
    repo.write_entry_enabled(&sid(), "e_1", false).unwrap();
    repo.write_entry_enabled(&sid(), "e_1", true).unwrap();
    repo.write_entry_enabled(&sid(), "e_2", false).unwrap();

    assert_eq!(
        repo.load_lore_revisions(&sid()).unwrap().len(),
        1,
        "toggles are not versions"
    );
    assert_eq!(
        repo.load_entry_enabled(&sid()).unwrap().len(),
        2,
        "one row per entry toggled, not one per click"
    );
}

#[test]
fn a_toggle_is_keyed_by_entry_id_so_an_edit_does_not_lose_it() {
    // The store's half of the id-stability contract: the override is a fact
    // about an entry, and an entry that keeps its id across an edit is the same
    // entry, so the switch still applies.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &structured(), "as authored", 1_000)
        .unwrap();
    repo.write_entry_enabled(&sid(), "e_1", false).unwrap();

    let mut edited = structured();
    edited.chapters[0].entries[0].content = "北境多山，且常年积雪。".to_owned();
    repo.write_lorebook(&sid(), &edited, "细化", 2_000).unwrap();

    assert_eq!(repo.read_entry_enabled(&sid(), "e_1").unwrap(), Some(false));
    assert_eq!(
        repo.read_entry_enabled(&sid(), "e_2").unwrap(),
        None,
        "an entry nobody toggled is untouched"
    );
}

#[test]
fn a_pre_v31_database_gains_the_new_shape_and_no_invented_world() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    // Build a pre-v31 database the way an existing installation has one: at the
    // previous version, holding the old shape of the world.
    {
        let _repo = open(&path);
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE IF EXISTS lore_revisions;
             CREATE TABLE lore_revisions (
                 version     INTEGER PRIMARY KEY,
                 parent      INTEGER,
                 canon       TEXT    NOT NULL,
                 rules       TEXT,
                 reason      TEXT    NOT NULL,
                 recorded_at INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX lore_revisions_parent ON lore_revisions(parent);
             INSERT INTO lore_revisions (version, parent, canon, rules, reason, recorded_at)
             VALUES (0, NULL, '旧世界的法则', NULL, 'as authored', 1000);
             PRAGMA user_version = 30;",
        )
        .unwrap();
    }

    // Reopen: the migration runs and the current version is written again.
    let repo = open(&path);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);

    // The old chain is gone rather than carried over: mapping `canon`/`rules` to
    // chapters and entries would invent ids, names and keys nobody chose, and
    // would put a book the author never wrote on screen. An empty chain is the
    // honest outcome — the author writes v0 again.
    assert!(
        repo.load_lore_revisions(&sid()).unwrap().is_empty(),
        "a pre-v31 chain is not carried into the new shape"
    );
    assert_eq!(
        repo.read_lorebook(&sid()).unwrap_err(),
        LoreError::NoLorebook
    );

    // The new shape works immediately.
    let written = repo
        .write_lorebook(&sid(), &lore("新的法则"), "as authored", 2_000)
        .unwrap();
    assert_eq!(written.version, 0);
    assert_eq!(
        repo.read_lorebook(&sid())
            .unwrap()
            .entries()
            .next()
            .unwrap()
            .content,
        "新的法则"
    );
}

#[test]
fn a_v31_database_is_not_rebuilt_on_open() {
    // The fast path's own guarantee: an up-to-date database is not rewritten.
    // A rebuild on every open would drop the chain of every user, every launch.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&sid(), &lore("魏国危在旦夕。"), "as authored", 1_000)
        .unwrap();
    drop(repo);

    let repo = open(&path);
    assert_eq!(
        repo.load_lore_revisions(&sid()).unwrap().len(),
        1,
        "an up-to-date database keeps its chain"
    );
}
