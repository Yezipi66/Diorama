//! 场景树改名（按位置路径）：级联改写所有按名字记位置的地方。
//!
//! 与 `map_rename.rs` 的分工：那个从**地图节点 id** 改名（审批链上的骨架），
//! 这个从**位置路径**改名（场景树页面看到的那棵树，是 `character_states` 的
//! 投影）。后者不要求地图上有对应节点；有同名节点的顺带同步。

use dio_core::memory::provenance::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::map_path::{LAYER_REALM, LAYER_ZONE, REALM_ROOT_ID};
use dio_store::SqliteCharacterMemoryRepository;

const SESSION: &str = "s1";
const USER: &str = "user_00000001";
const A: &str = "char_00000002";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("the store opens")
}

fn ensure_world(repo: &mut SqliteCharacterMemoryRepository, session: &str) {
    TranscriptStore::ensure_session(repo, &SessionId::new(session), "世界 s1").expect("the world");
}

fn place(
    repo: &SqliteCharacterMemoryRepository,
    who: &str,
    realm: &str,
    zone: &str,
    scene: &str,
    detail: &str,
    at_seq: u64,
) {
    let position = if detail.is_empty() {
        CharacterPosition::new(realm, zone, scene)
    } else {
        CharacterPosition::new(realm, zone, scene).with_detail(detail)
    };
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
    let base = std::env::temp_dir().join(format!(
        "diorama_place_rename_{}_{nonce}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("the directory is created");
    base
}

/// 改域：位置、轨迹、消息地点、簇路径、排队请求全部跟着改。
#[test]
fn renaming_a_zone_in_the_place_tree_rewrites_every_place_that_names_it() {
    let dir = tempdir();
    let path = dir.join("s.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        place(&repo, USER, "城", "钟楼", "夜", "顶层", 0);
        place(&repo, A, "城", "钟楼", "夜", "顶层", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, A, "二");
        repo.add_pending_map_change(
            SESSION,
            3,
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
        .rename_place(SESSION, 2, "城/钟楼", "钟楼广场")
        .expect("it renames");
    assert_eq!(renamed.old_name, "钟楼");
    assert_eq!(renamed.new_name, "钟楼广场");
    assert_eq!(renamed.level, 2);
    assert!(renamed.rewritten > 0, "级联改写了行：{renamed:?}");

    let (_, position) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads")
        .expect("A has a state");
    assert_eq!(
        position.to_string(),
        "城/钟楼广场/夜/顶层",
        "当前位置跟着改"
    );
    let stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads");
    assert!(
        stops.iter().all(|(_, p, _)| p == "城/钟楼广场/夜/顶层"),
        "轨迹跟着改（v46 起轨迹存含 detail 的完整路径）：{stops:?}"
    );
    let scenes = column(&path, "SELECT scene_id FROM turns ORDER BY seq");
    assert_eq!(
        scenes,
        vec!["城/钟楼广场/夜/顶层", "城/钟楼广场/夜/顶层"],
        "消息地点跟着改：隔音处的 scene_id 是含 detail 的四段路径（v46）"
    );
    let cluster_paths = column(&path, "SELECT path FROM clusters ORDER BY since_seq");
    assert_eq!(
        cluster_paths,
        vec!["城/钟楼广场/夜"],
        "簇按在场分组，路径只含三层（presence_events 取 realm/zone/scene），跟 detail 无关"
    );
    let pending = repo.list_pending_map_changes(SESSION).expect("it lists");
    assert_eq!(pending[0].name, "城/钟楼广场/广场");
}

/// 改界：只动第一段（界是位置的第一段，消息地点、簇路径、排队路径一起改）。
#[test]
fn renaming_the_realm_rewrites_the_first_segment() {
    let dir = tempdir();
    let path = dir.join("s.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        place(&repo, USER, "城", "钟楼", "夜", "", 0);
        say(&mut repo, USER, "一");
    }

    let repo = open(&path);
    repo.rename_place(SESSION, 1, "城", "人间")
        .expect("it renames");

    let (_, position) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(USER))
        .expect("it reads")
        .expect("the user has a state");
    assert_eq!(position.to_string(), "人间/钟楼/夜");
    let scenes = column(&path, "SELECT scene_id FROM turns ORDER BY seq");
    assert_eq!(scenes, vec!["人间/钟楼/夜"]);
}

/// 改处：动 detail 列；消息地点是隔音处的四段路径（v46），第四段也跟着改。
#[test]
fn renaming_the_detail_rewrites_detail_columns_and_scene_ids() {
    let dir = tempdir();
    let path = dir.join("s.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        place(&repo, USER, "城", "钟楼", "夜", "顶层", 0);
        say(&mut repo, USER, "一");
        place(&repo, A, "城", "钟楼", "夜", "台阶左端", 0);
    }

    let repo = open(&path);
    repo.rename_place(SESSION, 4, "城/钟楼/夜/顶层", "钟楼顶层")
        .expect("it renames");

    let (_, position) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(USER))
        .expect("it reads")
        .expect("the user has a state");
    assert_eq!(position.to_string(), "城/钟楼/夜/钟楼顶层");
    let (_, other) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(A))
        .expect("it reads")
        .expect("A has a state");
    assert_eq!(
        other.to_string(),
        "城/钟楼/夜/台阶左端",
        "别处的 detail 不碰"
    );
    let scenes = column(&path, "SELECT scene_id FROM turns ORDER BY seq");
    assert_eq!(
        scenes,
        vec!["城/钟楼/夜/钟楼顶层"],
        "消息地点的第四段跟着改：隔音处的 scene_id 含 detail（v46），改名必须级联"
    );
}

/// 同一层已经有叫新名字的地方 → 拒绝，一个字节不改。
#[test]
fn a_name_a_sibling_already_has_is_refused() {
    let dir = tempdir();
    let path = dir.join("s.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        place(&repo, USER, "城", "钟楼", "夜", "", 0);
        place(&repo, A, "城", "渡口", "夜", "", 0);
    }

    let repo = open(&path);
    let refused = repo.rename_place(SESSION, 2, "城/钟楼", "渡口");
    assert!(refused.is_err(), "同名兄弟必须拒绝");
    let (_, position) = repo
        .load_character_state(&SessionId::new(SESSION), &CharacterId::new(USER))
        .expect("it reads")
        .expect("the user has a state");
    assert_eq!(position.to_string(), "城/钟楼/夜", "拒绝时位置不改");
}

/// 地图上有同名节点时顺带同步；没有就不管（世界可能从没审批过地图）。
#[test]
fn renaming_a_place_syncs_the_map_node_with_the_same_name() {
    let dir = tempdir();
    let path = dir.join("s.db");
    {
        let mut repo = open(&path);
        ensure_world(&mut repo, SESSION);
        repo.insert_map_state(
            SESSION,
            LAYER_REALM,
            REALM_ROOT_ID,
            None,
            "世界1",
            None,
            "tmpl",
        )
        .expect("realm");
        repo.insert_map_state(
            SESSION,
            LAYER_ZONE,
            "map_z1",
            Some(REALM_ROOT_ID),
            "钟楼",
            None,
            "tmpl",
        )
        .expect("zone");
        place(&repo, USER, "城", "钟楼", "夜", "", 0);
    }

    let repo = open(&path);
    repo.rename_place(SESSION, 2, "城/钟楼", "钟楼广场")
        .expect("it renames");

    let zone = repo
        .load_map_state(SESSION, "map_z1")
        .expect("it reads")
        .expect("the zone is on the map");
    assert_eq!(zone.name, "钟楼广场", "地图上的同名节点跟着改");
}
