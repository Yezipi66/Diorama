//! 临时测量（不进仓库）：dump 每轮实际发送的 prompt，供前后缀对比。
//!
//! 场景：两个角色 + 用户，三轮发言，中间两次 /set 改主角状态 ——
//! 状态变化正是打掉前缀缓存的那类事件。

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    hero: String,
    me: String,
    //  配角卡要建出来（dump 里才有第二个角色的存在感），但 id 本身没用到。
    _side: String,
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
    let side = create_card_in(
        &cards,
        IdNamespace::Cast,
        "Marlow",
        "human",
        "repairs nets and tells the same three stories",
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
        _side: side.card.character_id.to_string(),
    }
}

fn parsed(f: &Fixture, dump: &str) -> ChatArgs {
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--dump-chat".to_owned(),
        dump.to_owned(),
    ];
    ChatArgs::parse(&v).expect("arguments parse")
}

fn play(f: &Fixture, dump: &str, script: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &parsed(f, dump),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::with_mode(dio_llm::StubChatMode::Healthy),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

/// 手动测量入口：`DUMP_PATH=/tmp/prompt.txt cargo test -p dio_app --test perf_probe -- --ignored`
/// 没有 `DUMP_PATH` 就没法落盘，所以默认 `#[ignore]`，不挡全量 `cargo test`。
#[test]
#[ignore = "手动测量用：需要 DUMP_PATH 指出 dump 落盘位置（见文件头）"]
fn dump_three_turns_with_state_changes() {
    let f = fixture();
    let dump = std::env::var("DUMP_PATH").expect("DUMP_PATH");
    let script = format!(
        "你好\n/set {} 受伤：左臂\n第二句\n/set {} 受伤：右臂\n第三句\n/quit\n",
        f.hero, f.hero
    );
    play(&f, &dump, &script);
    assert!(std::path::Path::new(&dump).exists());
}
