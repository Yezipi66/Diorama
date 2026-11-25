//! `append_turn` 在 `sessions` 没有行时补出来的行，必须有真正的世界名。
//!
//! 背景（Hark 验收 #19 阻塞项）：兜底曾把 session id（`story_00000031`）
//! 当 title 写进去。而 dio_app 的 `ensure_session_row` 看到行已存在就不碰
//! title（保护用户改过的名字），于是这个 id 会永远留在会话列表里。
//!
//! 这里只测 store 层：兜底行的名字走 `dio_core::session::next_world_name`，
//! 与开局建行是同一条规则。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;

fn say(repo: &mut SqliteCharacterMemoryRepository, session: &SessionId, kind: SourceType) {
    let speaker = match kind {
        SourceType::UserMessage => CharacterId::new("user_00000001"),
        _ => CharacterId::new("char_00000001"),
    };
    let turn = NewTurn::new(session.clone(), speaker, kind, "一").expect("a turn is valid");
    repo.append_turn(turn).expect("appended");
}

fn title_of(repo: &SqliteCharacterMemoryRepository, session: &SessionId) -> String {
    repo.session_rows()
        .expect("session rows read")
        .into_iter()
        .find(|(sid, _, _, _, _)| sid == session)
        .map(|(_, title, _, _, _)| title)
        .expect("the session has a row")
}

#[test]
fn a_turn_without_a_session_row_names_the_world_not_the_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).expect("store opens");
    let s = SessionId::new("story_00000031");

    say(&mut repo, &s, SourceType::UserMessage);

    let title = title_of(&repo, &s);
    assert_ne!(
        title,
        s.as_str(),
        "the fallback must not use the session id as the name"
    );
    assert_eq!(title, "世界1");
}

#[test]
fn the_fallback_name_skips_names_already_taken() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).expect("store opens");
    let first = SessionId::new("story_00000001");
    let second = SessionId::new("story_00000002");
    repo.ensure_session(&first, "世界1").expect("ensure");

    say(&mut repo, &second, SourceType::CharacterMessage);

    assert_eq!(title_of(&repo, &second), "世界2");
}

#[test]
fn the_fallback_row_still_records_the_wall_clock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).expect("store opens");
    let s = SessionId::new("story_00000001");

    say(&mut repo, &s, SourceType::CharacterMessage);

    let row = repo
        .session_rows()
        .expect("session rows read")
        .into_iter()
        .find(|(sid, _, _, _, _)| sid == &s)
        .expect("row");
    assert!(
        row.4.is_some(),
        "last_reply_at must be set by the fallback insert"
    );
    assert!(row.3.is_none(), "last_user_message_at must stay untouched");
}

#[test]
fn an_existing_row_keeps_the_name_the_user_gave_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).expect("store opens");
    let s = SessionId::new("story_00000001");
    repo.ensure_session(&s, "长安夜").expect("ensure");

    say(&mut repo, &s, SourceType::UserMessage);

    assert_eq!(title_of(&repo, &s), "长安夜");
}
