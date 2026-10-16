//! speaker_stats: who has actually been carrying the conversation.
//!
//! The store folds a session into narrative groups; this is the tally over
//! the recent window of those groups, so the director bar can show a rotation
//! that has gone lopsided. These tests pin the boundaries that matter — the
//! same superseded-row exclusion `turn_groups` applies, the same window, and
//! the user not being counted as a speaker.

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

fn counts(stats: &[(String, u32)], who: &str) -> u32 {
    stats
        .iter()
        .find(|(id, _)| id == who)
        .map(|(_, n)| *n)
        .unwrap_or(0)
}

#[test]
fn each_speaker_is_counted_in_the_recent_window() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "有人在吗");
    char_turn(&mut repo, CHAR_A, "（收剑）我在");
    char_turn(&mut repo, CHAR_B, "（抬头）也在");
    char_turn(&mut repo, CHAR_A, "（看向门口）先说要紧事");

    let stats = repo.speaker_stats(&session, 50).expect("stats");
    assert_eq!(counts(&stats, CHAR_A), 2);
    assert_eq!(counts(&stats, CHAR_B), 1);
    // The user who opened the group is not a speaker. Counting them would
    // make the user an entry in a bar about which characters are hogging.
    assert_eq!(counts(&stats, USER), 0);
    // Loudest first, so the imbalance is the lead row rather than one the
    // reader scans for.
    assert_eq!(
        stats.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        vec![CHAR_A, CHAR_B]
    );
}

#[test]
fn counts_sum_to_the_session_reply_count() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "一");
    char_turn(&mut repo, CHAR_A, "回一");
    user_turn(&mut repo, "二");
    char_turn(&mut repo, CHAR_B, "回二");
    char_turn(&mut repo, CHAR_A, "回三");

    let groups = repo.turn_groups(&session, 50).expect("groups");
    let replies: u32 = groups.iter().map(|g| g.reply_count).sum();
    let stats = repo.speaker_stats(&session, 50).expect("stats");
    let total: u32 = stats.iter().map(|(_, n)| *n).sum();
    assert_eq!(total, replies, "the tally covers every reply, once");
}

#[test]
fn the_window_keeps_the_most_recent_groups() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    // Three old rounds where B talks, then two recent ones where A does.
    for i in 0..3 {
        user_turn(&mut repo, &format!("旧{i}"));
        char_turn(&mut repo, CHAR_B, "旧回");
    }
    for i in 0..2 {
        user_turn(&mut repo, &format!("新{i}"));
        char_turn(&mut repo, CHAR_A, "新回");
    }

    let stats = repo.speaker_stats(&session, 2).expect("stats");
    assert_eq!(counts(&stats, CHAR_A), 2, "only the recent window is read");
    assert_eq!(
        counts(&stats, CHAR_B),
        0,
        "the bar is about the recent rotation, not the whole session"
    );
}

#[test]
fn superseded_replies_are_not_counted() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "一");
    let first = char_turn(&mut repo, CHAR_A, "被换掉的那版");
    let second = char_turn(&mut repo, CHAR_A, "留下来的那版");
    // `/retry` marks the replaced row; the same exclusion `turn_groups` uses.
    repo.supersede_turn(
        &dio_core::transcript::TurnId::new(first),
        &dio_core::transcript::TurnId::new(second),
    )
    .expect("supersede");

    let stats = repo.speaker_stats(&session, 50).expect("stats");
    assert_eq!(
        counts(&stats, CHAR_A),
        1,
        "a reply nobody saw is not a reply anybody made"
    );
}

#[test]
fn an_empty_session_has_no_stats_rather_than_an_error() {
    let (repo, _dir) = repo();
    let stats = repo
        .speaker_stats(&SessionId::new(SESSION), 50)
        .expect("stats");
    assert!(stats.is_empty(), "nothing has been said; nobody has spoken");
}

#[test]
fn a_session_with_no_replies_yet_has_no_stats() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    // A user who typed and got nothing back: the group exists, no speaker does.
    user_turn(&mut repo, "有人在吗");

    let stats = repo.speaker_stats(&session, 50).expect("stats");
    assert!(stats.is_empty(), "an empty group has no speakers to report");
}

#[test]
fn a_zero_limit_returns_nothing() {
    let (mut repo, _dir) = repo();
    let session = SessionId::new(SESSION);

    user_turn(&mut repo, "一");
    char_turn(&mut repo, CHAR_A, "回一");

    // The group limit means the same thing it does in `turn_groups`. Zero
    // groups is no groups, not "all of them".
    let stats = repo.speaker_stats(&session, 0).expect("stats");
    assert!(stats.is_empty());
}
