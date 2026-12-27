//! 多选删除：连续到末尾回滚状态快照，跳跃式只删消息（作者 2026-12-17）。
//! 以及编辑时把台词改记到不在场角色名下：说话人不知情。

use dio_app::chat::delete_turns;
use dio_core::memory::SourceType;
use dio_core::session::position::HealthStatus;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;
use tempfile::tempdir;

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const CHAR_A: &str = "char_00000001";

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("memory.db");
    (
        SqliteCharacterMemoryRepository::open(&path).expect("store"),
        dir,
    )
}

fn say(
    repo: &mut SqliteCharacterMemoryRepository,
    who: &str,
    kind: SourceType,
    body: &str,
) -> String {
    repo.append_turn(
        NewTurn::new(SessionId::new(SESSION), CharacterId::new(who), kind, body).expect("a turn"),
    )
    .expect("append")
    .as_str()
    .to_owned()
}

fn health(repo: &SqliteCharacterMemoryRepository) -> HealthStatus {
    repo.all_character_states(&SessionId::new(SESSION))
        .expect("states")
        .into_iter()
        .find(|(id, _, _)| id.as_str() == CHAR_A)
        .map(|(_, h, _)| h)
        .expect("char state")
}

fn set_health(repo: &SqliteCharacterMemoryRepository, h: HealthStatus) {
    repo.save_character_state(
        &SessionId::new(SESSION),
        &CharacterId::new(CHAR_A),
        None,
        Some(h),
    )
    .expect("save state");
}

fn bodies(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.recent_turns(&SessionId::new(SESSION), 50)
        .expect("recent")
        .into_iter()
        .map(|t| t.body)
        .collect()
}

/// 两轮：第一轮后角色健康，第二轮后受伤。
fn two_rounds(r: &mut SqliteCharacterMemoryRepository) -> Vec<String> {
    set_health(r, HealthStatus::Normal);
    let a = say(r, USER, SourceType::UserMessage, "你好。");
    let b = say(r, CHAR_A, SourceType::CharacterMessage, "你好。");
    let c = say(r, USER, SourceType::UserMessage, "小心！");
    let d = say(r, CHAR_A, SourceType::CharacterMessage, "我受伤了。");
    set_health(r, HealthStatus::Injured);
    vec![a, b, c, d]
}

#[test]
fn deleting_the_tail_rolls_state_back_to_before_the_first_deleted_line() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    assert_eq!(health(&r), HealthStatus::Injured);

    let report = delete_turns(&mut r, &[ids[3].clone(), ids[2].clone()]).expect("delete");
    assert_eq!(report.deleted, 2);
    assert!(report.tail);
    assert!(report.state_restored);
    assert_eq!(health(&r), HealthStatus::Normal, "回到「小心！」落库之前");
    assert_eq!(bodies(&r), ["你好。", "你好。"]);
}

#[test]
fn deleting_with_a_gap_keeps_the_state() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);

    let report = delete_turns(&mut r, &[ids[1].clone(), ids[3].clone()]).expect("delete");
    assert_eq!(report.deleted, 2);
    assert!(!report.tail, "中间跳过了「小心！」");
    assert!(!report.state_restored);
    assert_eq!(health(&r), HealthStatus::Injured);
    assert_eq!(bodies(&r), ["你好。", "小心！"]);
}

#[test]
fn deleting_older_lines_without_the_last_keeps_the_state() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);

    let report = delete_turns(&mut r, &[ids[0].clone(), ids[1].clone()]).expect("delete");
    assert!(!report.tail);
    assert_eq!(health(&r), HealthStatus::Injured);
}

#[test]
fn an_edited_line_rolls_back_through_its_original_snapshot() {
    let (mut r, _dir) = repo();
    let ids = two_rounds(&mut r);
    //  手改最后一句：新行没有自己的快照，沿版本链找旧行的。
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
