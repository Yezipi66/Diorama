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
    (SqliteCharacterMemoryRepository::open(&path).expect("store"), dir)
}

fn session() -> SessionId {
    SessionId::new(SESSION)
}

fn say(repo: &mut SqliteCharacterMemoryRepository, who: &str, kind: SourceType, body: &str) -> String {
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
        .edit_turn_text_in_place("我好像受伤了。", &dio_core::transcript::TurnId::new(ids[3].clone()))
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
