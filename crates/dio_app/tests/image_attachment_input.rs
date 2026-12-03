//! 图片输入通道：`\u{1}attach` 声明行 → 暂存 → 挂到下一条用户发言上。
//!
//! 这条通道的三条硬约束，各有一条用例：
//!
//! 1. **声明不是发言**：不写库、不推进轮次。否则贴一张图就等于说了一句话。
//! 2. **图挂在「下一条」发言上**，哪怕中间隔了命令。贴图后先看 `/status` 再说话，
//!    图仍应跟着那句话。
//! 3. **失效的声明整行丢掉并说明**：路径越界、JSON 坏掉，都不能悄悄挂上一张用户
//!    没打算发的图。

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::config::Settings;
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::session::SessionId;
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    hero: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let hero = create_card_in(
        &cards,
        IdNamespace::Cast,
        "Ling",
        "human",
        "keeps a lighthouse nobody has visited in years",
    )
    .expect("cast card");
    let me = create_card_in(
        &cards,
        IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card");

    Fixture {
        _dir: dir,
        cards,
        db,
        hero: hero.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

fn parsed(f: &Fixture) -> ChatArgs {
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    ChatArgs::parse(&v).expect("arguments parse")
}

fn play(f: &Fixture, script: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &parsed(f),
        &Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

fn store(f: &Fixture) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

fn session() -> SessionId {
    SessionId::new("story_00000001")
}

/// 用户说过的话（旧→新）。
fn user_turns(f: &Fixture) -> Vec<dio_core::transcript::TurnRecord> {
    store(f)
        .recent_turns(&session(), 20)
        .expect("read")
        .into_iter()
        .filter(|t| t.speaker.is_user())
        .collect()
}

fn attach_line(path: &str) -> String {
    format!(
        "\u{1}attach {}",
        serde_json::json!({
            "path": path,
            "sha256": format!("sha-{path}"),
            "media_type": "image/png",
            "width": 640,
            "height": 480,
        })
    )
}

#[test]
fn an_attach_line_is_not_an_utterance() {
    // 只贴图不说话：库里一条用户发言都不该多。
    let f = fixture();
    play(&f, &format!("{}\n/quit\n", attach_line("images/a.png")));

    assert!(
        user_turns(&f).is_empty(),
        "贴图声明不能自己变成一句发言"
    );
}

#[test]
fn the_image_rides_on_the_next_user_line() {
    let f = fixture();
    play(
        &f,
        &format!("{}\n看看这张船票\n/quit\n", attach_line("images/a.png")),
    );

    let turns = user_turns(&f);
    assert_eq!(turns.len(), 1, "只应有一句发言");
    let images = store(&f)
        .attachments_for_turn(&turns[0].id)
        .expect("read attachments");
    assert_eq!(images.len(), 1, "图挂在了那句话上");
    assert_eq!(images[0].path, "images/a.png");
    assert_eq!(images[0].media_type, "image/png");
    assert_eq!(images[0].width, 640);
}

#[test]
fn a_command_between_the_image_and_the_line_does_not_consume_it() {
    // 贴图 → 看状态 → 说话：图仍应挂在后面那句话上。
    let f = fixture();
    play(
        &f,
        &format!(
            "{}\n/status\n看看这张\n/quit\n",
            attach_line("images/a.png")
        ),
    );

    let turns = user_turns(&f);
    assert_eq!(turns.len(), 1);
    let images = store(&f).attachments_for_turn(&turns[0].id).expect("read");
    assert_eq!(images.len(), 1, "命令不该把待发的图吃掉");
}

#[test]
fn several_images_keep_their_order() {
    let f = fixture();
    play(
        &f,
        &format!(
            "{}\n{}\n两张\n/quit\n",
            attach_line("images/a.png"),
            attach_line("images/b.png")
        ),
    );
    let turns = user_turns(&f);
    let images = store(&f).attachments_for_turn(&turns[0].id).expect("read");
    assert_eq!(
        images.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(),
        vec!["images/a.png", "images/b.png"],
        "先声明的在前"
    );
}

#[test]
fn an_escaped_path_is_refused_and_the_line_still_goes_through() {
    // 越界路径：图不挂，但那句话照常发出去（不能让一句发言因为附件坏了而丢掉）。
    let f = fixture();
    let out = play(
        &f,
        &format!("{}\n看看这张\n/quit\n", attach_line("../../etc/passwd")),
    );

    assert!(out.contains("附件未接受"), "要说清为什么没收：{out}");
    let turns = user_turns(&f);
    assert_eq!(turns.len(), 1, "发言本身不受影响");
    assert!(
        store(&f)
            .attachments_for_turn(&turns[0].id)
            .expect("read")
            .is_empty(),
        "越界的图不能挂上去"
    );
}

#[test]
fn a_broken_declaration_says_so_and_changes_nothing() {
    let f = fixture();
    let out = play(&f, "\u{1}attach {not json\n看看这张\n/quit\n");
    assert!(out.contains("附件声明无法解析"), "{out}");
    let turns = user_turns(&f);
    assert_eq!(turns.len(), 1);
    assert!(store(&f)
        .attachments_for_turn(&turns[0].id)
        .expect("read")
        .is_empty());
}
