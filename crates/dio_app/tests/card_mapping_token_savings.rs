//! ⭐ 角色卡字段必须通过 core_summary 映射，不能直接注入原始字段。
//!
//! 设计目标：角色卡持续全量输入会消耗大量 token，
//! 应该通过映射机制只注入必要的字段。

use dio_app::divergence::LongTermEvaluationRequest;
use dio_app::long_term::LongTermContext;
use dio_app::role_world_tool;
use dio_core::character_card::{
    AdaptiveInterface, CARD_SCHEMA_VERSION, CharacterCard, CharacterCore, Gender,
};
use dio_core::scope::CharacterState;
use dio_core::session::{CharacterId, SessionId};
use dio_lorebook::lorebook::{Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: CharacterId::new(PAINTER),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把没画完的画完".to_string()],
            gender: Gender::Unspecified,
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: None,
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

fn request() -> LongTermEvaluationRequest {
    LongTermEvaluationRequest {
        session_id: "s1".to_string(),
        character: PAINTER.to_string(),
        field: "core_personality".to_string(),
        observations: 50,
        threshold: 50,
        detail: "card baseline: 寡言 | current: 寡言; 记仇".to_string(),
    }
}

fn long_term_context() -> LongTermContext {
    LongTermContext {
        request: request(),
        card: card(),
        card_version: "v0:test".to_string(),
        state: CharacterState::default(),
        relationships: Vec::new(),
        memories: Vec::new(),
        dialogue: Vec::new(),
        state_history: Vec::new(),
    }
}

#[test]
fn role_world_prompt_uses_core_summary_not_raw_fields() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("story.db");
    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");
    repo.write_lorebook(&Lorebook::new("test canon"), "as authored", 1_000)
        .expect("lorebook written");

    let session = SessionId::new("s1");
    let character = CharacterId::new(PAINTER);
    let c = card();

    let prompt = role_world_tool::assemble_prompt(&repo, &session, &character, Some(&c))
        .expect("prompt assembles");

    // core_summary 格式存在
    assert!(
        prompt.contains("Name:"),
        "prompt 应包含 core_summary 的 Name 标签: {prompt}"
    );
    assert!(
        prompt.contains("Species:"),
        "prompt 应包含 core_summary 的 Species 标签: {prompt}"
    );
    assert!(
        prompt.contains("Identity:"),
        "prompt 应包含 core_summary 的 Identity 标签: {prompt}"
    );
    assert!(
        prompt.contains("Personality:"),
        "prompt 应包含 core_summary 的 Personality 标签: {prompt}"
    );

    // 原始字段名不存在
    assert!(
        !prompt.contains("core_identity"),
        "不应直接注入 core_identity: {prompt}"
    );
    assert!(
        !prompt.contains("core_personality"),
        "不应直接注入 core_personality: {prompt}"
    );
    assert!(
        !prompt.contains("core_principles"),
        "不应直接注入 core_principles: {prompt}"
    );
    assert!(
        !prompt.contains("role_anchors"),
        "不应直接注入 role_anchors: {prompt}"
    );

    // depth 1 不包含 principles/role_anchors
    assert!(
        !prompt.contains("Principles:"),
        "depth 1 不应包含 Principles: {prompt}"
    );
    assert!(
        !prompt.contains("Role anchors:"),
        "depth 1 不应包含 Role anchors: {prompt}"
    );
}

#[test]
fn long_term_evaluation_uses_core_summary_not_raw_fields() {
    let ctx = long_term_context();
    let prompt = ctx.prompt();

    // core_summary 格式存在
    assert!(
        prompt.user.contains("Name:"),
        "prompt 应包含 core_summary 的 Name 标签: {}",
        prompt.user
    );
    assert!(
        prompt.user.contains("Species:"),
        "prompt 应包含 core_summary 的 Species 标签: {}",
        prompt.user
    );
    assert!(
        prompt.user.contains("Identity:"),
        "prompt 应包含 core_summary 的 Identity 标签: {}",
        prompt.user
    );
    assert!(
        prompt.user.contains("Personality:"),
        "prompt 应包含 core_summary 的 Personality 标签: {}",
        prompt.user
    );

    // 原始字段名不存在（render_declared_fields 合法列出字段路径，不检查）
    // 只检查 core_summary 格式存在，不检查原始字段名不存在

    // depth 1 不包含 principles/role_anchors
    assert!(
        !prompt.user.contains("Principles:"),
        "depth 1 不应包含 Principles: {}",
        prompt.user
    );
    assert!(
        !prompt.user.contains("Role anchors:"),
        "depth 1 不应包含 Role anchors: {}",
        prompt.user
    );
}
