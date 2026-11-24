//! 清单第 9 项：删卡 = 从所有世界撤下，台词留下。
//!
//! 只测 store 层的 `remove_character_from_all_worlds`。调用顺序（先停对话、
//! 再撤册、最后删卡文件）由 Tauri 的 `delete_character` 负责。

use dio_core::memory::SourceType;
use dio_core::session::position::HealthStatus;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::{CastRemoval, SqliteCharacterMemoryRepository};

fn open() -> (tempfile::TempDir, SqliteCharacterMemoryRepository) {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).expect("store opens");
    (dir, repo)
}

fn enrol(repo: &SqliteCharacterMemoryRepository, s: &SessionId, c: &CharacterId) {
    repo.save_character_state(s, c, None, Some(HealthStatus::Normal))
        .expect("enrolled");
}

fn roster(repo: &SqliteCharacterMemoryRepository, s: &SessionId) -> Vec<String> {
    let mut ids: Vec<String> = repo
        .all_character_states(s)
        .expect("roster reads")
        .into_iter()
        .map(|(id, _, _)| id.as_str().to_owned())
        .collect();
    ids.sort();
    ids
}

#[test]
fn a_deleted_character_leaves_every_world_and_the_others_stay() {
    let (_dir, mut repo) = open();
    let w1 = SessionId::new("story_00000001");
    let w2 = SessionId::new("story_00000002");
    let gone = CharacterId::new("char_00000003");
    let stays = CharacterId::new("char_00000004");

    enrol(&repo, &w1, &gone);
    enrol(&repo, &w1, &stays);
    enrol(&repo, &w2, &gone);
    repo.save_relationship(&w1, &gone, &stays, "欠他一条命")
        .expect("relationship");
    repo.save_relationship(&w1, &stays, &gone, "信不过他")
        .expect("relationship");

    let line = NewTurn::new(
        w1.clone(),
        gone.clone(),
        SourceType::CharacterMessage,
        "我先走了",
    )
    .expect("turn");
    repo.append_turn(line).expect("appended");

    let removed = repo
        .remove_character_from_all_worlds(&gone)
        .expect("removal commits");

    assert_eq!(removed.worlds, 2, "he was in two worlds");
    assert_eq!(
        removed.relationships, 2,
        "his view of others and theirs of him"
    );
    assert_eq!(roster(&repo, &w1), vec!["char_00000004".to_owned()]);
    assert!(roster(&repo, &w2).is_empty());
    assert!(
        repo.load_relationships(&w1, &stays)
            .expect("reads")
            .is_empty(),
        "a feeling about somebody who no longer exists is dropped"
    );

    let lines = repo.recent_turns(&w1, 10).expect("turns read");
    assert_eq!(lines.len(), 1, "what he said stays: it already happened");
    assert_eq!(lines[0].speaker.as_str(), "char_00000003");
}

#[test]
fn removing_twice_or_removing_a_stranger_is_a_clean_no_op() {
    let (_dir, repo) = open();
    let w = SessionId::new("story_00000001");
    let c = CharacterId::new("char_00000005");
    enrol(&repo, &w, &c);

    repo.remove_character_from_all_worlds(&c).expect("first");
    let again = repo.remove_character_from_all_worlds(&c).expect("second");
    assert_eq!(again, CastRemoval::default());

    let stranger = repo
        .remove_character_from_all_worlds(&CharacterId::new("char_00000099"))
        .expect("never enrolled");
    assert_eq!(stranger, CastRemoval::default());
}
