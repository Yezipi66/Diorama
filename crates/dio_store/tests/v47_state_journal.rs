//! v47：状态流水账 —— 唯一写入口、按剩余流水撤回、恢复、改名级联。

use dio_core::memory::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::{RetractPolicy, SqliteCharacterMemoryRepository, StateActor, StateSource};

const S: &str = "story_00000001";
const A: &str = "char_00000001";
const B: &str = "char_00000002";

fn open() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
    (repo, dir)
}

fn sid() -> SessionId {
    SessionId::new(S)
}

fn say(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> String {
    repo.append_turn(
        NewTurn::new(
            sid(),
            CharacterId::new(A),
            SourceType::CharacterMessage,
            body,
        )
        .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_owned()
}

fn src(turns: &[&str]) -> StateSource {
    StateSource::new(StateActor::SelfWrite, turns.iter().copied())
}

fn at(scene: &str) -> CharacterPosition {
    CharacterPosition::new("人界", "长街", scene)
}

fn scene_of(repo: &SqliteCharacterMemoryRepository, who: &str) -> String {
    repo.load_character_state(&sid(), &CharacterId::new(who))
        .unwrap()
        .unwrap()
        .1
        .scene
        .to_string()
}

fn soft_delete(repo: &mut SqliteCharacterMemoryRepository, id: &str) {
    repo.supersede_turn(&TurnId::new(id), &TurnId::new("deleted"))
        .unwrap();
}

#[test]
fn a_fresh_store_has_the_journal_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    SqliteCharacterMemoryRepository::open(&path).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    for table in ["state_journal", "state_journal_sources"] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{table}");
    }
    let col: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('pending_state_changes') WHERE name='source_turn'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(col, 1);
}

#[test]
fn every_change_is_journaled_with_its_source_and_a_no_op_is_not() {
    let (mut repo, _d) = open();
    let line = say(&mut repo, "我去后院。");
    let a = CharacterId::new(A);
    repo.save_character_state_by(
        &sid(),
        &a,
        Some(&at("茶馆")),
        Some(HealthStatus::Normal),
        &StateSource::system(),
    )
    .unwrap();
    repo.save_character_state_by(&sid(), &a, Some(&at("后院")), None, &src(&[&line]))
        .unwrap();
    // 同样的位置再写一遍：不是一次变化。
    repo.save_character_state_by(&sid(), &a, Some(&at("后院")), None, &src(&[&line]))
        .unwrap();
    repo.save_emotional_state_by(&sid(), &a, "安心", &src(&[&line]))
        .unwrap();

    let journal = repo.state_journal(&sid()).unwrap();
    let mine: Vec<_> = journal.iter().filter(|e| e.actor == "self").collect();
    assert_eq!(mine.len(), 2, "{journal:?}");
    assert_eq!(mine[0].field, "position");
    assert_eq!(mine[0].sources, vec![line.clone()]);
    assert_eq!(mine[0].before.as_ref().unwrap()["scene"], "茶馆");
    assert_eq!(mine[0].after.as_ref().unwrap()["scene"], "后院");
    assert_eq!(mine[1].field, "emotional_state");
    assert_eq!(mine[1].after.as_ref().unwrap(), "安心");
    // 手改：actor = user，没有来源。
    repo.save_emotional_state(&sid(), &a, "烦躁").unwrap();
    let last = repo.state_journal(&sid()).unwrap().pop().unwrap();
    assert_eq!(last.actor, "user");
    assert!(last.sources.is_empty());
}

#[test]
fn retract_then_unretract_round_trips() {
    let (mut repo, d) = open();
    let a = CharacterId::new(A);
    repo.save_character_state_by(
        &sid(),
        &a,
        Some(&at("茶馆")),
        Some(HealthStatus::Normal),
        &StateSource::system(),
    )
    .unwrap();
    let five = say(&mut repo, "去后院。");
    repo.save_character_state_by(&sid(), &a, Some(&at("后院")), None, &src(&[&five]))
        .unwrap();
    let eight = say(&mut repo, "去码头。");
    repo.save_character_state_by(&sid(), &a, Some(&at("码头")), None, &src(&[&eight]))
        .unwrap();

    soft_delete(&mut repo, &eight);
    let r = repo
        .retract_turns(
            &sid(),
            std::slice::from_ref(&eight),
            RetractPolicy::default(),
            "测试",
        )
        .unwrap();
    assert!(r.journaled);
    assert_eq!(r.rows, 1);
    assert_eq!(r.moved, vec![A.to_string()]);
    assert_eq!(scene_of(&repo, A), "后院");
    // 撤回给健康 / 位置变了的角色追加了一行状态历史。
    let history = repo.state_history_for(&sid(), &a, 1).unwrap();
    assert_eq!(history[0].scene, "后院");
    assert_eq!(history[0].reason, "测试");

    // 恢复：清掉撤回标记，再算一次。
    // 软删除的恢复：发言回到故事里（没有现成的入口，直接改库）。
    rusqlite::Connection::open(d.path().join("store.db"))
        .unwrap()
        .execute(
            "UPDATE turns SET superseded_by = '' WHERE id = ?1",
            [&eight],
        )
        .unwrap();
    repo.unretract_turns(
        &sid(),
        std::slice::from_ref(&eight),
        RetractPolicy::default(),
        "恢复",
    )
    .unwrap();
    assert_eq!(scene_of(&repo, A), "码头");
}

#[test]
fn a_write_with_several_sources_goes_when_any_of_them_goes() {
    let (mut repo, _d) = open();
    let a = CharacterId::new(A);
    repo.save_character_state_by(
        &sid(),
        &a,
        None,
        Some(HealthStatus::Normal),
        &StateSource::system(),
    )
    .unwrap();
    let one = say(&mut repo, "一。");
    let two = say(&mut repo, "二。");
    repo.save_character_state_by(
        &sid(),
        &a,
        None,
        Some(HealthStatus::Injured),
        &StateSource::new(StateActor::StateLlm, [one.as_str(), two.as_str()]),
    )
    .unwrap();
    repo.retract_turns(&sid(), &[two], RetractPolicy::default(), "测试")
        .unwrap();
    assert_eq!(
        repo.load_character_state(&sid(), &a).unwrap().unwrap().0,
        HealthStatus::Normal
    );
}

#[test]
fn positions_can_be_left_out_of_a_retraction() {
    let (mut repo, _d) = open();
    let a = CharacterId::new(A);
    repo.save_character_state_by(
        &sid(),
        &a,
        Some(&at("茶馆")),
        Some(HealthStatus::Normal),
        &StateSource::system(),
    )
    .unwrap();
    let line = say(&mut repo, "挨了一刀，退到后院。");
    repo.save_character_state_by(
        &sid(),
        &a,
        Some(&at("后院")),
        Some(HealthStatus::Injured),
        &src(&[&line]),
    )
    .unwrap();
    let r = repo
        .retract_turns(
            &sid(),
            &[line],
            RetractPolicy {
                include_positions: false,
            },
            "测试",
        )
        .unwrap();
    assert_eq!(r.rows, 1, "只撤健康那一行");
    assert!(r.moved.is_empty());
    let (health, pos) = repo.load_character_state(&sid(), &a).unwrap().unwrap();
    assert_eq!(health, HealthStatus::Normal);
    assert_eq!(pos.scene.to_string(), "后院");
}

#[test]
fn a_relationship_that_did_not_exist_before_is_removed() {
    let (mut repo, _d) = open();
    let (a, b) = (CharacterId::new(A), CharacterId::new(B));
    let line = say(&mut repo, "我信你。");
    repo.save_relationship_by(&sid(), &a, &b, "信任", &src(&[&line]))
        .unwrap();
    let later = say(&mut repo, "我更信你了。");
    repo.save_relationship_by(&sid(), &a, &b, "托付", &src(&[&later]))
        .unwrap();
    repo.retract_turns(&sid(), &[later], RetractPolicy::default(), "t")
        .unwrap();
    assert_eq!(
        repo.load_relationships(&sid(), &a).unwrap()[0].summary,
        "信任"
    );
    repo.retract_turns(&sid(), &[line], RetractPolicy::default(), "t")
        .unwrap();
    assert!(repo.load_relationships(&sid(), &a).unwrap().is_empty());
}

#[test]
fn orphans_written_before_the_reply_get_the_reply_as_their_source() {
    let (mut repo, _d) = open();
    let a = CharacterId::new(A);
    let mark = repo.state_journal_head(&sid()).unwrap();
    repo.save_emotional_state_by(
        &sid(),
        &a,
        "紧张",
        &StateSource::new(StateActor::SelfWrite, Vec::<String>::new()),
    )
    .unwrap();
    // 主人手改不是孤儿，不该被挂上来源。
    repo.save_character_state(&sid(), &a, None, Some(HealthStatus::Sleeping))
        .unwrap();
    let reply = say(&mut repo, "……");
    assert_eq!(
        repo.attach_state_journal_orphans(&sid(), mark, &reply)
            .unwrap(),
        1
    );
    let journal = repo.state_journal(&sid()).unwrap();
    assert_eq!(journal[0].sources, vec![reply.clone()]);
    assert!(journal[1].sources.is_empty());
}

#[test]
fn renaming_a_place_rewrites_the_journal_so_a_retraction_does_not_resurrect_the_old_name() {
    let (mut repo, _d) = open();
    let a = CharacterId::new(A);
    repo.save_character_state_by(&sid(), &a, Some(&at("茶馆")), None, &StateSource::system())
        .unwrap();
    let line = say(&mut repo, "去后院。");
    repo.save_character_state_by(&sid(), &a, Some(&at("后院")), None, &src(&[&line]))
        .unwrap();
    repo.rename_place(S, 3, "人界/长街/茶馆", "酒楼").unwrap();
    repo.retract_turns(&sid(), &[line], RetractPolicy::default(), "t")
        .unwrap();
    assert_eq!(scene_of(&repo, A), "酒楼");
}

#[test]
fn removing_a_character_from_every_world_drops_their_journal() {
    let (mut repo, _d) = open();
    let (a, b) = (CharacterId::new(A), CharacterId::new(B));
    let line = say(&mut repo, "我信你。");
    repo.save_relationship_by(&sid(), &b, &a, "信任", &src(&[&line]))
        .unwrap();
    repo.save_emotional_state_by(&sid(), &a, "安心", &src(&[&line]))
        .unwrap();
    repo.remove_character_from_all_worlds(&a).unwrap();
    let journal = repo.state_journal(&sid()).unwrap();
    assert!(journal.is_empty(), "{journal:?}");
    repo.retract_turns(&sid(), &[line], RetractPolicy::default(), "t")
        .unwrap();
    assert!(
        repo.load_character_state(&sid(), &a).unwrap().is_none(),
        "不被写回名册"
    );
}

#[test]
fn new_turns_take_no_state_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let line = say(&mut repo, "一句。");
    assert!(!repo
        .restore_state_before_turn(&TurnId::new(line), "t")
        .unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'state_snapshots'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    if n > 0 {
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM state_snapshots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}

#[test]
fn an_old_snapshot_is_still_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let a = CharacterId::new(A);
    repo.save_character_state(&sid(), &a, Some(&at("茶馆")), Some(HealthStatus::Normal))
        .unwrap();
    let line = say(&mut repo, "旧发言。");
    {
        // 流水上线前拍下的快照：`state_snapshots` 里这句话之前的样子。
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS state_snapshots (
                turn_id TEXT NOT NULL PRIMARY KEY, session TEXT NOT NULL,
                payload TEXT NOT NULL, taken_at TEXT NOT NULL DEFAULT (datetime('now'))) STRICT;",
        )
        .unwrap();
        let payload = serde_json::json!({
            "character_states": [{"session": S, "character": A, "health": "Normal",
                "realm": "人界", "zone": "长街", "scene": "茶馆", "detail": "", "updated_at": ""}],
            "character_relationships": [],
        });
        conn.execute(
            "INSERT INTO state_snapshots (turn_id, session, payload) VALUES (?1, ?2, ?3)",
            rusqlite::params![line, S, payload.to_string()],
        )
        .unwrap();
    }
    repo.save_character_state(&sid(), &a, Some(&at("后院")), Some(HealthStatus::Injured))
        .unwrap();
    assert!(repo
        .restore_state_before_turn(&TurnId::new(line), "t")
        .unwrap());
    assert_eq!(scene_of(&repo, A), "茶馆");
}

#[test]
fn an_approved_proposal_remembers_the_reply_that_made_it() {
    let (mut repo, _d) = open();
    let reply = say(&mut repo, "你受伤了。");
    let id = repo
        .add_pending_state_change(S, B, "health", "Normal", "Injured", "刀伤", A)
        .unwrap();
    repo.set_pending_state_change_source(S, id, &reply).unwrap();
    let rows = repo.list_pending_state_changes(S).unwrap();
    assert_eq!(rows[0].source_turn, reply);
}
