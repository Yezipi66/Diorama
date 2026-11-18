//! TurnGroup: the causal unit of a multi-character turn, not one message.
//!
//! The store folds a session into groups so the frontend does not re-derive the
//! grouping per view and drift between views. These tests pin the boundaries
//! that matter when a real session has been through `/retry`, `/edit` and an
//! interrupted reply.

use dio_core::memory::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;
use tempfile::tempdir;

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("memory.db");
    (
        SqliteCharacterMemoryRepository::open(&path).expect("store"),
        dir,
    )
}

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const CHAR_A: &str = "char_00000001";
const CHAR_B: &str = "char_00000002";

fn user_turn(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> String {
    repo.append_turn(
        NewTurn::new(
            SessionId::new(SESSION),
            CharacterId::new(USER),
            SourceType::UserMessage,
            body,
        )
        .expect("a valid turn"),
    )
    .expect("user turn")
    .as_str()
    .to_owned()
}

fn char_turn(repo: &mut SqliteCharacterMemoryRepository, who: &str, body: &str) -> String {
    repo.append_turn(
        NewTurn::new(
            SessionId::new(SESSION),
            CharacterId::new(who),
            SourceType::CharacterMessage,
            body,
        )
        .expect("a valid turn"),
    )
    .expect("character turn")
    .as_str()
    .to_owned()
}

#[test]
fn one_user_line_plus_its_replies_is_one_group() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "有人在吗");
    char_turn(&mut repo, CHAR_A, "（收剑）我在");
    char_turn(&mut repo, CHAR_B, "（抬头）也在");

    let groups = repo.turn_groups(&session, 50).expect("groups");
    assert_eq!(groups.len(), 1, "one input, one group");
    let g = &groups[0];
    assert_eq!(g.reply_count, 2, "both replies belong to that input");
    assert_eq!(g.turn_ids.len(), 2);
    assert_eq!(g.round_index, 1, "the first group is round one");
    assert!(g.user_turn_id.is_some());
    assert_eq!(g.group_id, "g_1", "the key is the user line's seq");
}

#[test]
fn each_user_line_opens_a_new_group() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "第一句");
    char_turn(&mut repo, CHAR_A, "回一");
    user_turn(&mut repo, "第二句");
    char_turn(&mut repo, CHAR_B, "回二");
    user_turn(&mut repo, "第三句");
    char_turn(&mut repo, CHAR_A, "回三");

    let groups = repo.turn_groups(&session, 50).expect("groups");
    assert_eq!(groups.len(), 3, "three inputs, three groups");
    assert_eq!(groups.iter().map(|g| g.reply_count).sum::<u32>(), 3);
    assert_eq!(
        groups.iter().map(|g| g.round_index).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[test]
fn the_same_transcript_always_produces_the_same_group_ids() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "有人在吗");
    char_turn(&mut repo, CHAR_A, "我在");

    let first: Vec<String> = repo
        .turn_groups(&session, 50)
        .expect("first read")
        .into_iter()
        .map(|g| g.group_id)
        .collect();
    // The id is derived from the user line's seq, which never moves for a
    // stored row — so a renderer keyed on it does not rebuild every group on
    // each read.
    let second: Vec<String> = repo
        .turn_groups(&session, 50)
        .expect("second read")
        .into_iter()
        .map(|g| g.group_id)
        .collect();
    assert_eq!(first, second);
}

#[test]
fn replies_before_the_first_user_line_still_have_a_group() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    // A story opened with a cold start speaks before the human does. Those
    // lines are history, not noise, so they keep a group of their own.
    char_turn(&mut repo, CHAR_A, "（睁眼）你醒了");

    let groups = repo.turn_groups(&session, 50).expect("groups");
    assert_eq!(groups.len(), 1);
    assert!(groups[0].user_turn_id.is_none());
    assert_eq!(groups[0].reply_count, 1);
}

#[test]
fn an_empty_session_has_no_groups_rather_than_an_error() {
    let (mut repo, _dir) = repo();
    let groups = repo
        .turn_groups(&SessionId::new(SESSION), 50)
        .expect("groups");
    assert!(groups.is_empty(), "nothing has been said; no groups");
}

#[test]
fn limit_keeps_the_most_recent_groups() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    for i in 0..5 {
        user_turn(&mut repo, &format!("第{i}句"));
        char_turn(&mut repo, CHAR_A, "回");
    }

    let groups = repo.turn_groups(&session, 2).expect("groups");
    // The tail is the live end of the story; the head is what a reader scrolled
    // past. `limit` should keep the tail.
    assert_eq!(groups.len(), 2);
    assert_eq!(groups.last().map(|g| g.round_index), Some(5));
}

#[test]
fn a_replaced_user_line_does_not_open_a_group() {
    // The doc on `turn_groups` says "a `UserMessage` that is not superseded
    // opens a group", and the code did not say it: a replaced user line
    // opened one too.
    //
    // It matters because `/retry` and `/edit` rewrite the user's line **in
    // place**. The old row stays on disk as history, and the new row takes
    // its position — so with the old row counted, the redone round appeared
    // twice: once as the round that was just redone, and once as a second,
    // empty round for a line that is history.
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "第一句");
    char_turn(&mut repo, CHAR_A, "回一");
    let second = user_turn(&mut repo, "第二句");
    let answer = char_turn(&mut repo, CHAR_B, "回二");

    // The rewrite: the replacement takes the old row's position, and the old
    // row points at it.
    let replacement = repo
        .replace_turn_in_place(
            NewTurn::new(
                SessionId::new(SESSION),
                CharacterId::new(USER),
                SourceType::UserMessage,
                "第二句",
            )
            .expect("a valid turn"),
            &TurnId::new(&second),
        )
        .expect("replaced in place");

    // And the round's answer goes back with it — the marker the CLI writes.
    // Spelled out rather than imported: `dio_store` cannot depend on
    // `dio_app`, and the literal is the contract — a non-empty
    // `superseded_by` means "not current", whatever it says.
    repo.supersede_turn(&TurnId::new(&answer), &TurnId::new("retracted"))
        .expect("the answer is withdrawn with the round");

    let groups = repo.turn_groups(&session, 50).expect("groups");
    assert_eq!(
        groups.len(),
        2,
        "two rounds were spoken and the rewrite did not add a third: {groups:?}"
    );
    let last = groups.last().expect("the last group");
    assert_eq!(
        last.user_turn_id.as_deref(),
        Some(replacement.as_str()),
        "the last group is the rewritten line, in its own position: {groups:?}"
    );
    assert_eq!(last.round_index, 2, "the redone round keeps its number");
    assert_eq!(
        last.reply_count, 0,
        "the answer to the redone round was withdrawn with it: {groups:?}"
    );
}

/// 分组头上的场景来自**开组那一行自己的场景**。
///
/// 这个字段从 v9 起就在契约里，后端一直给空串 —— 前端 `TurnGroup.tsx` 是
/// `{sceneAtStart ? …}` 渲染的，于是那块标签从来没出现过。用户换一处地方继续
/// 说话，分组头就该跟着换；不换等于告诉读者两组发生在同一间屋子。
#[test]
fn a_group_carries_the_scene_its_opening_line_was_said_in() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    let steps = CharacterPosition::new("冥界", "渡口", "石阶");
    repo.save_character_state(
        &session,
        &CharacterId::new(USER),
        Some(&steps),
        Some(HealthStatus::Normal),
    )
    .expect("the user is placed");

    user_turn(&mut repo, "第一问");
    char_turn(&mut repo, CHAR_A, "第一答");

    let bank = CharacterPosition::new("冥界", "渡口", "岸边");
    repo.save_character_state(
        &session,
        &CharacterId::new(USER),
        Some(&bank),
        Some(HealthStatus::Normal),
    )
    .expect("the user moves");

    user_turn(&mut repo, "第二问");
    char_turn(&mut repo, CHAR_A, "第二答");

    let groups = repo.turn_groups(&session, 10).expect("it groups");
    assert_eq!(groups.len(), 2);
    assert_eq!(
        groups[0].scene_at_start, "冥界/渡口/石阶",
        "the first group opened on the steps"
    );
    assert_eq!(
        groups[1].scene_at_start, "冥界/渡口/岸边",
        "and the second one opened on the bank, not where the story began"
    );
}
