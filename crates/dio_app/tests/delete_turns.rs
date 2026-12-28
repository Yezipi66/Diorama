//! 多选删除：按状态流水账撤回删掉的发言带来的变化（契约 §五，2026-12-27）。
//!
//! 旧规矩（2026-12-17）是「连续到末尾回滚状态快照，跳跃式只删消息」；流水上线后
//! 不论删哪几句、按什么顺序删，都按剩余流水重算。主人手改不撤，但会挡住撤回。

use dio_app::chat::{delete_turns, delete_turns_with, RetractOnDelete};
use dio_core::memory::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::{SqliteCharacterMemoryRepository, StateActor, StateSource};
use tempfile::tempdir;

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const CHAR_A: &str = "char_00000001";
const CHAR_B: &str = "char_00000002";

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("memory.db");
    (
        SqliteCharacterMemoryRepository::open(&path).expect("store"),
        dir,
    )
}

fn session() -> SessionId {
    SessionId::new(SESSION)
}

fn say(
    repo: &mut SqliteCharacterMemoryRepository,
    who: &str,
    kind: SourceType,
    body: &str,
) -> String {
    repo.append_turn(NewTurn::new(session(), CharacterId::new(who), kind, body).expect("a turn"))
        .expect("append")
        .as_str()
        .to_owned()
}

fn health(repo: &SqliteCharacterMemoryRepository) -> HealthStatus {
    repo.load_character_state(&session(), &CharacterId::new(CHAR_A))
        .expect("state")
        .expect("char state")
        .0
}

fn place(repo: &SqliteCharacterMemoryRepository, who: &str) -> String {
    repo.load_character_state(&session(), &CharacterId::new(who))
        .expect("state")
        .expect("char state")
        .1
        .scene
        .to_string()
}

fn by_self(turn: &str) -> StateSource {
    StateSource::new(StateActor::SelfWrite, [turn])
}

/// 一句发言让角色 A 的健康变成 `h`。
fn hurt_by(repo: &SqliteCharacterMemoryRepository, h: HealthStatus, turn: &str) {
    repo.save_character_state_by(
        &session(),
        &CharacterId::new(CHAR_A),
        None,
        Some(h),
        &by_self(turn),
    )
    .expect("save state");
}

/// 一句发言把 `who` 挪到场景 `scene`。
fn move_by(repo: &SqliteCharacterMemoryRepository, who: &str, scene: &str, turn: &str) {
    repo.save_character_state_by(
        &session(),
        &CharacterId::new(who),
        Some(&CharacterPosition::new("人界", "长街", scene)),
        None,
        &by_self(turn),
    )
    .expect("move");
}

fn seed(repo: &SqliteCharacterMemoryRepository) {
    for who in [CHAR_A, CHAR_B, USER] {
        repo.save_character_state_by(
            &session(),
            &CharacterId::new(who),
            Some(&CharacterPosition::new("人界", "长街", "茶馆")),
            Some(HealthStatus::Normal),
            &StateSource::system(),
        )
        .expect("seed");
    }
}

fn bodies(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.recent_turns(&session(), 50)
        .expect("recent")
        .into_iter()
        .map(|t| t.body)
        .collect()
}

/// 两轮：第一轮后角色健康，第二轮的回复让他受伤。
fn two_rounds(r: &mut SqliteCharacterMemoryRepository) -> Vec<String> {
    seed(r);
    let a = say(r, USER, SourceType::UserMessage, "你好。");
    let b = say(r, CHAR_A, SourceType::CharacterMessage, "你好。");
    let c = say(r, USER, SourceType::UserMessage, "小心！");
    let d = say(r, CHAR_A, SourceType::CharacterMessage, "我受伤了。");
    hurt_by(r, HealthStatus::Injured, &d);
    vec![a, b, c, d]
}

#[test]
fn deleting_the_tail_retracts_what_it_changed() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    assert_eq!(health(&r), HealthStatus::Injured);

    let report = delete_turns(&mut r, &[ids[3].clone(), ids[2].clone()]).expect("delete");
    assert_eq!(report.deleted, 2);
    assert!(report.tail);
    assert!(report.state_restored);
    assert_eq!(report.retracted, 1);
    assert!(!report.unjournaled);
    assert_eq!(health(&r), HealthStatus::Normal, "回到「我受伤了。」之前");
    assert_eq!(bodies(&r), ["你好。", "你好。"]);
}

#[test]
fn deleting_with_a_gap_still_retracts_the_deleted_line() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);

    let report = delete_turns(&mut r, &[ids[1].clone(), ids[3].clone()]).expect("delete");
    assert_eq!(report.deleted, 2);
    assert!(!report.tail, "中间跳过了「小心！」");
    assert!(
        report.state_restored,
        "跳着删也撤：契约 §5.3 不看删除的形状"
    );
    assert_eq!(health(&r), HealthStatus::Normal);
    assert_eq!(bodies(&r), ["你好。", "小心！"]);
}

#[test]
fn deleting_lines_that_changed_nothing_keeps_the_state() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);

    let report = delete_turns(&mut r, &[ids[0].clone(), ids[1].clone()]).expect("delete");
    assert!(!report.tail);
    assert!(!report.state_restored);
    assert!(report.unjournaled, "这两句没记过账");
    assert_eq!(health(&r), HealthStatus::Injured);
}

#[test]
fn an_edited_line_takes_its_earlier_versions_entries_with_it() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    //  手改最后一句：账记在旧行上，新行是同一句话的另一个版本。
    let edited = r
        .edit_turn_text_in_place(
            "我好像受伤了。",
            &dio_core::transcript::TurnId::new(ids[3].clone()),
        )
        .expect("edit");
    let report = delete_turns(&mut r, &[edited.as_str().to_owned()]).expect("delete");
    assert!(report.tail && report.state_restored);
    assert_eq!(health(&r), HealthStatus::Normal);
}

/// 契约 §5.3 的推论：第 5 句 A→B，第 8 句 B→C。删第 5 句仍是 C；
/// 两句都删回到 A —— 先删哪句都一样。
#[test]
fn a_middle_delete_is_order_independent() {
    for order in [[0usize, 1], [1, 0]] {
        let (mut r, _dir) = repo();
        seed(&r);
        let five = say(&mut r, CHAR_A, SourceType::CharacterMessage, "去后院。");
        move_by(&r, CHAR_A, "后院", &five);
        let _between = say(&mut r, USER, SourceType::UserMessage, "然后呢？");
        let eight = say(&mut r, CHAR_A, SourceType::CharacterMessage, "去码头。");
        move_by(&r, CHAR_A, "码头", &eight);
        let pair = [five.clone(), eight.clone()];

        delete_turns(&mut r, &[pair[order[0]].clone()]).expect("first delete");
        let after_first = place(&r, CHAR_A);
        if order[0] == 0 {
            assert_eq!(after_first, "码头", "删第 5 句：第 8 句的账还在，仍是 C");
        } else {
            assert_eq!(after_first, "后院", "删第 8 句：回到第 5 句之后");
        }
        delete_turns(&mut r, &[pair[order[1]].clone()]).expect("second delete");
        assert_eq!(
            place(&r, CHAR_A),
            "茶馆",
            "两句都删：回到 A（顺序 {order:?}）"
        );
    }
}

#[test]
fn a_manual_edit_is_never_retracted_and_blocks_older_entries() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    //  主人之后手动改成昏迷：这一笔不属于任何发言。
    r.save_character_state(
        &session(),
        &CharacterId::new(CHAR_A),
        None,
        Some(HealthStatus::Unconscious),
    )
    .expect("manual");
    let report = delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert_eq!(report.retracted, 0, "手改挡住了撤回");
    assert_eq!(health(&r), HealthStatus::Unconscious);
}

#[test]
fn turning_retraction_off_deletes_the_text_only() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let off = RetractOnDelete {
        enabled: false,
        positions: true,
    };
    let report = delete_turns_with(&mut r, &[ids[3].clone()], off).expect("delete");
    assert_eq!(report.deleted, 1);
    assert!(!report.state_restored);
    assert_eq!(health(&r), HealthStatus::Injured);
    assert_eq!(bodies(&r), ["你好。", "你好。", "小心！"]);
    //  流水没被撤：之后打开设置再删别的，这一笔不会凭空回来，也不会被误撤。
    let journal = r.state_journal(&session()).expect("journal");
    assert!(journal.iter().all(|e| !e.retracted));
}

#[test]
fn keeping_positions_retracts_everything_else() {
    let (mut r, _dir) = repo();
    seed(&r);
    let line = say(
        &mut r,
        CHAR_A,
        SourceType::CharacterMessage,
        "我挨了一刀，退到后院。",
    );
    hurt_by(&r, HealthStatus::Injured, &line);
    move_by(&r, CHAR_A, "后院", &line);
    let keep_place = RetractOnDelete {
        enabled: true,
        positions: false,
    };
    delete_turns_with(&mut r, &[line], keep_place).expect("delete");
    assert_eq!(health(&r), HealthStatus::Normal, "健康撤回");
    assert_eq!(place(&r, CHAR_A), "后院", "位置不撤");
}

#[test]
fn followers_rejoin_the_player_after_the_player_move_is_retracted() {
    let (mut r, _dir) = repo();
    seed(&r);
    let bond = dio_core::session::CompanionState {
        follow: Some(CharacterId::new(USER)),
        ..Default::default()
    };
    r.save_companion_state(&session(), &CharacterId::new(CHAR_B), &bond)
        .expect("follow");
    let line = say(&mut r, USER, SourceType::UserMessage, "我去码头。");
    move_by(&r, USER, "码头", &line);
    dio_app::companion::reconcile_from_store(&r, &session()).expect("follow along");
    assert_eq!(place(&r, CHAR_B), "码头", "追随者跟过去");

    delete_turns(&mut r, &[line]).expect("delete");
    assert_eq!(place(&r, USER), "茶馆", "玩家的移动撤回");
    assert_eq!(
        place(&r, CHAR_B),
        "茶馆",
        "追随者跟着玩家回来，没有单独记账"
    );
    let journal = r.state_journal(&session()).expect("journal");
    assert!(
        journal
            .iter()
            .filter(|e| e.row_key == CHAR_B && e.field == "position")
            .all(|e| e.actor == "system"),
        "追随者的跟随移动不记账：{journal:?}"
    );
}

#[test]
fn a_relationship_created_by_a_deleted_line_goes_away() {
    let (mut r, _dir) = repo();
    seed(&r);
    let line = say(&mut r, CHAR_A, SourceType::CharacterMessage, "我信你。");
    r.save_relationship_by(
        &session(),
        &CharacterId::new(CHAR_A),
        &CharacterId::new(CHAR_B),
        "信任",
        &by_self(&line),
    )
    .expect("feel");
    delete_turns(&mut r, &[line]).expect("delete");
    assert!(r
        .load_relationships(&session(), &CharacterId::new(CHAR_A))
        .expect("read")
        .is_empty());
}

#[test]
fn regenerating_a_reply_retracts_what_it_changed() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    dio_app::chat::regenerate_turn(&mut r, &ids[3]).expect("regenerate");
    assert_eq!(health(&r), HealthStatus::Normal);
}

// ---- 第二期：记忆、会话卡实例、卡片修订链（契约 §5.3 第 3 点） ----

use dio_core::memory::{
    ActiveMemoryHeadSource, CharacterMemoryRepository, CharacterMemoryScope, MemoryContent,
    MemoryId, MemoryStatus, NewRevision, WriteAuthority,
};
use dio_core::transcript::TurnId;

fn scope_a() -> CharacterMemoryScope {
    CharacterMemoryScope::new(session(), CharacterId::new(CHAR_A))
}

/// 角色在 `turn` 这句回复里用【记】记下一件事（聊天循环在回复落库后这样提交）。
fn note_by(r: &mut SqliteCharacterMemoryRepository, body: &str, turn: &str) -> MemoryId {
    let write = dio_app::self_write::SelfWrite {
        owner: CharacterId::new(CHAR_A),
        body: body.to_string(),
    };
    let before: Vec<MemoryId> = r
        .memories_for(&scope_a())
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    dio_app::self_write::commit_from(r, &session(), &write, 1, Some(turn)).expect("commit");
    r.memories_for(&scope_a())
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .find(|id| !before.contains(id))
        .expect("a new memory")
}

/// 后台记忆任务改写一条记忆，证据是这几句。
fn rewrite_by(r: &mut SqliteCharacterMemoryRepository, id: &MemoryId, body: &str, turns: &[&str]) {
    let rev = NewRevision::new(MemoryContent::new(body, 1), WriteAuthority::Lazy)
        .with_evidence(turns.iter().map(|t| TurnId::new(*t)).collect());
    r.add_revision(id, rev).expect("revision");
}

/// 主人在界面上改（`update_memory` 走的就是这条）。
fn edit_by_owner(r: &mut SqliteCharacterMemoryRepository, id: &MemoryId, body: &str) {
    r.add_revision(
        id,
        NewRevision::new(MemoryContent::new(body, 1), WriteAuthority::SlashCommand),
    )
    .expect("owner edit");
}

fn recalled(r: &SqliteCharacterMemoryRepository, id: &MemoryId) -> Option<String> {
    r.active_memory_heads_for(&scope_a())
        .unwrap()
        .into_iter()
        .find(|h| &h.memory == id)
        .map(|h| h.content.body)
}

const M1: &str = "{{char_00000002:乙}}替{{char_00000001:甲}}挡下了一箭";
const M2: &str = "{{char_00000002:乙}}替{{char_00000001:甲}}挡下了一箭，肩上留了疤";
const M3: &str = "{{char_00000002:乙}}后来再没提起那一箭";

#[test]
fn a_memory_noted_in_a_deleted_reply_is_retracted() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[3]);
    assert_eq!(recalled(&r, &id).as_deref(), Some(M1));
    let report = delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(report.state_restored);
    assert_eq!(r.memory(&id).unwrap().status, MemoryStatus::SoftDeleted);
    assert_eq!(recalled(&r, &id), None);
}

#[test]
fn deleting_the_line_behind_a_memory_update_restores_the_previous_text() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[1]);
    rewrite_by(&mut r, &id, M2, &[&ids[3]]);
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert_eq!(recalled(&r, &id).as_deref(), Some(M1));
    let shown = r
        .effective_revisions(&id)
        .unwrap()
        .pop()
        .unwrap()
        .content
        .body;
    assert_eq!(shown, M1, "界面读到的也是上一版");
}

#[test]
fn a_later_memory_write_from_another_line_survives() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[1]);
    rewrite_by(&mut r, &id, M2, &[&ids[3]]);
    delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
    assert_eq!(recalled(&r, &id).as_deref(), Some(M2));
}

#[test]
fn memory_retraction_is_order_independent() {
    let mut results = Vec::new();
    for order in [[1usize, 3], [3, 1]] {
        let (mut r, _dir) = repo();
        let ids = two_rounds(&mut r);
        let id = note_by(&mut r, M1, &ids[1]);
        rewrite_by(&mut r, &id, M2, &[&ids[3]]);
        let five = say(&mut r, CHAR_A, SourceType::CharacterMessage, "后来。");
        rewrite_by(&mut r, &id, M3, &[&five]);
        delete_turns(&mut r, &[ids[order[0]].clone()]).expect("first");
        delete_turns(&mut r, &[ids[order[1]].clone()]).expect("second");
        results.push((r.memory(&id).unwrap().status, recalled(&r, &id)));
        delete_turns(&mut r, &[five]).expect("third");
        results.push((r.memory(&id).unwrap().status, recalled(&r, &id)));
    }
    assert_eq!(results[0], (MemoryStatus::Active, Some(M3.to_string())));
    assert_eq!(results[1], (MemoryStatus::SoftDeleted, None));
    assert_eq!(results[0], results[2]);
    assert_eq!(results[1], results[3]);
}

#[test]
fn an_owner_memory_edit_blocks_the_retraction_and_is_never_retracted() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[3]);
    edit_by_owner(&mut r, &id, M3);
    let report = delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert_eq!(report.retracted, 1, "只有健康那一项变了");
    assert_eq!(r.memory(&id).unwrap().status, MemoryStatus::Active);
    assert_eq!(recalled(&r, &id).as_deref(), Some(M3));
}

#[test]
fn with_retraction_off_memories_stay() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[3]);
    let off = RetractOnDelete {
        enabled: false,
        positions: true,
    };
    delete_turns_with(&mut r, &[ids[3].clone()], off).expect("delete");
    assert_eq!(recalled(&r, &id).as_deref(), Some(M1));
    assert!(r
        .state_journal(&session())
        .unwrap()
        .iter()
        .all(|e| !e.retracted));
}

#[test]
fn a_background_write_with_several_sources_goes_when_any_one_is_deleted() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[0]);
    rewrite_by(&mut r, &id, M2, &[&ids[1], &ids[3]]);
    delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
    assert_eq!(recalled(&r, &id).as_deref(), Some(M1));
}

#[test]
fn a_card_instance_saved_from_a_deleted_line_falls_back() {
    use dio_core::session::CardInstance;
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let a = CharacterId::new(CHAR_A);
    let base = dio_core::card_revision::CardRevision::baseline(a.clone(), card(), 1).card;
    r.save_card_instance_by(
        &session(),
        &a,
        &CardInstance::new(0, base.clone()),
        &StateSource::system(),
    )
    .unwrap();
    let mut changed = base.clone();
    changed.core.core_personality = vec!["记仇".into()];
    r.save_card_instance_by(
        &session(),
        &a,
        &CardInstance::new(0, changed),
        &StateSource::new(StateActor::Bg, [ids[1].as_str(), ids[3].as_str()]),
    )
    .unwrap();
    let report = delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(report.state_restored);
    let now = r.load_card_instance(&session(), &a).unwrap().unwrap();
    assert_eq!(now.card.core.core_personality, base.core.core_personality);
}

#[test]
fn a_card_version_from_a_deleted_line_is_hidden() {
    use dio_core::card_field::{card_content_hash, ClaimSource, FieldChangeClaim};
    use dio_core::card_revision::{CardRevision, CardRevisionStore};
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let a = CharacterId::new(CHAR_A);
    r.insert_card_revision(&CardRevision::baseline(a.clone(), card(), 1))
        .unwrap();
    let claim = FieldChangeClaim {
        character: a.clone(),
        field: "core.core_personality".into(),
        before: "寡言".into(),
        after: "记仇".into(),
        reason: "他变了。".into(),
        source_turn_ids: vec![ids[3].clone()],
        base_card_version: card_content_hash(&card()),
        source: ClaimSource::Llm,
    };
    r.apply_card_claim(&claim, 2).unwrap();
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    let history = r.load_card_revisions(&a).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        dio_app::card_apply::current_card_of(&r, &a, &card())
            .core
            .core_personality,
        vec!["寡言".to_string()]
    );
}

fn card() -> dio_core::character_card::CharacterCard {
    use dio_core::character_card::{
        AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
    };
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: CharacterId::new(CHAR_A),
        core: CharacterCore {
            name: "甲".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: None,
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

// ---- 第三期：世界结算、时钟、幕、地图、待审提议、章节、设定集（契约 §5.12） ----

/// 软删除的恢复：发言回到故事里（没有现成的入口，直接改库），再清掉撤回标记重算。
fn restore(r: &SqliteCharacterMemoryRepository, dir: &tempfile::TempDir, ids: &[&str]) {
    let conn = rusqlite::Connection::open(dir.path().join("memory.db")).expect("db");
    for id in ids {
        conn.execute("UPDATE turns SET superseded_by = '' WHERE id = ?1", [id])
            .expect("undelete");
    }
    let turns: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    r.unretract_turns(
        &session(),
        &turns,
        dio_store::RetractPolicy::default(),
        "恢复",
    )
    .expect("unretract");
}

fn bg(turns: &[&str]) -> StateSource {
    StateSource::new(StateActor::StateLlm, turns.iter().copied())
}

fn off() -> RetractOnDelete {
    RetractOnDelete {
        enabled: false,
        positions: true,
    }
}

/// 一个第三期的目标：怎么由发言写、怎么由主人写、读回来是什么。
struct World {
    name: &'static str,
    write: fn(&SqliteCharacterMemoryRepository, &str, &StateSource),
    read: fn(&SqliteCharacterMemoryRepository) -> Option<String>,
}

fn settlement_write(r: &SqliteCharacterMemoryRepository, v: &str, by: &StateSource) {
    r.record_settlement_by(&session(), 1, v, 1, by)
        .expect("settle");
}
fn settlement_read(r: &SqliteCharacterMemoryRepository) -> Option<String> {
    r.last_settlement(&session())
        .expect("read")
        .map(|p| p.turn_id)
}
fn clock_write(r: &SqliteCharacterMemoryRepository, v: &str, by: &StateSource) {
    r.set_world_clock_by(&session(), v, "", by).expect("clock");
}
fn clock_read(r: &SqliteCharacterMemoryRepository) -> Option<String> {
    r.story_ruler(&session()).in_story_time
}
fn act_write(r: &SqliteCharacterMemoryRepository, v: &str, by: &StateSource) {
    r.record_story_act_by(&session(), 1, v, "", by)
        .expect("act");
}
fn act_read(r: &SqliteCharacterMemoryRepository) -> Option<String> {
    r.story_ruler(&session()).act.map(|a| a.title)
}

const WORLDS: [World; 3] = [
    World {
        name: "结算点",
        write: settlement_write,
        read: settlement_read,
    },
    World {
        name: "世界时钟",
        write: clock_write,
        read: clock_read,
    },
    World {
        name: "幕",
        write: act_write,
        read: act_read,
    },
];

#[test]
fn world_rows_written_by_a_deleted_line_are_retracted_and_restored() {
    for w in &WORLDS {
        let (mut r, dir) = repo();
        let ids = two_rounds(&mut r);
        (w.write)(&r, "清晨", &bg(&[&ids[1]]));
        assert_eq!((w.read)(&r).as_deref(), Some("清晨"), "{}", w.name);
        delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
        assert_eq!((w.read)(&r), None, "{}：新建撤回 = 这一行没了", w.name);
        restore(&r, &dir, &[&ids[1]]);
        assert_eq!(
            (w.read)(&r).as_deref(),
            Some("清晨"),
            "{}：恢复同样重算",
            w.name
        );
    }
}

#[test]
fn an_update_from_a_deleted_line_falls_back_and_a_later_write_survives() {
    for w in &WORLDS {
        let (mut r, _dir) = repo();
        let ids = two_rounds(&mut r);
        (w.write)(&r, "清晨", &bg(&[&ids[1]]));
        (w.write)(&r, "正午", &bg(&[&ids[3]]));
        //  删后来那句：更新退回上一版。
        let (mut r2, _d2) = repo();
        let ids2 = two_rounds(&mut r2);
        (w.write)(&r2, "清晨", &bg(&[&ids2[1]]));
        (w.write)(&r2, "正午", &bg(&[&ids2[3]]));
        delete_turns(&mut r2, &[ids2[3].clone()]).expect("delete");
        assert_eq!(
            (w.read)(&r2).as_deref(),
            Some("清晨"),
            "{}：更新退回",
            w.name
        );
        //  删先前那句：后来别的发言写的值留着（单值字段：A→B 删了，B→C 还在，仍是 C）。
        delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
        assert_eq!(
            (w.read)(&r).as_deref(),
            Some("正午"),
            "{}：后写保留",
            w.name
        );
    }
}

#[test]
fn world_retraction_does_not_depend_on_the_deletion_order() {
    for w in &WORLDS {
        let mut finals = Vec::new();
        for order in [[1usize, 3], [3, 1]] {
            let (mut r, _dir) = repo();
            let ids = two_rounds(&mut r);
            (w.write)(&r, "清晨", &StateSource::system());
            (w.write)(&r, "正午", &bg(&[&ids[1]]));
            (w.write)(&r, "黄昏", &bg(&[&ids[3]]));
            for i in order {
                delete_turns(&mut r, &[ids[i].clone()]).expect("delete");
            }
            finals.push((w.read)(&r));
        }
        assert_eq!(finals[0], finals[1], "{}", w.name);
        assert_eq!(finals[0].as_deref(), Some("清晨"), "{}：回到种子", w.name);
    }
}

#[test]
fn an_owner_world_edit_is_never_retracted_and_blocks_older_entries() {
    for w in &WORLDS {
        let (mut r, _dir) = repo();
        let ids = two_rounds(&mut r);
        (w.write)(&r, "清晨", &bg(&[&ids[1]]));
        (w.write)(&r, "主人改的", &StateSource::user());
        delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
        assert_eq!((w.read)(&r).as_deref(), Some("主人改的"), "{}", w.name);
    }
}

#[test]
fn with_retraction_off_world_rows_stay() {
    for w in &WORLDS {
        let (mut r, _dir) = repo();
        let ids = two_rounds(&mut r);
        (w.write)(&r, "清晨", &bg(&[&ids[1]]));
        delete_turns_with(&mut r, &[ids[1].clone()], off()).expect("delete");
        assert_eq!((w.read)(&r).as_deref(), Some("清晨"), "{}", w.name);
    }
}

#[test]
fn a_world_write_with_several_sources_goes_when_any_one_is_deleted() {
    for w in &WORLDS {
        let (mut r, _dir) = repo();
        let ids = two_rounds(&mut r);
        (w.write)(&r, "清晨", &bg(&[&ids[0], &ids[1], &ids[3]]));
        delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
        assert_eq!((w.read)(&r), None, "{}", w.name);
    }
}

// ---- 地图节点与待审提议 ----

fn node(r: &SqliteCharacterMemoryRepository, id: &str) -> Option<String> {
    r.load_map_state(SESSION, id).expect("read").map(|n| n.name)
}

fn add_node(r: &SqliteCharacterMemoryRepository, id: &str, name: &str, by: &StateSource) {
    r.insert_map_state_by(SESSION, 1, id, None, name, None, "test", by)
        .expect("node");
}

#[test]
fn a_map_node_from_a_deleted_line_goes_and_an_owner_rename_keeps_it() {
    let (mut r, dir) = repo();
    let ids = two_rounds(&mut r);
    add_node(&r, "n1", "仙界", &by_self(&ids[1]));
    add_node(&r, "n2", "妖界", &by_self(&ids[1]));
    r.rename_map_node(SESSION, "n2", "魔界").expect("rename");
    add_node(&r, "n3", "冥界", &bg(&[&ids[1], &ids[3]]));
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert_eq!(node(&r, "n3"), None, "多来源：删一条，整次写入撤回");
    assert_eq!(node(&r, "n1").as_deref(), Some("仙界"));
    delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
    assert_eq!(node(&r, "n1"), None, "新建撤回");
    assert_eq!(node(&r, "n2").as_deref(), Some("魔界"), "主人改名挡住撤回");
    restore(&r, &dir, &[&ids[1]]);
    assert_eq!(node(&r, "n1").as_deref(), Some("仙界"));
    assert_eq!(node(&r, "n3"), None, "另一条来源仍删着");
}

#[test]
fn with_retraction_off_map_nodes_stay() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    add_node(&r, "n1", "仙界", &by_self(&ids[1]));
    delete_turns_with(&mut r, &[ids[1].clone()], off()).expect("delete");
    assert_eq!(node(&r, "n1").as_deref(), Some("仙界"));
}

fn pending_map_ids(r: &SqliteCharacterMemoryRepository) -> Vec<i64> {
    r.list_pending_map_changes(SESSION)
        .expect("pending")
        .into_iter()
        .map(|p| p.id)
        .collect()
}

fn ask_to_move(r: &SqliteCharacterMemoryRepository, by: &StateSource) -> i64 {
    r.add_pending_map_change_by(
        SESSION,
        3,
        "add",
        Some(""),
        "人界/长街/码头",
        Some("想去码头"),
        "move",
        CHAR_A,
        by,
    )
    .expect("pending")
}

#[test]
fn a_pending_move_from_a_deleted_reply_leaves_the_list_and_comes_back_on_restore() {
    let (mut r, dir) = repo();
    let ids = two_rounds(&mut r);
    let id = ask_to_move(&r, &by_self(&ids[3]));
    let report = delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(report.retracted >= 1);
    assert!(pending_map_ids(&r).is_empty());
    restore(&r, &dir, &[&ids[3]]);
    assert_eq!(pending_map_ids(&r), vec![id], "同一个编号回来");
}

#[test]
fn a_pending_move_written_before_the_reply_lands_gets_the_reply_as_its_source() {
    let (mut r, _dir) = repo();
    seed(&r);
    say(&mut r, USER, SourceType::UserMessage, "去码头吧。");
    let mark = r.state_journal_head(&session()).expect("head");
    //  回复落库前登记：记 `self`、暂无来源。
    ask_to_move(
        &r,
        &StateSource::new(StateActor::SelfWrite, Vec::<String>::new()),
    );
    let reply = say(
        &mut r,
        CHAR_A,
        SourceType::CharacterMessage,
        "我去码头看看。",
    );
    r.attach_state_journal_orphans(&session(), mark, &reply)
        .expect("attach");
    delete_turns(&mut r, &[reply]).expect("delete");
    assert!(pending_map_ids(&r).is_empty());
}

#[test]
fn an_approved_or_rejected_move_is_not_undone_by_deleting_the_reply() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let approved = ask_to_move(&r, &by_self(&ids[3]));
    let rejected = ask_to_move(&r, &by_self(&ids[3]));
    r.approve_pending_change(SESSION, approved)
        .expect("approve");
    r.reject_pending_change(SESSION, rejected).expect("reject");
    let node_id = format!("map_{approved:08}");
    assert!(node(&r, &node_id).is_some());
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(
        pending_map_ids(&r).is_empty(),
        "获批 / 驳回挡住撤回，提议不回来"
    );
    assert!(
        node(&r, &node_id).is_some(),
        "获批的地点没有来源，不撤（§5.10）"
    );
}

fn pending_states(r: &SqliteCharacterMemoryRepository) -> Vec<(i64, String)> {
    r.list_pending_state_changes(SESSION)
        .expect("pending")
        .into_iter()
        .map(|p| (p.id, p.after_value))
        .collect()
}

fn propose(r: &SqliteCharacterMemoryRepository, turn: &str) -> i64 {
    r.add_pending_state_change_by(
        SESSION,
        CHAR_B,
        "health",
        "Normal",
        "Injured",
        "被打了",
        CHAR_A,
        &by_self(turn),
    )
    .expect("propose")
}

#[test]
fn a_pending_state_proposal_from_a_deleted_reply_is_withdrawn() {
    let (mut r, dir) = repo();
    let ids = two_rounds(&mut r);
    let id = propose(&r, &ids[3]);
    assert_eq!(
        r.list_pending_state_changes(SESSION).expect("p")[0].source_turn,
        ids[3]
    );
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(pending_states(&r).is_empty());
    restore(&r, &dir, &[&ids[3]]);
    assert_eq!(pending_states(&r), vec![(id, "Injured".to_string())]);
}

#[test]
fn an_owner_edit_keeps_a_pending_proposal_and_retraction_off_keeps_it_too() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = propose(&r, &ids[3]);
    r.edit_pending_state_change(SESSION, id, "Unconscious")
        .expect("edit");
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert_eq!(pending_states(&r), vec![(id, "Unconscious".to_string())]);

    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = propose(&r, &ids[3]);
    delete_turns_with(&mut r, &[ids[3].clone()], off()).expect("delete");
    assert_eq!(pending_states(&r), vec![(id, "Injured".to_string())]);
}

#[test]
fn an_approved_proposal_and_its_landing_are_retracted_together() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = propose(&r, &ids[3]);
    //  批准：落地与清掉提议同来源（提议所在的回复）。
    let approved = StateSource::new(StateActor::Approved, [ids[3].as_str()]);
    r.save_character_state_by(
        &session(),
        &CharacterId::new(CHAR_B),
        None,
        Some(HealthStatus::Injured),
        &approved,
    )
    .expect("land");
    r.reject_pending_state_change_by(SESSION, id, &approved)
        .expect("clear");
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    assert!(pending_states(&r).is_empty(), "提议不回到待审列表");
    let b = r
        .load_character_state(&session(), &CharacterId::new(CHAR_B))
        .expect("state")
        .expect("row")
        .0;
    assert_eq!(b, HealthStatus::Normal, "落地撤回");
}

// ---- 主人才写的：章节、设定集、地点互通 ----

#[test]
fn chapters_lore_and_place_switches_are_journaled_as_owner_writes_and_never_retracted() {
    use dio_lorebook::lorebook::{EnabledOverrideStore, LorebookStore};
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let turn = TurnId::new(ids[1].as_str());
    let chapter = r
        .create_chapter(
            &session(),
            dio_store::ChapterLevel::Chapter,
            "",
            "第一章",
            std::slice::from_ref(&turn),
        )
        .expect("chapter");
    r.rename_chapter(&chapter, "开端").expect("rename");
    r.save_chapter_summary(&chapter, "两人见面。")
        .expect("summary");
    r.set_place_open_to_parent(SESSION, "人界/长街/茶馆/雅间", true)
        .expect("acoustics");
    let lore = dio_lorebook::lorebook::Lorebook::with_entry(
        dio_lorebook::lorebook::LoreEntry::new("e1", "灵气", "此界有灵气。", Vec::new()),
    );
    r.write_lorebook(&session(), &lore, "设定", 1)
        .expect("lore");
    r.write_entry_enabled(&session(), "e1", false)
        .expect("enabled");

    let journal = r.state_journal(&session()).expect("journal");
    for table in [
        "chapters",
        "place_acoustics",
        "lore_revisions",
        "lore_entry_enabled",
    ] {
        let rows: Vec<_> = journal.iter().filter(|e| e.table_name == table).collect();
        assert!(!rows.is_empty(), "{table} 记了账");
        assert!(
            rows.iter()
                .all(|e| e.actor == "user" && e.sources.is_empty()),
            "{table}：主人写的，没有来源"
        );
    }
    delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
    let chapters = r.list_chapters(&session()).expect("chapters");
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0].title, "开端");
    assert!(r.read_lorebook(&session()).is_ok());
    assert_eq!(
        r.open_place_paths(SESSION).expect("open"),
        vec!["人界/长街/茶馆/雅间".to_string()]
    );
}

// ---- 写闸：后台结果在依据的发言删掉之后才落地（契约 §5.12） ----

#[test]
fn a_late_state_settlement_whose_line_was_deleted_is_refused() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    let before = r.state_journal(&session()).expect("journal").len();
    let err = r
        .save_character_state_by(
            &session(),
            &CharacterId::new(CHAR_A),
            None,
            Some(HealthStatus::Dead),
            &bg(&[&ids[3]]),
        )
        .expect_err("refused");
    assert!(err.is_write_refused(), "{err}");
    assert_eq!(health(&r), HealthStatus::Normal, "数据没落");
    assert_eq!(
        r.state_journal(&session()).expect("journal").len(),
        before,
        "流水也没落"
    );
    let err = r
        .record_settlement_by(&session(), 2, &ids[2], 9, &bg(&[&ids[3]]))
        .expect_err("refused");
    assert!(err.is_write_refused());
    assert_eq!(r.last_settlement(&session()).expect("read"), None);
}

#[test]
fn a_write_with_one_deleted_source_among_several_is_refused_whole() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    delete_turns(&mut r, &[ids[1].clone()]).expect("delete");
    let err = r
        .save_character_state_by(
            &session(),
            &CharacterId::new(CHAR_A),
            Some(&CharacterPosition::new("人界", "长街", "码头")),
            Some(HealthStatus::Dead),
            &bg(&[&ids[0], &ids[1], &ids[3]]),
        )
        .expect_err("refused");
    assert!(err.is_write_refused());
    assert_eq!(health(&r), HealthStatus::Injured);
    assert_eq!(place(&r, CHAR_A), "茶馆", "整次写入都没落");
    //  其余来源都还在的写入照常。
    r.save_character_state_by(
        &session(),
        &CharacterId::new(CHAR_A),
        Some(&CharacterPosition::new("人界", "长街", "码头")),
        None,
        &bg(&[&ids[0], &ids[3]]),
    )
    .expect("lands");
    assert_eq!(place(&r, CHAR_A), "码头");
}

#[test]
fn a_late_background_memory_write_whose_line_was_deleted_is_refused() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    let id = note_by(&mut r, M1, &ids[0]);
    delete_turns(&mut r, &[ids[3].clone()]).expect("delete");
    let late = NewRevision::new(MemoryContent::new(M2, 1), WriteAuthority::Lazy)
        .with_evidence(vec![TurnId::new(ids[3].as_str())]);
    let err = r.add_revision(&id, late).expect_err("refused");
    assert!(dio_store::is_write_refused(&err.to_string()), "{err}");
    assert_eq!(recalled(&r, &id).as_deref(), Some(M1));
}

#[test]
fn an_edited_line_still_counts_as_said_and_owner_writes_pass_the_gate() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    dio_app::chat::edit_turn(&mut r, &ids[3], "我只是擦伤。").expect("edit");
    //  旧版本指向新版本，那句话还在：照常落地。
    r.save_character_state_by(
        &session(),
        &CharacterId::new(CHAR_A),
        None,
        Some(HealthStatus::Normal),
        &bg(&[&ids[3]]),
    )
    .expect("edited line is alive");
    delete_turns(&mut r, &[ids[2].clone()]).expect("delete");
    r.save_character_state(
        &session(),
        &CharacterId::new(CHAR_A),
        None,
        Some(HealthStatus::Dead),
    )
    .expect("owner write");
    assert_eq!(health(&r), HealthStatus::Dead);
}
