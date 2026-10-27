//! 身份提示词修复验证：手写脚本跑一轮，捕获模型实际拿到的
//! `ChatRequest`，逐段断言 handshake / 事实段 / 无重复前缀。
//!
//! 直接测后端，不走前端，不需要真实 LLM（SpyChatModel 捕获请求即可）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::character_card::CharacterCard;
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, WriteAuthority,
};
use dio_core::render::RenderedInput;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_store::SqliteCharacterMemoryRepository;

struct SpyChatModel {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Option<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        *self.captured.lock().unwrap() = Some(request.rendered.clone());
        Ok(ChatReply::new("[stub] ok"))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    char_id: String,
    user_id: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let char_id = create_card_in(
        &cards,
        IdNamespace::Cast,
        "苏晚",
        "人类",
        "灯塔镇的守夜人，替整座镇子记着每一个夜里发生过的事",
    )
    .expect("su wan card")
    .card
    .character_id
    .to_string();

    // 治卡：补原则/锚点（排他边界在原则第一条）—— 写回磁盘，供 run_chat 重新加载
    let lib = dio_app::cards::CardLibrary::load_dir(&cards).expect("library loads");
    let loaded = lib
        .get(&CharacterId::try_new(&char_id).expect("char id"))
        .expect("card on disk");
    let card_path = loaded.path.clone();
    let mut card = loaded.card.clone();
    card.core.core_principles = vec![
        "只记镇上的事，不记亡魂的账——渡口的簿子是渡口差人的，不替别的差事代言".into(),
        "守夜人先看灯，再看人".into(),
        "答应替谁记下的事，天亮前一定记完".into(),
    ];
    card.core.role_anchors = vec![
        "一盏走到哪儿提到哪儿的守夜灯".into(),
        "一本只记灯塔镇事的夜册".into(),
    ];
    let json = serde_json::to_string_pretty(&card).expect("card serializes");
    std::fs::write(&card_path, json).expect("card written back");

    let user_id = create_card_in(
        &cards,
        IdNamespace::User,
        "User",
        "human",
        "the human at the keyboard",
    )
    .expect("user card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        char_id,
        user_id,
    }
}

fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.char_id.clone(),
        "--user".to_owned(),
        f.user_id.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ])
    .expect("args parse")
}

fn say_with_spy(f: &Fixture, script: &str) -> (Arc<Mutex<Option<RenderedInput>>>, String) {
    let captured = Arc::new(Mutex::new(None));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &args(f),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    (captured, String::from_utf8(out).expect("utf-8"))
}

fn segments_with_label<'a>(input: &'a RenderedInput, prefix: &str) -> Vec<&'a str> {
    input
        .segments
        .iter()
        .filter(|s| s.label.starts_with(prefix))
        .map(|s| s.text.as_str())
        .collect()
}

// ---------------------------------------------------------------------------
// 1. handshake：合并句 + 无前缀 + 无 get_own_card 引流
// ---------------------------------------------------------------------------

#[test]
fn handshake_merged_identity_no_prefix() {
    let f = fixture();
    let (captured, _out) = say_with_spy(&f, "你是谁啊？\n/quit\n");
    let request = captured.lock().unwrap().clone().unwrap();

    let handshakes = segments_with_label(&request, "system.handshake_protocol");
    assert!(!handshakes.is_empty(), "handshake segment missing: {request:?}");
    let hs = handshakes.join("\n");

    // 合并句：名字/id/种族/设定只出现一次
    assert!(
        hs.contains("从现在起，你的名字是苏晚，id是") && hs.contains("种族是人类") && hs.contains("你的设定是灯塔镇的守夜人"),
        "merged identity sentence missing:\n{hs}"
    );
    // 名字只出现一次
    assert_eq!(
        hs.matches("苏晚").count(),
        1,
        "name should appear exactly once in handshake:\n{hs}"
    );
    // 删除了品牌前缀
    assert!(!hs.contains("Diorama："), "品牌前缀必须删掉:\n{hs}");
    // 删除了“你就是那个人”占位句
    assert!(!hs.contains("你就是那个人"), "占位句必须删掉:\n{hs}");
    // 删除了“用 get_own_card 读取设定”的引流句——改为“不必为此调用 get_own_card”
    assert!(
        !hs.contains("用 get_own_card 读取") && !hs.contains("读取你自己的长期设定"),
        "get_own_card引流句必须被“不必调用”替代:\n{hs}"
    );
    // 提示里明确告知不必调用工具
    assert!(
        hs.contains("不必为此调用 get_own_card"),
        "提示句必须明确告知不必调用工具:\n{hs}"
    );
}

// ---------------------------------------------------------------------------
// 2. 事实段：原则/锚点/健康；空白不写段
// ---------------------------------------------------------------------------

#[test]
fn facts_segment_principles_and_anchors() {
    let f = fixture();
    let (captured, _out) = say_with_spy(&f, "你是谁啊？\n/quit\n");
    let request = captured.lock().unwrap().clone().unwrap();

    let facts = segments_with_label(&request, "character.character_core");
    assert!(!facts.is_empty(), "facts segment missing: {request:?}");
    let text = facts.join("\n");

    // 原则首次进提示
    assert!(
        text.contains("只记镇上的事，不记亡魂的账"),
        "排他边界原则必须进提示:\n{text}"
    );
    // 锚点进提示
    assert!(
        text.contains("一盏走到哪儿提到哪儿的守夜灯"),
        "锚点必须进提示:\n{text}"
    );
    assert!(
        text.contains("一本只记灯塔镇事的夜册"),
        "锚点必须进提示:\n{text}"
    );
}

// ---------------------------------------------------------------------------
// 3. 空白卡：事实段整段缺席，不写空段
// ---------------------------------------------------------------------------

#[test]
fn blank_card_no_facts_segment() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let char_id = create_card_in(
        &cards,
        IdNamespace::Cast,
        "空白角色",
        "human",
        "没填任何设定的空白卡",
    )
    .expect("blank card")
    .card
    .character_id
    .to_string();

    let user_id = create_card_in(
        &cards,
        IdNamespace::User,
        "User",
        "human",
        "the human at the keyboard",
    )
    .expect("user card")
    .card
    .character_id
    .to_string();

    let args = ChatArgs::parse(&[
        "--cards".to_owned(),
        cards.display().to_string(),
        "--character".to_owned(),
        char_id.clone(),
        "--user".to_owned(),
        user_id.clone(),
        "--store".to_owned(),
        db.display().to_string(),
    ])
    .expect("args parse");

    let captured = Arc::new(Mutex::new(None));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &args,
        &dio_app::config::Settings::default(),
        &mut PipedLines::new("你好\n/quit\n".as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");

    let request = captured.lock().unwrap().clone().unwrap();
    let facts = segments_with_label(&request, "character.character_core");
    // 空白卡：事实段整段缺席
    assert!(
        facts.is_empty(),
        "blank card must not emit a facts segment: {facts:?}"
    );
}

// ---------------------------------------------------------------------------
// 4. 记忆读取：memories 表为空时不注入记忆（独立问题，先断言为空）
// ---------------------------------------------------------------------------

#[test]
fn empty_memories_no_memory_segment() {
    let f = fixture();
    let (captured, _out) = say_with_spy(&f, "你晚上都记什么？\n/quit\n");
    let request = captured.lock().unwrap().clone().unwrap();

    let candidates = segments_with_label(&request, "character.memory_candidates");
    assert!(
        candidates.is_empty(),
        "no memories were written to the store, so no candidate segment:\n{candidates:?}"
    );
}
