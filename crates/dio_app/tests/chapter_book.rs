//! 故事书：统一写入再写一次是更新同一条，不是再写一条。

use dio_core::memory::{CharacterMemoryRepository, CharacterMemoryScope, MemoryStatus, SourceType};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::{ChapterLevel, ChapterMemoryMode, SqliteCharacterMemoryRepository};

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const HERO: &str = "char_00000001";

#[test]
fn rewriting_a_unified_memory_updates_the_same_memory() {
    let dir = tempfile::tempdir().expect("dir");
    let mut repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).expect("store");
    let session = SessionId::new(SESSION);
    let a = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                CharacterId::new(USER),
                SourceType::UserMessage,
                "你好。",
            )
            .unwrap(),
        )
        .unwrap();
    let b = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                CharacterId::new(HERO),
                SourceType::CharacterMessage,
                "嗯。",
            )
            .unwrap(),
        )
        .unwrap();
    let chapter = repo
        .create_chapter(&session, ChapterLevel::Chapter, "", "第一章", &[a, b])
        .unwrap();
    let hero = CharacterId::new(HERO);

    let (first, updated) = dio_app::chapter_book::save_unified(
        &mut repo,
        &session,
        &chapter,
        &hero,
        "{{char_00000001:陆迟}}初见{{user_00000001:旅人}}。",
        false,
    )
    .expect("first write");
    assert!(!updated);

    let (second, updated) = dio_app::chapter_book::save_unified(
        &mut repo,
        &session,
        &chapter,
        &hero,
        "{{char_00000001:陆迟}}在雨夜初见{{user_00000001:旅人}}。",
        true,
    )
    .expect("rewrite");
    assert!(updated, "再写一次是更新");
    assert_eq!(first, second);

    let scope = CharacterMemoryScope::new(session.clone(), hero.clone());
    let active: Vec<_> = repo
        .memories_for(&scope)
        .unwrap()
        .into_iter()
        .filter(|m| m.status == MemoryStatus::Active)
        .collect();
    assert_eq!(active.len(), 1);
    let head = repo.effective_revisions(&first).unwrap();
    assert_eq!(
        head.last().unwrap().content.body,
        "{{char_00000001:陆迟}}在雨夜初见{{user_00000001:旅人}}。"
    );

    let links = repo
        .chapter_memory_links(
            &session,
            Some(&chapter),
            Some(&hero),
            Some(ChapterMemoryMode::Unified),
        )
        .unwrap();
    assert_eq!(links.len(), 1);
    assert!(links[0].include_private);
    repo.mark_chapter_memory_written(&chapter).unwrap();
    assert!(!repo.list_chapters(&session).unwrap()[0].memory_stale);
}

#[test]
fn a_deleted_unified_memory_is_written_fresh() {
    let dir = tempfile::tempdir().expect("dir");
    let mut repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).expect("store");
    let session = SessionId::new(SESSION);
    let a = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                CharacterId::new(HERO),
                SourceType::CharacterMessage,
                "嗯。",
            )
            .unwrap(),
        )
        .unwrap();
    let chapter = repo
        .create_chapter(&session, ChapterLevel::Chapter, "", "章", &[a])
        .unwrap();
    let hero = CharacterId::new(HERO);
    let (first, _) = dio_app::chapter_book::save_unified(
        &mut repo,
        &session,
        &chapter,
        &hero,
        "{{char_00000001:陆迟}}沉默。",
        false,
    )
    .unwrap();
    repo.soft_delete_memory(&first).unwrap();
    let (second, updated) = dio_app::chapter_book::save_unified(
        &mut repo,
        &session,
        &chapter,
        &hero,
        "{{char_00000001:陆迟}}开口了。",
        false,
    )
    .unwrap();
    assert!(!updated);
    assert_ne!(first, second);
}

#[test]
fn a_confirmed_per_perspective_item_updates_its_target_and_links_the_source() {
    use dio_app::chapter_book::{save_each, EachItem};
    let dir = tempfile::tempdir().expect("dir");
    let mut repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).expect("store");
    let session = SessionId::new(SESSION);
    let a = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                CharacterId::new(HERO),
                SourceType::CharacterMessage,
                "嗯。",
            )
            .unwrap(),
        )
        .unwrap();
    let chapter = repo
        .create_chapter(
            &session,
            ChapterLevel::Chapter,
            "",
            "章",
            std::slice::from_ref(&a),
        )
        .unwrap();
    let hero = CharacterId::new(HERO);

    let first = save_each(
        &mut repo,
        &session,
        &chapter,
        &hero,
        &[EachItem {
            body: "{{char_00000001:陆迟}}沉默不语。".into(),
            target: None,
            cites: vec![a.clone()],
        }],
    )
    .unwrap();
    assert_eq!(first.created.len(), 1);
    let id = first.created[0].clone();

    let second = save_each(
        &mut repo,
        &session,
        &chapter,
        &hero,
        &[EachItem {
            body: "{{char_00000001:陆迟}}沉默良久才开口。".into(),
            target: Some(id.clone()),
            cites: vec![a],
        }],
    )
    .unwrap();
    assert!(second.created.is_empty());
    assert_eq!(second.updated, vec![id.clone()]);
    let links = repo
        .chapter_memory_links(
            &session,
            Some(&chapter),
            Some(&hero),
            Some(ChapterMemoryMode::Each),
        )
        .unwrap();
    assert_eq!(links.len(), 1);
}
