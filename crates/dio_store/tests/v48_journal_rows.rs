//! v48：按行存放的数据进流水账 —— 记忆、会话卡实例、卡片修订链。
//!
//! 契约 §5.3 第 3 点：以一次写入为单位，来源里只要有一条被删，整次写入撤回；
//! 新建 → 这一行不存在（记忆软删、修订版本藏起），更新 → 退回上一版；其他发言
//! 后来的写入各自保留；结果与删除顺序无关；主人手改不撤，但挡住撤回。

use dio_core::card_field::{card_content_hash, ClaimSource, FieldChangeClaim};
use dio_core::card_revision::{CardRevision, CardRevisionStore};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::memory::{
    ActiveMemoryHeadSource, CharacterMemoryRepository, CharacterMemoryScope, ForceWrite,
    ForceWriteIdempotencyKey, MemoryContent, MemoryId, MemoryStatus, NewRevision, SourceRef,
    SourceType, WriteAuthority,
};
use dio_core::session::{CardInstance, CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::{
    RetractPolicy, SqliteCharacterMemoryRepository, StateActor, StateSource, SCHEMA_VERSION,
};

const S: &str = "story_00000001";
const A: &str = "char_00000001";

fn open() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
    (repo, dir)
}

fn sid() -> SessionId {
    SessionId::new(S)
}

fn who() -> CharacterId {
    CharacterId::new(A)
}

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(sid(), who())
}

fn say(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> String {
    repo.append_turn(NewTurn::new(sid(), who(), SourceType::CharacterMessage, body).unwrap())
        .unwrap()
        .as_str()
        .to_owned()
}

/// 删除 = 软删发言 + 撤回它们记的账（聊天循环里就是这两步）。
fn delete(repo: &mut SqliteCharacterMemoryRepository, ids: &[&str]) {
    for id in ids {
        repo.supersede_turn(&TurnId::new(*id), &TurnId::new("deleted"))
            .unwrap();
    }
    let turns: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    repo.retract_turns(&sid(), &turns, RetractPolicy::default(), "删除发言")
        .unwrap();
}

fn content(body: &str) -> MemoryContent {
    MemoryContent::new(body, 1)
}

/// 角色自己记下一件事（【记】的样子：来源是回复的 id，写在 `provenance.source_turn`）。
fn self_note(
    repo: &mut SqliteCharacterMemoryRepository,
    body: &str,
    turn: Option<&str>,
) -> MemoryId {
    let key = format!("note:{body}");
    let mut w = ForceWrite::new(
        scope(),
        content(body),
        WriteAuthority::SlashCommand,
        vec![SourceRef::new(
            sid(),
            OutputAttemptId::new(key.clone()),
            who(),
        )],
    );
    w.provenance.source_turn = turn.map(TurnId::new);
    repo.force_write(w, ForceWriteIdempotencyKey::new(key))
        .unwrap()
        .memory
}

/// 后台更新一条记忆：来源是它引用的整段发言。
fn bg_update(
    repo: &mut SqliteCharacterMemoryRepository,
    id: &MemoryId,
    body: &str,
    turns: &[&str],
) {
    let rev = NewRevision::new(content(body), WriteAuthority::Lazy)
        .with_evidence(turns.iter().map(|t| TurnId::new(*t)).collect());
    repo.add_revision(id, rev).unwrap();
}

/// 主人在界面上改：没有来源。
fn user_update(repo: &mut SqliteCharacterMemoryRepository, id: &MemoryId, body: &str) {
    repo.add_revision(
        id,
        NewRevision::new(content(body), WriteAuthority::SlashCommand),
    )
    .unwrap();
}

/// 召回读到的样子：`None` = 不在召回里。
fn recalled(repo: &SqliteCharacterMemoryRepository, id: &MemoryId) -> Option<String> {
    repo.active_memory_heads_for(&scope())
        .unwrap()
        .into_iter()
        .find(|h| &h.memory == id)
        .map(|h| h.content.body)
}

/// 界面读到的样子：最后一条有效修订（`list_memories` 就这么读）。
fn shown(repo: &SqliteCharacterMemoryRepository, id: &MemoryId) -> Option<String> {
    repo.effective_revisions(id)
        .unwrap()
        .pop()
        .map(|r| r.content.body)
}

#[test]
fn a_fresh_store_is_v48_with_a_retracted_column_on_card_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    SqliteCharacterMemoryRepository::open(&path).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 48);
    let col: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('card_revisions') WHERE name='retracted_at'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(col, 1);
}

#[test]
fn a_v47_database_gains_the_column_and_keeps_its_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    {
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        repo.insert_card_revision(&CardRevision::baseline(who(), card(), 1))
            .unwrap();
    }
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE card_revisions DROP COLUMN retracted_at; PRAGMA user_version = 47;",
        )
        .unwrap();
    }
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    assert_eq!(repo.load_card_revisions(&who()).unwrap().len(), 1);
}

#[test]
fn every_memory_write_is_journaled_with_its_real_turns_only() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "我记住了。");
    let t2 = say(&mut repo, "后来又想起一件。");
    let id = self_note(&mut repo, "{{char_00000001:甲}}见过那把伞", Some(&t1));
    bg_update(
        &mut repo,
        &id,
        "{{char_00000001:甲}}见过那把黑伞",
        &[&t1, &t2],
    );
    user_update(&mut repo, &id, "{{char_00000001:甲}}见过那把旧黑伞");
    let _manual = self_note(&mut repo, "{{char_00000001:甲}}手写的一条", None);

    let rows: Vec<_> = repo
        .state_journal(&sid())
        .unwrap()
        .into_iter()
        .filter(|e| e.table_name == "memories")
        .collect();
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[0].actor, "self");
    assert_eq!(rows[0].sources, vec![t1.clone()]);
    assert!(rows[0].before.is_none());
    assert_eq!(rows[0].after.as_ref().unwrap()["status"], "Active");
    assert_eq!(rows[1].actor, "bg");
    assert_eq!(rows[1].sources, vec![t1.clone(), t2.clone()]);
    assert_eq!(rows[2].actor, "user");
    assert!(rows[2].sources.is_empty());
    // 幂等键不是发言：手写的那条没有来源。
    assert_eq!(rows[3].actor, "user");
    assert!(rows[3].sources.is_empty());
}

#[test]
fn deleting_the_turn_that_created_a_memory_soft_deletes_it_and_restoring_brings_it_back() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "我记住了。");
    let id = self_note(&mut repo, "{{char_00000001:甲}}见过那把伞", Some(&t1));
    assert!(recalled(&repo, &id).is_some());

    delete(&mut repo, &[&t1]);
    assert_eq!(repo.memory(&id).unwrap().status, MemoryStatus::SoftDeleted);
    assert_eq!(recalled(&repo, &id), None);
    assert_eq!(shown(&repo, &id), None, "撤回的新建不留有效修订");

    repo.unretract_turns(
        &sid(),
        std::slice::from_ref(&t1),
        RetractPolicy::default(),
        "恢复",
    )
    .unwrap();
    assert_eq!(repo.memory(&id).unwrap().status, MemoryStatus::Active);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}见过那把伞")
    );
    assert_eq!(
        shown(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}见过那把伞")
    );
}

#[test]
fn deleting_the_turn_of_an_update_restores_the_previous_text() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let t2 = say(&mut repo, "二");
    let id = self_note(&mut repo, "{{char_00000001:甲}}旧文字", Some(&t1));
    bg_update(&mut repo, &id, "{{char_00000001:甲}}新文字", &[&t2]);
    delete(&mut repo, &[&t2]);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}旧文字")
    );
    assert_eq!(
        shown(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}旧文字")
    );
    // 之后再改一次不撞编号。
    user_update(&mut repo, &id, "{{char_00000001:甲}}再改");
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}再改")
    );
    assert_eq!(
        shown(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}再改")
    );
}

#[test]
fn a_later_write_from_another_turn_survives_deleting_the_creator() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let t2 = say(&mut repo, "二");
    let id = self_note(&mut repo, "{{char_00000001:甲}}旧文字", Some(&t1));
    bg_update(&mut repo, &id, "{{char_00000001:甲}}新文字", &[&t2]);
    delete(&mut repo, &[&t1]);
    assert_eq!(repo.memory(&id).unwrap().status, MemoryStatus::Active);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}新文字")
    );
    assert_eq!(
        shown(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}新文字")
    );
}

/// 三句话各写一次，按每一种顺序删其中两句、或者三句全删，结果都一样。
#[test]
fn the_result_does_not_depend_on_the_deletion_order() {
    fn run(order: &[usize], keep_last: bool) -> (MemoryStatus, Option<String>, Option<String>) {
        let (mut repo, _d) = open();
        let t: Vec<String> = (0..3)
            .map(|i| say(&mut repo, &format!("第{i}句")))
            .collect();
        let id = self_note(&mut repo, "{{char_00000001:甲}}v1", Some(&t[0]));
        bg_update(&mut repo, &id, "{{char_00000001:甲}}v2", &[&t[1]]);
        bg_update(&mut repo, &id, "{{char_00000001:甲}}v3", &[&t[2]]);
        for i in order {
            if keep_last && *i == 1 {
                continue;
            }
            delete(&mut repo, &[&t[*i]]);
        }
        (
            repo.memory(&id).unwrap().status,
            recalled(&repo, &id),
            shown(&repo, &id),
        )
    }
    let orders: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let all: Vec<_> = orders.iter().map(|o| run(o, false)).collect();
    for r in &all {
        assert_eq!(r, &(MemoryStatus::SoftDeleted, None, None));
    }
    // 只删第 0、2 句：剩第 1 句写的 v2。
    let partial: Vec<_> = orders.iter().map(|o| run(o, true)).collect();
    for r in &partial {
        assert_eq!(
            r,
            &(
                MemoryStatus::Active,
                Some("{{char_00000001:甲}}v2".to_string()),
                Some("{{char_00000001:甲}}v2".to_string())
            )
        );
    }
}

#[test]
fn an_owner_edit_is_never_retracted_and_blocks_the_retraction_before_it() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let id = self_note(&mut repo, "{{char_00000001:甲}}模型写的", Some(&t1));
    user_update(&mut repo, &id, "{{char_00000001:甲}}主人改的");
    delete(&mut repo, &[&t1]);
    assert_eq!(repo.memory(&id).unwrap().status, MemoryStatus::Active);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}主人改的")
    );

    // 主人删掉的记忆，删除发言也不会让它回来。
    let t2 = say(&mut repo, "二");
    let other = self_note(&mut repo, "{{char_00000001:甲}}另一条", Some(&t2));
    let t3 = say(&mut repo, "三");
    bg_update(&mut repo, &other, "{{char_00000001:甲}}另一条改", &[&t3]);
    repo.soft_delete_memory(&other).unwrap();
    delete(&mut repo, &[&t3]);
    assert_eq!(
        repo.memory(&other).unwrap().status,
        MemoryStatus::SoftDeleted
    );
}

#[test]
fn a_write_with_several_sources_is_retracted_when_any_one_is_deleted() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let t2 = say(&mut repo, "二");
    let t3 = say(&mut repo, "三");
    let id = self_note(&mut repo, "{{char_00000001:甲}}原文", Some(&t1));
    bg_update(&mut repo, &id, "{{char_00000001:甲}}合并后", &[&t2, &t3]);
    delete(&mut repo, &[&t3]);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}原文")
    );
    // 恢复 t3 但 t2 没删：整次写入回来。
    repo.unretract_turns(
        &sid(),
        std::slice::from_ref(&t3),
        RetractPolicy::default(),
        "恢复",
    )
    .unwrap();
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}合并后")
    );
}

#[test]
fn a_memory_with_no_turn_behind_it_is_never_retracted() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let id = self_note(&mut repo, "{{char_00000001:甲}}手写", None);
    delete(&mut repo, &[&t1]);
    assert_eq!(
        recalled(&repo, &id).as_deref(),
        Some("{{char_00000001:甲}}手写")
    );
}

// ---- 会话卡实例 ----

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: who(),
        core: CharacterCore {
            name: "画师".to_string(),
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

fn with_personality(p: &str) -> CharacterCard {
    let mut c = card();
    c.core.core_personality = vec![p.to_string()];
    c
}

fn instance_personality(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.load_card_instance(&sid(), &who())
        .unwrap()
        .unwrap()
        .card
        .core
        .core_personality
}

#[test]
fn a_long_term_save_of_the_card_instance_is_retracted_as_a_whole() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let t2 = say(&mut repo, "二");
    let t3 = say(&mut repo, "三");
    repo.save_card_instance_by(
        &sid(),
        &who(),
        &CardInstance::new(0, card()),
        &StateSource::system(),
    )
    .unwrap();
    let bg = |turns: &[&str]| StateSource::new(StateActor::Bg, turns.iter().copied());
    repo.save_card_instance_by(
        &sid(),
        &who(),
        &CardInstance::new(0, with_personality("记仇")),
        &bg(&[&t1, &t2]),
    )
    .unwrap();
    repo.save_card_instance_by(
        &sid(),
        &who(),
        &CardInstance::new(0, with_personality("记仇又心软")),
        &bg(&[&t3]),
    )
    .unwrap();

    let report = repo
        .retract_turns(
            &sid(),
            std::slice::from_ref(&t3),
            RetractPolicy::default(),
            "删除",
        )
        .unwrap();
    assert_eq!(report.cards, vec![A.to_string()]);
    assert_eq!(instance_personality(&repo), vec!["记仇"]);
    repo.retract_turns(
        &sid(),
        std::slice::from_ref(&t1),
        RetractPolicy::default(),
        "删除",
    )
    .unwrap();
    assert_eq!(instance_personality(&repo), vec!["寡言"], "退回种子那张");

    // 主人手改挡住撤回。
    let t4 = say(&mut repo, "四");
    repo.save_card_instance_by(
        &sid(),
        &who(),
        &CardInstance::new(0, with_personality("暴躁")),
        &bg(&[&t4]),
    )
    .unwrap();
    repo.save_card_instance(
        &sid(),
        &who(),
        &CardInstance::new(0, with_personality("温和")),
    )
    .unwrap();
    repo.retract_turns(
        &sid(),
        std::slice::from_ref(&t4),
        RetractPolicy::default(),
        "删除",
    )
    .unwrap();
    assert_eq!(instance_personality(&repo), vec!["温和"]);
}

// ---- 卡片修订链 ----

fn claim(before: &str, after: &str, base: &str, turns: &[&str]) -> FieldChangeClaim {
    FieldChangeClaim {
        character: who(),
        field: "core.core_personality".to_string(),
        before: before.to_string(),
        after: after.to_string(),
        reason: "一段时间以来他变了。".to_string(),
        source_turn_ids: turns.iter().map(|t| t.to_string()).collect(),
        base_card_version: base.to_string(),
        source: ClaimSource::Llm,
    }
}

fn head(repo: &SqliteCharacterMemoryRepository) -> (u64, Vec<String>) {
    let h = repo.load_card_revisions(&who()).unwrap();
    let last = h.last().unwrap();
    (last.version, last.card.core.core_personality.clone())
}

#[test]
fn a_card_version_backed_by_a_deleted_turn_is_hidden_and_the_chain_keeps_one_line() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    let t2 = say(&mut repo, "二");
    repo.insert_card_revision(&CardRevision::baseline(who(), card(), 1))
        .unwrap();
    let v1 = repo
        .apply_card_claim(
            &claim("寡言", "记仇", &card_content_hash(&card()), &[&t1]),
            2,
        )
        .unwrap();
    let v2 = repo
        .apply_card_claim(&claim("记仇", "记仇又心软", &v1.content_hash, &[&t2]), 3)
        .unwrap();
    assert_eq!(v2.version, 2);

    delete(&mut repo, &[&t2]);
    assert_eq!(head(&repo), (1, vec!["记仇".to_string()]));
    // 版本号不复用：下一版是 3，父版本是露出来的头 1。
    let v3 = repo
        .apply_card_claim(
            &claim(
                "记仇",
                "记仇但守信",
                &v1.content_hash,
                &["user:manual-edit"],
            ),
            4,
        )
        .unwrap();
    assert_eq!((v3.version, v3.parent), (3, Some(1)));

    // 删 t1：v1 藏起，v3 是之后的写入，保留。
    delete(&mut repo, &[&t1]);
    assert_eq!(head(&repo), (3, vec!["记仇但守信".to_string()]));
    let shown: Vec<u64> = repo
        .load_card_revisions(&who())
        .unwrap()
        .iter()
        .map(|r| r.version)
        .collect();
    assert_eq!(shown, vec![0, 3]);

    // 恢复 t2：v2 露出，但头仍是最后一次写入 v3。
    repo.unretract_turns(
        &sid(),
        std::slice::from_ref(&t2),
        RetractPolicy::default(),
        "恢复",
    )
    .unwrap();
    assert_eq!(head(&repo).0, 3);
}

#[test]
fn an_owner_card_version_is_never_hidden() {
    let (mut repo, _d) = open();
    let t1 = say(&mut repo, "一");
    repo.insert_card_revision(&CardRevision::baseline(who(), card(), 1))
        .unwrap();
    repo.apply_card_claim(
        &claim(
            "寡言",
            "温和",
            &card_content_hash(&card()),
            &["user:manual-edit"],
        ),
        2,
    )
    .unwrap();
    delete(&mut repo, &[&t1]);
    assert_eq!(head(&repo), (1, vec!["温和".to_string()]));
    let journal = repo.state_journal(&SessionId::new("")).unwrap();
    assert!(journal.iter().all(|e| e.sources.is_empty()), "{journal:?}");
    assert_eq!(
        journal
            .iter()
            .filter(|e| e.table_name == "card_revisions")
            .count(),
        2
    );
}
