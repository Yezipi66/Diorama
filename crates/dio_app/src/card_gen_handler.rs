//! Stage 1 of the auto character-card generation system: the text-only
//! generation handler. It drives a bounded tool loop over any [`ChatModel`]
//! and any read-only [`CardGenTool`], validates the written body against the
//! tier manifest, and stages the result as a [`CardProposal`]. Generic over
//! both seams so tests run offline with stubs.

use std::fmt;

use dio_core::card_field::{card_field_value, validate_machine_value, CARD_FIELD_PATHS};
use dio_core::card_gen::{manifest, FieldManifest, Importance};
use dio_core::character_card::CharacterCard;
use dio_core::portrait::{PortraitProvider, PortraitRequest};
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_core::session::SessionId;
use dio_llm::{ChatModel, ChatRequest, ToolCallRequest, ToolDefinition, ToolResultMessage};

use crate::card_gen::{CardProposal, ProposalCaller};
use crate::card_gen_tools::CardGenTool;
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
    let tools = tool_definitions();
    // The provider correlates a result with its call by id, so answered calls
    // are replayed on every later round (same bookkeeping as the chat loop).
    let mut wire_calls: Vec<ToolCallRequest> = Vec::new();
    let mut wire_results: Vec<ToolResultMessage> = Vec::new();
    let mut last_text = String::new();
    let mut nudge = false;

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

        // The write is terminal: validate, image, stage, return. No further rounds.
        if let Some(write) = calls.iter().find(|c| c.name == WRITE_CARD_TOOL) {
            return complete(write, &m, &request, pending, portrait);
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
        .http_chat_model(&dio_llm::Role::card(), dio_llm::ThinkingPolicy::Off)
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
    let provider = crate::portrait::ComfyUiProvider::from_settings(settings)
        .map_err(|e| CardGenError::Llm(format!("portrait provider: {e}")))?;
    generate_card(
        &model,
        tool,
        pending,
        request,
        provider.as_ref().map(|p| p as &dyn PortraitProvider),
    )
}

/// The Chinese system prompt: tier meaning, manifest, bounds, and the protocol.
fn system_prompt(request: &CardGenRequest, m: &FieldManifest) -> String {
    let tier = match request.importance {
        Importance::OneShot => "one_shot：只出现一次、可能再也不出场的路人",
        Importance::Minor => "minor：偶尔出场的次要角色",
        Importance::Major => "major：反复出场的重要角色",
        Importance::Protagonist => "protagonist：故事的主角，叙事核心",
    };
    let mut s = String::from("你是桌面 RPG 的角色卡生成器。请用中文写一张新角色卡。\n\n");
    s.push_str(&format!("## 重要程度\n本次档位：{tier}。\n"));
    s.push_str("角色之间重要程度差别极大，one_shot 只填必填项，不要硬凑性格/目标/开场设定。\n\n");
    s.push_str(&format!("## 必填字段\n{}\n", m.required.join("、")));
    s.push_str(&format!("## 可选字段\n{}\n", m.optional.join("、")));
    s.push_str(&format!(
        "## 列表条数限制\n若填写 core.core_personality，须 {}–{} 条；\
         若填写 core.role_anchors，须 {}–{} 条。空列表表示不填（必填字段除外）。\n\n",
        m.min_personality, m.max_personality, m.min_role_anchors, m.max_role_anchors
    ));
    s.push_str(
        "## 卡体形状\n\
         card 是嵌套 JSON，形如：\n\
         {\"schema_version\":\"v2\",\"core\":{\"name\":\"名字\",\"species\":\"物种\",\"core_identity\":\"核心身份\",\"core_personality\":[],\"core_principles\":[],\"role_anchors\":[],\"long_term_goals\":[],\"gender\":\"unspecified\"}}\n\
         cold_start / adaptive_interface / extensions 可选。不要写 character_id，它在审批时才铸造。\n\n",
    );
    s.push_str(&format!("## 本次生成意图\n{}\n", request.intent));
    if let Some(name) = &request.name_hint {
        s.push_str(&format!("名字提示：{name}\n"));
    }
    if let Some(species) = &request.species_hint {
        s.push_str(&format!("物种提示：{species}\n"));
    }
    s.push('\n');
    if request.session_id.is_some() {
        s.push_str(
            "## 流程\n当前有会话：先调用 scene_snapshot 和 character_roster \
             读场景与现有角色，避免与已有角色重复，然后写卡。\n",
        );
    } else {
        s.push_str("## 流程\n当前没有会话：不要调用读取工具，直接写卡。\n");
    }
    s.push_str(&format!(
        "最后调用 {WRITE_CARD_TOOL} 恰好一次，提交完整卡体；这是唯一的完成方式，之后不要再输出。\n"
    ));
    if m.portrait_prompt_required {
        s.push_str("本档位必须同时提交非空 portrait_prompt（立绘提示词）。\n");
    } else {
        s.push_str("portrait_prompt 可选；给出时用于后续立绘生成。\n");
    }
    s.push_str(
        "\n## 文本工具协议（无法原生调用工具时）\n\
         在回复中单独一行输出 JSON 调用工具，然后停止生成：\n\
         {\"tool\": \"工具名\", \"args\": {...参数...}}\n",
    );
    s
}

/// The user half: the concrete ask. Tool results ride in the replayed exchange.
fn user_prompt(request: &CardGenRequest) -> String {
    format!(
        "请生成一张新角色卡。\n意图：{}\n准备好后调用 {WRITE_CARD_TOOL} 提交完整卡体。",
        request.intent
    )
}

/// The three tools as JSON-Schema definitions: two reads and the terminal write.
fn tool_definitions() -> Vec<ToolDefinition> {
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
            description: "写入一张新角色卡（终局动作，恰好调用一次）。card 为完整嵌套卡体，不含 character_id。"
                .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "card": {
                        "type": "object",
                        "description": "完整角色卡体（嵌套 JSON，不含 character_id）"
                    },
                    "portrait_prompt": {
                        "type": "string",
                        "description": "立绘生成提示词；protagonist 必填，其余可选"
                    }
                },
                "required": ["card"]
            }),
        },
    ]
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

/// Validate a written body against the tier manifest, reusing the field vocabulary.
fn validate_body(
    body: &serde_json::Value,
    m: &FieldManifest,
    portrait_prompt: Option<&str>,
) -> Result<(), CardGenError> {
    let card: CharacterCard = serde_json::from_value(body.clone())
        .map_err(|e| CardGenError::Validation(format!("卡体不是合法的角色卡：{e}")))?;
    for path in &m.required {
        let filled = card_field_value(&card, path).is_some_and(|v| !v.trim().is_empty());
        if !filled {
            return Err(CardGenError::Validation(format!(
                "必填字段缺失或为空：{path}"
            )));
        }
    }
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

/// Extract the terminal write's args, validate, strip any id, image, stage, return.
fn complete(
    write: &ToolCallRequest,
    m: &FieldManifest,
    request: &CardGenRequest,
    pending: &PendingStore,
    portrait: Option<&dyn PortraitProvider>,
) -> Result<CardProposal, CardGenError> {
    let body = write
        .arguments
        .get("card")
        .cloned()
        .ok_or_else(|| CardGenError::Validation(format!("{WRITE_CARD_TOOL} 缺少 card 参数")))?;
    if !body.is_object() {
        return Err(CardGenError::Validation(
            "card 参数必须是 JSON 对象".to_owned(),
        ));
    }
    let portrait_prompt = write
        .arguments
        .get("portrait_prompt")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    validate_body(&body, m, portrait_prompt.as_deref())?;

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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(body, None)]))]);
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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(body, None)]))]);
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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(body, None)]))]);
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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(body, None)]))]);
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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(
            full_body(),
            None,
        )]))]);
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
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![write_call(body, None)]))]);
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

    #[test]
    fn a_write_without_a_card_argument_is_rejected() {
        let (_dir, pending) = store();
        let call = ToolCallRequest::new("c", WRITE_CARD_TOOL, serde_json::Map::new());
        let model = StubModel::new(vec![Ok(ChatReply::calls(vec![call]))]);
        let err = generate_card(
            &model,
            &StubTool::new(),
            &pending,
            request(Importance::Minor, None),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, CardGenError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("card"), "{err}");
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
