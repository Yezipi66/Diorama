//! 一句话的版本：列出来、切回去，故事里读到的永远是选中的那一版。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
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

fn bodies(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.recent_turns(&SessionId::new(SESSION), 50)
        .expect("recent")
        .into_iter()
        .map(|t| t.body)
        .collect()
}

/// 三版：「一」「二」「三」，现在是「三」。
fn three_versions(r: &mut SqliteCharacterMemoryRepository) -> (String, String, String) {
    say(r, USER, SourceType::UserMessage, "你好。");
    let v1 = say(r, CHAR_A, SourceType::CharacterMessage, "一");
    say(r, USER, SourceType::UserMessage, "后来呢？");
    let v2 = r
        .edit_turn_text_in_place("二", &TurnId::new(v1.clone()))
        .expect("v2");
    let v3 = r.edit_turn_text_in_place("三", &v2).expect("v3");
    (v1, v2.as_str().to_owned(), v3.as_str().to_owned())
}

#[test]
fn every_version_of_a_line_is_listed_oldest_first() {
    let (mut r, _dir) = repo();
    let (v1, _v2, v3) = three_versions(&mut r);
    let versions = r.turn_versions(&TurnId::new(v1)).expect("versions");
    let texts: Vec<_> = versions.iter().map(|v| v.body.as_str()).collect();
    assert_eq!(texts, ["一", "二", "三"]);
    assert_eq!(versions.iter().filter(|v| v.current).count(), 1);
    assert_eq!(versions[2].id.as_str(), v3);
    assert!(versions[2].current);

    let positions = r
        .version_positions(&SessionId::new(SESSION))
        .expect("positions");
    assert_eq!(positions.get(&v3), Some(&(3, 3)));
    assert_eq!(positions.len(), 1, "只有一个版本的行不列");
}

#[test]
fn switching_puts_the_chosen_version_back_where_the_line_stands() {
    let (mut r, _dir) = repo();
    let (v1, v2, v3) = three_versions(&mut r);
    assert_eq!(bodies(&r), ["你好。", "三", "后来呢？"]);

    let outgoing = r
        .activate_turn_version(&TurnId::new(v1.clone()))
        .expect("switch");
    assert_eq!(outgoing.as_str(), v3);
    assert_eq!(
        bodies(&r),
        ["你好。", "一", "后来呢？"],
        "位置不动，读到的是选中的版本"
    );

    let positions = r
        .version_positions(&SessionId::new(SESSION))
        .expect("positions");
    assert_eq!(positions.get(&v1), Some(&(1, 3)));

    // 再切到中间那一版，链上仍然只有一个现行版本。
    r.activate_turn_version(&TurnId::new(v2.clone()))
        .expect("switch again");
    assert_eq!(bodies(&r), ["你好。", "二", "后来呢？"]);
    let versions = r.turn_versions(&TurnId::new(v3)).expect("versions");
    assert_eq!(versions.len(), 3);
    assert_eq!(
        versions
            .iter()
            .filter(|v| v.current)
            .map(|v| v.id.as_str())
            .collect::<Vec<_>>(),
        [v2.as_str()]
    );

    // 在切回来的版本上继续改，新版本接在同一串上。
    let v4 = r
        .edit_turn_text_in_place("四", &TurnId::new(v2))
        .expect("v4");
    assert_eq!(bodies(&r), ["你好。", "四", "后来呢？"]);
    assert_eq!(r.turn_versions(&v4).expect("versions").len(), 4);
}

#[test]
fn switching_to_the_current_version_changes_nothing() {
    let (mut r, _dir) = repo();
    let (_v1, _v2, v3) = three_versions(&mut r);
    let outgoing = r
        .activate_turn_version(&TurnId::new(v3.clone()))
        .expect("no-op");
    assert_eq!(outgoing.as_str(), v3);
    assert_eq!(bodies(&r), ["你好。", "三", "后来呢？"]);
}

#[test]
fn a_withdrawn_line_is_not_a_version_of_anything() {
    let (mut r, _dir) = repo();
    say(&mut r, USER, SourceType::UserMessage, "你好。");
    let gone = say(&mut r, CHAR_A, SourceType::CharacterMessage, "撤回的话");
    r.supersede_turn(&TurnId::new(gone.clone()), &TurnId::new("deleted"))
        .expect("withdraw");
    let versions = r.turn_versions(&TurnId::new(gone)).expect("versions");
    assert_eq!(versions.len(), 1);
    assert!(!versions[0].current);
    assert!(r
        .version_positions(&SessionId::new(SESSION))
        .expect("positions")
        .is_empty());
}

/// 作者 2026-12-12：重发、重新生成不该出现翻页 —— 只有手改留版本。
#[test]
fn regenerating_replaces_without_adding_a_version() {
    let (mut r, _dir) = repo();
    say(&mut r, USER, SourceType::UserMessage, "你好。");
    let v1 = say(&mut r, CHAR_A, SourceType::CharacterMessage, "一");
    let v2 = r
        .replace_turn_text_in_place("重新生成的", &TurnId::new(v1))
        .expect("regen");
    assert_eq!(bodies(&r), ["你好。", "重新生成的"]);
    assert!(r
        .version_positions(&SessionId::new(SESSION))
        .expect("positions")
        .is_empty());
    assert_eq!(r.turn_versions(&v2).expect("versions").len(), 1);
}

#[test]
fn regenerating_an_edited_line_takes_its_place_among_the_versions() {
    let (mut r, _dir) = repo();
    let (_v1, _v2, v3) = three_versions(&mut r);
    let regen = r
        .replace_turn_text_in_place("新三", &TurnId::new(v3))
        .expect("regen");
    assert_eq!(bodies(&r), ["你好。", "新三", "后来呢？"]);
    let texts: Vec<_> = r
        .turn_versions(&regen)
        .expect("versions")
        .into_iter()
        .map(|v| v.body)
        .collect();
    assert_eq!(texts, ["一", "二", "新三"], "被顶替的「三」退出版本串");
    let positions = r
        .version_positions(&SessionId::new(SESSION))
        .expect("positions");
    assert_eq!(positions.get(regen.as_str()), Some(&(3, 3)));
}
