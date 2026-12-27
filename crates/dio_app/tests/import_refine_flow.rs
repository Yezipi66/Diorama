//! #82 精修整条链的集成测试：暂存的机械提案 → 模型分段精修 → card.json 覆盖。
//!
//! 失败安全在这里最要紧：模型一直给垃圾时，`.pending/` 里的提案必须
//! 和精修前逐字节一致 —— 用户还可以走人工确认，机械结果没有被破坏。

use std::path::PathBuf;
use std::sync::Mutex;

use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};

use dio_app::card_pending::PendingStore;
use dio_app::char_interop::CharacterImportDto;

/// 脚本化的假模型：按次序吐回复；脚本耗尽后返回空串。
struct ScriptedModel {
    metadata: ChatModelMetadata,
    replies: Mutex<Vec<String>>,
}

impl ScriptedModel {
    fn new(replies: Vec<String>) -> Self {
        Self {
            metadata: ChatModelMetadata {
                provider: "scripted".into(),
                model: "scripted".into(),
            },
            replies: Mutex::new(replies),
        }
    }
}

impl ChatModel for ScriptedModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }
    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let mut queue = self.replies.lock().unwrap();
        let text = if queue.is_empty() {
            String::new()
        } else {
            queue.remove(0)
        };
        Ok(ChatReply::new(text))
    }
}

fn source_json() -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "苏晚",
            "description": "山间茶铺的守灯人， {{user}} 的旧识。",
            "personality": "沉静、惜字如金",
        },
    })
}

fn dto_from(source: serde_json::Value) -> CharacterImportDto {
    dio_app::char_interop::dto_from_raw_json(&source, "玩家").unwrap()
}

fn staged_proposal(cards: &PathBuf) -> dio_app::card_gen::CardProposal {
    let dto = CharacterImportDto {
        name: "苏晚".into(),
        aliases: vec![],
        description: String::new(),
        personality: String::new(),
        scenario: String::new(),
        mes_example: String::new(),
        first_mes: String::new(),
        alternate_greetings: vec![],
        creator_notes: String::new(),
        raw_json: source_json(),
        main_image: None,
        emotion_assets: vec![],
        world_book_entries: vec![],
        companions: vec![],
    };
    dio_app::char_interop::stage_import_proposal(cards, &dto).unwrap()
}

fn refinement(identity: &str) -> String {
    serde_json::json!({
        "core_identity": identity,
        "core_personality": ["沉静", "惜字如金"],
        "core_principles": ["不熄灯"],
        "role_anchors": ["茶铺守灯人"],
        "long_term_goals": [],
    })
    .to_string()
}

#[test]
fn refinement_overwrites_the_staged_card_and_keeps_the_import_source() {
    let dir = tempfile::TempDir::new().unwrap();
    let cards: PathBuf = dir.path().to_path_buf();
    let proposal = staged_proposal(&cards);

    let model = ScriptedModel::new(vec![refinement("茶铺守灯人，玩家的旧识。"), refinement("")]);
    let (refined, attempts) =
        dio_app::import_refine::refine_import(&model, &cards, &proposal.proposal_id, "玩家")
            .unwrap();
    assert_eq!(attempts, vec![1, 1]);

    // 内存里的提案已更新，盘上的也一致（read 走同一份文件）。
    let pending = PendingStore::new(&cards);
    let reread = pending.read(&proposal.proposal_id).unwrap();
    let core = &refined.card["core"];
    assert_eq!(core["core_identity"], "茶铺守灯人，玩家的旧识。");
    assert_eq!(
        core["core_personality"],
        serde_json::json!(["沉静", "惜字如金"])
    );
    assert_eq!(core["role_anchors"], serde_json::json!(["茶铺守灯人"]));
    assert_eq!(
        reread.card["core"]["core_identity"],
        "茶铺守灯人，玩家的旧识。"
    );
    // 源卡原样保留，机械回退与再导出都靠它。
    assert_eq!(
        reread.card["extensions"]["import_source_card"]["data"]["description"],
        "山间茶铺的守灯人， {{user}} 的旧识。"
    );
}

#[test]
fn a_failed_refinement_leaves_the_staged_card_untouched() {
    let dir = tempfile::TempDir::new().unwrap();
    let cards: PathBuf = dir.path().to_path_buf();
    let proposal = staged_proposal(&cards);
    let mechanical_identity = proposal.card["core"]["core_identity"].clone();

    let model = ScriptedModel::new(vec!["垃圾输出".to_string(); 3]);
    let error =
        dio_app::import_refine::refine_import(&model, &cards, &proposal.proposal_id, "玩家")
            .unwrap_err();
    assert!(error.contains("未得到合法 JSON"), "{error}");

    // 盘上的卡与精修前一致：机械结果没有被半成品覆盖。
    let pending = PendingStore::new(&cards);
    let reread = pending.read(&proposal.proposal_id).unwrap();
    assert_eq!(reread.card["core"]["core_identity"], mechanical_identity);
    assert!(reread.card["core"]["core_personality"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn dto_from_raw_json_rebuilds_the_fields_the_mechanical_stage_saw() {
    let dto = dto_from(source_json());
    assert_eq!(dto.name, "苏晚");
    assert!(dto.description.contains("山间茶铺的守灯人"));
    assert!(
        dto.description.contains("玩家"),
        "宏必须按机械阶段同一套规则替换"
    );
    assert_eq!(dto.personality, "沉静、惜字如金");
}
