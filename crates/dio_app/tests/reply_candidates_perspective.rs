//! 「生成候选」按说话人自己的视角取历史（2026-12-18）。
//!
//! 候选是替这个角色写的台词：他没听见的私语、读不到的心声，不能出现在提示词
//! 里。编辑框换了说话人，候选按新的人的名字与视角生成。

use dio_app::reply_rewrite::context_for;
use dio_core::memory::{PrivacyRow, SourceType};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;
use tempfile::tempdir;

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const CHAR_A: &str = "char_00000001";
const CHAR_B: &str = "char_00000002";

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

fn name_of(id: &str) -> Option<String> {
    match id {
        CHAR_A => Some("米迦勒".into()),
        CHAR_B => Some("加百列".into()),
        _ => None,
    }
}

/// 同一间屋子：玩家公开说一句、对米迦勒说一句悄悄话、带一段心声说一句；
/// 然后加百列开口 —— 要重写的就是她这句。
fn scene(r: &mut SqliteCharacterMemoryRepository) -> String {
    let session = SessionId::new(SESSION);
    for who in [CHAR_A, CHAR_B] {
        r.save_character_state(
            &session,
            &CharacterId::new(who),
            None,
            Some(dio_core::session::position::HealthStatus::Normal),
        )
        .expect("state");
    }
    say(r, USER, SourceType::UserMessage, "大家好。");
    let whisper = say(r, USER, SourceType::UserMessage, "今晚带我走。");
    r.save_turn_privacy(
        &session,
        &whisper,
        &PrivacyRow {
            audience: Some(vec![CharacterId::new(CHAR_A)]),
            inner_readers: Vec::new(),
        },
    )
    .expect("privacy");
    say(
        r,
        USER,
        SourceType::UserMessage,
        "天使姐姐你干嘛？#其实有点害羞#",
    );
    say(
        r,
        CHAR_B,
        SourceType::CharacterMessage,
        "连姐姐我都想看看你藏着什么。",
    )
}

fn texts(ctx: &dio_app::reply_rewrite::ReplyContext) -> Vec<String> {
    ctx.history.iter().map(|t| t.text.clone()).collect()
}

#[test]
fn candidates_never_see_a_whisper_or_inner_voice_the_speaker_did_not_hear() {
    let (mut r, _dir) = repo();
    let line = scene(&mut r);

    let ctx = context_for(&r, &line, None, &name_of).expect("context");
    assert_eq!(ctx.speaker, "加百列");
    let seen = texts(&ctx);
    assert!(seen.iter().any(|t| t == "大家好。"), "{seen:?}");
    assert!(
        !seen.iter().any(|t| t.contains("今晚带我走")),
        "私语不给加百列：{seen:?}"
    );
    assert!(
        seen.iter().all(|t| !t.contains("害羞")),
        "心声剥掉：{seen:?}"
    );
    assert!(
        seen.iter().any(|t| t == "天使姐姐你干嘛？"),
        "剥掉心声后的部分照给：{seen:?}"
    );
}

#[test]
fn switching_the_speaker_switches_the_name_and_the_perspective() {
    let (mut r, _dir) = repo();
    let line = scene(&mut r);

    let ctx = context_for(&r, &line, Some(CHAR_A), &name_of).expect("context");
    assert_eq!(ctx.speaker, "米迦勒");
    let seen = texts(&ctx);
    assert!(
        seen.iter().any(|t| t == "今晚带我走。"),
        "米迦勒听得见对他的悄悄话：{seen:?}"
    );
    assert!(
        seen.iter().all(|t| !t.contains("害羞")),
        "心声他也读不到：{seen:?}"
    );

    //  选回原说话人 = 不换。
    let same = context_for(&r, &line, Some(CHAR_B), &name_of).expect("context");
    assert_eq!(same.speaker, "加百列");
}

#[test]
fn the_player_cannot_be_chosen_as_the_candidate_speaker() {
    let (mut r, _dir) = repo();
    let line = scene(&mut r);
    assert!(context_for(&r, &line, Some(USER), &name_of).is_err());
}
