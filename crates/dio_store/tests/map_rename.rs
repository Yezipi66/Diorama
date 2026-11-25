//! 地图改名：级联改写所有「按名字记位置」的地方。
//!
//! 债的原文（`docs/CLUSTER-DESIGN.md` §8）：只改 `map_states.name` 会让同一处
//! 出现两个名字——屋里的人还是旧名，用新名走进来的人是新名，判定成两处，
//! 同处的人互相听不见。这些用例钉住级联的每一张表，以及「界改名不动位置」
//! 和「同名兄弟拒绝」两条边界。
//!
//! 位置的 `realm` 段用「城」，而地图的界叫「世界1」——这不是笔误：界不按名字
//! 匹配，位置里的界是角色自己的叫法，改名也不该改它。

use dio_core::memory::provenance::SourceType;
use dio_core::memory::{judge_turns, SceneTrail};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::map_path::{resolve_path, LAYER_REALM, LAYER_SCENE, LAYER_ZONE, REALM_ROOT_ID};
use dio_store::SqliteCharacterMemoryRepository;

const SESSION: &str = "s1";
const USER: &str = "user_00000001";
const A: &str = "char_00000002";
const B: &str = "char_00000003";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("the store opens")
}

/// 地图的 `session` 外键要求世界行存在（v27 起）。
fn ensure_world(repo: &mut SqliteCharacterMemoryRepository, session: &str) {
    TranscriptStore::ensure_session(repo, &SessionId::new(session), "世界 s1").expect("the world");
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

fn seed_zone(repo: &SqliteCharacterMemoryRepository, session: &str, id: &str, name: &str) {
    repo.insert_map_state(
        session,
        LAYER_ZONE,
        id,
        Some(REALM_ROOT_ID),
        name,
        None,
        "tmpl",
    )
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

fn place(
    repo: &SqliteCharacterMemoryRepository,
    who: &str,
    realm: &str,
    zone: &str,
    scene: &str,
    at_seq: u64,
) {
    let position = CharacterPosition::new(realm, zone, scene);
    let session = SessionId::new(SESSION);
    let character = CharacterId::new(who);
    repo.save_character_state(
        &session,
        &character,
        Some(&position),
        Some(HealthStatus::Normal),
    )
    .expect("the state is written");
    repo.append_state_history_at(
        &session,
        &character,
        HealthStatus::Normal,
        &position,
        "位置变化",
        at_seq,
    )
    .expect("the history is written");
}

fn say(repo: &mut SqliteCharacterMemoryRepository, who: &str, body: &str) {
    let kind = if who.starts_with("user_") {
        SourceType::UserMessage
    } else {
        SourceType::CharacterMessage
    };
    repo.append_turn(
        NewTurn::new(SessionId::new(SESSION), CharacterId::new(who), kind, body)
            .expect("valid turn"),
    )
    .expect("it appends");
}

/// 直接查一列，绕开仓库的读取接口（测试要看库里的真头发）。
fn column(path: &std::path::Path, sql: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).expect("raw open");
    let mut stmt = conn.prepare(sql).expect("prepare");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("rows");
    rows
}

fn tempdir() -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base =
        std::env::temp_dir().join(format!("diorama_map_rename_{}_{nonce}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("the directory is created");
    base
}

/// 改域：位置、轨迹、消息地点、簇路径、排队请求全部跟着改，判定不再撕裂。
#[test]
fn renaming_a_zone_rewrites_every_place_that_names_it() {
    let dir = tempdir();
    let path = dir.join("m.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        seed_realm(&repo, SESSION, "世界1");
        seed_zone(&repo, SESSION, "map_z1", "钟楼");
        seed_scene(&repo, SESSION, "map_s1", "map_z1", "顶层");

        place(&repo, USER, "城", "钟楼", "顶层", 0);
        place(&repo, A, "城", "钟楼", "顶层", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, A, "二");

        //  一条排队中的移动：路径里带着旧域名的中间段。
        repo.add_pending_map_change(
            SESSION,
            LAYER_SCENE,
            "add",
            Some("map_z1"),
            "城/钟楼/广场",
            Some("想去广场"),
            "move",
            A,
        )
        .expect("it is queued");
    }

    let repo = open(&path);
    let renamed = repo
        .rename_map_node(SESSION, "map_z1", "钟楼广场")
        .expect("it renames");
    assert_eq!(renamed.old_name, "钟楼");
    assert_eq!(renamed.new_name, "钟楼广场");
    assert_eq!(renamed.layer, LAYER_ZONE);
    assert!(renamed.rewritten > 0, "级联改写了行：{renamed:?}");

    //  地图节点本身。
    let zone = repo
        .load_map_state(SESSION, "map_z1")
        .expect("it reads")
        .expect("the zone is there");
    assert_eq!(zone.name, "钟楼广场");

    //  当前位置与轨迹。
    let (_, position) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads")
        .expect("A has a state");
    assert_eq!(position.to_string(), "城/钟楼广场/顶层", "当前位置跟着改");
    let stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads");
    assert!(
        stops.iter().all(|(_, p, _)| p == "城/钟楼广场/顶层"),
        "轨迹里的旧域名也改了：{stops:?}"
    );

    //  消息地点与簇路径。
    let scenes = column(&path, "SELECT scene_id FROM turns ORDER BY seq");
    assert_eq!(
        scenes,
        vec!["城/钟楼广场/顶层", "城/钟楼广场/顶层"],
        "消息说的地方跟着改"
    );
    let cluster_paths = column(&path, "SELECT path FROM clusters ORDER BY since_seq");
    assert_eq!(cluster_paths, vec!["城/钟楼广场/顶层"], "簇的路径跟着改");

    //  排队中的移动路径。
    let pending = repo.list_pending_map_changes(SESSION).expect("it lists");
    assert_eq!(pending[0].name, "城/钟楼广场/广场", "排队请求的路径跟着改");

    //  旧名已经不再是一个地方，新名解析得到同一个节点。
    let old = resolve_path(
        &repo,
        SESSION,
        &CharacterPosition::new("城", "钟楼", "顶层"),
    )
    .expect("it resolves");
    assert!(!old.is_complete(), "旧名不该还能走进来：{old:?}");
    let new = resolve_path(
        &repo,
        SESSION,
        &CharacterPosition::new("城", "钟楼广场", "顶层"),
    )
    .expect("it resolves");
    assert!(new.is_complete(), "新名解析到同一处：{new:?}");

    //  判定不再撕裂：从新名进来的人，听得见改名前说的话。
    let (_, b_pos) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(B))
        .expect("it reads")
        .unwrap_or((
            HealthStatus::Normal,
            CharacterPosition::new("城", "钟楼广场", "顶层"),
        ));
    let b_trail = SceneTrail::new(
        repo.scene_trail(&SessionId::new(SESSION), &CharacterId::new(B))
            .unwrap_or_default(),
        b_pos.to_string(),
    );
    let turns = repo
        .recent_turns(&SessionId::new(SESSION), 10)
        .expect("it reads");
    let verdicts = judge_turns(&CharacterId::new(B), &turns, &b_trail);
    assert!(
        verdicts.iter().all(|(_, v)| v.is_visible()),
        "同一个地方的人必须互相听得见：{verdicts:?}"
    );
}

/// 改场：只动自己那个域下面的场，别处同名的场不碰。
#[test]
fn renaming_a_scene_only_touches_the_scene_under_its_own_zone() {
    let dir = tempdir();
    let path = dir.join("m.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        seed_realm(&repo, SESSION, "世界1");
        seed_zone(&repo, SESSION, "map_z1", "钟楼");
        seed_zone(&repo, SESSION, "map_z2", "渡口");
        seed_scene(&repo, SESSION, "map_s1", "map_z1", "石阶");
        seed_scene(&repo, SESSION, "map_s2", "map_z2", "石阶");

        place(&repo, USER, "城", "钟楼", "石阶", 0);
        place(&repo, A, "城", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
    }

    let repo = open(&path);
    repo.rename_map_node(SESSION, "map_s1", "石阶边")
        .expect("it renames");

    let stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(USER))
        .expect("it reads");
    assert!(
        stops.iter().all(|(_, p, _)| p == "城/钟楼/石阶边"),
        "{stops:?}"
    );
    let a_stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads");
    assert!(
        a_stops.iter().all(|(_, p, _)| p == "城/渡口/石阶"),
        "另一个域下面的石阶不是这一处：{a_stops:?}"
    );
}

/// 改界：只动地图节点，位置里的界叫法是角色自己的词。
#[test]
fn a_realm_rename_leaves_positions_alone() {
    let dir = tempdir();
    let path = dir.join("m.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        seed_realm(&repo, SESSION, "世界1");
        seed_zone(&repo, SESSION, "map_z1", "钟楼");
        seed_scene(&repo, SESSION, "map_s1", "map_z1", "顶层");
        place(&repo, A, "城", "钟楼", "顶层", 0);
        say(&mut repo, A, "一");
    }

    let repo = open(&path);
    let renamed = repo
        .rename_map_node(SESSION, REALM_ROOT_ID, "长安")
        .expect("it renames");
    assert_eq!(renamed.rewritten, 0, "界改名不写位置：{renamed:?}");
    let realm = repo
        .load_map_state(SESSION, REALM_ROOT_ID)
        .expect("it reads")
        .expect("the realm is there");
    assert_eq!(realm.name, "长安");
    let stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads");
    assert!(
        stops.iter().all(|(_, p, _)| p == "城/钟楼/顶层"),
        "角色自己的叫法不动：{stops:?}"
    );
}

/// 同名兄弟会被解析成「谁先被找到算谁」，改名时拒绝。
#[test]
fn a_name_a_sibling_already_has_is_refused() {
    let dir = tempdir();
    let path = dir.join("m.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        seed_realm(&repo, SESSION, "世界1");
        seed_zone(&repo, SESSION, "map_z1", "钟楼");
        seed_zone(&repo, SESSION, "map_z2", "渡口");
    }

    let repo = open(&path);
    let refused = repo.rename_map_node(SESSION, "map_z1", "渡口");
    assert!(refused.is_err(), "同名兄弟必须拒绝");
    let zone = repo
        .load_map_state(SESSION, "map_z1")
        .expect("it reads")
        .expect("the zone is there");
    assert_eq!(zone.name, "钟楼", "拒绝时一个字节都不该改");
}
