//! # 阻塞项 2：编辑一条历史 turn 之后，它必须**留在原来的位置**。
//!
//! # 为什么不先修就往上叠东西
//!
//! Hark #13 阻塞项 2 要求：作废逻辑（编辑/删除/重生成 → 作废依赖它的队列任务）
//! 建立在"编辑后的 turn 读出来还在原位"这个前提上。`edit_turn` 现在的实现是
//! `append_turn` 开一条新的再 `supersede_turn` 旧的 —— 而 `append_turn` 的排序键
//! `seq` 来自 `ids::next_turn`（**追加顺序**，见
//! `crates/dio_store/src/sqlite/transcript.rs`），不是"它替身的那条 turn 的位置"。
//!
//! 那么编辑第 2 条历史，新条目会不会跳到对话末尾？这个测试就是问这个问题的。
//! 读出来的顺序必须仍是 `1、2′、3`。
//!
//! 这条测试也是后面作废逻辑的地基：如果顺序本来就不对，那么"读出来仍是
//! 1、2′、3"就是先要修的 bug，而不是作废逻辑的地基。
//!
//! # 结论（先钉住，再修的）
//!
//! **它是 bug，修好了。** 旧实现读出来是 `1、3、2′` —— 编辑一条中间的历史，
//! 对话会在读者眼前自己重排。新实现把这条改成 `1、2′、3`。
//!
//! # 修法为什么不是"两行共用一个 seq"
//!
//! `turns.seq` 是全库 `UNIQUE`，而"旧版本全量保留"要求旧行留在盘上，所以两行
//! 不能同 `seq`。做法是在**一个** `IMMEDIATE` 事务里：把旧行的 `seq` 挪到一个
//! 新铸的计数值（它是历史，不是活位置），再让新行占住 vacated 的位置。读者跳过
//! 被取代的行，所以旧行落到末尾是看不见的。
//!
//! 花掉的不变量：别的 turn 的 `seq` 是 id 里那个数字（"追加顺序与 id 顺序永不一致"
//! 那条保证），编辑之后**旧行**的 `seq` 不再等于它的 id 里的数字。只对被取代的行
//! 如此，而且是有意如此：没有任何读路径靠被取代行的 `seq` 定位（都先排序再跳过）。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;

fn open(dir: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(dir.join("memory.db")).expect("store opens")
}

fn session() -> SessionId {
    SessionId::new("story_00000001")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000001")
}

/// Append one turn, the way the chat loop does.
fn append(
    repo: &mut SqliteCharacterMemoryRepository,
    speaker: &CharacterId,
    kind: SourceType,
    body: &str,
) -> String {
    repo.append_turn(NewTurn::new(session(), speaker.clone(), kind, body).expect("valid turn"))
        .expect("append succeeds")
        .as_str()
        .to_string()
}

/// The visible order of the conversation, as a reader sees it: superseded
/// turns are skipped, so this is what the chat window would show.
fn visible_order(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.recent_turns(&session(), usize::MAX)
        .expect("reads")
        .iter()
        .filter(|t| t.superseded_by.is_empty())
        .map(|t| t.body.clone())
        .collect()
}

/// Every row, superseded included, in stored order.
///
/// `recent_turns` 自 2026-10-22 起只回「现在这一版」（过滤被取代的行，
/// 问题 4）；而这里要的是**全量旧版本** —— `turns_before` 是不按版本过滤
/// 的读法，LIMIT 用 i64 上界而不是 `u64::MAX`（绑定参数会溢出 i64）。
fn stored_order(repo: &SqliteCharacterMemoryRepository) -> Vec<(String, String)> {
    repo.turns_before(&session(), i64::MAX as u64, 100)
        .expect("reads")
        .iter()
        .map(|t| (t.id.as_str().to_string(), t.body.clone()))
        .collect()
}

#[test]
fn editing_a_middle_turn_leaves_it_where_it_was() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");

    dio_app::chat::edit_turn(&mut repo, &second, "2 edited").expect("edit succeeds");

    assert_eq!(
        visible_order(&repo),
        vec!["1", "2 edited", "3"],
        "编辑第 2 条之后，读出来的顺序应当仍是 1、2′、3 —— 编辑不是把它搬到末尾"
    );
}

#[test]
fn the_old_version_stays_readable_after_an_edit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");

    dio_app::chat::edit_turn(&mut repo, &second, "2 edited").expect("edit succeeds");

    let stored = stored_order(&repo);
    assert_eq!(
        stored.len(),
        4,
        "旧版本全量保留：新旧各一条，1 和 3 不动。实际 {stored:?}"
    );
    let bodies: Vec<&str> = stored.iter().map(|(_, b)| b.as_str()).collect();
    assert!(
        bodies.contains(&"2"),
        "旧版本的正文还在库里（标了 superseded，不是删除）"
    );
    assert!(bodies.contains(&"2 edited"), "新版本也在库里");

    // 旧行指向新行；新行自己没有被取代。
    let old = repo
        .turn(&TurnId::new(&second))
        .expect("old turn still readable");
    assert!(!old.superseded_by.is_empty(), "旧行必须被标记为被取代");
    let new_id = stored
        .iter()
        .find(|(_, b)| b == "2 edited")
        .map(|(id, _)| id.clone())
        .expect("新版本的 id");
    assert_eq!(old.superseded_by, new_id, "旧行指向新版本");
    let new_row = repo.turn(&TurnId::new(&new_id)).expect("new turn readable");
    assert!(new_row.superseded_by.is_empty(), "新版本自己没有版本取代它");
}

#[test]
fn editing_twice_keeps_editing_the_current_version() {
    // 一条历史可以被反复编辑，位置不动；而"编辑一个已经被取代的旧版本"必须被
    // 拒绝 —— 否则版本链会分叉成两支，之后谁都说不清哪条是当前版本。
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");

    dio_app::chat::edit_turn(&mut repo, &second, "2 once").expect("first edit");
    assert_eq!(visible_order(&repo), vec!["1", "2 once", "3"]);

    let current = repo
        .turn(&TurnId::new(&second))
        .expect("old row readable")
        .superseded_by;
    dio_app::chat::edit_turn(&mut repo, &current, "2 twice").expect("second edit");
    assert_eq!(
        visible_order(&repo),
        vec!["1", "2 twice", "3"],
        "再编辑一次仍旧在原位"
    );

    let err = dio_app::chat::edit_turn(&mut repo, &second, "2 thrice")
        .expect_err("编辑已被取代的旧版本必须被拒绝");
    assert!(
        err.contains("already superseded"),
        "错误要说清是哪个版本的问题：{err}"
    );
    assert_eq!(
        visible_order(&repo),
        vec!["1", "2 twice", "3"],
        "被拒绝的编辑不该改变任何东西"
    );
}

#[test]
fn a_later_turn_still_lands_after_the_edited_one() {
    // 让位那一步挪走了旧行的 seq；新行必须占住 vacated 的位置，而不是被这次
    // 挪动挤到后面。这条盯的就是这个交错。
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");
    dio_app::chat::edit_turn(&mut repo, &second, "2 edited").expect("edit succeeds");

    append(
        &mut repo,
        &user(),
        SourceType::UserMessage,
        "4 after the edit",
    );

    assert_eq!(
        visible_order(&repo),
        vec!["1", "2 edited", "3", "4 after the edit"],
        "编辑之后再追加的 turn 仍然排在末尾，不能被让位那一步弄乱"
    );
}

#[test]
fn deleting_a_middle_turn_takes_it_out_without_moving_the_rest() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");

    dio_app::chat::delete_turn(&mut repo, &second).expect("delete succeeds");

    assert_eq!(
        visible_order(&repo),
        vec!["1", "3"],
        "删除一条不该让其余的顺序变化"
    );
    assert_eq!(
        stored_order(&repo).len(),
        3,
        "删除是软删除：正文留在库里，只是被跳过"
    );
}

#[test]
fn regenerating_a_middle_turn_hides_it_until_the_next_round() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());

    append(&mut repo, &user(), SourceType::UserMessage, "1");
    let second = append(&mut repo, &character(), SourceType::CharacterMessage, "2");
    append(&mut repo, &character(), SourceType::CharacterMessage, "3");

    dio_app::chat::regenerate_turn(&mut repo, &second).expect("regenerate succeeds");

    assert_eq!(
        visible_order(&repo),
        vec!["1", "3"],
        "重生成让这条退出视野，等下一轮重新说；其余不动"
    );
}
