//! TurnGroup: the causal unit of a multi-character turn, not one message.
//!
//! The store folds a session into groups so the frontend does not re-derive the
//! grouping per view and drift between views. These tests pin the boundaries
//! that matter when a real session has been through `/retry`, `/edit` and an
//! interrupted reply.

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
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
