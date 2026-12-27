//! 进世界读历史按**用户发言**分页：默认最近 20 句用户发言及其后的全部行，
//! 往上翻再取更早的 20 句。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;

fn session() -> SessionId {
    SessionId::new("s1")
}

fn push(
    repo: &mut SqliteCharacterMemoryRepository,
    who: &str,
    kind: SourceType,
    body: &str,
) -> TurnId {
    repo.append_turn(NewTurn::new(session(), CharacterId::new(who), kind, body).unwrap())
        .unwrap()
}

fn open() -> (tempfile::TempDir, SqliteCharacterMemoryRepository) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(&dir.path().join("store.db")).unwrap();
    (dir, repo)
}

/// 开场白 + 5 轮（每轮 1 句用户 + 2 句角色）。
fn story(repo: &mut SqliteCharacterMemoryRepository) {
    push(repo, "char_0000000a", SourceType::Narration, "开场");
    for round in 1..=5 {
        push(
            repo,
            "user_00000001",
            SourceType::UserMessage,
            &format!("问{round}"),
        );
        push(
            repo,
            "char_0000000a",
            SourceType::CharacterMessage,
            &format!("甲答{round}"),
        );
        push(
            repo,
            "char_0000000b",
            SourceType::CharacterMessage,
            &format!("乙答{round}"),
        );
    }
}

fn bodies(page: &dio_store::HistoryPage) -> Vec<String> {
    page.turns.iter().map(|t| t.body.clone()).collect()
}

#[test]
fn the_newest_page_starts_at_a_user_line_and_runs_to_the_end() {
    let (_dir, mut repo) = open();
    story(&mut repo);
    let page = repo.history_page(&session(), None, 2).unwrap();
    assert_eq!(
        bodies(&page),
        vec!["问4", "甲答4", "乙答4", "问5", "甲答5", "乙答5"]
    );
    assert!(page.has_more);
}

#[test]
fn an_older_page_stops_right_before_the_cursor_and_reaches_the_opening() {
    let (_dir, mut repo) = open();
    story(&mut repo);
    let newest = repo.history_page(&session(), None, 2).unwrap();
    let cursor = newest.turns[0].seq;
    let older = repo.history_page(&session(), Some(cursor), 2).unwrap();
    assert_eq!(
        bodies(&older),
        vec!["问2", "甲答2", "乙答2", "问3", "甲答3", "乙答3"]
    );
    assert!(older.has_more);
    let oldest = repo
        .history_page(&session(), Some(older.turns[0].seq), 2)
        .unwrap();
    assert_eq!(bodies(&oldest), vec!["开场", "问1", "甲答1", "乙答1"]);
    assert!(!oldest.has_more, "开场白已在本页，再往前没有了");
}

#[test]
fn a_short_story_comes_back_whole() {
    let (_dir, mut repo) = open();
    story(&mut repo);
    let page = repo.history_page(&session(), None, 20).unwrap();
    assert_eq!(page.turns.len(), 16);
    assert!(!page.has_more);
}

#[test]
fn replaced_lines_do_not_count_as_rounds_or_show_up() {
    let (_dir, mut repo) = open();
    story(&mut repo);
    let latest = repo.recent_turns(&session(), 3).unwrap();
    let user_line = latest[0].id.clone();
    repo.replace_turn_in_place(
        NewTurn::new(
            session(),
            CharacterId::new("user_00000001"),
            SourceType::UserMessage,
            "问5（改）",
        )
        .unwrap(),
        &user_line,
    )
    .unwrap();
    let page = repo.history_page(&session(), None, 1).unwrap();
    assert_eq!(bodies(&page), vec!["问5（改）", "甲答5", "乙答5"]);
}
