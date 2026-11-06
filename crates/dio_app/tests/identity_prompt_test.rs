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
// 1. handshake：合并句 + 无前缀 + 散文不点名工具
// ---------------------------------------------------------------------------

/// 工具名。清单里列着它们，那是合法的；散文里出现它们不合法 —— 角色读到
/// 的是一句话，而一句话里冒出的工具名会被当成可说的词，漏进台词。
const TOOL_NAMES: &[&str] = &[
    "get_own_card",
    "get_own_state",
    "observe_target",
    "perceive_nearby",
    "recall_memories",
    "mark_for_memory",
    "listen_to",
    "write_own_memory",
    "propose_state_change",
    "set_own_",
];

fn tools_named_in(text: &str) -> Vec<&'static str> {
    TOOL_NAMES
        .iter()
        .copied()
        .filter(|name| text.contains(name))
        .collect()
}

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
    //  「卡的内容都在这段提示里」那句假话必须绝迹：卡只能靠读卡的工具拿到，
    //  所以握手要说的是缺席，而不是「都在」。
    assert!(
        !hs.contains("都在这段提示里"),
        "handshake must stop claiming the card is in the prompt:\n{hs}"
    );
    //  缺席说的是缺席，而工具名一个都不提 —— 提了就是往台词里漏词。
    assert!(
        hs.contains("角色卡") && hs.contains("不在这段提示里"),
        "handshake must state the card's absence plainly:\n{hs}"
    );
    assert!(
        tools_named_in(&hs).is_empty(),
        "the handshake names no tool: {:?}\n{hs}",
        tools_named_in(&hs)
    );
}

/// 系统散文（握手 + 三份契约）不提名工具，只有工具清单提名。
///
/// 这条规则的成因是同一轮里的两句互相打脸：握手说「设定都在提示里，不必
/// 调用 get_own_card」，清单末尾又说「其余需要时用 get_own_card 读」——
/// 而两句都在散文里点了名。缺席由散文说，名字只由清单列。
#[test]
fn the_system_prose_names_no_tool_while_the_tools_list_does() {
    let f = fixture();
    let (captured, _out) = say_with_spy(&f, "你是谁啊？\n/quit\n");
    let request = captured.lock().unwrap().clone().unwrap();

    for label in [
        "system.handshake_protocol",
        "system.rp_system_contract",
        "system.response_policy",
        "system.output_format_contract",
    ] {
        let prose = segments_with_label(&request, label).join("\n");
        assert!(!prose.is_empty(), "{label} missing from the prompt");
        assert!(
            tools_named_in(&prose).is_empty(),
            "{label} names a tool in prose: {:?}\n{prose}",
            tools_named_in(&prose)
        );
    }

    //  规则本身还在：只有角色能改自己的健康，别人的状态由系统每轮结算。
    let contract = segments_with_label(&request, "system.rp_system_contract").join("\n");
    assert!(
        contract.contains("只有你能改变自己的健康状态")
            && contract.contains("不要为其他角色创建状态提议")
            && contract.contains("由系统在每轮结束时统一结算"),
        "the self-state rules survived the rewording:\n{contract}"
    );

    let tools = segments_with_label(&request, "tools.available").join("\n");
    assert!(
        tools.contains("get_own_card") && tools.contains("set_own_state"),
        "the tools list is where the names live:\n{tools}"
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
