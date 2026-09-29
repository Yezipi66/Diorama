//! Slice 3: role-world persistence — a character's own understanding of the
//! world's rules.
//!
//! # What this is, and why it is not a character state
//!
//! `CharacterState` holds what the **system** observes: where someone is, how
//! hurt they are, what they feel. Those are facts, and another character
//! standing in the room would agree about them.
//!
//! A role-world holds what **one character has worked out** about the rules of
//! the world it is in. It is a conclusion, not an observation: it can be wrong,
//! two characters can disagree about the same rule, and it is produced by the
//! model rather than by the engine. Putting it in `CharacterState` would put a
//! subjective reading next to the coordinates, where everything in that table
//! is a fact somebody else could check.
//!
//! It therefore lives in its own table, keyed like the state is.
//!
//! # Why the key is (session, character)
//!
//! The first draft of the design keyed this by `character` alone. That is wrong,
//! and the reason is the same reason the lorebook is keyed by nothing: a
//! character's understanding is a product of what happened to *them*, and the
//! same character in a different story has lived a different life. A soldier who
//! watched their city fall holds a different view of the war from the one who
//! never left home — and those are two sessions, not two versions of one view.
//! Keyed by character alone, the second story would inherit the first's
//! conclusions, and a resumed session would be indistinguishable from a new one.
//!
//! # No history
//!
//! A role-world is current state, not a record. Each regeneration overwrites the
//! content and increments the version. What a character used to believe is kept
//! by the memory system, which is where the evidence for it already lives —
//! keeping a second copy here would be a history nobody queries and that can
//! disagree with the memories it was derived from.

use dio_core::session::{CharacterId, SessionId};
use dio_lorebook::roleworld::{RoleWorldSource, RoleWorldStore};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use std::path::Path;

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn scope(session: &str, character: &str) -> (SessionId, CharacterId) {
    (SessionId::new(session), CharacterId::new(character))
}

#[test]
fn a_role_world_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let (s, c) = scope("s1", "char_00000001");

    {
        let repo = open(&path);
        repo.write_role_world(
            &s,
            &c,
            "我知道魏国撑不了多久。",
            RoleWorldSource::Initial,
            1_000,
        )
        .unwrap();
    }

    let repo = open(&path);
    let rw = repo
        .read_role_world(&s, &c)
        .unwrap()
        .expect("the character's understanding did not survive a restart");
    assert_eq!(rw.content, "我知道魏国撑不了多久。");
    assert_eq!(rw.version, 0, "the first understanding is v0");
}

#[test]
fn two_characters_hold_different_understandings_of_the_same_rule() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let s = SessionId::new("s1");

    // ⭐ This is the reason role-world is not derived from the lorebook on
    // read: two people in one room can read the same rule and conclude
    // different things. A design that made the lorebook the only input would
    // have them agree, which is the opposite of what a character is for.
    repo.write_role_world(
        &s,
        &CharacterId::new("char_00000001"),
        "蜀汉必胜。",
        RoleWorldSource::Initial,
        1_000,
    )
    .unwrap();
    repo.write_role_world(
        &s,
        &CharacterId::new("char_00000002"),
        "蜀汉必败。",
        RoleWorldSource::Initial,
        1_000,
    )
    .unwrap();

    let a = repo
        .read_role_world(&s, &CharacterId::new("char_00000001"))
        .unwrap()
        .unwrap();
    let b = repo
        .read_role_world(&s, &CharacterId::new("char_00000002"))
        .unwrap()
        .unwrap();
    assert_ne!(
        a.content, b.content,
        "one character's belief is not another's"
    );
}

#[test]
fn the_same_character_in_two_stories_holds_two_understandings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let c = CharacterId::new("char_00000001");

    // ⭐ The case the single-column key got wrong. A soldier who watched the
    // city fall and one who never left home are the same character in two
    // stories; keyed by character alone, the second would inherit the first's
    // conclusion, and no test of a single chain would notice.
    repo.write_role_world(
        &SessionId::new("story_one"),
        &c,
        "我亲眼看着城破了，没有人能赢。",
        RoleWorldSource::Initial,
        1_000,
    )
    .unwrap();
    repo.write_role_world(
        &SessionId::new("story_two"),
        &c,
        "前线还在，人心没散。",
        RoleWorldSource::Initial,
        1_000,
    )
    .unwrap();

    let one = repo
        .read_role_world(&SessionId::new("story_one"), &c)
        .unwrap()
        .unwrap();
    let two = repo
        .read_role_world(&SessionId::new("story_two"), &c)
        .unwrap()
        .unwrap();
    assert_ne!(
        one.content, two.content,
        "a story is not shared: the same character lives a different life in each"
    );
}

#[test]
fn regenerating_replaces_the_understanding_and_counts_up() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let (s, c) = scope("s1", "char_00000001");

    let first = repo
        .write_role_world(&s, &c, "我以为会赢。", RoleWorldSource::Initial, 1_000)
        .unwrap();
    let second = repo
        .write_role_world(
            &s,
            &c,
            "我错了，蜀汉必败。",
            RoleWorldSource::Periodic,
            60_000,
        )
        .unwrap();

    assert_eq!(first.version, 0);
    assert_eq!(second.version, 1, "the counter is the store's to advance");
    let current = repo.read_role_world(&s, &c).unwrap().unwrap();
    assert_eq!(
        current.content, "我错了，蜀汉必败。",
        "the newer reading is current"
    );
    assert_eq!(current.source, RoleWorldSource::Periodic);
}

#[test]
fn a_character_who_has_formed_no_view_reads_as_absent() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let (s, c) = scope("s1", "char_00000001");

    // ⭐ Absent is not blank. "This character has not yet worked anything out"
    // and "this character has worked out nothing" are different states, and
    // only the first is one a caller can act on — the second is a claim about
    // the world that nobody made.
    assert!(repo.read_role_world(&s, &c).unwrap().is_none());
    // And a blank write is refused rather than stored: writing "" would be the
    // engine asserting a view nobody holds.
    assert!(repo
        .write_role_world(&s, &c, "   ", RoleWorldSource::Initial, 1_000)
        .is_err());
}

#[test]
fn a_migration_invents_nobody_a_view() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    {
        let _repo = open(&path);
        let conn = rusqlite::Connection::open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    let repo = open(&path);
    let (s, c) = scope("s1", "char_00000001");
    assert!(
        repo.read_role_world(&s, &c).unwrap().is_none(),
        "an existing story must gain an empty role-world, not a seeded opinion"
    );
}
