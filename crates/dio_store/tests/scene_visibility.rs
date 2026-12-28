//! 从写入到判定：三个冻结坐标是不是真的从库里读出来的，谓词是不是真的按它们判。
//!
//! 这个文件不测窗口算术（`dio_core::window` 自己测），也不测路线怎么排序
//! （`arrival_seq.rs` 测）。它测的是**接头**：一次真实的位置变更之后，下一条
//! 记录的场景列是不是新地方；以及同一个观察者在那之前、之后说的话，可见性
//! 是不是跟着变了。

use dio_core::memory::provenance::SourceType;
use dio_core::memory::{visible_turns, SceneTrail};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;
use std::path::PathBuf;

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("memory.db");
    Fixture { _dir: dir, db }
}

fn open(f: &Fixture) -> SqliteCharacterMemoryRepository {
    let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    TranscriptStore::ensure_session(&mut repo, &SessionId::new("s1"), "世界 s1")
        .expect("the world is written");
    repo
}

fn say(repo: &mut SqliteCharacterMemoryRepository, who: &str, kind: SourceType, body: &str) {
    let turn = NewTurn {
        session: SessionId::new("s1"),
        speaker: CharacterId::new(who),
        kind,
        body: body.to_owned(),
        attempt: None,
        created_at: None,
        tool_calls: Vec::new(),
    };
    repo.append_turn(turn).expect("it appends");
}

fn place(repo: &SqliteCharacterMemoryRepository, who: &str, realm: &str, zone: &str, scene: &str) {
    let position = CharacterPosition::new(realm, zone, scene);
    repo.save_character_state(
        &SessionId::new("s1"),
        &CharacterId::new(who),
        Some(&position),
        Some(HealthStatus::Normal),
    )
    .expect("the position is written");
    //  v32: `enterSession` writes this second row too — "this is where it stood
    //  when the story opened". Without it a character's trail starts at its
    //  first *move*, and everything before that reads as the place it moved to.
    repo.append_state_history_at(
        &SessionId::new("s1"),
        &CharacterId::new(who),
        HealthStatus::Normal,
        &position,
        "开场位置",
        0,
    )
    .expect("the opening position is recorded");
}

const USER: &str = "user_00000001";
const A: &str = "char_00000002";
const B: &str = "char_00000003";

#[test]
fn every_row_carries_the_speakers_own_scene_and_both_round_numbers() {
    let f = fixture();
    let mut repo = open(&f);

    place(&repo, USER, "冥界", "渡口", "石阶");
    place(&repo, A, "冥界", "渡口", "石阶");
    place(&repo, B, "冥界", "渡口", "岸边");

    say(&mut repo, USER, SourceType::UserMessage, "都到齐了吗");
    say(&mut repo, A, SourceType::CharacterMessage, "到了。");
    say(&mut repo, B, SourceType::CharacterMessage, "我在岸边。");

    let turns = repo
        .recent_turns(&SessionId::new("s1"), 10)
        .expect("it reads");
    assert_eq!(turns.len(), 3);

    // 场景是**说话人自己**的，不是玩家的：B 在岸边，所以它那条记岸边。
    assert_eq!(turns[0].scene_id, "冥界/渡口/石阶");
    assert_eq!(turns[1].scene_id, "冥界/渡口/石阶");
    assert_eq!(turns[2].scene_id, "冥界/渡口/岸边");

    // 用户轮：一条用户回合，A 的第一句，B 的第一句。
    assert_eq!(turns[0].user_round, 1);
    assert_eq!(turns[0].actor_round, 1);
    assert_eq!(turns[1].user_round, 1);
    assert_eq!(turns[1].actor_round, 1);
    assert_eq!(turns[2].user_round, 1);
    assert_eq!(turns[2].actor_round, 1);
}

#[test]
fn the_round_numbers_are_frozen_when_a_turn_is_withdrawn() {
    //  `/retry` 把旧行标成 superseded 再追加新行。今天的轮号会因此前移，
    //  写进库里的那个不会 —— 这正是它要存下来的理由。
    let f = fixture();
    let mut repo = open(&f);
    place(&repo, USER, "冥界", "渡口", "石阶");
    place(&repo, A, "冥界", "渡口", "石阶");

    say(&mut repo, USER, SourceType::UserMessage, "第一问");
    say(&mut repo, A, SourceType::CharacterMessage, "第一答");
    let old = repo
        .recent_turns(&SessionId::new("s1"), 1)
        .expect("it reads")
        .first()
        .expect("there is a turn")
        .id
        .clone();

    say(&mut repo, USER, SourceType::UserMessage, "第二问");
    let replacement = repo
        .recent_turns(&SessionId::new("s1"), 1)
        .expect("it reads")
        .first()
        .expect("there is a turn")
        .id
        .clone();
    repo.supersede_turn(&old, &replacement)
        .expect("it withdraws");

    let all = repo
        .recent_turns(&SessionId::new("s1"), 10)
        .expect("it reads");
    let last = all.last().expect("there is a turn");
    assert_eq!(
        last.user_round, 2,
        "the second question is the second round of the conversation as it stood"
    );

    // The withdrawn row is still on disk and still says what round it was.
    let withdrawn = repo.turn(&old).expect("the evidence survives");
    assert_eq!(
        withdrawn.user_round, 1,
        "第一答 answered round 1, and the withdrawal does not renumber it"
    );
    assert_eq!(withdrawn.actor_round, 1);
    assert!(!withdrawn.superseded_by.is_empty());
}

#[test]
fn after_a_move_the_next_line_is_in_the_new_room_and_the_old_one_is_not() {
    let f = fixture();
    let mut repo = open(&f);
    let session = SessionId::new("s1");

    place(&repo, USER, "冥界", "渡口", "石阶");
    place(&repo, A, "冥界", "渡口", "石阶");
    place(&repo, B, "冥界", "渡口", "石阶");

    say(&mut repo, USER, SourceType::UserMessage, "都到齐了吗");
    say(&mut repo, A, SourceType::CharacterMessage, "到了。");
    say(&mut repo, B, SourceType::CharacterMessage, "我也在。");

    // B walks to the far bank, recorded at the transcript's own "now".
    let at_seq = repo.latest_turn_seq(&session).expect("it reads");
    repo.save_character_state(
        &session,
        &CharacterId::new(B),
        Some(&CharacterPosition::new("冥界", "渡口", "岸边")),
        None,
    )
    .expect("it moves");
    repo.append_state_history_at(
        &session,
        &CharacterId::new(B),
        HealthStatus::Normal,
        &CharacterPosition::new("冥界", "渡口", "岸边"),
        "角色自述移动：去岸边",
        at_seq,
    )
    .expect("the history is recorded");

    say(
        &mut repo,
        A,
        SourceType::CharacterMessage,
        "（在石阶上）你走远了。",
    );
    say(
        &mut repo,
        B,
        SourceType::CharacterMessage,
        "（在岸边）我听得见。",
    );

    let turns = repo.recent_turns(&session, 10).expect("it reads");
    assert_eq!(
        turns.last().expect("there is a turn").scene_id,
        "冥界/渡口/岸边",
        "the scene column follows the move"
    );

    // A stays on the steps: its trail has no stops, so the fallback is where it
    // stands now — and it hears the room, not the far bank.
    let a_trail = SceneTrail::new(
        repo.scene_trail(&session, &CharacterId::new(A))
            .expect("it reads"),
        "冥界/渡口/石阶",
    );
    let heard_by_a = visible_turns(&CharacterId::new(A), &turns, &a_trail);
    let bodies: Vec<&str> = heard_by_a.iter().map(|t| t.body.as_str()).collect();
    assert!(
        bodies.contains(&"（在石阶上）你走远了。"),
        "its own line is always audible"
    );
    assert!(
        !bodies.contains(&"（在岸边）我听得见。"),
        "the far bank is not audible from the steps: {bodies:?}"
    );

    // B's trail has one stop stamped at the move, so from that seq on it is on
    // the bank — and the earlier round on the steps is still its own memory.
    let b_trail = SceneTrail::new(
        repo.scene_trail(&session, &CharacterId::new(B))
            .expect("it reads"),
        "",
    );
    assert_eq!(
        b_trail.scene_at(3),
        "冥界/渡口/石阶",
        "the move was stamped after turn 3, so turn 3 still has B on the steps"
    );
    assert_eq!(
        b_trail.scene_at(at_seq + 1),
        "冥界/渡口/岸边",
        "and the next turn it is on the bank"
    );
}

/// 滚动总结只读这个角色**听过**的那些话。
///
/// 窗口那一段是按场景过滤过的，窗外的旧行一直是原样交给总结器的；总结进的是
/// 对话提示（120 槽），于是没听过的内容经摘要重新渗回提示。方向与「窗口过滤
/// 过狠」相反：那边丢一句，这边编一句，两边都不报错。
///
/// 这条测试建在库里而不是纯函数上：场景是写入时冻在行上的，只有真实存储才
/// 有「这一行当时说在哪」这个事实可判。
#[test]
fn a_summary_reads_only_what_the_observer_heard() {
    let f = fixture();
    let mut repo = open(&f);
    place(&repo, USER, "冥界", "渡口", "石阶");
    place(&repo, A, "冥界", "渡口", "石阶");
    place(&repo, B, "冥界", "渡口", "岸边");

    say(&mut repo, USER, SourceType::UserMessage, "都到齐了吗");
    say(&mut repo, A, SourceType::CharacterMessage, "到了。");
    say(&mut repo, B, SourceType::CharacterMessage, "我在岸边。");

    let session = SessionId::new("s1");
    let all = repo.recent_turns(&session, 10).expect("it reads");
    let before_seq = all.last().expect("there is a turn").seq + 1;

    let a_trail = SceneTrail::new(
        repo.scene_trail(&session, &CharacterId::new(A))
            .expect("it reads"),
        "冥界/渡口/石阶",
    );
    let heard = dio_core::window::audible_turns_before(
        &repo,
        &session,
        &CharacterId::new(A),
        before_seq,
        20,
        &a_trail,
    )
    .expect("it reads");

    assert_eq!(
        heard.iter().map(|t| t.body.as_str()).collect::<Vec<_>>(),
        vec!["都到齐了吗", "到了。"],
        "the bank line was never heard, so it is not the summariser's material"
    );

    // 一句都听不见时返回空 —— 调用方据此知道不必花一次模型调用，也不会拼出
    // 一句「摘要：无」塞进提示。
    let b_trail = SceneTrail::new(vec![], "");
    let deaf = dio_core::window::audible_turns_before(
        &repo,
        &session,
        &CharacterId::new(B),
        before_seq,
        20,
        &b_trail,
    )
    .expect("it reads");
    assert!(
        deaf.iter()
            .all(|t| t.body == "我在岸边。" || t.body == "到了。"),
        "an unplaceable listener hears only its own line: {:?}",
        deaf.iter().map(|t| t.body.as_str()).collect::<Vec<_>>()
    );
}

/// 第四级（处）默认隔音（v46，所有者 2026-12-27）：站在处里说的话冻结成四段
/// 路径，轨迹也读成四段，父场景里的人对不上；打开「与上层互通」后回到三段。
#[test]
fn a_detail_is_its_own_room_until_it_is_opened_to_its_scene() {
    let f = fixture();
    let mut repo = open(&f);
    let side = CharacterPosition::new("天堂", "天界内", "父神殿").with_detail("殿侧");
    repo.save_character_state(
        &SessionId::new("s1"),
        &CharacterId::new(USER),
        Some(&side),
        Some(HealthStatus::Normal),
    )
    .expect("placed in the detail");
    repo.append_state_history_at(
        &SessionId::new("s1"),
        &CharacterId::new(USER),
        HealthStatus::Normal,
        &side,
        "开场位置",
        0,
    )
    .expect("history row");

    say(&mut repo, USER, SourceType::UserMessage, "悄悄话");
    let trail = repo
        .scene_trail(&SessionId::new("s1"), &CharacterId::new(USER))
        .expect("trail");
    assert_eq!(
        trail.last().map(|t| t.1.as_str()),
        Some("天堂/天界内/父神殿/殿侧")
    );
    let first = repo.recent_turns(&SessionId::new("s1"), 1).expect("turns");
    assert_eq!(
        first[0].scene_id, "天堂/天界内/父神殿/殿侧",
        "the line is frozen in the detail"
    );

    repo.set_place_open_to_parent("s1", "天堂/天界内/父神殿/殿侧", true)
        .expect("opened");
    assert_eq!(
        repo.open_place_paths("s1").expect("read"),
        vec!["天堂/天界内/父神殿/殿侧".to_owned()]
    );
    say(&mut repo, USER, SourceType::UserMessage, "大声说");
    let last = repo.recent_turns(&SessionId::new("s1"), 1).expect("turns");
    assert_eq!(
        last[0].scene_id, "天堂/天界内/父神殿",
        "an opened detail is its scene"
    );
    let trail = repo
        .scene_trail(&SessionId::new("s1"), &CharacterId::new(USER))
        .expect("trail");
    assert_eq!(
        trail.last().map(|t| t.1.as_str()),
        Some("天堂/天界内/父神殿")
    );

    assert!(
        repo.set_place_open_to_parent("s1", "天堂/天界内/父神殿", true)
            .is_err(),
        "only a detail has the switch"
    );
}
