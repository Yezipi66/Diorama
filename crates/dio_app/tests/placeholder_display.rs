//! 台词里的占位符：落库存原文，人看到名字。
//!
//! # 两条通道，两件事
//!
//! 台词进库时**存占位符原文**（`{{char_00000001:苏晚}}`）—— id 是身份，
//! 名字是快照；改名之后名字会跟着改，而快照不会。**人看到的那一行是另一次
//! 渲染**：把 id 换成此刻的名字。
//!
//! 这一次渲染**只有一个地方**做：`display::for_user`（模型侧那个
//! `expand_for_model` 是反方向的，不能混）。这个文件钉的就是那条通道 ——
//! **用户眼前不能出现 `{{`**。
//!
//! # 为什么值得单独钉
//!
//! 落库校验那层保证的是「库里没有坏残片」；它管不到**显示**。如果读的那
//! 一侧忘了渲染，库里躺着好好的 `{{char_00000001:苏晚}}`，用户眼前就是
//! 一串 `{{char_00000001:苏晚}}` —— 那是**给人看的故事**，不是给人看的 id。
//!
//! 所以这个文件只测一件事：**台词落到用户眼前时，占位符已经变成名字了**。

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::transcript::TranscriptStore;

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
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

/// What the user sees has **no placeholder in it**.
///
/// The stub echoes the last user input, and the user's line in this script
/// carries a placeholder — so if the display path rendered it, the echo would
/// carry the **name**; if it did not, the echo would carry the raw
/// `{{char_…}}`.
///
/// This is the one assertion that catches "the check passed but the reader
/// still sees the id".
#[test]
fn the_reader_sees_a_name_and_not_a_placeholder() {
    let f = fixture();
    //  The user's own line carries a reference to the character. The echo
    //  proves what the display path did with it.
    let out = play(&f, "{{char_00000001:Ling}}，灯塔还亮着吗？\n/quit\n");

    assert!(
        !out.contains("{{char_"),
        "the reader must never see a placeholder: {out}"
    );
    assert!(out.contains("Ling"), "the reader sees the name: {out}");
}

/// What is **stored** keeps the placeholder.
///
/// The store is the identity record: the id is what a rename does not touch,
/// and what two characters who happen to share a name never collapse into.
/// The display path must not eat it.
#[test]
fn the_story_keeps_the_placeholder() {
    let f = fixture();
    play(&f, "{{char_00000001:Ling}}，灯塔还亮着吗？\n/quit\n");

    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let session = store.sessions().expect("sessions read");
    let session = session.first().expect("a session");
    let bodies: Vec<String> = store
        .recent_turns(session, 50)
        .expect("turns read")
        .iter()
        .map(|t| t.body.clone())
        .collect();

    assert!(
        bodies.iter().any(|b| b.contains("{{char_00000001:Ling}}")),
        "the stored line keeps the placeholder: {bodies:?}"
    );
}
