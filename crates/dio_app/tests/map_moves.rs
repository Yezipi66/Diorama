//! Answering a character's request to move somewhere.
//!
//! The module is shared by the CLI's `/map approve` and the desktop app's
//! approval button, so these tests are about the shared behaviour: the place
//! is created, and the character goes into it.

use dio_app::map_moves::{approve_move, MoveOutcome, NotMovedReason};
use dio_core::session::SessionId;
use dio_store::SqliteCharacterMemoryRepository;

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("m.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).expect("the store opens");
    dio_core::transcript::TranscriptStore::ensure_session(
        &mut repo,
        &SessionId::new("s1"),
        "世界 s1",
    )
    .expect("the world is written");
    repo.insert_map_state("s1", 1, "realm_root", None, "世界1", None, "tmpl")
        .expect("the realm is written");
    (repo, dir)
}

#[test]
fn approving_a_move_creates_the_place() {
    let (repo, _dir) = repo();

    let outcome = approve_move(&repo, "s1", 7, "冥界/渡口/石阶", "char_00000003")
        .expect("it approves");

    match outcome {
        MoveOutcome::Moved {
            scene_id,
            character,
            position,
        } => {
            assert_eq!(character, "char_00000003");
            assert_eq!(position.scene.as_str(), "石阶");
            assert_eq!(position.zone.as_str(), "渡口");
            // The scene is on the map, under a zone that was created with it.
            let scene = repo
                .load_map_state("s1", &scene_id)
                .expect("it reads")
                .expect("the scene is on the map");
            assert_eq!(scene.name, "石阶");
            let zone = repo
                .load_map_state("s1", &scene.parent_id)
                .expect("it reads")
                .expect("the zone is on the map");
            assert_eq!(zone.name, "渡口");
        }
        other => panic!("the character moved: {other:?}"),
    }
}

#[test]
fn approving_a_move_twice_creates_one_place() {
    let (repo, _dir) = repo();

    let first = approve_move(&repo, "s1", 7, "冥界/渡口/石阶", "char_00000003")
        .expect("it approves");
    let second = approve_move(&repo, "s1", 9, "冥界/渡口/石阶", "char_00000003")
        .expect("it approves");

    let id = |o: &MoveOutcome| match o {
        MoveOutcome::Moved { scene_id, .. } => scene_id.clone(),
        other => panic!("moved: {other:?}"),
    };
    assert_eq!(id(&first), id(&second), "the same place is the same node");

    let zones = repo
        .list_map_children("s1", "realm_root")
        .expect("it lists");
    assert_eq!(zones.len(), 1, "{zones:?}");
}

#[test]
fn a_path_that_cannot_be_read_moves_nobody() {
    let (repo, _dir) = repo();

    let outcome = approve_move(&repo, "s1", 7, "冥界/渡口", "char_00000003").expect("it approves");

    match outcome {
        MoveOutcome::NotMoved { reason } => {
            assert_eq!(reason, NotMovedReason::UnreadablePath);
        }
        other => panic!("nobody moved: {other:?}"),
    }
    // And nothing was created.
    let zones = repo
        .list_map_children("s1", "realm_root")
        .expect("it lists");
    assert!(zones.is_empty(), "{zones:?}");
}

#[test]
fn a_move_by_someone_who_is_not_a_character_still_creates_the_place() {
    // The user approved a place. A place they approved does not disappear
    // because the character who asked has left the session.
    let (repo, _dir) = repo();

    let outcome = approve_move(&repo, "s1", 7, "冥界/渡口/石阶", "not-a-character-id")
        .expect("it approves");

    match outcome {
        MoveOutcome::NotMoved { reason } => {
            assert_eq!(reason, NotMovedReason::NoSuchCharacter);
        }
        other => panic!("nobody moved: {other:?}"),
    }
    let zones = repo
        .list_map_children("s1", "realm_root")
        .expect("it lists");
    assert_eq!(zones.len(), 1, "the place was still created: {zones:?}");
}
