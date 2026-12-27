//! AI 建世界：新建世界向导第 1 步的「AI 创建世界」。
//!
//! 作者先填一张**预设问卷**（想要怎样的世界、主要场景、主要角色、世界观……），
//! 每一题都可以留空，全空也是合法提交。提交后模型跑一个有界的工具循环：
//! 先用只读工具看现有角色库与以前的世界（名字、设定集、场景树），最后调用
//! 终局工具 `submit_world_plan` 交一份**全新的世界方案**：世界名、出场角色
//! （可复用现有卡）、场景树、设定集。方案只回填向导草稿，不写任何存储。
//!
//! 追问是可选的（默认关，因为每多一轮就多花一次模型调用）：打开时模型可以
//! 改调 `ask_follow_up` 提出问题（个数不设上限，由模型按需要定），本次调用
//! 就此结束、把问题交给界面；作者答完（或跳过）后再调一次，带上这一轮的问答。
//! 追问轮数由作者设（默认 [`MAX_FOLLOW_UP_ROUNDS`]，不设上限：花多少次模型调用、
//! 上下文写多长由作者按预算决定），用完之后工具清单里不再有追问工具。
//!
//! 与 [`crate::card_gen_handler`] 同一个形状：对任意 [`ChatModel`] 与任意只读
//! [`WorldPlanTool`] 泛型，测试用桩模型离线跑。
//!
//! 角色在这里**只是意图**：方案里没有复用现有卡的角色，由界面逐个交给已有的
//! 车卡链路（`request_card_generation` / `generate_user_card`），由作者点了才花钱。

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::PathBuf;

use dio_core::render::{RenderedInput, RenderedSegment};
use dio_llm::{ChatModel, ChatRequest, ToolCallRequest, ToolDefinition, ToolResultMessage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::prompt_templates::{
    render_fresh, WORLD_PLAN_FOLLOW_UP_DECLINED, WORLD_PLAN_FOLLOW_UP_EXHAUSTED,
    WORLD_PLAN_FOLLOW_UP_OFF, WORLD_PLAN_FOLLOW_UP_OPEN, WORLD_PLAN_SYSTEM, WORLD_PLAN_TASK_ASK,
    WORLD_PLAN_TASK_PLAIN,
};

/// 只读：现有角色卡。
pub const LIBRARY_TOOL: &str = "character_library";
/// 只读：以前建过的世界。
pub const WORLDS_TOOL: &str = "world_list";
/// 只读：一个旧世界的设定集与场景树。
pub const WORLD_DETAIL_TOOL: &str = "world_detail";
/// 终局：提交方案。
pub const PLAN_TOOL: &str = "submit_world_plan";
/// 终局（仅在允许追问时出现）：向作者追问。
pub const FOLLOW_UP_TOOL: &str = "ask_follow_up";

/// 一次调用最多跑几轮模型。读三类工具各一轮、提交一轮，再留两轮给校验退回。
pub const MAX_ROUNDS: usize = 6;
/// 追问默认最多几轮（作者没设时）。每轮一次模型调用之外还要作者再答一次，所以压得很小。
pub const MAX_FOLLOW_UP_ROUNDS: usize = 2;

/// 世界名上限，与向导的 `nameError` 一致。
pub const WORLD_NAME_MAX_CHARS: usize = 20;
/// 方案里最多几名角色。
pub const MAX_PLAN_CHARACTERS: usize = 8;
/// 场景树最多几个节点（含补出来的祖先节点）。
pub const MAX_SCENE_NODES: usize = 24;
/// 场景最深四层：界 / 域 / 场 / 处。
pub const MAX_SCENE_DEPTH: usize = 4;
/// 设定集最多几章。
pub const MAX_CHAPTERS: usize = 6;
/// 每章最多几条。
pub const MAX_ENTRIES_PER_CHAPTER: usize = 8;
/// 每条最多几个关键词。
pub const MAX_KEYS_PER_ENTRY: usize = 8;

/// 标准设定集的章，从大到小。提示词（`world_plan_system`）里写的就是这一列。
pub const STANDARD_CHAPTERS: &[&str] = &[
    "世界总纲",
    "地区与地理",
    "势力与组织",
    "人物",
    "种族与生物",
    "物品与术语",
];

/// 一章在标准章序里的位置；不在标准里的排在最后。
fn standard_chapter_rank(title: &str) -> usize {
    STANDARD_CHAPTERS
        .iter()
        .position(|t| *t == title)
        .unwrap_or(STANDARD_CHAPTERS.len())
}

/// `world_list` 最多列几个旧世界。
const MAX_WORLDS_LISTED: usize = 30;
/// `world_detail` 里一条设定正文最多带几个字给模型（只为参考，不必全文）。
const DETAIL_CONTENT_CHARS: usize = 200;
/// `world_detail` 最多带几条设定。
const DETAIL_MAX_ENTRIES: usize = 40;
/// `world_detail` 最多带几个场景节点。
const DETAIL_MAX_NODES: usize = 60;

// ─── 请求 ───

/// 一问一答。答案为空 = 作者跳过了这一题。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    /// 题目原文。
    pub question: String,
    #[serde(default)]
    /// 作者的回答；空 = 跳过。
    pub answer: String,
}

/// 一次「AI 创建世界」调用。界面整份传进来，后端不留状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldPlanRequest {
    /// 预设问卷，题目原文与作者的回答（可空）。
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
    /// 已经问过并答过的追问，一轮一组。
    #[serde(default)]
    pub follow_ups: Vec<Vec<QuestionAnswer>>,
    /// 作者是否勾选了「允许追问」。
    #[serde(default)]
    pub allow_follow_up: bool,
    /// 作者设的追问轮数；缺省按 [`MAX_FOLLOW_UP_ROUNDS`]，至少 1，不设上限。
    #[serde(default)]
    pub max_follow_up_rounds: Option<usize>,
}

impl WorldPlanRequest {
    /// 这次请求的追问轮数上限（已钳制）。
    pub fn follow_up_rounds(&self) -> usize {
        self.max_follow_up_rounds
            .unwrap_or(MAX_FOLLOW_UP_ROUNDS)
            .max(1)
    }

    /// 这一次还能不能追问：勾选了、且轮数没用完。
    pub fn may_follow_up(&self) -> bool {
        self.allow_follow_up && self.follow_ups.len() < self.follow_up_rounds()
    }
}

// ─── 只读工具 ───

/// 角色库里的一张卡。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCard {
    /// 卡 id（`char_…` / `user_…`）。
    pub id: String,
    /// 卡上的名字。
    pub name: String,
    /// 物种。
    pub species: String,
    /// 卡上的核心身份（`core.core_identity`），给模型判断能不能复用。
    pub identity: String,
    /// 玩家卡（`user_…`）。
    pub is_user: bool,
}

/// 以前建过的一个世界。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldSummary {
    /// 世界（会话）id。
    pub world_id: String,
    /// 世界标题。
    pub title: String,
}

/// 旧世界设定集里的一条（正文截短）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldDetailEntry {
    /// 所在章的标题。
    pub chapter: String,
    /// 条目名称。
    pub name: String,
    /// 正文（截短）。
    pub content: String,
}

/// 一个旧世界的设定与场景。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldDetail {
    /// 世界（会话）id。
    pub world_id: String,
    /// 世界标题。
    pub title: String,
    /// 设定集条目，按章展开。
    pub lore: Vec<WorldDetailEntry>,
    /// 场景树节点路径，`界/域/场/处`。
    pub scenes: Vec<String>,
}

/// 模型能用的只读工具。泛型接缝，测试里换成桩。
pub trait WorldPlanTool {
    /// 现有角色卡，按 id 排序。
    fn character_library(&self) -> Result<Vec<LibraryCard>, String>;
    /// 以前建过的世界。
    fn worlds(&self) -> Result<Vec<WorldSummary>, String>;
    /// 一个旧世界的设定集与场景树。
    fn world_detail(&self, world_id: &str) -> Result<WorldDetail, String>;
}

// ─── 方案 ───

/// 方案里的一名角色。`existing_id` 有值 = 复用现有卡；没有 = 待生成的意图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanCharacter {
    /// 角色名。
    pub name: String,
    /// 一句话的角色意图；待生成时原样交给车卡链路。
    pub intent: String,
    #[serde(default)]
    /// 物种提示。
    pub species: Option<String>,
    /// `one_shot` / `minor` / `major` / `protagonist`。
    pub importance: String,
    /// 玩家扮演的角色（恰好一名）。
    pub is_player: bool,
    #[serde(default)]
    /// 复用的现有卡 id；必须在角色库里，玩家只复用玩家卡。
    pub existing_id: Option<String>,
    /// 出场地点：方案场景树里的一条路径。
    #[serde(default)]
    pub location: Option<String>,
}

/// 设定集的一条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// 条目名称。
    pub name: String,
    /// 正文。
    pub content: String,
    /// 关键词。
    pub keys: Vec<String>,
}

/// 设定集的一章。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanChapter {
    /// 章标题。
    pub title: String,
    /// 条目。
    pub entries: Vec<PlanEntry>,
}

/// 一份整理过的世界方案。所有上限都已执行，界面可以直接回填。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldPlan {
    /// 世界名，至多 20 字。
    pub world_name: String,
    /// 一两句话的世界概述，界面上给作者看。
    pub summary: String,
    /// 出场角色。
    pub characters: Vec<PlanCharacter>,
    /// 场景节点路径，父节点在前。
    pub scenes: Vec<String>,
    /// 设定集。
    pub lore: Vec<PlanChapter>,
}

/// 一次调用的结果：要么一轮追问，要么一份方案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorldPlanOutcome {
    /// 追问：问题个数不限，界面答完后再调一次。
    FollowUp {
        /// 要问作者的问题，已去空去重。
        questions: Vec<String>,
    },
    /// 方案：回填向导草稿。
    Plan {
        /// 整理过的方案。
        plan: WorldPlan,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// AI 建世界失败的原因。
pub enum WorldPlanError {
    /// 模型调用失败（网络、没配置通道……）。
    Llm(String),
    /// 轮数用完也没有交方案。带最后一段文字，方便排查。
    NoPlan(String),
    /// 交了方案但始终不合法。
    Validation(String),
}

impl fmt::Display for WorldPlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldPlanError::Llm(e) => write!(f, "world plan model failed: {e}"),
            WorldPlanError::NoPlan(text) => {
                write!(
                    f,
                    "the model did not submit a world plan: {}",
                    truncate(text, 200)
                )
            }
            WorldPlanError::Validation(why) => write!(f, "world plan rejected: {why}"),
        }
    }
}

impl std::error::Error for WorldPlanError {}

// ─── 循环 ───

/// 跑一次 AI 建世界。返回一轮追问或一份方案。
pub fn plan_world<M: ChatModel, T: WorldPlanTool>(
    model: &M,
    tool: &T,
    request: &WorldPlanRequest,
) -> Result<WorldPlanOutcome, WorldPlanError> {
    let may_follow_up = request.may_follow_up();
    let system = system_prompt(request);
    let base_user = user_prompt(may_follow_up);
    let tools = tool_definitions(may_follow_up);
    let mut wire_calls: Vec<ToolCallRequest> = Vec::new();
    let mut wire_results: Vec<ToolResultMessage> = Vec::new();
    let mut last_text = String::new();
    let mut last_validation: Option<String> = None;
    let mut nudge = false;
    // 复用校验要用角色库；第一次用到时读一次，之后共用。
    let mut library: Option<Vec<LibraryCard>> = None;

    for round in 0..MAX_ROUNDS {
        let user = if nudge {
            format!("{base_user}\n\n（提醒：上一轮没有任何工具调用。请调用 {PLAN_TOOL} 提交完整方案。）")
        } else if round + 1 == MAX_ROUNDS {
            format!("{base_user}\n\n（这是最后一次机会：不要再读工具，直接调用 {PLAN_TOOL}。）")
        } else {
            base_user.clone()
        };
        let rendered = RenderedInput {
            segments: vec![
                RenderedSegment {
                    label: "world_plan.system".into(),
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
            .map_err(|e| WorldPlanError::Llm(e.to_string()))?;
        last_text = reply.text.clone();

        let calls: Vec<ToolCallRequest> = if reply.tool_calls.is_empty() {
            crate::tool_call::parse_tool_calls(&reply.text)
                .into_iter()
                .enumerate()
                .map(|(i, c)| ToolCallRequest::new(format!("text_{round}_{i}"), c.name, c.args))
                .collect()
        } else {
            reply.tool_calls
        };

        // 终局：方案。合法就返回；不合法把原因交回模型，下一轮改。
        if let Some(submit) = calls.iter().find(|c| c.name == PLAN_TOOL) {
            if library.is_none() {
                library = Some(tool.character_library().unwrap_or_default());
            }
            match parse_plan(&submit.arguments, library.as_deref().unwrap_or(&[])) {
                Ok(plan) => return Ok(WorldPlanOutcome::Plan { plan }),
                Err(why) => {
                    last_validation = Some(why.clone());
                    wire_results.push(ToolResultMessage::failed(
                        submit.id.clone(),
                        submit.name.clone(),
                        why,
                    ));
                    wire_calls.push(submit.clone());
                    nudge = false;
                    continue;
                }
            }
        }

        // 终局：追问（只在允许时）。
        if let Some(ask) = calls.iter().find(|c| c.name == FOLLOW_UP_TOOL) {
            if may_follow_up {
                let questions = parse_follow_up(&ask.arguments);
                if !questions.is_empty() {
                    return Ok(WorldPlanOutcome::FollowUp { questions });
                }
            }
        }

        nudge = calls.is_empty();
        for call in &calls {
            let result = match call.name.as_str() {
                LIBRARY_TOOL | WORLDS_TOOL | WORLD_DETAIL_TOOL => read_result(tool, call),
                FOLLOW_UP_TOOL if may_follow_up => ToolResultMessage::failed(
                    call.id.clone(),
                    call.name.clone(),
                    "questions 为空：至少给一个问题，或直接提交方案",
                ),
                FOLLOW_UP_TOOL => ToolResultMessage::failed(
                    call.id.clone(),
                    call.name.clone(),
                    "本次不允许追问，请直接调用 submit_world_plan",
                ),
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
        return Err(WorldPlanError::Validation(why));
    }
    Err(WorldPlanError::NoPlan(last_text))
}

/// 用配置里的角色卡通道跑一次（只在联网构建里有）。
#[cfg(feature = "llm-http")]
pub fn plan_world_with_settings<T: WorldPlanTool>(
    settings: &crate::config::Settings,
    tool: &T,
    request: &WorldPlanRequest,
) -> Result<WorldPlanOutcome, WorldPlanError> {
    let hub = settings
        .build_hub()
        .map_err(|e| WorldPlanError::Llm(format!("cannot build the model hub: {e}")))?;
    let model = hub
        .http_chat_model_with(
            &dio_llm::Role::card(),
            settings.card_thinking_policy(),
            Some(settings.card_sampling.request_options()),
        )
        .map_err(|e| match e {
            dio_llm::HubError::UnknownRole(_) => WorldPlanError::Llm(
                "card role not configured: set DIORAMA_CARD_ENDPOINT and DIORAMA_CARD_MODEL"
                    .to_owned(),
            ),
            other => WorldPlanError::Llm(format!("cannot build the card model: {other}")),
        })?;
    plan_world(&model, tool, request)
}

// ─── 提示词 ───

/// 问卷渲染成提示词里的一段。空答案写成「（未填）」，让模型知道这题由它补。
pub fn render_answers(request: &WorldPlanRequest) -> String {
    let mut out = String::new();
    for qa in &request.answers {
        push_qa(&mut out, qa);
    }
    for (i, round) in request.follow_ups.iter().enumerate() {
        let skipped = round.iter().all(|qa| qa.answer.trim().is_empty());
        out.push_str(&format!(
            "\n### 第 {} 轮追问（之前向作者提的问题与作者的回答{}）\n",
            i + 1,
            if skipped {
                "；作者整轮跳过，没有回答"
            } else {
                ""
            }
        ));
        for qa in round {
            push_qa(&mut out, qa);
        }
    }
    if out.trim().is_empty() {
        out.push_str("（作者没有填写任何内容）\n");
    }
    out
}

fn push_qa(out: &mut String, qa: &QuestionAnswer) {
    let answer = qa.answer.trim();
    out.push_str(&format!(
        "- {}\n  {}\n",
        qa.question.trim(),
        if answer.is_empty() {
            "（未填）"
        } else {
            answer
        }
    ));
}

fn system_prompt(request: &WorldPlanRequest) -> String {
    let answers = render_answers(request);
    let asked = request.follow_ups.len();
    let limit = request.follow_up_rounds();
    let follow_up = if request.may_follow_up() {
        let (limit, asked, next, left) = (
            limit.to_string(),
            asked.to_string(),
            (asked + 1).to_string(),
            (limit - asked).to_string(),
        );
        render_fresh(
            &WORLD_PLAN_FOLLOW_UP_OPEN,
            &[
                ("limit", limit.as_str()),
                ("asked", asked.as_str()),
                ("next", next.as_str()),
                ("left", left.as_str()),
            ],
        )
    } else if request.allow_follow_up && asked > 0 {
        let (limit, asked) = (limit.to_string(), asked.to_string());
        render_fresh(
            &WORLD_PLAN_FOLLOW_UP_EXHAUSTED,
            &[("asked", asked.as_str()), ("limit", limit.as_str())],
        )
    } else if asked > 0 {
        render_fresh(&WORLD_PLAN_FOLLOW_UP_DECLINED, &[])
    } else {
        render_fresh(&WORLD_PLAN_FOLLOW_UP_OFF, &[])
    };
    // 在应用里一次性调用，不在某局对话里：直接读盘上的改写，刚保存的马上生效。
    render_fresh(
        &WORLD_PLAN_SYSTEM,
        &[
            ("answers", answers.as_str()),
            ("follow_up", follow_up.as_str()),
        ],
    )
}

fn user_prompt(may_follow_up: bool) -> String {
    if may_follow_up {
        render_fresh(&WORLD_PLAN_TASK_ASK, &[])
    } else {
        render_fresh(&WORLD_PLAN_TASK_PLAIN, &[])
    }
}

fn tool_definitions(may_follow_up: bool) -> Vec<ToolDefinition> {
    let no_args = serde_json::json!({"type": "object", "properties": {}, "required": []});
    let mut tools = vec![
        ToolDefinition {
            name: LIBRARY_TOOL.to_owned(),
            description: "读取现有角色卡：id、名字、物种、核心身份、是否玩家卡。无参数。"
                .to_owned(),
            parameters: no_args.clone(),
        },
        ToolDefinition {
            name: WORLDS_TOOL.to_owned(),
            description: "读取以前建过的世界：id 与标题。无参数。".to_owned(),
            parameters: no_args,
        },
        ToolDefinition {
            name: WORLD_DETAIL_TOOL.to_owned(),
            description: "读取一个旧世界的设定集（正文截短）与场景树。".to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"world_id": {"type": "string", "description": "world_list 给出的 id"}},
                "required": ["world_id"]
            }),
        },
        ToolDefinition {
            name: PLAN_TOOL.to_owned(),
            description: "提交新世界方案（终局动作；不合法时会被退回并说明原因）。".to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "world_name": {"type": "string"},
                    "summary": {"type": "string"},
                    "characters": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": {"type": "string"},
                                "intent": {"type": "string"},
                                "species": {"type": "string"},
                                "importance": {"type": "string", "enum": ["one_shot", "minor", "major", "protagonist"]},
                                "is_player": {"type": "boolean"},
                                "existing_id": {"type": "string"},
                                "location": {"type": "string"}
                            },
                            "required": ["name", "intent", "is_player"]
                        }
                    },
                    "scenes": {"type": "array", "items": {"type": "string"}},
                    "lore": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string"},
                                "entries": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "name": {"type": "string"},
                                            "content": {"type": "string"},
                                            "keys": {"type": "array", "items": {"type": "string"}}
                                        },
                                        "required": ["name", "content"]
                                    }
                                }
                            },
                            "required": ["title", "entries"]
                        }
                    }
                },
                "required": ["world_name", "characters"]
            }),
        },
    ];
    if may_follow_up {
        tools.push(ToolDefinition {
            name: FOLLOW_UP_TOOL.to_owned(),
            description:
                "向作者追问（终局动作，本次就此结束）。提出简短问题，只问会明显改变方案的。"
                    .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"questions": {"type": "array", "items": {"type": "string"}}},
                "required": ["questions"]
            }),
        });
    }
    tools
}

fn read_result<T: WorldPlanTool>(tool: &T, call: &ToolCallRequest) -> ToolResultMessage {
    let outcome = match call.name.as_str() {
        LIBRARY_TOOL => tool
            .character_library()
            .and_then(|v| serde_json::to_string(&v).map_err(|e| e.to_string())),
        WORLDS_TOOL => tool.worlds().and_then(|mut v| {
            v.truncate(MAX_WORLDS_LISTED);
            serde_json::to_string(&v).map_err(|e| e.to_string())
        }),
        WORLD_DETAIL_TOOL => match call.arguments.get("world_id").and_then(Value::as_str) {
            Some(id) if !id.trim().is_empty() => tool
                .world_detail(id.trim())
                .and_then(|d| serde_json::to_string(&trim_detail(d)).map_err(|e| e.to_string())),
            _ => Err("world_id 不可为空".to_owned()),
        },
        other => Err(format!("unknown tool: {other}")),
    };
    match outcome {
        Ok(content) => ToolResultMessage::ok(call.id.clone(), call.name.clone(), content),
        Err(msg) => ToolResultMessage::failed(call.id.clone(), call.name.clone(), msg),
    }
}

/// 旧世界只作参考：条数与正文都截短，免得一个大世界把上下文撑满。
fn trim_detail(mut detail: WorldDetail) -> WorldDetail {
    detail.lore.truncate(DETAIL_MAX_ENTRIES);
    for entry in &mut detail.lore {
        entry.content = truncate(&entry.content, DETAIL_CONTENT_CHARS);
    }
    detail.scenes.truncate(DETAIL_MAX_NODES);
    detail
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

// ─── 解析与整理 ───

/// 追问的问题：去空白、去空、去重；个数不截。
pub fn parse_follow_up(args: &Map<String, Value>) -> Vec<String> {
    let raw: Vec<String> = match args.get("questions") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(s)) => match serde_json::from_str::<Vec<String>>(s) {
            Ok(list) => list,
            Err(_) => s.lines().map(str::to_owned).collect(),
        },
        _ => Vec::new(),
    };
    let mut seen = HashSet::new();
    raw.into_iter()
        .map(|q| q.trim().to_owned())
        .filter(|q| !q.is_empty() && seen.insert(q.clone()))
        .collect()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawPlan {
    world_name: String,
    summary: String,
    characters: Vec<RawCharacter>,
    scenes: Vec<String>,
    lore: Vec<RawChapter>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawCharacter {
    name: String,
    intent: String,
    species: Option<String>,
    importance: Option<String>,
    is_player: bool,
    existing_id: Option<String>,
    location: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawChapter {
    title: String,
    entries: Vec<RawEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawEntry {
    name: String,
    content: String,
    keys: KeysField,
}

/// 关键词：数组，或一串用逗号 / 顿号 / 换行分隔的文字（模型常写成后者）。
#[derive(Debug, Default)]
struct KeysField(Vec<String>);

impl<'de> Deserialize<'de> for KeysField {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        let keys = match value {
            Value::Array(items) => items
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            Value::String(s) => s
                .split(|c| matches!(c, ',' | '，' | '、' | '\n' | ';' | '；'))
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        Ok(KeysField(keys))
    }
}

/// 把模型交上来的参数整理成一份合法方案；不合法时返回给模型看的原因。
///
/// 宽进严出：参数被整个包进 `plan`（对象或 JSON 字符串）也认；名字截到
/// 20 字；复用的卡必须真在角色库里，玩家只能复用玩家卡；没写 id 但名字与库里
/// 某张卡完全一致时自动认作复用；场景补齐祖先节点；出场地点不在树上时补进树。
pub fn parse_plan(args: &Map<String, Value>, library: &[LibraryCard]) -> Result<WorldPlan, String> {
    let value = unwrap_plan(args)?;
    let raw: RawPlan =
        serde_json::from_value(value).map_err(|e| format!("方案字段格式不对：{e}"))?;

    let world_name = truncate_plain(raw.world_name.trim(), WORLD_NAME_MAX_CHARS);
    let summary = raw.summary.trim().to_owned();

    // 场景先整理：角色的出场地点要挂在树上。
    let mut scenes = SceneSet::default();
    for path in &raw.scenes {
        if let Some(p) = normalize_path(path) {
            scenes.insert(&p);
        }
    }

    let mut characters: Vec<PlanCharacter> = Vec::new();
    let mut names = HashSet::new();
    let mut used_ids = HashSet::new();
    let mut has_player = false;
    for c in raw.characters {
        let name = c.name.trim().to_owned();
        if name.is_empty() || !names.insert(name.clone()) {
            continue;
        }
        if characters.len() >= MAX_PLAN_CHARACTERS {
            break;
        }
        let is_player = c.is_player && !has_player;
        has_player |= is_player;

        let fits = |card: &LibraryCard| card.is_user == is_player && !used_ids.contains(&card.id);
        let by_id = c
            .existing_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .and_then(|id| library.iter().find(|card| card.id == id && fits(card)));
        let existing =
            by_id.or_else(|| library.iter().find(|card| card.name == name && fits(card)));
        let existing_id = existing.map(|card| card.id.clone());
        if let Some(id) = &existing_id {
            used_ids.insert(id.clone());
        }

        let location = c
            .location
            .as_deref()
            .and_then(normalize_path)
            .filter(|p| scenes.insert(p));

        characters.push(PlanCharacter {
            intent: {
                let intent = c.intent.trim();
                if intent.is_empty() {
                    name.clone()
                } else {
                    intent.to_owned()
                }
            },
            name,
            species: c
                .species
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            importance: normalize_importance(c.importance.as_deref(), is_player),
            is_player,
            existing_id,
            location,
        });
    }

    let mut lore = Vec::new();
    for chapter in raw.lore {
        if lore.len() >= MAX_CHAPTERS {
            break;
        }
        let entries: Vec<PlanEntry> = chapter
            .entries
            .into_iter()
            .filter(|e| !e.content.trim().is_empty())
            .take(MAX_ENTRIES_PER_CHAPTER)
            .map(|e| {
                let mut seen = HashSet::new();
                PlanEntry {
                    name: e.name.trim().to_owned(),
                    content: e.content.trim().to_owned(),
                    keys: e
                        .keys
                        .0
                        .into_iter()
                        .map(|k| k.trim().to_owned())
                        .filter(|k| !k.is_empty() && seen.insert(k.clone()))
                        .take(MAX_KEYS_PER_ENTRY)
                        .collect(),
                }
            })
            .collect();
        if entries.is_empty() {
            continue;
        }
        let title = chapter.title.trim().to_owned();
        if let Some(same) = lore
            .iter_mut()
            .find(|c: &&mut PlanChapter| c.title == title)
        {
            // 同名章合并：模型偶尔把一章拆成两段交上来。
            let room = MAX_ENTRIES_PER_CHAPTER.saturating_sub(same.entries.len());
            same.entries.extend(entries.into_iter().take(room));
        } else {
            lore.push(PlanChapter { title, entries });
        }
    }
    // 按标准设定集的章序排：从大到小（总纲 → 地区 → 势力 → 人物 → 种族 → 术语）。
    // 不在标准里的章保持原顺序排在后面。
    lore.sort_by_key(|c| standard_chapter_rank(&c.title));

    if characters.is_empty() {
        // 世界唯一必不可少的是角色：没有角色的方案回填进去，作者什么也开始不了。
        return Err("characters 为空：至少给一名角色，并标出恰好一名 is_player=true".to_owned());
    }

    Ok(WorldPlan {
        world_name,
        summary,
        characters,
        scenes: scenes.into_paths(),
        lore,
    })
}

fn unwrap_plan(args: &Map<String, Value>) -> Result<Value, String> {
    match args.get("plan") {
        Some(Value::Object(inner)) if !args.contains_key("characters") => {
            Ok(Value::Object(inner.clone()))
        }
        Some(Value::String(s)) if !args.contains_key("characters") => {
            serde_json::from_str(s).map_err(|e| format!("plan 不是合法 JSON：{e}"))
        }
        _ => Ok(Value::Object(args.clone())),
    }
}

fn normalize_importance(raw: Option<&str>, is_player: bool) -> String {
    match raw.map(str::trim) {
        Some(v @ ("one_shot" | "minor" | "major" | "protagonist")) => v.to_owned(),
        _ if is_player => "protagonist".to_owned(),
        _ => "minor".to_owned(),
    }
}

fn truncate_plain(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// `人界 / 雾港:码头` → `人界/雾港/码头`。分隔符认 `/`、`:`、`：`、`>`；
/// 截到四层；空段丢掉；全空返回 None。
pub fn normalize_path(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .split(|c| matches!(c, '/' | ':' | '：' | '>' | '＞'))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .take(MAX_SCENE_DEPTH)
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// 场景节点集合：插入一条路径时连同祖先一起插，总数不超过上限；保持插入顺序。
#[derive(Default)]
struct SceneSet {
    order: Vec<String>,
    seen: BTreeSet<String>,
}

impl SceneSet {
    /// 插入路径及其祖先。超出上限插不进去时返回 false（已在树上的返回 true）。
    fn insert(&mut self, path: &str) -> bool {
        let parts: Vec<&str> = path.split('/').collect();
        let chain: Vec<String> = (1..=parts.len()).map(|n| parts[..n].join("/")).collect();
        let missing = chain.iter().filter(|p| !self.seen.contains(*p)).count();
        if self.order.len() + missing > MAX_SCENE_NODES {
            return false;
        }
        for p in chain {
            if self.seen.insert(p.clone()) {
                self.order.push(p);
            }
        }
        true
    }

    fn into_paths(self) -> Vec<String> {
        self.order
    }
}

// ─── 真实的只读工具 ───

/// 读本机角色库目录与存储库的只读工具。
pub struct StoreWorldPlanTool {
    cards_dir: PathBuf,
    store_path: PathBuf,
}

impl StoreWorldPlanTool {
    /// 角色库目录与存储库路径。
    pub fn new(cards_dir: impl Into<PathBuf>, store_path: impl Into<PathBuf>) -> Self {
        Self {
            cards_dir: cards_dir.into(),
            store_path: store_path.into(),
        }
    }

    fn repo(&self) -> Result<dio_store::sqlite::SqliteCharacterMemoryRepository, String> {
        dio_store::sqlite::SqliteCharacterMemoryRepository::open(&self.store_path)
            .map_err(|e| format!("Failed to open store: {e}"))
    }
}

impl WorldPlanTool for StoreWorldPlanTool {
    fn character_library(&self) -> Result<Vec<LibraryCard>, String> {
        if !self.cards_dir.exists() {
            return Ok(Vec::new());
        }
        let library = crate::cards::CardLibrary::load_dir(&self.cards_dir)
            .map_err(|e| format!("Failed to load cards: {e}"))?;
        let mut cards: Vec<LibraryCard> = library
            .iter()
            .map(|loaded| {
                let id = loaded.card.character_id.to_string();
                LibraryCard {
                    is_user: id.starts_with("user_"),
                    id,
                    name: loaded.card.core.name.clone(),
                    species: loaded.card.core.species.clone(),
                    identity: truncate(&loaded.card.core.core_identity, 120),
                }
            })
            .collect();
        cards.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(cards)
    }

    fn worlds(&self) -> Result<Vec<WorldSummary>, String> {
        let repo = self.repo()?;
        let sessions = crate::session::summarize_sessions(&repo)
            .map_err(|e| format!("Failed to list worlds: {e}"))?;
        Ok(sessions
            .into_iter()
            .map(|s| WorldSummary {
                world_id: s.session_id,
                title: s.title,
            })
            .collect())
    }

    fn world_detail(&self, world_id: &str) -> Result<WorldDetail, String> {
        let repo = self.repo()?;
        let title = crate::session::summarize_sessions(&repo)
            .map_err(|e| format!("Failed to list worlds: {e}"))?
            .into_iter()
            .find(|s| s.session_id == world_id)
            .map(|s| s.title)
            .ok_or_else(|| format!("no such world: {world_id}"))?;
        let session = dio_core::session::SessionId::new(world_id);
        let view = crate::lore_ui::view_world(&self.store_path, &session)?;
        let lore = view
            .chapters
            .into_iter()
            .flat_map(|chapter| {
                let title = chapter.title;
                chapter.entries.into_iter().map(move |e| WorldDetailEntry {
                    chapter: title.clone(),
                    name: e.name,
                    content: e.content,
                })
            })
            .collect();
        let nodes = repo
            .list_map_nodes(world_id)
            .map_err(|e| format!("Failed to read map nodes: {e}"))?;
        Ok(WorldDetail {
            world_id: world_id.to_owned(),
            title,
            lore,
            scenes: scene_paths(&nodes),
        })
    }
}

/// 地图节点（id + parent_id + name）还原成名字路径。
fn scene_paths(nodes: &[dio_store::sqlite::MapState]) -> Vec<String> {
    let by_id: std::collections::HashMap<&str, &dio_store::sqlite::MapState> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    nodes
        .iter()
        .map(|node| {
            let mut parts = vec![node.name.as_str()];
            let mut parent = node.parent_id.as_str();
            let mut guard = 0;
            while let Some(p) = by_id.get(parent) {
                parts.push(p.name.as_str());
                parent = p.parent_id.as_str();
                guard += 1;
                if guard > MAX_SCENE_DEPTH {
                    break;
                }
            }
            parts.reverse();
            parts.join("/")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use dio_llm::{ChatModelError, ChatModelMetadata, ChatReply};
    use serde_json::json;

    use super::*;

    struct Seen {
        system: String,
        user: String,
        tools: Vec<String>,
        results: Vec<ToolResultMessage>,
    }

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
                    model: "world-plan-test".to_owned(),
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
                results: request.tool_results.clone(),
            });
            self.replies
                .borrow_mut()
                .pop_front()
                .unwrap_or(Err(ChatModelError::EmptyReply))
        }
    }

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

    fn library() -> Vec<LibraryCard> {
        vec![
            LibraryCard {
                id: "char_00000001".into(),
                name: "巡夜人".into(),
                species: "human".into(),
                identity: "港口的守夜人".into(),
                is_user: false,
            },
            LibraryCard {
                id: "user_00000002".into(),
                name: "旅人".into(),
                species: "human".into(),
                identity: "外来者".into(),
                is_user: true,
            },
        ]
    }

    impl WorldPlanTool for StubTool {
        fn character_library(&self) -> Result<Vec<LibraryCard>, String> {
            self.calls.borrow_mut().push(LIBRARY_TOOL.into());
            Ok(library())
        }
        fn worlds(&self) -> Result<Vec<WorldSummary>, String> {
            self.calls.borrow_mut().push(WORLDS_TOOL.into());
            Ok(vec![WorldSummary {
                world_id: "story_1".into(),
                title: "旧港".into(),
            }])
        }
        fn world_detail(&self, world_id: &str) -> Result<WorldDetail, String> {
            self.calls
                .borrow_mut()
                .push(format!("{WORLD_DETAIL_TOOL}:{world_id}"));
            Ok(WorldDetail {
                world_id: world_id.into(),
                title: "旧港".into(),
                lore: vec![WorldDetailEntry {
                    chapter: "地理".into(),
                    name: "雾".into(),
                    content: "长".repeat(500),
                }],
                scenes: vec!["人界".into(), "人界/旧港".into()],
            })
        }
    }

    fn call(id: &str, name: &str, args: Value) -> ToolCallRequest {
        let Value::Object(map) = args else {
            panic!("args must be an object")
        };
        ToolCallRequest::new(id, name, map)
    }

    fn with_calls(calls: Vec<ToolCallRequest>) -> Result<ChatReply, ChatModelError> {
        let mut reply = ChatReply::new("");
        reply.tool_calls = calls;
        Ok(reply)
    }

    fn good_plan() -> Value {
        json!({
            "world_name": "雾港",
            "summary": "终年起雾的港口城",
            "characters": [
                {"name": "旅人", "intent": "外来的冒险者", "is_player": true},
                {"name": "巡夜人", "intent": "守夜人", "is_player": false, "location": "人界/雾港/码头"},
                {"name": "灯塔看守", "intent": "沉默寡言的老人", "is_player": false, "importance": "major", "location": "人界/雾港/灯塔"}
            ],
            "scenes": ["人界/雾港/码头"],
            "lore": [
                {"title": "地理", "entries": [
                    {"name": "雾", "content": "港口终年起雾", "keys": ["雾", "雾港"]},
                    {"name": "空条目", "content": "  ", "keys": []}
                ]},
                {"title": "空章", "entries": []}
            ]
        })
    }

    fn request(answers: &[(&str, &str)], allow_follow_up: bool) -> WorldPlanRequest {
        WorldPlanRequest {
            answers: answers
                .iter()
                .map(|(q, a)| QuestionAnswer {
                    question: (*q).into(),
                    answer: (*a).into(),
                })
                .collect(),
            follow_ups: Vec::new(),
            allow_follow_up,
            max_follow_up_rounds: None,
        }
    }

    #[test]
    fn reads_tools_then_submits_a_plan() {
        let model = StubModel::new(vec![
            with_calls(vec![
                call("c1", LIBRARY_TOOL, json!({})),
                call("c2", WORLDS_TOOL, json!({})),
            ]),
            with_calls(vec![call(
                "c3",
                WORLD_DETAIL_TOOL,
                json!({"world_id": "story_1"}),
            )]),
            with_calls(vec![call("c4", PLAN_TOOL, good_plan())]),
        ]);
        let tool = StubTool::new();
        let outcome = plan_world(
            &model,
            &tool,
            &request(&[("想要怎样的世界", "雾气港口")], false),
        )
        .expect("plan");
        let WorldPlanOutcome::Plan { plan } = outcome else {
            panic!("expected a plan")
        };

        assert_eq!(plan.world_name, "雾港");
        // 名字与库里的卡一致 → 自动复用；玩家只匹配玩家卡。
        assert_eq!(
            plan.characters[0].existing_id.as_deref(),
            Some("user_00000002")
        );
        assert!(plan.characters[0].is_player);
        assert_eq!(plan.characters[0].importance, "protagonist");
        assert_eq!(
            plan.characters[1].existing_id.as_deref(),
            Some("char_00000001")
        );
        assert_eq!(plan.characters[2].existing_id, None);
        assert_eq!(plan.characters[2].importance, "major");
        // 出场地点不在树上 → 补进树，祖先在前。
        assert_eq!(
            plan.scenes,
            vec!["人界", "人界/雾港", "人界/雾港/码头", "人界/雾港/灯塔"]
        );
        // 空条目、空章被丢掉。
        assert_eq!(plan.lore.len(), 1);
        assert_eq!(plan.lore[0].entries.len(), 1);

        // 读到的东西作为工具结果回放给模型；旧世界正文被截短。
        let seen = model.seen.borrow();
        assert_eq!(seen.len(), 3);
        let detail = &seen[2].results.last().unwrap().content;
        assert!(detail.contains("旧港"));
        assert!(detail.chars().count() < 500);
        // 没开追问：工具清单里没有追问工具。
        assert!(!seen[0].tools.contains(&FOLLOW_UP_TOOL.to_owned()));
        assert!(seen[0].system.contains("雾气港口"));
        assert!(seen[0].system.contains("本次不允许追问"));
    }

    #[test]
    fn all_blank_form_is_a_valid_submission() {
        let model = StubModel::new(vec![with_calls(vec![call("c1", PLAN_TOOL, good_plan())])]);
        let tool = StubTool::new();
        let req = request(&[("想要怎样的世界", ""), ("主要场景", "  ")], false);
        let outcome = plan_world(&model, &tool, &req).expect("plan");
        assert!(matches!(outcome, WorldPlanOutcome::Plan { .. }));
        let seen = model.seen.borrow();
        assert!(seen[0].system.contains("（未填）"));
    }

    #[test]
    fn empty_request_renders_a_placeholder() {
        let text = render_answers(&WorldPlanRequest::default());
        assert!(text.contains("没有填写任何内容"));
    }

    #[test]
    fn follow_up_returns_questions_when_allowed() {
        let model = StubModel::new(vec![with_calls(vec![call(
            "c1",
            FOLLOW_UP_TOOL,
            json!({"questions": ["想让主角是谁", "想让主角是谁", " ", "偏好的基调", "时代", "多余"]}),
        )])]);
        let tool = StubTool::new();
        let outcome = plan_world(&model, &tool, &request(&[("想要怎样的世界", "随便")], true))
            .expect("outcome");
        assert_eq!(
            outcome,
            WorldPlanOutcome::FollowUp {
                questions: vec![
                    "想让主角是谁".into(),
                    "偏好的基调".into(),
                    "时代".into(),
                    "多余".into()
                ]
            }
        );
        let seen = model.seen.borrow();
        assert!(seen[0].tools.contains(&FOLLOW_UP_TOOL.to_owned()));
        assert!(seen[0].system.contains("作者允许追问"));
    }

    #[test]
    fn follow_up_is_refused_when_disabled() {
        let model = StubModel::new(vec![
            with_calls(vec![call(
                "c1",
                FOLLOW_UP_TOOL,
                json!({"questions": ["时代"]}),
            )]),
            with_calls(vec![call("c2", PLAN_TOOL, good_plan())]),
        ]);
        let tool = StubTool::new();
        let outcome = plan_world(&model, &tool, &request(&[], false)).expect("plan");
        assert!(matches!(outcome, WorldPlanOutcome::Plan { .. }));
        let seen = model.seen.borrow();
        assert!(seen[1].results[0].content.contains("不允许追问"));
    }

    #[test]
    fn follow_up_budget_is_bounded() {
        let mut req = request(&[("想要怎样的世界", "随便")], true);
        assert!(req.may_follow_up());
        req.follow_ups = vec![Vec::new(); MAX_FOLLOW_UP_ROUNDS];
        assert!(!req.may_follow_up());
        let model = StubModel::new(vec![with_calls(vec![call("c1", PLAN_TOOL, good_plan())])]);
        plan_world(&model, &StubTool::new(), &req).expect("plan");
        let seen = model.seen.borrow();
        assert!(!seen[0].tools.contains(&FOLLOW_UP_TOOL.to_owned()));
    }

    #[test]
    fn follow_up_answers_reach_the_prompt() {
        let mut req = request(&[("想要怎样的世界", "随便")], true);
        req.follow_ups = vec![vec![QuestionAnswer {
            question: "偏好的基调".into(),
            answer: "轻松".into(),
        }]];
        let model = StubModel::new(vec![with_calls(vec![call("c1", PLAN_TOOL, good_plan())])]);
        plan_world(&model, &StubTool::new(), &req).expect("plan");
        let seen = model.seen.borrow();
        assert!(seen[0].system.contains("第 1 轮追问"));
        assert!(seen[0].system.contains("轻松"));
    }

    #[test]
    fn invalid_plan_is_sent_back_and_corrected() {
        let model = StubModel::new(vec![
            with_calls(vec![call(
                "c1",
                PLAN_TOOL,
                json!({"world_name": "空", "characters": []}),
            )]),
            with_calls(vec![call("c2", PLAN_TOOL, good_plan())]),
        ]);
        let outcome = plan_world(&model, &StubTool::new(), &request(&[], false)).expect("plan");
        assert!(matches!(outcome, WorldPlanOutcome::Plan { .. }));
        let seen = model.seen.borrow();
        assert!(seen[1].results[0].content.contains("characters 为空"));
    }

    #[test]
    fn persistent_invalid_plan_reports_validation() {
        let bad = || with_calls(vec![call("c", PLAN_TOOL, json!({"characters": []}))]);
        let model = StubModel::new((0..MAX_ROUNDS).map(|_| bad()).collect());
        let err = plan_world(&model, &StubTool::new(), &request(&[], false)).unwrap_err();
        assert!(matches!(err, WorldPlanError::Validation(_)));
        assert_eq!(model.seen.borrow().len(), MAX_ROUNDS);
    }

    #[test]
    fn no_tool_call_is_nudged_then_gives_up() {
        let model = StubModel::new(
            (0..MAX_ROUNDS)
                .map(|_| Ok(ChatReply::new("我想想")))
                .collect(),
        );
        let err = plan_world(&model, &StubTool::new(), &request(&[], false)).unwrap_err();
        assert!(matches!(err, WorldPlanError::NoPlan(ref t) if t == "我想想"));
        let seen = model.seen.borrow();
        assert!(seen[1].user.contains("没有任何工具调用"));
    }

    #[test]
    fn model_error_is_llm_error() {
        let model = StubModel::new(vec![Err(ChatModelError::EmptyReply)]);
        let err = plan_world(&model, &StubTool::new(), &request(&[], false)).unwrap_err();
        assert!(matches!(err, WorldPlanError::Llm(_)));
    }

    #[test]
    fn prose_tool_call_is_parsed() {
        let line = format!(
            "{{\"tool\": \"{PLAN_TOOL}\", \"args\": {}}}",
            serde_json::to_string(&good_plan()).unwrap()
        );
        let model = StubModel::new(vec![Ok(ChatReply::new(line))]);
        let outcome = plan_world(&model, &StubTool::new(), &request(&[], false)).expect("plan");
        assert!(matches!(outcome, WorldPlanOutcome::Plan { .. }));
    }

    #[test]
    fn parse_plan_unwraps_nested_and_string_plans() {
        let lib = library();
        let mut nested = Map::new();
        nested.insert("plan".into(), good_plan());
        assert_eq!(parse_plan(&nested, &lib).unwrap().world_name, "雾港");

        let mut stringly = Map::new();
        stringly.insert("plan".into(), Value::String(good_plan().to_string()));
        assert_eq!(parse_plan(&stringly, &lib).unwrap().world_name, "雾港");
    }

    #[test]
    fn parse_plan_enforces_reuse_rules_and_limits() {
        let lib = library();
        let many: Vec<Value> = (0..12)
            .map(|i| json!({"name": format!("角色{i}"), "intent": "", "is_player": true}))
            .collect();
        let mut args = json!({
            "world_name": "一个非常非常非常非常非常非常长的世界名字超过二十字",
            "characters": [
                // 玩家试图复用一张角色卡：拒绝复用，当作待生成。
                {"name": "甲", "intent": "x", "is_player": true, "existing_id": "char_00000001"},
                // 不存在的 id：丢掉。
                {"name": "乙", "intent": "y", "is_player": false, "existing_id": "char_99999999"},
                // 重名：丢掉。
                {"name": "甲", "intent": "z", "is_player": false}
            ],
            "scenes": ["a/b/c/d/e/f", " / ", "x：y"],
            "lore": [{"title": "t", "entries": [{"name": "n", "content": "c", "keys": "雾，港、雾"}]}]
        });
        args["characters"].as_array_mut().unwrap().extend(many);
        let Value::Object(map) = args else {
            unreachable!()
        };
        let plan = parse_plan(&map, &lib).unwrap();

        assert_eq!(plan.world_name.chars().count(), WORLD_NAME_MAX_CHARS);
        assert_eq!(plan.characters.len(), MAX_PLAN_CHARACTERS);
        assert_eq!(plan.characters[0].existing_id, None);
        assert!(plan.characters[0].is_player);
        assert_eq!(plan.characters[1].existing_id, None);
        // 恰好一名玩家。
        assert_eq!(plan.characters.iter().filter(|c| c.is_player).count(), 1);
        // 空意图回落到名字。
        assert_eq!(plan.characters[2].intent, "角色0");
        assert_eq!(
            plan.scenes,
            vec!["a", "a/b", "a/b/c", "a/b/c/d", "x", "x/y"]
        );
        assert_eq!(plan.lore[0].entries[0].keys, vec!["雾", "港"]);
    }

    #[test]
    fn existing_card_is_reused_only_once() {
        let lib = library();
        let Value::Object(map) = json!({
            "characters": [
                {"name": "巡夜人", "intent": "a", "is_player": false},
                {"name": "副手", "intent": "b", "is_player": false, "existing_id": "char_00000001"}
            ]
        }) else {
            unreachable!()
        };
        let plan = parse_plan(&map, &lib).unwrap();
        assert_eq!(
            plan.characters[0].existing_id.as_deref(),
            Some("char_00000001")
        );
        assert_eq!(plan.characters[1].existing_id, None);
    }

    #[test]
    fn scene_set_is_capped() {
        let scenes: Vec<String> = (0..40).map(|i| format!("界{i}")).collect();
        let Value::Object(map) = json!({
            "characters": [{"name": "甲", "intent": "a", "is_player": true, "location": "界39/港"}],
            "scenes": scenes
        }) else {
            unreachable!()
        };
        let plan = parse_plan(&map, &[]).unwrap();
        assert_eq!(plan.scenes.len(), MAX_SCENE_NODES);
        // 地点挂不上树 → 不给地点，而不是指向一个不存在的节点。
        assert_eq!(plan.characters[0].location, None);
    }

    #[test]
    fn normalize_path_handles_separators() {
        assert_eq!(
            normalize_path("人界 / 雾港:码头").as_deref(),
            Some("人界/雾港/码头")
        );
        assert_eq!(normalize_path(" / "), None);
    }

    #[test]
    fn scene_paths_rebuild_names_from_parents() {
        use dio_store::sqlite::MapState;
        let node = |id: &str, parent: &str, name: &str, layer: i64| MapState {
            layer,
            id: id.into(),
            parent_id: parent.into(),
            name: name.into(),
            description: String::new(),
            status: "active".into(),
            source: String::new(),
        };
        let nodes = vec![node("m1", "", "人界", 1), node("m2", "m1", "雾港", 2)];
        assert_eq!(scene_paths(&nodes), vec!["人界", "人界/雾港"]);
    }

    #[test]
    fn outcome_serializes_with_a_kind_tag() {
        let v = serde_json::to_value(WorldPlanOutcome::FollowUp {
            questions: vec!["a".into()],
        })
        .unwrap();
        assert_eq!(v["kind"], "follow_up");
        let req: WorldPlanRequest =
            serde_json::from_value(json!({"answers": [{"question": "q"}]})).unwrap();
        assert_eq!(req.answers[0].answer, "");
        assert!(!req.allow_follow_up);
    }
    #[test]
    fn lore_chapters_follow_the_standard_order_and_merge_duplicates() {
        let mut raw = good_plan();
        raw["lore"] = json!([
            {"title": "自创章", "entries": [{"name": "a", "content": "x"}]},
            {"title": "势力与组织", "entries": [{"name": "灯塔会", "content": "守灯的人"}]},
            {"title": "世界总纲", "entries": [{"name": "雾", "content": "终年起雾"}]},
            {"title": "势力与组织", "entries": [{"name": "渔帮", "content": "码头的渔民"}]}
        ]);
        let Value::Object(args) = raw else {
            unreachable!()
        };
        let plan = parse_plan(&args, &library()).unwrap();
        let titles: Vec<&str> = plan.lore.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["世界总纲", "势力与组织", "自创章"]);
        assert_eq!(plan.lore[1].entries.len(), 2);
    }

    #[test]
    fn the_prompt_names_every_standard_chapter() {
        let prompt = crate::prompt_templates::WORLD_PLAN_SYSTEM.builtin;
        for title in STANDARD_CHAPTERS {
            assert!(prompt.contains(&format!("「{title}」")), "{title}");
        }
    }

    #[test]
    fn follow_up_rounds_default_clamp_and_gate() {
        let mut r = request(&[], true);
        assert_eq!(r.follow_up_rounds(), MAX_FOLLOW_UP_ROUNDS);
        r.max_follow_up_rounds = Some(0);
        assert_eq!(r.follow_up_rounds(), 1);
        r.max_follow_up_rounds = Some(12);
        assert_eq!(
            r.follow_up_rounds(),
            12,
            "no ceiling: the author's budget decides"
        );
        r.max_follow_up_rounds = Some(3);
        let round = vec![QuestionAnswer {
            question: "基调".into(),
            answer: "轻松".into(),
        }];
        r.follow_ups = vec![round.clone(), round.clone()];
        assert!(r.may_follow_up(), "2 of 3 used");
        r.follow_ups.push(round);
        assert!(!r.may_follow_up(), "3 of 3 used");
    }

    #[test]
    fn follow_up_context_carries_history_count_and_exhaustion() {
        let mut r = request(&[("想要怎样的世界", "海边小镇")], true);
        r.max_follow_up_rounds = Some(3);
        r.follow_ups = vec![
            vec![QuestionAnswer {
                question: "偏好的基调".into(),
                answer: "轻松".into(),
            }],
            vec![QuestionAnswer {
                question: "有没有魔法".into(),
                answer: "".into(),
            }],
        ];
        let p = system_prompt(&r);
        assert!(p.contains("海边小镇"), "{p}");
        assert!(
            p.contains("第 1 轮追问（之前向作者提的问题与作者的回答）"),
            "{p}"
        );
        assert!(p.contains("偏好的基调\n  轻松"), "{p}");
        assert!(
            p.contains("第 2 轮追问（之前向作者提的问题与作者的回答；作者整轮跳过"),
            "{p}"
        );
        assert!(
            p.contains("最多 3 次，已问 2 次，这是第 3 次机会（含本次还剩 1 次）"),
            "{p}"
        );
        assert!(p.contains("问过的问题不要重复问"), "{p}");
        assert!(!p.contains("{%"), "unfilled slot: {p}");

        r.follow_ups.push(vec![QuestionAnswer {
            question: "主角几岁".into(),
            answer: "十七".into(),
        }]);
        let p = system_prompt(&r);
        assert!(p.contains("追问次数已用完（3/3）"), "{p}");
        assert!(!tool_definitions(r.may_follow_up())
            .iter()
            .any(|t| t.name == FOLLOW_UP_TOOL));

        r.allow_follow_up = false;
        assert!(system_prompt(&r).contains("作者选择不再追问"));
    }
}
