//! Stage 1 of the auto character-card generation system: the text-only
//! generation handler. It drives a bounded tool loop over any [`ChatModel`]
//! and any read-only [`CardGenTool`], validates the written body against the
//! tier manifest, and stages the result as a [`CardProposal`]. Generic over
//! both seams so tests run offline with stubs.

use std::fmt;

use dio_core::card_field::{card_field_value, validate_machine_value, CARD_FIELD_PATHS};
use dio_core::card_gen::{manifest, FieldManifest, Importance};
use dio_core::character_card::{CharacterCard, CARD_SCHEMA_VERSION};
use dio_core::portrait::{PortraitProvider, PortraitRequest};
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_core::session::SessionId;
use dio_llm::{ChatModel, ChatRequest, ToolCallRequest, ToolDefinition, ToolResultMessage};

use crate::card_gen::{CardProposal, ProposalCaller};
use crate::card_gen_tools::CardGenTool;
use crate::prompt_templates::{template, CARD_SYSTEM};
use crate::card_pending::PendingStore;

/// The terminal write tool: called exactly once, ends the loop.
const WRITE_CARD_TOOL: &str = "write_new_character_card";
/// Read tool: the scene as it stands.
const SCENE_TOOL: &str = "scene_snapshot";
/// Read tool: the cast the new card would join.
const ROSTER_TOOL: &str = "character_roster";

/// How many model rounds one generation may spend before it is cut off.
pub const MAX_ROUNDS: usize = 4;

/// Portrait output width in pixels. 2:3 with [`PORTRAIT_HEIGHT`].
const PORTRAIT_WIDTH: u32 = 512;
/// Portrait output height in pixels.
const PORTRAIT_HEIGHT: u32 = 768;

/// One card-generation ask. The clock is injected: `created_at` is supplied by
/// the caller and never read from the system here.
#[derive(Debug, Clone)]
pub struct CardGenRequest {
    /// The one-line idea the card should realise, verbatim.
    pub intent: String,
    /// The importance tier; decides the field manifest.
    pub importance: Importance,
    /// Who asked for the card.
    pub caller: ProposalCaller,
    /// The session the request came from, when one is open.
    pub session_id: Option<SessionId>,
    /// Turn ids the generation is based on. Empty for a manual request.
    pub source_turn_ids: Vec<String>,
    /// Creation time, Unix milliseconds, caller-supplied.
    pub created_at: i64,
    /// A name the caller suggested, when any.
    pub name_hint: Option<String>,
    /// A species the caller suggested, when any.
    pub species_hint: Option<String>,
    /// 提案者当时所在的位置：新角色就出现在这里。
    ///
    /// `None` = 不知道（手动请求、或提案者自己没有位置）。空位置不等于一个地点，
    /// 导入时不能拿它当「在某某处」写进名册。
    pub position: Option<dio_core::session::position::CharacterPosition>,
}

/// Everything that can go wrong generating one card.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardGenError {
    /// The model call failed. Carries the model error's message.
    Llm(String),
    /// The round budget ran out with no card written. Carries the last reply text.
    NoCard(String),
    /// The written body failed manifest or field validation. Carries the reason.
    Validation(String),
    /// Staging the proposal failed. Carries `PendingError`'s message.
    Pending(String),
}

impl fmt::Display for CardGenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Llm(msg) => write!(f, "card generation model call failed: {msg}"),
            Self::NoCard(text) => {
                write!(
                    f,
                    "no card written within {MAX_ROUNDS} rounds; last reply: {text}"
                )
            }
            Self::Validation(reason) => write!(f, "generated card failed validation: {reason}"),
            Self::Pending(msg) => write!(f, "staging the generated card failed: {msg}"),
        }
    }
}

impl std::error::Error for CardGenError {}

/// Generate one card: a bounded read-then-write tool loop, validated, imaged,
/// and staged. `portrait` is the image seam; when it is `None`, or the model
/// wrote no non-empty prompt, the proposal carries no image and nothing else
/// about the path changes.
///
/// # Errors
/// [`CardGenError`] on model failure, exhausted budget, invalid body, or staging
/// failure. Nothing is staged unless the whole path succeeds. An image failure is
/// never one of them: it is dropped on the floor as `raw = None`.
pub fn generate_card<M: ChatModel, T: CardGenTool>(
    model: &M,
    tool: &T,
    pending: &PendingStore,
    request: CardGenRequest,
    portrait: Option<&dyn PortraitProvider>,
) -> Result<CardProposal, CardGenError> {
    let m = manifest(request.importance);
    let system = system_prompt(&request, &m);
    let base_user = user_prompt(&request);
    let tools = tool_definitions(&m);
    // The provider correlates a result with its call by id, so answered calls
    // are replayed on every later round (same bookkeeping as the chat loop).
    let mut wire_calls: Vec<ToolCallRequest> = Vec::new();
    let mut wire_results: Vec<ToolResultMessage> = Vec::new();
    let mut last_text = String::new();
    let mut nudge = false;
    // 上一次提交被校验拒绝的原因：最后一轮还没改对时，把它原样交给用户，
    // 而不是只说「没有卡」。
    let mut last_validation: Option<String> = None;

    for round in 0..MAX_ROUNDS {
        let user = if nudge {
            format!(
                "{base_user}\n\n（提醒：上一轮没有任何工具调用。请调用 {WRITE_CARD_TOOL} 提交完整卡体。）"
            )
        } else {
            base_user.clone()
        };
        let rendered = RenderedInput {
            segments: vec![
                RenderedSegment {
                    label: "card_gen.system".into(),
                    text: system.clone(),
                    speaker: None,
                },
                RenderedSegment {
                    label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                    text: user,
                    speaker: None,
                },
            ],
        };
        let chat_request = ChatRequest::new(&rendered)
            .with_tools(tools.clone())
            .with_tool_exchange(wire_calls.clone(), wire_results.clone());
        let reply = model
            .reply(&chat_request)
            .map_err(|e| CardGenError::Llm(e.to_string()))?;
        last_text = reply.text.clone();

        // Native calls first; the prose fallback gets synthesized ids so its
        // calls can be replayed exactly like native ones.
        let calls: Vec<ToolCallRequest> = if reply.tool_calls.is_empty() {
            crate::tool_call::parse_tool_calls(&reply.text)
                .into_iter()
                .enumerate()
                .map(|(i, c)| ToolCallRequest::new(format!("text_{round}_{i}"), c.name, c.args))
                .collect()
        } else {
            reply.tool_calls
        };

        // The write is terminal when it passes. A validation failure is not:
        // tell the model exactly what is wrong and let it submit a corrected
        // body next round. Without this, one malformed field ends the whole
        // generation and the user is left with an unexplained failure.
        if let Some(write) = calls.iter().find(|c| c.name == WRITE_CARD_TOOL) {
            match complete(write, &m, &request, pending, portrait) {
                Ok(proposal) => return Ok(proposal),
                Err(CardGenError::Validation(why)) => {
                    last_validation = Some(why.clone());
                    wire_results.push(ToolResultMessage::failed(
                        write.id.clone(),
                        write.name.clone(),
                        why,
                    ));
                    wire_calls.push(write.clone());
                    continue;
                }
                Err(other) => return Err(other),
            }
        }

        nudge = calls.is_empty();
        for call in &calls {
            let result = match call.name.as_str() {
                SCENE_TOOL | ROSTER_TOOL => match &request.session_id {
                    Some(session) => read_result(tool, call, session),
                    None => ToolResultMessage::failed(
                        call.id.clone(),
                        call.name.clone(),
                        "no session open",
                    ),
                },
                other => ToolResultMessage::failed(
                    call.id.clone(),
                    call.name.clone(),
                    format!("unknown tool: {other}"),
                ),
            };
            wire_results.push(result);
        }
        wire_calls.extend(calls);
    }
    if let Some(why) = last_validation {
        return Err(CardGenError::Validation(why));
    }
    Err(CardGenError::NoCard(last_text))
}

/// Generate one card through the configured card role (networked builds only).
/// Hub/model failures become [`CardGenError::Llm`]; an unregistered card role
/// is reported as "card role not configured" rather than borrowing chat.
#[cfg(feature = "llm-http")]
pub fn generate_card_with_settings<T: CardGenTool>(
    settings: &crate::config::Settings,
    tool: &T,
    pending: &PendingStore,
    request: CardGenRequest,
) -> Result<CardProposal, CardGenError> {
    let hub = settings
        .build_hub()
        .map_err(|e| CardGenError::Llm(format!("cannot build the model hub: {e}")))?;
    let model = hub
        .http_chat_model_with(&dio_llm::Role::card(), settings.card_thinking_policy(), Some(settings.card_sampling.request_options()))
        .map_err(|e| match e {
            dio_llm::HubError::UnknownRole(_) => CardGenError::Llm(
                "card role not configured: set DIORAMA_CARD_ENDPOINT and DIORAMA_CARD_MODEL"
                    .to_owned(),
            ),
            other => CardGenError::Llm(format!("cannot build the card model: {other}")),
        })?;
    // An unconfigured image endpoint is `Ok(None)`, not an error: the card text
    // is legitimate on its own, so the wrapper degrades to no image, not to a
    // failed generation.
    // The 立绘 lane picks the backend by its endpoint's kind (OpenAI images,
    // ComfyUI, SD WebUI); an unbound lane is `None`.
    let provider = crate::portrait_lane::provider_from_settings(settings)
        .map_err(|e| CardGenError::Llm(format!("portrait provider: {e}")))?;
    generate_card(&model, tool, pending, request, provider.as_deref())
}

/// The Chinese system prompt: tier meaning, manifest, bounds, and the protocol.
fn system_prompt(request: &CardGenRequest, m: &FieldManifest) -> String {
    let tier = match request.importance {
        Importance::OneShot => "one_shot：只出现一次、可能再也不出场的路人",
        Importance::Minor => "minor：偶尔出场的次要角色",
        Importance::Major => "major：反复出场的重要角色",
        Importance::Protagonist => "protagonist：故事的主角，叙事核心",
    };
    let required = m.required.join("、");
    let optional = m.optional.join("、");
    let min_personality = m.min_personality.to_string();
    let max_personality = m.max_personality.to_string();
    let min_role_anchors = m.min_role_anchors.to_string();
    let max_role_anchors = m.max_role_anchors.to_string();

    let mut hints = String::new();
    if let Some(name) = &request.name_hint {
        hints.push_str(&format!("名字提示：{name}\n"));
    }
    if let Some(species) = &request.species_hint {
        hints.push_str(&format!("物种提示：{species}\n"));
    }

    let flow = if request.session_id.is_some() {
        "## 流程\n当前有会话：先调用 scene_snapshot 和 character_roster 读场景与现有角色，避免与已有角色重复，然后写卡。\n"
    } else {
        "## 流程\n当前没有会话：不要调用读取工具，直接写卡。\n"
    };
    let portrait_rule = if m.portrait_prompt_required {
        "本档位必须同时提交非空 portrait_prompt（立绘提示词）。\n"
    } else {
        "portrait_prompt 可选；给出时用于后续立绘生成。\n"
    };

    template::render(
        &CARD_SYSTEM,
        &[
            ("tier", tier),
            ("required", required.as_str()),
            ("optional", optional.as_str()),
            ("min_personality", min_personality.as_str()),
            ("max_personality", max_personality.as_str()),
            ("min_role_anchors", min_role_anchors.as_str()),
            ("max_role_anchors", max_role_anchors.as_str()),
            ("intent", request.intent.as_str()),
            ("hints", hints.as_str()),
            ("flow", flow),
            ("portrait_rule", portrait_rule),
        ],
    )
}

/// The user half: the concrete ask. Tool results ride in the replayed exchange.
fn user_prompt(request: &CardGenRequest) -> String {
    format!(
        "请生成一张新角色卡。\n意图：{}\n准备好后调用 {WRITE_CARD_TOOL} 提交完整卡体。",
        request.intent
    )
}

/// The three tools as JSON-Schema definitions: two reads and the terminal write.
fn tool_definitions(m: &FieldManifest) -> Vec<ToolDefinition> {
    let no_args = serde_json::json!({"type": "object", "properties": {}, "required": []});
    vec![
        ToolDefinition {
            name: SCENE_TOOL.to_owned(),
            description: "读取当前会话的场景快照：最近对话、角色位置、世界事件。无参数。".to_owned(),
            parameters: no_args.clone(),
        },
        ToolDefinition {
            name: ROSTER_TOOL.to_owned(),
            description: "读取当前会话的角色名册：名字、物种、身份、健康、位置与近期记忆摘要。无参数。"
                .to_owned(),
            parameters: no_args,
        },
        ToolDefinition {
            name: WRITE_CARD_TOOL.to_owned(),
            description: "写入一张新角色卡（终局动作；字段不合法时会被退回并说明原因，可修正后再调一次）。字段直接作为参数填写，不要嵌套 card，也不要再包成字符串。"
                .to_owned(),
            parameters: write_arguments_schema(m),
        },
    ]
}

/// 卡字段路径 → 工具参数名。参数是扁平的：模型直接填 `name`、`gender`、
/// `core_personality`，不再把整张卡塞进一个 `card` 对象。少一层嵌套，就少一次
/// 「对象被当成字符串」的机会。
fn flat_argument_name(path: &str) -> Option<&'static str> {
    match path {
        "core.name" => Some("name"),
        "core.species" => Some("species"),
        "core.gender" => Some("gender"),
        "core.core_identity" => Some("core_identity"),
        "core.public_title" => Some("public_title"),
        "core.aliases" => Some("aliases"),
        "core.core_personality" => Some("core_personality"),
        "core.core_principles" => Some("core_principles"),
        "core.role_anchors" => Some("role_anchors"),
        "core.long_term_goals" => Some("long_term_goals"),
        "cold_start.enabled" => Some("cold_start_enabled"),
        "cold_start.relationship_premise" => Some("relationship_premise"),
        "cold_start.first_meeting_context" => Some("first_meeting_context"),
        "cold_start.initial_user_assumption" => Some("initial_user_assumption"),
        "cold_start.expiry_policy" => Some("expiry_policy"),
        "adaptive.default_relationship_state" => Some("default_relationship_state"),
        "adaptive.default_emotional_state" => Some("default_emotional_state"),
        _ => None,
    }
}

/// 写卡工具的扁平参数 schema。必填项直接来自本档位的 [`FieldManifest`]，列表
/// 上下界、性别枚举与开场退役策略也写进去。`additionalProperties: false` 是刻意
/// 的：模型若自造 `card`、`schema_version` 或别的包装层，宁可被退回重填。
fn write_arguments_schema(m: &FieldManifest) -> serde_json::Value {
    let personality_required = m.required.iter().any(|p| p == "core.core_personality");
    let role_anchors_required = m.required.iter().any(|p| p == "core.role_anchors");

    let mut properties = serde_json::Map::new();
    properties.insert(
        "name".to_owned(),
        serde_json::json!({"type": "string", "description": "角色名"}),
    );
    properties.insert(
        "species".to_owned(),
        serde_json::json!({"type": "string", "description": "物种"}),
    );
    properties.insert(
        "gender".to_owned(),
        serde_json::json!({
            "type": "string",
            "enum": ["female", "male", "neutral", "unspecified"],
            "description": "叙述时用的语法性别；不确定写 unspecified"
        }),
    );
    properties.insert(
        "core_identity".to_owned(),
        serde_json::json!({"type": "string", "description": "一句话核心身份"}),
    );
    properties.insert(
        "public_title".to_owned(),
        serde_json::json!({"type": "string", "description": "公开身份：在场的人都知道的头衔或职业，如「店小二」「大理寺卿」；不写秘密"}),
    );
    properties.insert(
        "aliases".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {"type": "string"},
            "description": "称呼：旁人会怎么叫这个角色（「魏卿」「钱老板」），只写确实指向本人的叫法；直接给 JSON 数组"
        }),
    );
    properties.insert(
        "core_personality".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {"type": "string"},
            "minItems": if personality_required { m.min_personality } else { 0 },
            "maxItems": m.max_personality,
            "description": "性格条目；直接给 JSON 数组"
        }),
    );
    properties.insert(
        "core_principles".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {"type": "string"},
            "description": "行事原则；直接给 JSON 数组"
        }),
    );
    properties.insert(
        "role_anchors".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {"type": "string"},
            "minItems": if role_anchors_required { m.min_role_anchors } else { 0 },
            "maxItems": m.max_role_anchors,
            "description": "角色锚点；直接给 JSON 数组"
        }),
    );
    properties.insert(
        "long_term_goals".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {"type": "string"},
            "description": "长期目标；直接给 JSON 数组"
        }),
    );
    properties.insert(
        "cold_start_enabled".to_owned(),
        serde_json::json!({
            "type": "boolean",
            "description": "开场设定是否启用；与三段散文、expiry_policy 一起给"
        }),
    );
    properties.insert(
        "relationship_premise".to_owned(),
        serde_json::json!({"type": "string", "description": "开场时双方已经是什么关系"}),
    );
    properties.insert(
        "first_meeting_context".to_owned(),
        serde_json::json!({"type": "string", "description": "相遇的时间、地点与情境"}),
    );
    properties.insert(
        "initial_user_assumption".to_owned(),
        serde_json::json!({"type": "string", "description": "角色对玩家的初始身份假设"}),
    );
    properties.insert(
        "expiry_policy".to_owned(),
        serde_json::json!({
            "oneOf": [
                {
                    "type": "string",
                    "pattern": "^(Manual|OnFirstRelationshipMemory|manual|on_first_relationship_memory|after_turns:[0-9]+)$"
                },
                {
                    "type": "object",
                    "properties": {"AfterTurns": {"type": "integer", "minimum": 1}},
                    "required": ["AfterTurns"]
                }
            ],
            "description": "serde 形式：\"Manual\"、\"OnFirstRelationshipMemory\" 或 {\"AfterTurns\":N}；字段词汇 manual / after_turns:N 也会被归一化"
        }),
    );
    properties.insert(
        "default_relationship_state".to_owned(),
        serde_json::json!({"type": "string", "description": "可选：关系状态的作者默认值"}),
    );
    properties.insert(
        "default_emotional_state".to_owned(),
        serde_json::json!({"type": "string", "description": "可选：情绪状态的作者默认值"}),
    );
    properties.insert(
        "portrait_prompt".to_owned(),
        serde_json::json!({
            "type": "string",
            "description": "立绘生成提示词；protagonist 必填，其余可选"
        }),
    );

    let mut required: Vec<&str> = m
        .required
        .iter()
        .filter_map(|path| flat_argument_name(path))
        .collect();
    if m.portrait_prompt_required {
        required.push("portrait_prompt");
    }

    serde_json::json!({
        "type": "object",
        "description": "角色卡字段。字段直接作为参数填写；不要嵌套 card，不要把参数包成字符串。",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

/// Answer one read call from the tool, serializing the result as JSON text.
fn read_result<T: CardGenTool>(
    tool: &T,
    call: &ToolCallRequest,
    session: &SessionId,
) -> ToolResultMessage {
    let outcome = match call.name.as_str() {
        SCENE_TOOL => tool
            .scene_snapshot(session)
            .and_then(|v| serde_json::to_string(&v).map_err(|e| e.to_string())),
        ROSTER_TOOL => tool
            .character_roster(session)
            .and_then(|v| serde_json::to_string(&v).map_err(|e| e.to_string())),
        other => Err(format!("unknown tool: {other}")),
    };
    match outcome {
        Ok(content) => ToolResultMessage::ok(call.id.clone(), call.name.clone(), content),
        Err(msg) => ToolResultMessage::failed(call.id.clone(), call.name.clone(), msg),
    }
}

/// 在原始 JSON 里走一条字段路径。`adaptive.*` 在卡体上的键是
/// `adaptive_interface`，与 `CARD_FIELD_PATHS` 的简写不同。
fn value_at_path<'a>(root: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut current = root;
    for part in path.split('.') {
        let key = if part == "adaptive" {
            "adaptive_interface"
        } else {
            part
        };
        current = current.get(key)?;
    }
    Some(current)
}

/// 这个值算不算「填了」。空串、空列表、null 都不算；`false` 与 `0` 是填了。
fn is_filled(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

/// 模型常把 `expiry_policy` 写成字段词汇里的 `manual` / `after_turns:N`；
/// 卡体要的是 serde 形式。这里只做这一种归一化，其余非法值仍交给 serde 报错。
fn normalize_expiry_policy(body: &mut serde_json::Value) {
    let Some(cold) = body.get_mut("cold_start").and_then(|v| v.as_object_mut()) else {
        return;
    };
    if let Some(serde_json::Value::String(raw)) = cold.get("expiry_policy").cloned() {
        let lower = raw.trim().to_ascii_lowercase();
        let normalized = match lower.as_str() {
            "manual" => Some(serde_json::json!("Manual")),
            "on_first_relationship_memory" => {
                Some(serde_json::json!("OnFirstRelationshipMemory"))
            }
            _ => lower
                .strip_prefix("after_turns:")
                .and_then(|n| n.trim().parse::<u32>().ok())
                .map(|n| serde_json::json!({ "AfterTurns": n })),
        };
        if let Some(value) = normalized {
            cold.insert("expiry_policy".to_owned(), value);
        }
    }
}

/// Validate a written body against the tier manifest, reusing the field vocabulary.
///
/// 必填检查看**原始 JSON**，不是反序列化后的卡：`core.gender` 之类有默认值的
/// 字段，缺了会悄悄变成 `unspecified`，只看结构体永远发现不了「模型没写」。
fn validate_body(
    body: &mut serde_json::Value,
    m: &FieldManifest,
    portrait_prompt: Option<&str>,
) -> Result<(), CardGenError> {
    normalize_expiry_policy(body);
    for path in &m.required {
        let filled = value_at_path(body, path).is_some_and(is_filled);
        if !filled {
            return Err(CardGenError::Validation(format!(
                "必填字段缺失或为空：{path}"
            )));
        }
    }
    let card: CharacterCard = serde_json::from_value(body.clone())
        .map_err(|e| CardGenError::Validation(format!("卡体不是合法的角色卡：{e}")))?;
    for (path, len, min, max) in [
        (
            "core.core_personality",
            card.core.core_personality.len(),
            m.min_personality,
            m.max_personality,
        ),
        (
            "core.role_anchors",
            card.core.role_anchors.len(),
            m.min_role_anchors,
            m.max_role_anchors,
        ),
    ] {
        // An empty optional list is "not filled"; an empty required one already
        // failed the check above, so bounds only apply to non-empty lists.
        if len > 0 && (len < min || len > max) {
            return Err(CardGenError::Validation(format!(
                "{path} 有 {len} 条，须在 {min}–{max} 条之间"
            )));
        }
    }
    // Backstop: every non-empty rendered value must pass the machine caps.
    for path in CARD_FIELD_PATHS {
        if let Some(value) = card_field_value(&card, path) {
            if !value.trim().is_empty() {
                validate_machine_value(path, &value)
                    .map_err(|e| CardGenError::Validation(e.to_string()))?;
            }
        }
    }
    if m.portrait_prompt_required && !portrait_prompt.is_some_and(|p| !p.trim().is_empty()) {
        return Err(CardGenError::Validation(
            "本档位必须提供非空 portrait_prompt".to_owned(),
        ));
    }
    Ok(())
}

/// 一个参数名是不是扁平的卡字段。`portrait_prompt` 是提案字段，不在这里。
fn is_flat_argument(name: &str) -> bool {
    CARD_FIELD_PATHS
        .iter()
        .any(|path| flat_argument_name(path) == Some(name))
}

/// 把旧版 `card` 参数归一化成对象。兼容两种历史形状：原生对象、对象 JSON 文本。
fn normalize_card_value(raw: serde_json::Value) -> Result<serde_json::Value, CardGenError> {
    let body = match raw {
        serde_json::Value::Object(_) => raw,
        serde_json::Value::String(text) => serde_json::from_str(&text).map_err(|e| {
            CardGenError::Validation(format!("card 参数的 JSON 文本无法解析：{e}"))
        })?,
        other => {
            let shown = serde_json::to_string(&other).unwrap_or_default();
            return Err(CardGenError::Validation(format!(
                "card 参数必须是 JSON 对象或对象的 JSON 文本，收到 {shown}"
            )));
        }
    };
    if !body.is_object() {
        return Err(CardGenError::Validation(
            "card 参数的 JSON 文本必须是对象".to_owned(),
        ));
    }
    Ok(body)
}

/// 把扁平工具参数组装成卡体。模型只填字段，`schema_version` 和结构由这里补，
/// 少一层嵌套就少一次「整张卡被写成字符串」的机会。
fn card_body_from_arguments(
    write: &ToolCallRequest,
) -> Result<serde_json::Value, CardGenError> {
    let mut has_flat = false;
    for key in write.arguments.keys() {
        if matches!(
            key.as_str(),
            "card" | "portrait_prompt" | "schema_version" | "character_id"
        ) {
            continue;
        }
        if !is_flat_argument(key) {
            return Err(CardGenError::Validation(format!(
                "未知的写卡参数：{key}；请直接填写 name、species、core_identity 等扁平字段"
            )));
        }
        has_flat = true;
    }

    if let Some(raw) = write.arguments.get("card") {
        if has_flat {
            return Err(CardGenError::Validation(
                "card 与扁平字段不能同时出现；请只用扁平字段".to_owned(),
            ));
        }
        return normalize_card_value(raw.clone());
    }
    if !has_flat {
        return Err(CardGenError::Validation(format!(
            "{WRITE_CARD_TOOL} 缺少卡体字段；请直接填写 name、species、core_identity 等参数"
        )));
    }

    let mut core = serde_json::Map::new();
    for (arg, field) in [
        ("name", "name"),
        ("species", "species"),
        ("gender", "gender"),
        ("core_identity", "core_identity"),
        ("public_title", "public_title"),
        ("aliases", "aliases"),
        ("core_personality", "core_personality"),
        ("core_principles", "core_principles"),
        ("role_anchors", "role_anchors"),
        ("long_term_goals", "long_term_goals"),
    ] {
        if let Some(value) = write.arguments.get(arg).filter(|v| !v.is_null()) {
            core.insert(field.to_owned(), value.clone());
        }
    }

    let mut body = serde_json::Map::new();
    body.insert(
        "schema_version".to_owned(),
        serde_json::json!(CARD_SCHEMA_VERSION),
    );
    body.insert("core".to_owned(), serde_json::Value::Object(core));

    let mut cold = serde_json::Map::new();
    for (arg, field) in [
        ("cold_start_enabled", "enabled"),
        ("relationship_premise", "relationship_premise"),
        ("first_meeting_context", "first_meeting_context"),
        ("initial_user_assumption", "initial_user_assumption"),
        ("expiry_policy", "expiry_policy"),
    ] {
        if let Some(value) = write.arguments.get(arg).filter(|v| !v.is_null()) {
            cold.insert(field.to_owned(), value.clone());
        }
    }
    if !cold.is_empty() {
        if !cold.contains_key("enabled") {
            return Err(CardGenError::Validation(
                "cold_start 字段出现时 cold_start_enabled 必填".to_owned(),
            ));
        }
        if !cold.contains_key("expiry_policy") {
            return Err(CardGenError::Validation(
                "cold_start 字段出现时 expiry_policy 必填".to_owned(),
            ));
        }
        body.insert("cold_start".to_owned(), serde_json::Value::Object(cold));
    }

    let mut adaptive = serde_json::Map::new();
    for (arg, field) in [
        ("default_relationship_state", "default_relationship_state"),
        ("default_emotional_state", "default_emotional_state"),
    ] {
        if let Some(value) = write.arguments.get(arg).filter(|v| !v.is_null()) {
            adaptive.insert(field.to_owned(), value.clone());
        }
    }
    if !adaptive.is_empty() {
        body.insert(
            "adaptive_interface".to_owned(),
            serde_json::Value::Object(adaptive),
        );
    }

    Ok(serde_json::Value::Object(body))
}

/// Extract the terminal write's args, validate, strip any id, image, stage, return.
fn complete(
    write: &ToolCallRequest,
    m: &FieldManifest,
    request: &CardGenRequest,
    pending: &PendingStore,
    portrait: Option<&dyn PortraitProvider>,
) -> Result<CardProposal, CardGenError> {
    let mut body = card_body_from_arguments(write)?;
    let portrait_prompt = write
        .arguments
        .get("portrait_prompt")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    validate_body(&mut body, m, portrait_prompt.as_deref())?;

    let mut card = body;
    if let Some(object) = card.as_object_mut() {
        object.remove("character_id");
    }
    let mut proposal = CardProposal {
        // 走到这里说明模型已经把卡写完了 —— 手头这份是成品，不是草稿。
        status: crate::card_gen::ProposalStatus::Generated,
        proposal_id: format!("prop_{:016x}", rand::random::<u64>()),
        session_id: request.session_id.as_ref().map(|s| s.as_str().to_owned()),
        caller: request.caller,
        importance: request.importance,
        intent: request.intent.clone(),
        name_hint: request.name_hint.clone(),
        species_hint: request.species_hint.clone(),
        created_at: request.created_at,
        source_turn_ids: request.source_turn_ids.clone(),
        card,
        portrait_prompt,
        portrait_crop: None,
        avatar_crop: None,
        raw: None,
        position: request.position.clone(),
    };
    // Image last, right before staging: a failed call is "no image", never "no
    // card", and never a reason to skip or delay staging. An empty prompt is
    // treated as "no prompt", which `validate_body` already admitted.
    if let (Some(provider), Some(prompt)) = (portrait, proposal.portrait_prompt.as_deref()) {
        if !prompt.trim().is_empty() {
            let req = PortraitRequest {
                prompt: prompt.to_owned(),
                negative_prompt: None,
                width: PORTRAIT_WIDTH,
                height: PORTRAIT_HEIGHT,
                seed: None,
                workflow: None,
                init_images: Vec::new(),
            };
            // Every error variant is swallowed: the card text is unaffected.
            if let Ok(bytes) = provider.generate(&req) {
                proposal.raw = Some(bytes);
            }
        }
    }
    pending
        .stage(&proposal)
        .map_err(|e| CardGenError::Pending(e.to_string()))?;
    Ok(proposal)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use dio_core::character_card::{
        CharacterCore, ColdStart, ExpiryPolicy, Gender, CARD_SCHEMA_VERSION,
    };
    use dio_core::session::position::{CharacterPosition, HealthStatus};
    use dio_core::session::{CharacterId, SessionId};
    use dio_llm::{ChatModelError, ChatModelMetadata, ChatReply};
    use tempfile::TempDir;

    use super::*;
    use crate::card_gen_tools::{RosterEntry, SceneEvent, ScenePosition, SceneSnapshot, SceneTurn};

    /// What one stubbed request carried, for prompt and replay assertions.
    struct Seen {
        system: String,
        user: String,
        tools: Vec<String>,
        calls: Vec<ToolCallRequest>,
        results: Vec<ToolResultMessage>,
    }

    /// A queue-driven ChatModel that records every request it answers.
    struct StubModel {
        metadata: ChatModelMetadata,
        replies: RefCell<VecDeque<Result<ChatReply, ChatModelError>>>,
        seen: RefCell<Vec<Seen>>,
    }

    impl StubModel {
        fn new(replies: Vec<Result<ChatReply, ChatModelError>>) -> Self {
            Self {
                metadata: ChatModelMetadata {
                    provider: "stub".to_owned(),
                    model: "card-gen-test".to_owned(),
                },
                replies: RefCell::new(replies.into()),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl ChatModel for StubModel {
        fn metadata(&self) -> &ChatModelMetadata {
            &self.metadata
        }

        fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            self.seen.borrow_mut().push(Seen {
                system: request
                    .rendered
                    .segments
                    .first()
                    .map(|s| s.text.clone())
                    .unwrap_or_default(),
                user: request
                    .rendered
                    .segments
                    .last()
                    .map(|s| s.text.clone())
                    .unwrap_or_default(),
                tools: request.tools.iter().map(|t| t.name.clone()).collect(),
                calls: request.prior_tool_calls.clone(),
                results: request.tool_results.clone(),
            });
            self.replies
                .borrow_mut()
                .pop_front()
                .unwrap_or(Err(ChatModelError::EmptyReply))
        }
    }

    /// A CardGenTool returning one fixed scene and cast, recording its calls.
    struct StubTool {
        calls: RefCell<Vec<String>>,
    }

    impl StubTool {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CardGenTool for StubTool {
        fn scene_snapshot(&self, session: &SessionId) -> Result<SceneSnapshot, String> {
            self.calls
                .borrow_mut()
                .push(format!("scene_snapshot:{}", session.as_str()));
            Ok(SceneSnapshot {
                session_id: session.as_str().to_owned(),
                recent_turns: vec![SceneTurn {
                    speaker_id: "char_00000001".to_owned(),
                    speaker_name: "林晚".to_owned(),
                    text: "雪下了一夜。".to_owned(),
                }],
                positions: vec![ScenePosition {
                    character_id: "char_00000001".to_owned(),
                    name: "林晚".to_owned(),
                    position: CharacterPosition::new("长安", "驿站", "大厅"),
                }],
                events: vec![SceneEvent {
                    kind: "act".to_owned(),
                    text: "第 1 幕".to_owned(),
                }],
                world_overview: String::new(),
            })
        }

        fn character_roster(&self, session: &SessionId) -> Result<Vec<RosterEntry>, String> {
            self.calls
                .borrow_mut()
                .push(format!("character_roster:{}", session.as_str()));
            Ok(vec![RosterEntry {
                character_id: "char_00000001".to_owned(),
                name: "林晚".to_owned(),
                species: "人类".to_owned(),
                core_identity: "驿站的女驿丞".to_owned(),
                health: HealthStatus::Normal,
                position: CharacterPosition::new("长安", "驿站", "大厅"),
                emotional_state: String::new(),
                recent_memory_summary: None,
            }])
        }
    }

    /// A minimal legal body: identity only, every optional list omitted.
    fn minimal_body() -> serde_json::Value {
        serde_json::json!({
            "schema_version": "v2",
            "core": {"name": "林晚", "species": "人类", "core_identity": "驿站的女驿丞"}
        })
    }

    /// A fully filled body, legal at the protagonist tier.
    fn full_body() -> serde_json::Value {
        let card = CharacterCard {
            schema_version: CARD_SCHEMA_VERSION.to_string(),
            character_id: CharacterId::default(),
            core: CharacterCore {
                name: "林晚".to_owned(),
                species: "人类".to_owned(),
                core_identity: "驿站的女驿丞".to_owned(),
                core_personality: vec!["沉静".to_owned(), "记性极好".to_owned()],
                core_principles: vec!["不拿不该拿的".to_owned()],
                role_anchors: vec!["驿丞".to_owned()],
                long_term_goals: vec!["守住驿站".to_owned()],
                gender: Gender::Female,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: Some(ColdStart {
                enabled: true,
                relationship_premise: Some("旧识".to_owned()),
                first_meeting_context: Some("雪夜在驿站".to_owned()),
                initial_user_assumption: Some("以为是投宿的旅人".to_owned()),
                expiry_policy: ExpiryPolicy::Manual,
            }),
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };
        let mut value = serde_json::to_value(&card).expect("card json");
        value
            .as_object_mut()
            .expect("object")
            .remove("character_id");
        value
    }

    /// A native write call carrying the given body and optional portrait prompt.
    fn write_call(body: serde_json::Value, portrait: Option<&str>) -> ToolCallRequest {
        let mut args = serde_json::Map::new();
        args.insert("card".to_owned(), body);
        if let Some(p) = portrait {
            args.insert(
                "portrait_prompt".to_owned(),
                serde_json::Value::String(p.to_owned()),
            );
        }
        ToolCallRequest::new("call_write", WRITE_CARD_TOOL, args)
    }

    /// A flat write call: the shape the current prompt asks for.
    fn flat_write_call() -> ToolCallRequest {
        let mut args = serde_json::Map::new();
        args.insert("name".to_owned(), serde_json::json!("林晚"));
        args.insert("species".to_owned(), serde_json::json!("人类"));
        args.insert(
            "core_identity".to_owned(),
            serde_json::json!("驿站的女驿丞"),
        );
        ToolCallRequest::new("call_write", WRITE_CARD_TOOL, args)
    }

    /// 同一份不合法卡体，重复到轮数用完：校验失败现在会退回模型重试，
    /// 只给一次回复的桩会先撞上「空回复」，测不到原本那条校验错误。
    fn repeated_calls(
        body: serde_json::Value,
        portrait: Option<&str>,
    ) -> Vec<Result<ChatReply, ChatModelError>> {
        (0..MAX_ROUNDS)
            .map(|_| Ok(ChatReply::calls(vec![write_call(body.clone(), portrait)])))
            .collect()
    }

    /// A request with hints and a source turn, at the given tier and session.
    fn request(importance: Importance, session: Option<SessionId>) -> CardGenRequest {
        CardGenRequest {
            intent: "一个在驿站帮忙的沉默女人".to_owned(),
            importance,
            caller: ProposalCaller::Chat,
            session_id: session,
            source_turn_ids: vec!["t-1".to_owned()],
            created_at: 1_700_000_000_000,
            name_hint: Some("林晚".to_owned()),
            species_hint: Some("人类".to_owned()),
            position: None,
        }
    }

    /// A fresh cards dir and its pending store; the TempDir keeps it alive.
    fn store() -> (TempDir, PendingStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let pending = PendingStore::new(&cards);
        (dir, pending)
    }

    #[test]
    fn a_native_write_is_validated_and_staged() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            None,
        )]))]);
        let tool = StubTool::new();
        let proposal = generate_card(
            &model,
            &tool,
            &pending,
            request(Importance::Minor, Some(SessionId::new("story_00000001"))),
            None,
        )
        .expect("generated");

        assert!(proposal.proposal_id.starts_with("prop_"));
        assert_eq!(proposal.importance, Importance::Minor);
        assert_eq!(proposal.caller, ProposalCaller::Chat);
        assert_eq!(proposal.intent, "一个在驿站帮忙的沉默女人");
        assert_eq!(proposal.created_at, 1_700_000_000_000);
        assert_eq!(proposal.source_turn_ids, vec!["t-1".to_string()]);
        assert_eq!(proposal.session_id.as_deref(), Some("story_00000001"));
        assert!(proposal.card.get("character_id").is_none());
        assert_eq!(proposal.portrait_prompt, None);
        assert_eq!(proposal.portrait_crop, None);
        assert_eq!(proposal.avatar_crop, None);
        assert_eq!(proposal.raw, None);

        let card_path = pending
            .cards_dir()
            .join(".pending")
            .join(&proposal.proposal_id)
            .join("card.json");
        let on_disk: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(card_path).expect("card.json"))
                .expect("json");
        assert!(on_disk.get("character_id").is_none());
        assert_eq!(on_disk, proposal.card);
        assert_eq!(pending.read(&proposal.proposal_id).expect("read"), proposal);

        // The prompt carried the tier guidance, the manifest, intent and hints.
        let seen = model.seen.borrow();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].system.contains("one_shot 只填必填项"));
        assert!(seen[0].system.contains("core.name"));
        assert!(seen[0].system.contains("一个在驿站帮忙的沉默女人"));
        assert!(seen[0].system.contains("名字提示：林晚"));
        assert_eq!(
            seen[0].tools,
            vec![
                SCENE_TOOL.to_string(),
                ROSTER_TOOL.to_string(),
                WRITE_CARD_TOOL.to_string()
            ]
        );
        assert!(tool.calls.borrow().is_empty(), "no read call was made");
    }

    #[test]
    fn a_string_wrapped_card_body_is_accepted() {
        let (_dir, pending) = store();
        let body = minimal_body();
        let mut args = serde_json::Map::new();
        args.insert(
            "card".to_owned(),
            serde_json::Value::String(serde_json::to_string(&body).expect("json text")),
        );
        let call = ToolCallRequest::new("call_write", WRITE_CARD_TOOL, args);
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![call]))]);

        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::OneShot, None),
            None,
        )
        .expect("string-wrapped card is still a card");

        assert_eq!(proposal.card, body);
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_flat_write_is_assembled_and_staged() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![flat_write_call()]))]);

        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("flat write is a card");

        assert_eq!(proposal.card, minimal_body());
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_flat_write_missing_a_required_field_is_rejected() {
        let (_dir, pending) = store();
        let mut call = flat_write_call();
        call.arguments.remove("species");

        let error = complete(
            &call,
            &manifest(Importance::Minor),
            &request(Importance::Minor, None),
            &pending,
            None,
        )
        .expect_err("species is required");

        assert!(error.to_string().contains("core.species"), "{error}");
    }

    #[test]
    fn an_unknown_flat_argument_is_rejected() {
        let (_dir, pending) = store();
        let mut call = flat_write_call();
        call.arguments
            .insert("card_body".to_owned(), serde_json::json!("{}"));

        let error = complete(
            &call,
            &manifest(Importance::Minor),
            &request(Importance::Minor, None),
            &pending,
            None,
        )
        .expect_err("unknown argument");

        assert!(error.to_string().contains("未知的写卡参数"), "{error}");
    }

    #[test]
    fn cold_start_fields_without_expiry_are_rejected_clearly() {
        let (_dir, pending) = store();
        let mut call = flat_write_call();
        call.arguments
            .insert("cold_start_enabled".to_owned(), serde_json::json!(true));
        call.arguments.insert(
            "relationship_premise".to_owned(),
            serde_json::json!("旧识"),
        );

        let error = complete(
            &call,
            &manifest(Importance::Minor),
            &request(Importance::Minor, None),
            &pending,
            None,
        )
        .expect_err("expiry_policy is required");

        assert!(error.to_string().contains("expiry_policy 必填"), "{error}");
    }

    #[test]
    fn a_non_object_card_argument_is_still_rejected() {
        let (_dir, pending) = store();
        let mut args = serde_json::Map::new();
        args.insert("card".to_owned(), serde_json::json!([]));
        let call = ToolCallRequest::new("call_write", WRITE_CARD_TOOL, args);

        let error = complete(
            &call,
            &manifest(Importance::OneShot),
            &request(Importance::OneShot, None),
            &pending,
            None,
        )
        .expect_err("an array is not a card");

        assert!(
            error.to_string().contains("card 参数必须是 JSON 对象或对象的 JSON 文本"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_one_shot_body_with_only_required_fields_is_accepted() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            None,
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::OneShot, None),
            None,
        )
        .expect("one_shot ok");
        assert_eq!(proposal.importance, Importance::OneShot);
        assert_eq!(proposal.session_id, None);
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn read_calls_are_executed_and_replayed_before_the_write() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![
            Ok(ChatReply::calls(vec![
                ToolCallRequest::new("call_scene", SCENE_TOOL, serde_json::Map::new()),
                ToolCallRequest::new("call_roster", ROSTER_TOOL, serde_json::Map::new()),
            ])),
            Ok(ChatReply::calls(vec![write_call(minimal_body(), None)])),
        ]);
        let tool = StubTool::new();
        let proposal = generate_card(
            &model,
            &tool,
            &pending,
            request(Importance::Minor, Some(SessionId::new("story_00000001"))),
            None,
        )
        .expect("generated");

        assert_eq!(
            *tool.calls.borrow(),
            vec![
                "scene_snapshot:story_00000001".to_string(),
                "character_roster:story_00000001".to_string()
            ]
        );
        let seen = model.seen.borrow();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].calls.len(), 2);
        assert_eq!(seen[1].calls[0].id, "call_scene");
        assert_eq!(seen[1].results.len(), 2);
        assert!(seen[1].results.iter().all(|r| r.ok));
        assert_eq!(seen[1].results[0].call_id, "call_scene");
        assert!(seen[1].results[0].content.contains("雪下了一夜。"));
        assert!(seen[1].results[1].content.contains("驿站的女驿丞"));
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn reads_without_a_session_and_unknown_tools_get_failed_results() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![
            Ok(ChatReply::calls(vec![
                ToolCallRequest::new("c1", SCENE_TOOL, serde_json::Map::new()),
                ToolCallRequest::new("c2", ROSTER_TOOL, serde_json::Map::new()),
                ToolCallRequest::new("c3", "make_coffee", serde_json::Map::new()),
            ])),
            Ok(ChatReply::calls(vec![write_call(minimal_body(), None)])),
        ]);
        let tool = StubTool::new();
        let proposal = generate_card(
            &model,
            &tool,
            &pending,
            request(Importance::OneShot, None),
            None,
        )
        .expect("generated");

        assert!(tool.calls.borrow().is_empty(), "the tool was never reached");
        let seen = model.seen.borrow();
        assert_eq!(seen[1].results.len(), 3);
        assert!(seen[1].results.iter().all(|r| !r.ok));
        assert_eq!(seen[1].results[0].content, "no session open");
        assert_eq!(seen[1].results[1].content, "no session open");
        assert!(seen[1].results[2].content.contains("make_coffee"));
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_one_shot_body_with_three_traits_is_rejected() {
        let (_dir, pending) = store();
        let mut body = minimal_body();
        body["core"]["core_personality"] = serde_json::json!(["沉静", "记性极好", "寡言"]);
        let model = StubModel::new(repeated_calls(body, None));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::OneShot, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("core.core_personality"), "{err}");
        assert!(pending.list().expect("list").is_empty());
        assert!(!pending.cards_dir().join(".pending").exists());
    }

    #[test]
    fn a_minor_body_with_three_role_anchors_is_rejected() {
        let (_dir, pending) = store();
        let mut body = minimal_body();
        body["core"]["role_anchors"] = serde_json::json!(["驿丞", "母亲", "旅人"]);
        let model = StubModel::new(repeated_calls(body, None));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("core.role_anchors"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn a_body_missing_a_required_field_is_rejected() {
        let (_dir, pending) = store();
        let mut body = minimal_body();
        body["core"]
            .as_object_mut()
            .expect("core")
            .remove("species");
        let model = StubModel::new(repeated_calls(body, None));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn an_empty_required_field_is_rejected_by_name() {
        let (_dir, pending) = store();
        let mut body = minimal_body();
        body["core"]["species"] = serde_json::json!("   ");
        let model = StubModel::new(repeated_calls(body, None));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("core.species"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn a_protagonist_without_a_portrait_prompt_is_rejected() {
        let (_dir, pending) = store();
        let model = StubModel::new(repeated_calls(full_body(), None));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Protagonist, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("portrait_prompt"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn a_protagonist_with_a_portrait_prompt_is_staged() {
        let (_dir, pending) = store();
        let prompt = "a quiet woman at a relay station, snow, ink painting";
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            full_body(),
            Some(prompt),
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Protagonist, None),
            None,
        )
        .expect("protagonist ok");
        assert_eq!(proposal.portrait_prompt.as_deref(), Some(prompt));
        assert_eq!(pending.read(&proposal.proposal_id).expect("read"), proposal);
    }

    #[test]
    fn a_model_that_never_writes_exhausts_the_budget() {
        let (_dir, pending) = store();
        let replies = (0..MAX_ROUNDS)
            .map(|i| Ok(ChatReply::new(format!("让我想想……第 {i} 轮"))))
            .collect();
        let model = StubModel::new(replies);
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::NoCard(_)), "{err:?}");
        assert!(err.to_string().contains("第 3 轮"), "{err}");
        let seen = model.seen.borrow();
        assert_eq!(seen.len(), MAX_ROUNDS);
        assert!(
            seen[1].user.contains("提醒"),
            "later rounds carry the nudge"
        );
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn a_prose_tool_line_is_parsed_and_staged() {
        let (_dir, pending) = store();
        let body = serde_json::to_string(&minimal_body()).expect("body json");
        let text = format!(
            "好的，我来写这张卡。\n{{\"tool\":\"write_new_character_card\",\"args\":{{\"card\":{body}}}}}"
        );
        let model = StubModel::new(vec![Ok(ChatReply::new(text))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("text fallback ok");
        assert_eq!(proposal.card, minimal_body());
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_prose_flat_tool_line_is_parsed_and_staged() {
        let (_dir, pending) = store();
        let text = "{\"tool\":\"write_new_character_card\",\"args\":{\"name\":\"林晚\",\"species\":\"人类\",\"core_identity\":\"驿站的女驿丞\"}}";
        let model = StubModel::new(vec![Ok(ChatReply::new(text))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("flat text fallback ok");
        assert_eq!(proposal.card, minimal_body());
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_prose_read_call_replays_under_a_synthesized_id() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![
            Ok(ChatReply::new(
                "{\"tool\":\"scene_snapshot\",\"args\":{}}".to_owned(),
            )),
            Ok(ChatReply::calls(vec![write_call(minimal_body(), None)])),
        ]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, Some(SessionId::new("story_00000001"))),
            None,
        )
        .expect("ok");
        let seen = model.seen.borrow();
        assert_eq!(seen[1].calls[0].id, "text_0_0");
        assert_eq!(seen[1].results[0].call_id, "text_0_0");
        assert!(seen[1].results[0].ok);
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    #[test]
    fn a_model_failure_is_an_llm_error() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![Err(ChatModelError::Transport(
            "connection reset".to_owned(),
        ))]);
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Llm(_)), "{err:?}");
        assert!(err.to_string().contains("connection reset"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn an_echoed_character_id_is_stripped_from_the_staged_body() {
        let (_dir, pending) = store();
        let mut body = minimal_body();
        body["character_id"] = serde_json::json!("char_00000001");
        let model = StubModel::new(repeated_calls(body, None));
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("ok");
        assert!(proposal.card.get("character_id").is_none());
        let staged = pending.read(&proposal.proposal_id).expect("read");
        assert!(staged.card.get("character_id").is_none());
    }

    /// 校验失败不是终局：原因退回模型，下一轮改正后仍然可以落草稿。
    #[test]
    fn a_bad_body_is_returned_to_the_model_and_a_corrected_one_is_staged() {
        let (_dir, pending) = store();
        let mut bad = minimal_body();
        bad["core"]
            .as_object_mut()
            .expect("core")
            .remove("species");
        let model = StubModel::new(vec![
            Ok(ChatReply::calls(vec![write_call(bad, None)])),
            Ok(ChatReply::calls(vec![write_call(minimal_body(), None)])),
        ]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("second, corrected write is staged");

        let seen = model.seen.borrow();
        assert_eq!(seen.len(), 2, "invalid write must not end the generation");
        assert_eq!(seen[1].calls.len(), 1, "the rejected call is replayed");
        assert!(
            seen[1]
                .results
                .iter()
                .any(|r| !r.ok && r.content.contains("core.species")),
            "the model must see which field is wrong"
        );
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }

    /// 模型的字段词汇是 `manual`；卡体要 `Manual`。归一化后落盘的是合法卡。
    #[test]
    fn a_field_vocabulary_expiry_policy_is_normalized_before_staging() {
        let (_dir, pending) = store();
        let mut body = full_body();
        body["cold_start"]["expiry_policy"] = serde_json::json!("manual");
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            body,
            Some("a quiet woman at a relay station"),
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Protagonist, None),
            None,
        )
        .expect("normalized expiry policy is accepted");
        assert_eq!(
            proposal.card["cold_start"]["expiry_policy"],
            serde_json::json!("Manual")
        );
    }

    /// `gender` 有默认值，但「没写」和「写了 unspecified」不是同一件事。
    #[test]
    fn a_missing_gender_fails_even_though_the_struct_has_a_default() {
        let (_dir, pending) = store();
        let mut body = full_body();
        body["core"].as_object_mut().expect("core").remove("gender");
        let model = StubModel::new(repeated_calls(body, Some("portrait")));
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Major, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("core.gender"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    /// 工具 schema 要把本档位的必填项、列表上下界与枚举写清楚 —— 旧工具只有一个
    /// 自由 object，模型只能靠猜。
    #[test]
    fn the_write_schema_names_the_tier_requirements() {
        let major = tool_definitions(&manifest(Importance::Major));
        let write = major
            .iter()
            .find(|tool| tool.name == WRITE_CARD_TOOL)
            .expect("write tool");
        let required: Vec<&str> = write.parameters["required"]
            .as_array()
            .expect("required")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(required.contains(&"gender"), "{required:?}");
        assert!(required.contains(&"core_personality"), "{required:?}");
        assert!(required.contains(&"core_principles"), "{required:?}");
        assert!(!required.contains(&"cold_start_enabled"), "{required:?}");
        assert_eq!(
            write.parameters["properties"]["gender"]["enum"],
            serde_json::json!(["female", "male", "neutral", "unspecified"])
        );
        assert_eq!(
            write.parameters["properties"]["core_personality"]["maxItems"],
            16
        );
        assert_eq!(
            write.parameters["additionalProperties"],
            serde_json::json!(false)
        );
        assert!(write.parameters["properties"].get("card").is_none());

        let protagonist = tool_definitions(&manifest(Importance::Protagonist));
        let write = protagonist
            .iter()
            .find(|tool| tool.name == WRITE_CARD_TOOL)
            .expect("write tool");
        let required: Vec<&str> = write.parameters["required"]
            .as_array()
            .expect("required")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(required.contains(&"cold_start_enabled"), "{required:?}");
        assert!(required.contains(&"relationship_premise"), "{required:?}");
        assert!(required.contains(&"expiry_policy"), "{required:?}");
        assert!(required.contains(&"portrait_prompt"), "{required:?}");
        assert!(
            write.parameters["properties"]["expiry_policy"]["oneOf"]
                .as_array()
                .is_some()
        );
    }

    #[test]
    fn a_write_without_any_card_fields_is_rejected() {
        let (_dir, pending) = store();
        let call = ToolCallRequest::new("c", WRITE_CARD_TOOL, serde_json::Map::new());
        let model = StubModel::new(
            (0..MAX_ROUNDS)
                .map(|_| Ok(ChatReply::calls(vec![call.clone()])))
                .collect(),
        );
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("缺少卡体字段"), "{err}");
        assert!(pending.list().expect("list").is_empty());
    }

    #[test]
    fn a_staging_failure_is_a_pending_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cards = dir.path().join("cards");
        // A regular file where the cards dir should be: staging cannot create
        // `.pending/` under it, so the proposal is refused, not half-written.
        std::fs::write(&cards, "not a directory").expect("file");
        let pending = PendingStore::new(&cards);
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            None,
        )]))]);
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Pending(_)), "{err:?}");
    }

    /// The settings wrapper names an unconfigured card role; no network needed
    /// because the hub refuses the unregistered role before any dial.
    #[cfg(feature = "llm-http")]
    #[test]
    fn settings_without_a_card_role_are_an_llm_error() {
        let (_dir, pending) = store();
        let err = generate_card_with_settings(
            &crate::config::Settings::default(),
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Llm(_)), "{err:?}");
        assert!(
            err.to_string().contains("card role not configured"),
            "{err}"
        );
        assert!(pending.list().expect("list").is_empty());
    }

    /// A portrait provider answering with fixed bytes or a fixed error.
    struct StubPortrait {
        outcome: Result<Vec<u8>, dio_core::portrait::PortraitError>,
        seen: RefCell<Vec<PortraitRequest>>,
    }

    impl StubPortrait {
        fn ok(bytes: Vec<u8>) -> Self {
            Self {
                outcome: Ok(bytes),
                seen: RefCell::new(Vec::new()),
            }
        }

        fn err(error: dio_core::portrait::PortraitError) -> Self {
            Self {
                outcome: Err(error),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl PortraitProvider for StubPortrait {
        fn generate(
            &self,
            req: &PortraitRequest,
        ) -> Result<Vec<u8>, dio_core::portrait::PortraitError> {
            self.seen.borrow_mut().push(req.clone());
            self.outcome.clone()
        }
    }

    /// A provider that answers is used: raw lands on the proposal and the staged
    /// card is unchanged apart from still having no id.
    #[test]
    fn a_provider_that_answers_puts_raw_on_the_proposal() {
        let (_dir, pending) = store();
        let bytes = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4];
        let provider = StubPortrait::ok(bytes.clone());
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            Some("a quiet woman at a relay station"),
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            Some(&provider),
        )
        .expect("generated");

        assert_eq!(proposal.raw, Some(bytes));
        assert!(proposal.card.get("character_id").is_none());
        // The request carried the prompt and the fixed 2:3 size.
        let seen = provider.seen.borrow();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].prompt, "a quiet woman at a relay station");
        assert_eq!(seen[0].width, PORTRAIT_WIDTH);
        assert_eq!(seen[0].height, PORTRAIT_HEIGHT);
        assert!(seen[0].init_images.is_empty());
        // Staged exactly once, and the staged copy matches the returned one.
        let staged = pending.read(&proposal.proposal_id).expect("read");
        assert_eq!(staged, proposal);
        let card_path = pending
            .cards_dir()
            .join(".pending")
            .join(&proposal.proposal_id)
            .join("card.json");
        let on_disk: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(card_path).expect("card.json"))
                .expect("json");
        assert!(on_disk.get("character_id").is_none());
    }

    /// A provider that fails is not a card failure: raw is None, text is staged.
    #[test]
    fn a_provider_failure_leaves_the_card_text_intact() {
        let (_dir, pending) = store();
        let provider = StubPortrait::err(dio_core::portrait::PortraitError::Timeout);
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            Some("a quiet woman at a relay station"),
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            Some(&provider),
        )
        .expect("image failure must not fail the card");

        assert_eq!(proposal.raw, None);
        assert_eq!(proposal.card, minimal_body());
        assert!(proposal.card.get("character_id").is_none());
        let staged = pending.read(&proposal.proposal_id).expect("read");
        assert_eq!(staged, proposal);
        assert_eq!(staged.raw, None);
    }

    /// No provider means no image, and the prompt alone is not an error.
    #[test]
    fn no_provider_means_no_image() {
        let (_dir, pending) = store();
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            minimal_body(),
            Some("a quiet woman at a relay station"),
        )]))]);
        let proposal = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .expect("generated");

        assert_eq!(proposal.raw, None);
        assert_eq!(
            proposal.portrait_prompt.as_deref(),
            Some("a quiet woman at a relay station")
        );
        assert!(pending.read(&proposal.proposal_id).is_ok());
    }
}
