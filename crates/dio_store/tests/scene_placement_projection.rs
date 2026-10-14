//! The placement read a scene tree is projected from.
//!
//! # Scope
//!
//! `character_placements` is a reader, not a writer and not a second copy of
//! the position. It exists because something has to hand "where is everybody"
//! to a caller that is building a hierarchy rather than comparing two
//! positions, and a hierarchy needs the *raw* columns, not a `CharacterPosition`.
//!
//! The questions storage alone can answer:
//!
//! - Do two characters in different places come back as two rows, each with its
//!   own realm/zone/scene/detail?
//! - Is the result ordered, so a renderer can treat an id as a stable key?
//! - Does a row for another session stay out of this session's answer?
//! - Does "no detail" come back as empty rather than as a detail node the tree
//!   would then be obliged to draw?
//!
//! That last one is the one a projection gets wrong. `CharacterPosition`'s
//! constructor substitutes `"realm"`/`"zone"`/`"scene"` for empty columns,
//! which is right for a reader that needs a usable position and wrong for a
//! reader that has to answer "does this character have a location at all".
//! Building a tree over the placeholders shows a real place called "realm" and
//! counts as a location a character is at.

use dio_core::session::{CharacterId, SessionId};
use dio_store::{sqlite::CharacterPlacement, SqliteCharacterMemoryRepository};

const SWORD: &str = "char_00000101";
const LANTERN: &str = "char_00000102";
const MOTH: &str = "char_00000103";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn place(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &str,
    realm: &str,
    zone: &str,
    scene: &str,
    detail: Option<&str>,
) {
    let mut position = dio_core::session::position::CharacterPosition::new(realm, zone, scene);
    if let Some(detail) = detail {
        position = position.with_detail(detail);
    }
    repo.save_character_state(session, &CharacterId::new(character), Some(&position), None)
        .expect("position is stored");
}

#[test]
fn two_characters_in_different_places_come_back_as_two_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    let session = SessionId::new("s1");

    place(
        &repo,
        &session,
        SWORD,
        "终南",
        "山门",
        "后山石阶",
        Some("石阶顶"),
    );
    place(&repo, &session, LANTERN, "终南", "山门", "藏经阁", None);
    place(
        &repo,
        &session,
        MOTH,
        "东海",
        "渡口",
        "旧船坞",
        Some("船底"),
    );

    let rows = repo.character_placements(&session).expect("readable");

    assert_eq!(
        rows.len(),
        3,
        "one row per character with a stored position"
    );

    let sword = rows
        .iter()
        .find(|p| p.character.as_str() == SWORD)
        .expect("the sword character is present");
    assert_eq!(sword.realm, "终南");
    assert_eq!(sword.zone, "山门");
    assert_eq!(sword.scene, "后山石阶");
    assert_eq!(sword.detail, "石阶顶");

    let lantern = rows
        .iter()
        .find(|p| p.character.as_str() == LANTERN)
        .expect("the lantern character is present");
    assert_eq!(lantern.scene, "藏经阁");
    assert_eq!(
        lantern.realm, "终南",
        "a character only at a scene still belongs to its realm"
    );
    assert_eq!(
        lantern.detail, "",
        "no detail stays empty rather than becoming a placeholder node"
    );

    let moth = rows
        .iter()
        .find(|p| p.character.as_str() == MOTH)
        .expect("the moth character is present");
    assert_eq!(moth.realm, "东海", "a different realm is a different row");
    assert_eq!(moth.detail, "船底");
}

#[test]
fn the_result_is_ordered_by_character_so_an_id_is_a_stable_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    let session = SessionId::new("s1");

    // Written in a deliberately scrambled order.
    for character in [MOTH, SWORD, LANTERN] {
        place(&repo, &session, character, "终南", "山门", "后山石阶", None);
    }

    let first = repo.character_placements(&session).expect("first read");
    let second = repo.character_placements(&session).expect("second read");

    let ids: Vec<&str> = first.iter().map(|p| p.character.as_str()).collect();
    assert_eq!(
        ids,
        vec![SWORD, LANTERN, MOTH],
        "ordered by character id, not by insertion"
    );
    assert_eq!(first, second, "unchanged data reads back identically");
}

#[test]
fn another_sessions_placements_are_not_in_this_answer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));

    place(
        &repo,
        &SessionId::new("s1"),
        SWORD,
        "终南",
        "山门",
        "后山石阶",
        None,
    );
    place(
        &repo,
        &SessionId::new("s2"),
        LANTERN,
        "东海",
        "渡口",
        "旧船坞",
        None,
    );

    let first = repo
        .character_placements(&SessionId::new("s1"))
        .expect("s1 reads");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].character.as_str(), SWORD);

    let second = repo
        .character_placements(&SessionId::new("s2"))
        .expect("s2 reads");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].character.as_str(), LANTERN);
}

#[test]
fn a_session_that_has_never_been_played_reads_as_empty_not_as_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    place(
        &repo,
        &SessionId::new("s1"),
        SWORD,
        "终南",
        "山门",
        "后山石阶",
        None,
    );

    let rows = repo
        .character_placements(&SessionId::new("never-played"))
        .expect("an unplayed session is not a failure");
    assert!(rows.is_empty(), "no rows, and no invented ones");
}

#[test]
fn a_character_stored_without_a_position_reads_back_blank_not_fabricated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    let session = SessionId::new("s1");

    // A health-only write: the row exists, every position column is empty.
    repo.save_character_state(
        &session,
        &CharacterId::new(SWORD),
        None,
        Some(dio_core::session::position::HealthStatus::Injured),
    )
    .expect("health is stored");

    let rows = repo.character_placements(&session).expect("readable");
    let row: &CharacterPlacement = &rows[0];
    assert_eq!(row.character.as_str(), SWORD);
    assert_eq!(row.realm, "");
    assert_eq!(row.zone, "");
    assert_eq!(row.scene, "");
    assert_eq!(row.detail, "");
}

#[test]
fn a_moved_character_reads_back_at_where_it_is_now() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    let session = SessionId::new("s1");

    place(
        &repo,
        &session,
        SWORD,
        "终南",
        "山门",
        "后山石阶",
        Some("石阶顶"),
    );
    place(
        &repo,
        &session,
        SWORD,
        "终南",
        "山门",
        "藏经阁",
        Some("梁上"),
    );

    let rows = repo.character_placements(&session).expect("readable");
    assert_eq!(
        rows.len(),
        1,
        "a move replaces the row, it does not add one"
    );
    assert_eq!(rows[0].scene, "藏经阁");
    assert_eq!(rows[0].detail, "梁上");
}

/// A move that carries no detail keeps the previous one, because
/// `save_character_state` preserves every position column the incoming
/// position does not mention.
///
/// This is recorded rather than asserted-as-correct: it is the *writer's*
/// rule, and the reader's only obligation is to report the stored row without
/// embellishing it. A tree built on these rows will show the stale detail as a
/// detail node under the new scene until a write clears it — a question for the
/// move path, not something this reader may paper over by inventing a value.
#[test]
fn a_detail_is_kept_until_a_write_replaces_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = open(&dir.path().join("memory.db"));
    let session = SessionId::new("s1");

    place(
        &repo,
        &session,
        SWORD,
        "终南",
        "山门",
        "后山石阶",
        Some("石阶顶"),
    );
    place(&repo, &session, SWORD, "终南", "山门", "藏经阁", None);

    let rows = repo.character_placements(&session).expect("readable");
    assert_eq!(rows[0].scene, "藏经阁");
    assert_eq!(
        rows[0].detail, "石阶顶",
        "the stored detail is reported as it is on disk, not as it should be"
    );
}
