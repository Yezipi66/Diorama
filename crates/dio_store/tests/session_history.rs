//! Tests for session history retrieval through SqliteCharacterMemoryRepository.
//!
//! Verifies that `recent_turns` returns turns oldest-first, respects the limit,
//! and correctly isolates turns by session — the same contract the
//! `get_session_history` Tauri command relies on.

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000101")
}

fn append_user_turn(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    body: &str,
) {
    let turn = NewTurn::new(session.clone(), user(), SourceType::UserMessage, body).unwrap();
    repo.append_turn(turn).unwrap();
}

fn append_character_turn(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    body: &str,
) {
    let turn = NewTurn::new(
        session.clone(),
        character(),
        SourceType::CharacterMessage,
        body,
    )
    .unwrap();
    repo.append_turn(turn).unwrap();
}

#[test]
fn recent_turns_returns_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let session = SessionId::new("story_00000001");
    append_user_turn(&mut repo, &session, "第一");
    append_character_turn(&mut repo, &session, "第二");
    append_user_turn(&mut repo, &session, "第三");

    let bodies: Vec<String> = repo
        .recent_turns(&session, 10)
        .unwrap()
        .into_iter()
        .map(|t| t.body)
        .collect();

    assert_eq!(bodies, vec!["第一", "第二", "第三"]);
}

#[test]
fn recent_turns_respects_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let session = SessionId::new("story_00000001");
    for i in 0..5 {
        append_user_turn(&mut repo, &session, &format!("消息{}", i));
    }

    let turns = repo.recent_turns(&session, 3).unwrap();
    assert_eq!(turns.len(), 3);
    // Oldest first, so the last 3 are messages 2, 3, 4
    assert_eq!(turns[0].body, "消息2");
    assert_eq!(turns[1].body, "消息3");
    assert_eq!(turns[2].body, "消息4");
}

#[test]
fn recent_turns_isolates_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let s1 = SessionId::new("story_00000001");
    let s2 = SessionId::new("story_00000002");

    append_user_turn(&mut repo, &s1, "只属于 s1");
    append_user_turn(&mut repo, &s2, "只属于 s2");

    let s1_turns = repo.recent_turns(&s1, 10).unwrap();
    assert_eq!(s1_turns.len(), 1);
    assert_eq!(s1_turns[0].body, "只属于 s1");

    let s2_turns = repo.recent_turns(&s2, 10).unwrap();
    assert_eq!(s2_turns.len(), 1);
    assert_eq!(s2_turns[0].body, "只属于 s2");
}

#[test]
fn recent_turns_returns_empty_for_unknown_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let session = SessionId::new("story_99999999");
    let turns = repo.recent_turns(&session, 10).unwrap();
    assert!(turns.is_empty());
}

#[test]
fn recent_turns_preserves_turn_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let session = SessionId::new("story_00000001");
    append_user_turn(&mut repo, &session, "用户消息");
    append_character_turn(&mut repo, &session, "角色回复");

    let turns = repo.recent_turns(&session, 10).unwrap();
    assert_eq!(turns.len(), 2);

    // User turn has no character name
    assert!(turns[0].speaker.is_user());
    assert_eq!(turns[0].kind, SourceType::UserMessage);

    // Character turn has a character speaker
    assert!(!turns[1].speaker.is_user());
    assert_eq!(turns[1].kind, SourceType::CharacterMessage);

    // Turn IDs are unique
    assert_ne!(turns[0].id.as_str(), turns[1].id.as_str());
}
