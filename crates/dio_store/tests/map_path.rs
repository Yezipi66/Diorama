//! Resolving a position to a place on the map, and putting missing places on it.
//!
//! The shape under test is a real tree: a realm seeded the way a world seeds
//! it, a zone under it, a scene under that. A position names three strings and
//! the question is whether those three strings name nodes on that tree.

use dio_core::session::position::CharacterPosition;
use dio_core::session::SessionId;
use dio_store::map_path::{
    ensure_path, resolve_path, MapPath, LAYER_REALM, LAYER_SCENE, LAYER_ZONE, REALM_ROOT_ID,
};
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("the store opens")
}

/// Create the `sessions` row the map's foreign key needs.
///
/// Since v27 `map_states.session` references `sessions(session)`, so a map
/// write requires the world to exist. That is not a new ceremony — it is what
/// the foreign key was always for.
fn ensure_world(repo: &mut SqliteCharacterMemoryRepository, session: &str) {
    dio_core::transcript::TranscriptStore::ensure_session(
        repo,
        &SessionId::new(session),
        &format!("世界 {session}"),
    )
    .expect("the world is written");
}

fn pos(realm: &str, zone: &str, scene: &str) -> CharacterPosition {
    CharacterPosition::new(realm, zone, scene)
}

fn seed_realm(repo: &SqliteCharacterMemoryRepository, session: &str, name: &str) {
    repo.insert_map_state(
        session,
        LAYER_REALM,
        REALM_ROOT_ID,
        None,
        name,
        None,
        "tmpl",
    )
    .expect("the realm is written");
}

fn seed_zone(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    id: &str,
    realm: &str,
    name: &str,
) {
    repo.insert_map_state(session, LAYER_ZONE, id, Some(realm), name, None, "tmpl")
        .expect("the zone is written");
}

fn seed_scene(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    id: &str,
    zone: &str,
    name: &str,
) {
    repo.insert_map_state(session, LAYER_SCENE, id, Some(zone), name, None, "tmpl")
        .expect("the scene is written");
}

#[test]
fn a_position_on_the_map_resolves_to_its_three_nodes() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");
    seed_scene(&repo, "s1", "map_s1", "map_z1", "石阶");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口", "石阶")).expect("it resolves");

    match resolved {
        MapPath::Complete {
            realm_id,
            zone_id,
            scene_id,
        } => {
            assert_eq!(realm_id, REALM_ROOT_ID);
            assert_eq!(zone_id, "map_z1");
            assert_eq!(scene_id, "map_s1");
        }
        other => panic!("the path is complete, not {other:?}"),
    }
}

#[test]
fn the_realm_is_the_worlds_own_whatever_the_character_calls_it() {
    // The world's realm is named after the world ("世界1"); the character calls
    // it "冥界". The path still resolves, because there is one realm per
    // world and the character's word for it is not a row.
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");
    seed_scene(&repo, "s1", "map_s1", "map_z1", "石阶");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口", "石阶")).expect("it resolves");
    assert!(resolved.is_complete(), "{resolved:?}");
}

#[test]
fn a_zone_that_is_not_on_the_map_is_the_missing_layer() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口", "石阶")).expect("it resolves");

    match resolved {
        MapPath::Missing {
            missing_layer,
            missing_name,
            parent_id,
        } => {
            assert_eq!(missing_layer, LAYER_ZONE);
            assert_eq!(missing_name, "渡口");
            assert_eq!(parent_id, REALM_ROOT_ID);
        }
        other => panic!("the zone is missing, not {other:?}"),
    }
}

#[test]
fn a_scene_whose_zone_exists_but_which_does_not_is_the_missing_layer() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口", "石阶")).expect("it resolves");

    match resolved {
        MapPath::Missing {
            missing_layer,
            missing_name,
            parent_id,
        } => {
            assert_eq!(missing_layer, LAYER_SCENE);
            assert_eq!(missing_name, "石阶");
            assert_eq!(parent_id, "map_z1");
        }
        other => panic!("the scene is missing, not {other:?}"),
    }
}

#[test]
fn a_near_miss_is_a_miss() {
    // "渡口边" is not "渡口". A fuzzy match would put the character in the
    // wrong place and grow a second name for one place.
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");
    seed_scene(&repo, "s1", "map_s1", "map_z1", "石阶");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口边", "石阶")).expect("it resolves");
    assert!(!resolved.is_complete(), "{resolved:?}");
}

#[test]
fn a_world_with_no_map_at_all_is_missing_its_realm() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    let resolved = resolve_path(&repo, "s1", &pos("冥界", "渡口", "石阶")).expect("it resolves");

    match resolved {
        MapPath::Missing {
            missing_layer,
            parent_id,
            ..
        } => {
            assert_eq!(missing_layer, LAYER_REALM);
            assert!(parent_id.is_empty(), "a missing realm has no parent");
        }
        other => panic!("the realm is missing, not {other:?}"),
    }
}

#[test]
fn ensuring_a_path_creates_only_what_is_absent() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");

    let scene_id =
        ensure_path(&repo, "s1", &pos("冥界", "渡口", "石阶"), 7).expect("it is ensured");

    // The scene was created under the zone that was already there.
    let scene = repo
        .load_map_state("s1", &scene_id)
        .expect("it reads")
        .expect("the scene is on the map");
    assert_eq!(scene.name, "石阶");
    assert_eq!(scene.parent_id, "map_z1");
    // And the zone was not created a second time.
    let zones = repo
        .list_map_children("s1", REALM_ROOT_ID)
        .expect("it lists");
    assert_eq!(zones.len(), 1, "{zones:?}");
}

#[test]
fn ensuring_a_path_creates_the_layers_underneath_it_too() {
    // A scene cannot hang under a zone that does not exist, so approving a
    // path creates the zone as well.
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");

    let scene_id =
        ensure_path(&repo, "s1", &pos("冥界", "渡口", "石阶"), 7).expect("it is ensured");

    let scene = repo
        .load_map_state("s1", &scene_id)
        .expect("it reads")
        .expect("the scene is on the map");
    let zone = repo
        .load_map_state("s1", &scene.parent_id)
        .expect("it reads")
        .expect("the zone is on the map");
    assert_eq!(zone.name, "渡口");
    assert_eq!(zone.parent_id, REALM_ROOT_ID);
    assert_eq!(scene.name, "石阶");
}

#[test]
fn ensuring_a_path_twice_does_not_duplicate_anything() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");

    let first = ensure_path(&repo, "s1", &pos("冥界", "渡口", "石阶"), 7).expect("it is ensured");
    let second = ensure_path(&repo, "s1", &pos("冥界", "渡口", "石阶"), 9).expect("it is ensured");

    assert_eq!(first, second, "the same place is the same node");
    let zones = repo
        .list_map_children("s1", REALM_ROOT_ID)
        .expect("it lists");
    assert_eq!(zones.len(), 1, "{zones:?}");
    let scenes = repo
        .list_map_children("s1", &zones[0].id)
        .expect("it lists");
    assert_eq!(scenes.len(), 1, "{scenes:?}");
}

#[test]
fn the_map_of_one_world_is_not_the_map_of_another() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    seed_realm(&repo, "s1", "世界1");
    seed_zone(&repo, "s1", "map_z1", REALM_ROOT_ID, "渡口");
    seed_scene(&repo, "s1", "map_s1", "map_z1", "石阶");

    let resolved = resolve_path(&repo, "s2", &pos("冥界", "渡口", "石阶")).expect("it resolves");
    assert!(!resolved.is_complete(), "{resolved:?}");
}

#[test]
fn a_pending_change_carries_its_kind_and_its_author() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    let id = repo
        .add_pending_map_change(
            "s1",
            LAYER_SCENE,
            "add",
            Some("map_z1"),
            "岸边",
            Some("角色要去那里"),
            "move",
            "char_00000003",
        )
        .expect("it is queued");

    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    let row = pending
        .iter()
        .find(|p| p.id == id)
        .expect("the row is there");
    assert_eq!(row.kind, "move");
    assert_eq!(row.requested_by, "char_00000003");
    assert_eq!(row.name, "岸边");
}

#[test]
fn a_map_proposal_has_no_author() {
    let dir = tempdir();
    let path = dir.join("m.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    repo.add_pending_map_change(
        "s1",
        LAYER_ZONE,
        "add",
        Some(REALM_ROOT_ID),
        "洛阳",
        Some("第二主城"),
        "map",
        "",
    )
    .expect("it is queued");

    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "map");
    assert!(pending[0].requested_by.is_empty());
}

/// A directory no other run is using.
///
/// `pid + counter` alone does not give that: the counter restarts at zero in
/// every process, and a process id is reused. A rerun that happened to land on
/// the same pid found the previous run's `m.db` still there and counted two
/// pending proposals where the test expected one — `a_map_proposal_has_no_author`
/// red for a reason that has nothing to do with map proposals.
///
/// The nanosecond stamp makes the name unique across runs; the `remove_dir_all`
/// is belt and braces, because a stale directory under the same name would
/// still be a silent wrong answer rather than an error.
fn tempdir() -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "diorama_map_path_{}_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        nonce,
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("the directory is created");
    base
}

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
