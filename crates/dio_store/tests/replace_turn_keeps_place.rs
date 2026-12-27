//! 换掉一句台词：位置、轮次、场景都不许动。
//!
//! # 为什么这条单独立一个文件
//!
//! 「重写一条回复」看起来只是改一段文字，落库却有两种写法，而另一种是**错的**：
//!
//! * `replace_turn_in_place` 让新版本重新快照坐标 —— `actor_round` 数的是
//!   「这个角色说过几条」，多写一行就 +1。改一次文案，这个角色的回合数往前走
//!   一格，之后的静默惩罚、窗口取数、结算节奏全跟着偏。
//! * `replace_turn_text_in_place` 让新行沿用旧行的坐标 —— 换的是「他当时说了
//!   什么」，不是「这件事发生在第几轮、哪一场、哪一段」。
//!
//! 这个文件钉的是第二种的形状：**只有 body 变了，别的都没变**。

use dio_core::memory::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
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

/// 一回合：用户说一句，角色答一句。
fn a_round(repo: &mut SqliteCharacterMemoryRepository) -> (String, String) {
    let user = say(repo, USER, SourceType::UserMessage, "你怎么样了？");
    let reply = say(repo, CHAR_A, SourceType::CharacterMessage, "我没事。");
    (user, reply)
}

/// 场所在场：让这一行真的带上 scene_id，否则「场景没变」这条断言是空的。
fn place_character(repo: &mut SqliteCharacterMemoryRepository) {
    repo.save_character_state(
        &SessionId::new(SESSION),
        &CharacterId::new(CHAR_A),
        Some(&CharacterPosition::new("人间", "长安", "杂货铺")),
        Some(HealthStatus::Normal),
    )
    .expect("the character is placed");
}

fn row(repo: &SqliteCharacterMemoryRepository, id: &str) -> dio_core::transcript::TurnRecord {
    repo.turn(&TurnId::new(id)).expect("the row reads back")
}

#[test]
fn replacing_a_line_changes_only_its_text() {
    let (mut r, _dir) = repo();
    place_character(&mut r);
    let (_user, reply) = a_round(&mut r);
    let before = row(&r, &reply);

    let new_id = r
        .replace_turn_text_in_place("我没事……只是有点累。", &TurnId::new(reply.clone()))
        .expect("replace");

    let after = row(&r, new_id.as_str());
    assert_eq!(after.body, "我没事……只是有点累。");
    // 位置与坐标一个都不能动。
    assert_eq!(after.seq, before.seq, "同一句话的位置");
    assert_eq!(after.user_round, before.user_round, "第几轮不变");
    assert_eq!(
        after.actor_round, before.actor_round,
        "这个角色的第几条不变"
    );
    assert_eq!(after.scene_id, before.scene_id, "说在哪不变");
    assert_eq!(after.speaker, before.speaker, "谁说的不变");
    assert_eq!(after.kind, before.kind, "是不是台词不变");
    assert!(
        !after.scene_id.is_empty(),
        "这条用例得真带场景，否则上面那句是空的"
    );
}

#[test]
fn the_old_version_stays_readable_and_points_at_the_new_one() {
    let (mut r, _dir) = repo();
    let (_user, reply) = a_round(&mut r);

    let new_id = r
        .replace_turn_text_in_place("我没事。", &TurnId::new(reply.clone()))
        .expect("replace");

    let old = row(&r, &reply);
    assert_eq!(old.superseded_by, new_id.as_str());
    assert_eq!(old.body, "我没事。", "旧文案留在库里，只是不再是「现在」");

    // 窗口只回当前版本。
    let current = r
        .recent_turns(&SessionId::new(SESSION), 10)
        .expect("recent");
    assert_eq!(current.len(), 2, "用户一句 + 角色一句，替换不新增一行");
    assert_eq!(current[1].id.as_str(), new_id.as_str());
}

#[test]
fn the_round_number_does_not_move_when_a_line_is_replaced() {
    // owner 的原话：「注意一下这个替换是不改变轮次的」。
    let (mut r, _dir) = repo();
    // 两个回合，替换第二回合的一句。
    a_round(&mut r);
    let (_user, reply) = a_round(&mut r);
    let before = r
        .current_round_index(&SessionId::new(SESSION))
        .expect("round");

    r.replace_turn_text_in_place("我没事，真的。", &TurnId::new(reply.clone()))
        .expect("replace");

    assert_eq!(
        r.current_round_index(&SessionId::new(SESSION))
            .expect("round"),
        before,
        "换一句台词不是又说了一轮"
    );
}

#[test]
fn a_line_that_was_already_replaced_is_refused() {
    // 第二次替换必须落在**当前版本**上：落在已被取代的行上，版本链会分叉成两条。
    let (mut r, _dir) = repo();
    let (_user, reply) = a_round(&mut r);
    r.replace_turn_text_in_place("第一版。", &TurnId::new(reply.clone()))
        .expect("first replace");

    let err = r
        .replace_turn_text_in_place("第二版。", &TurnId::new(reply))
        .expect_err("a superseded row cannot be replaced again");
    assert!(
        format!("{err}").contains("already superseded"),
        "错误要说清是「已经换过了」：{err}"
    );
}

#[test]
fn an_empty_replacement_is_refused() {
    let (mut r, _dir) = repo();
    let (_user, reply) = a_round(&mut r);
    assert!(
        r.replace_turn_text_in_place("   ", &TurnId::new(reply))
            .is_err(),
        "空白不是一句台词"
    );
}

/// 换行不换话：改文案之后，图要跟着那句话走到新行上。
///
/// `/retry`、`/edit` 都会为改写的文案铸一行新 id。不搬附件的话，用户重答一次，
/// 他贴的图就没了 —— 而界面上那句话还在，只是图悄悄消失。
#[test]
fn the_images_follow_the_line_when_its_text_is_replaced() {
    let (mut r, _dir) = repo();
    let (user, _reply) = a_round(&mut r);
    r.attach_to_turn(
        &TurnId::new(user.clone()),
        &[dio_core::transcript::NewAttachment {
            path: "attachments/story/a.png".to_string(),
            sha256: "sha-a".to_string(),
            media_type: "image/png".to_string(),
            width: 640,
            height: 480,
        }],
    )
    .expect("attach");

    let new_id = r
        .replace_turn_text_in_place("你还好吗？", &TurnId::new(user.clone()))
        .expect("replace");

    let moved = r.attachments_for_turn(&new_id).expect("read");
    assert_eq!(moved.len(), 1, "图跟着这句话到了新行");
    assert_eq!(moved[0].path, "attachments/story/a.png");
    // 旧行**保留**它那一份：版本链里每一版都该是完整的，回滚到旧版时图还在。
    // 不会因此重复计费 —— 组装只查当前版本的行，作废的行进不了窗口。
    assert_eq!(
        r.attachments_for_turn(&TurnId::new(user))
            .expect("read old")
            .len(),
        1,
        "旧版本仍持有自己的图"
    );
}
