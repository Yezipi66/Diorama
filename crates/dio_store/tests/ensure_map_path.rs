//! `/map add` 的底层语义：给一条完整路径，缺哪层就建哪层。
//!
//! 路径是 界/域/场/处 四段（第 1 段是界）。**界可以有很多个** —— 仙界 / 人界 /
//! 妖界 —— 顶层按名字区分，写路径时同名复用、没有就新建一个界。`/map add` 在调用
//! 之前会用用户当前所在位置把左边补齐，所以这里拿到的一定是它真正想写的那条路径。
//! 世界可以一个节点都没有（新建世界不预置界），所以必须能从零建出整条链。

use dio_core::session::SessionId;
use dio_store::SqliteCharacterMemoryRepository;

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("map.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).expect("the store opens");
    // map_states 的 session 列有外键，先让这个世界存在。
    dio_core::transcript::TranscriptStore::ensure_session(&mut repo, &SessionId::new("s1"), "三界")
        .expect("the world is written");
    (repo, dir)
}

fn names_of(repo: &SqliteCharacterMemoryRepository, ids: &[String]) -> Vec<String> {
    ids.iter()
        .map(|id| {
            repo.load_map_state("s1", id)
                .expect("readable")
                .expect("node exists")
                .name
        })
        .collect()
}

#[test]
fn a_four_segment_path_grows_from_an_empty_world() {
    let (repo, _dir) = repo();
    let ids = repo
        .ensure_map_path("s1", &["仙界", "瑶池", "蟠桃园", "桃树下"], "manual")
        .expect("written");

    assert_eq!(ids.len(), 4);
    assert_eq!(names_of(&repo, &ids), ["仙界", "瑶池", "蟠桃园", "桃树下"]);

    let nodes = repo.list_map_nodes("s1").expect("readable");
    let by_id = |id: &str| {
        nodes
            .iter()
            .find(|node| node.id == id)
            .cloned()
            .expect("node")
    };
    assert_eq!(by_id(&ids[0]).layer, 1);
    assert_eq!(by_id(&ids[0]).parent_id, "", "界是顶层");
    for (index, id) in ids.iter().enumerate().skip(1) {
        assert_eq!(by_id(id).layer, (index + 1) as i64);
        assert_eq!(by_id(id).parent_id, ids[index - 1]);
    }
}

#[test]
fn two_realms_live_side_by_side() {
    let (repo, _dir) = repo();
    let fairy = repo
        .ensure_map_path("s1", &["仙界", "瑶池"], "manual")
        .expect("written");
    let mortal = repo
        .ensure_map_path("s1", &["人界", "长安"], "manual")
        .expect("written");

    assert_ne!(fairy[0], mortal[0], "两个界是两个顶层节点");
    let roots: Vec<String> = repo
        .list_map_nodes("s1")
        .expect("readable")
        .into_iter()
        .filter(|node| node.parent_id.is_empty())
        .map(|node| node.name)
        .collect();
    assert_eq!(roots.len(), 2, "顶层各有一个界");
    assert!(roots.contains(&"仙界".to_string()) && roots.contains(&"人界".to_string()));
}

#[test]
fn the_same_path_twice_reuses_every_node() {
    let (repo, _dir) = repo();
    let first = repo
        .ensure_map_path("s1", &["人界", "长安"], "manual")
        .expect("written");
    let second = repo
        .ensure_map_path("s1", &["人界", "长安"], "manual")
        .expect("written again");

    assert_eq!(first, second, "同名同路复用同一批节点");
    assert_eq!(repo.list_map_nodes("s1").expect("readable").len(), 2);
}

#[test]
fn writing_does_not_fall_back_to_a_differently_named_realm() {
    let (repo, _dir) = repo();
    // 旧库那种「世界名当界名」的样子：顶层只有一个界。
    repo.insert_map_state("s1", 1, "realm_root", None, "三界", None, "tmpl")
        .expect("the realm is seeded");

    let ids = repo
        .ensure_map_path("s1", &["仙界", "瑶池"], "manual")
        .expect("written");

    // 写路径不兜底：要「仙界」就建「仙界」，不能把旧界悄悄改名或合并。
    assert_ne!(ids[0], "realm_root");
    let roots: Vec<String> = repo
        .list_map_nodes("s1")
        .expect("readable")
        .into_iter()
        .filter(|node| node.parent_id.is_empty())
        .map(|node| node.name)
        .collect();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&"三界".to_string()));
    assert!(roots.contains(&"仙界".to_string()));
}

#[test]
fn a_single_segment_only_names_the_realm() {
    let (repo, _dir) = repo();
    let ids = repo
        .ensure_map_path("s1", &["妖界"], "manual")
        .expect("written");
    assert_eq!(ids.len(), 1);
    assert_eq!(names_of(&repo, &ids), ["妖界"]);
    assert_eq!(
        repo.load_map_state("s1", &ids[0])
            .expect("readable")
            .expect("realm")
            .layer,
        1
    );
}

#[test]
fn an_empty_or_too_deep_path_is_refused() {
    let (repo, _dir) = repo();
    assert!(repo.ensure_map_path("s1", &[], "manual").is_err());
    assert!(repo
        .ensure_map_path("s1", &["仙界", "  "], "manual")
        .is_err());
    // 地图一共四层。
    assert!(repo
        .ensure_map_path("s1", &["a", "b", "c", "d", "e"], "manual")
        .is_err());
    assert!(
        repo.list_map_nodes("s1").expect("readable").is_empty(),
        "被拒绝的路径不留下半个节点"
    );
}
