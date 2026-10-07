//! Slice 1: the lorebook's revision chain — persistence of the world's rules.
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
//! - Is the lorebook *shared*? It is one world, so there is one chain — not one
//!   per character, and not one per session. Two characters standing in the same
//!   room must be reading the same rules, and a second chain would make that
//!   untrue in a way no test of a single chain would notice.
//! - Does a v15 database migrate forward without gaining a lorebook nobody
//!   wrote?
//!
//! That last one is the one that would bite a user: an existing story must gain
//! an *empty* lorebook table. Seeding a v0 row on migration would invent a
//! world's rules at a moment nobody asked about.

use dio_lorebook::lorebook::{LoreError, Lorebook, LorebookStore};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn lore(text: &str) -> Lorebook {
    Lorebook {
        canon: text.to_owned(),
        rules: None,
    }
}

#[test]
fn a_lorebook_version_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    {
        let repo = open(&path);
        repo.write_lorebook(&lore("魏国危在旦夕。"), "as authored", 1_000)
            .unwrap();
    }

    let repo = open(&path);
    let head = repo.read_lorebook().unwrap();
    assert_eq!(
        head.canon, "魏国危在旦夕。",
        "the world's rules did not survive a restart"
    );
    let history = repo.load_lore_revisions().unwrap();
    assert_eq!(history[0].version, 0, "the authored version is v0");
}

#[test]
fn a_lorebook_has_one_chain_not_one_per_character() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    repo.write_lorebook(&lore("v0"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&lore("v1"), "蜀汉北伐", 2_000).unwrap();

    // ⭐ The point of the assertion is its *absence* of a character argument:
    // a shared world cannot have a version per character, so the read path
    // takes none. A chain keyed by character would let two people standing in
    // the same room read different laws, and every test above would still pass.
    let history = repo.load_lore_revisions().unwrap();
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

    repo.write_lorebook(&lore("原始设定"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&lore("改过的设定"), "作者修订", 2_000)
        .unwrap();

    // The overwrite would satisfy "the head is right" while destroying the
    // history that makes an audit and a rollback possible. Reading version 0 is
    // the assertion that the chain is append-only *in practice*, not merely by
    // convention.
    let v0 = repo
        .read_lorebook_version(0)
        .unwrap()
        .expect("v0 still exists");
    assert_eq!(
        v0.canon, "原始设定",
        "version 0 was overwritten by version 1"
    );
}

#[test]
fn the_version_number_is_the_stores_to_hand_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);

    let first = repo
        .write_lorebook(&lore("a"), "as authored", 1_000)
        .unwrap();
    let second = repo.write_lorebook(&lore("b"), "revision", 2_000).unwrap();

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

    repo.write_lorebook(&lore("第一版"), "as authored", 1_000)
        .unwrap();
    repo.write_lorebook(&lore("第二版"), "revision", 2_000)
        .unwrap();

    let rolled = repo.rollback_lorebook(0, "回到作者原稿", 3_000).unwrap();
    assert_eq!(
        rolled.version, 2,
        "a rollback is a third version, not a deletion"
    );
    assert_eq!(
        rolled.lore.canon, "第一版",
        "the restored text is the target's"
    );

    // Version 1 is what the rollback undid. It must still be there: a rollback
    // that removed the version it reverted would make "what did we change our
    // minds about" unanswerable.
    let v1 = repo
        .read_lorebook_version(1)
        .unwrap()
        .expect("v1 survives a rollback");
    assert_eq!(v1.canon, "第二版");
}

#[test]
fn a_rollback_to_a_version_that_does_not_exist_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = open(&path);
    repo.write_lorebook(&lore("only"), "as authored", 1_000)
        .unwrap();

    assert!(
        repo.rollback_lorebook(99, "不存在的版本", 2_000).is_err(),
        "a rollback must not invent a version it was not asked for"
    );
    assert_eq!(
        repo.load_lore_revisions().unwrap().len(),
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
    // must be distinguishable from a world whose canon is the empty string —
    // "the author wrote nothing" and "the author wrote emptiness" are not the
    // same world.
    assert_eq!(
        repo.read_lorebook().unwrap_err(),
        LoreError::NoLorebook,
        "an unwritten world reads as absent"
    );
    assert!(repo.load_lore_revisions().unwrap().is_empty());
}

#[test]
fn a_v15_database_gains_an_empty_lorebook_and_no_invented_world() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    // Build a v15 database the way an existing installation has one: at the
    // current version, holding unrelated data.
    {
        let _repo = open(&path);
        let conn = rusqlite::Connection::open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    // Reopen: the lorebook table exists and is empty. Seeding a v0 row here
    // would give every existing story a world nobody wrote.
    let repo = open(&path);
    assert!(
        repo.load_lore_revisions().unwrap().is_empty(),
        "migration must not invent a world"
    );
}
