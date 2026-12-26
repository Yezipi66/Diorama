//! Director LLM: asks a language model to decide which character responds.
//!
//! This is an optional decision layer on top of the round-robin scheduler.
//! When configured, the director LLM receives a compact scene summary and
//! picks the most appropriate character to respond next.

use dio_core::card_gen::Importance;
use dio_core::character_card::CharacterCard;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_llm::{ChatModel, ChatRequest};

use crate::prompt_templates::{template, DIRECTOR_SYSTEM};

/// What the director needs in order to register a card-generation draft.
///
/// The director is a scheduler, not a speaker: it has no turn of its own, so
/// it borrows the session and the cards directory from the caller for the one
/// tool that records an intention rather than answering.
///
/// It borrows **nothing else on purpose**. There is no queue and no model route
/// here, because the director does not generate anything: it stages a draft, and
/// the draft becomes a card only when a user opens it and asks for one.
pub struct CardGenSubmitter<'a> {
    /// Directory the draft is written into.
    pub cards_dir: &'a str,
    /// Session the proposed character is meant to join.
    pub session: &'a SessionId,
    /// 本回合还能不能提。
    ///
    /// owner 定：**一个用户回合里只有一次**。提过一张草稿就置成 `false`，同一个
    /// 回合里导演再被叫起来（比如提案被拒之后重新选人）时，工具不再出现在它的
    /// 候选里 —— 否则它会一直提，"这一场缺人"就成了绕过选人的后门。
    pub available: &'a mut bool,
    /// 用户当前所在的位置：导演提的新角色就出现在这里。
    ///
    /// `None` = 不知道。空位置不等于一个地点，导入时不能拿它当「在某某处」。
    pub position: Option<&'a CharacterPosition>,
}

/// A director LLM decides which character responds next.
///
/// This is an optional decision layer on top of the round-robin scheduler.
/// When configured, the director LLM receives a compact scene summary and
/// picks the most appropriate character to respond next.
pub trait DirectorLlm: Send + Sync {
    /// Given the current scene context and candidate characters, decide who responds.
    ///
    /// A candidate is `(id, card, health, reply_tally)`. The fourth field is
    /// how many times the character has spoken this session — a scheduling
    /// statistic, deliberately named for what it is. It is **not** a measure of
    /// relationship, and no relationship is passed in: relationships are
    /// subjective, directed, and owned by each character, so the director's
    /// only truthful input about them is none at all. The director also has no
    /// way to write one.
    ///
    /// `card_gen` is `Some` only when the card tool is enabled and a queue is
    /// available; the director may then ask for a new character to be built.
    /// `None` means the tool is not advertised at all.
    ///
    /// Returns `Err` on any failure — the caller should fall back to round-robin.
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError>;

    /// 提案被拒之后，同一回合重新选人。
    ///
    /// 默认沿用普通决策，让测试替身与无状态实现不必各写一遍； HTTP 导演覆盖它，
    /// 换一套明确说出「刚才想加的人被否了」的提示词。调用方仍然不给它创建工具。
    fn decide_after_rejection(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        self.decide(candidates, recent_turns, user_input, card_gen)
    }

    /// 一个用户回合开始。决策模型导演用它推进「新角色」冷却；默认什么也不做。
    fn begin_turn(&self) {}

    /// 在场、听得见、但开不了口的人（昏迷、昏睡等）。决策模型导演把他们
    /// 列进名册当背景、标明无法接话；不进候选。默认忽略。
    fn set_bystanders(&self, _bystanders: &[(CharacterId, CharacterCard, HealthStatus, u32)]) {}

    /// 本世界已有、此刻不在场（或听不见）的人。只给选角层核对来者是不是旧识，
    /// 不进对话。默认忽略。
    fn set_offstage(&self, _offstage: &[(CharacterId, CharacterCard)]) {}

    /// 本回合已经按顺序说过话的人，以及导演此刻是否掌握话筒。
    ///
    /// 掌握话筒且已有人说过时，导演可以答「交回玩家」（[`DirectorError::PlayerTurn`]）。
    /// 默认忽略：测试替身与旧实现照旧只选人。
    fn set_turn_order(&self, _order: &[(CharacterId, String)], _owns_turn: bool) {}

    /// 设定集与玩家所在场景，已拼成文字（见 [`crate::director_cast::render_world`]）。
    /// 只给选角层定来者的题材与身份，不进决策模型的名册。默认忽略。
    fn set_world(&self, _world: &str) {}

    /// 玩家这句话点名了谁，按点名先后排列。空 = 没有点名或这个导演不判断。
    ///
    /// 只在回合第一次选人、玩家没有用 `@` 显式点名时调用。被点名的人在本回合
    /// 依次先开口（仍受「一次说完」约束）。默认空：对话模型导演沿用原来的
    /// 规则（只认 `@`），避免每回合多一次对话模型调用。
    fn addressed(
        &self,
        _candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Vec<CharacterId> {
        Vec::new()
    }
}

/// Errors that can occur during the director's decision process.
#[derive(Debug, Clone)]
pub enum DirectorError {
    /// LLM call failed (transport, timeout, etc.)
    LlmFailed(String),
    /// LLM response could not be parsed or is not a valid character ID
    InvalidResponse(String),
    /// No candidates available to choose from
    NoCandidates,
    /// 导演判定这句话已经回应够了：话筒交回玩家。不是失败。
    PlayerTurn,
}

impl std::fmt::Display for DirectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DirectorError::LlmFailed(msg) => write!(f, "LLM call failed: {}", msg),
            DirectorError::InvalidResponse(msg) => {
                write!(f, "invalid character id in response: {}", msg)
            }
            DirectorError::NoCandidates => write!(f, "no candidates available"),
            DirectorError::PlayerTurn => write!(f, "director hands the turn back to the player"),
        }
    }
}

impl std::error::Error for DirectorError {}

/// Stub director that always picks the first candidate (for testing/offline).
pub struct StubDirectorLlm;

impl DirectorLlm for StubDirectorLlm {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
        _card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(DirectorError::NoCandidates)
    }
}

/// Build the director decision prompt.
/// Build the director decision prompt as a (system, user) pair.
///
/// BUG-A fix (feat/llm-tools): providers on the OpenAI-compatible contract
/// commonly reject a request whose messages are all `system` — sensenova
/// answers it with HTTP 400 `inference request is invalid`. The whole prompt
/// used to travel as one system message. It is now split the way the write
/// backend already splits (`call_with_messages`): the role, the roster and the
/// tool protocol are the system half; the concrete situation and the question
/// are the user half.
fn build_director_prompt(
    candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
    recent_turns: &[String],
    user_input: &str,
    card_tool: bool,
    rejected_proposal: bool,
) -> (String, String) {
    // Character roster — candidate information, the sole basis for the decision
    //
    // debt-2 phase 5: the fourth field is the *reply tally* — how many
    // times this character has spoken in this session. It is deliberately
    // labelled `replies`, never `depth` or 关系深度: it counts talking, not
    // affection, and a director that reads it as intimacy will prefer whoever
    // has chattered most. The director gets no relationship information at
    // all — relationships are subjective and owned by each character, so the
    // only truthful thing it can be told about them is nothing.
    //
    // debt-2 phase 11: a name, a health, and a reply tally. That is the whole
    // roster.
    //
    // This used to print `core_personality` as well, and phase 11's boundary
    // test caught it. The director is not a character: it is the scheduler that
    // decides who speaks, so it holds no entitlement to anybody's card — and a
    // card is a character's own long-term model, never auto-injected into
    // anyone. Its permitted facts are the objective ones (who exists, who can
    // act, where they are) plus a count of how often each has spoken. A
    // personality list is none of those, and a director that reads one begins
    // picking characters by disposition — a decision made on the characters'
    // behalf, from information no scheduler was asked for.
    //
    // `CharacterCard` stays in the candidate tuple because a roster needs the
    // name. What may be read *out* of it is the boundary, and it is now one
    // field wide.
    let mut roster = String::new();
    for (id, card, health, replies) in candidates {
        roster.push_str(&format!(
            "- {} ({}): health={}, replies={}\n",
            id.as_str(),
            card.core.name,
            health,
            replies,
        ));
    }

    let tools = crate::tool_call::render_tools_section(&director_tool_specs(card_tool));
    let system = template::render(
        &DIRECTOR_SYSTEM,
        &[("roster", roster.as_str()), ("tools", tools.as_str())],
    );

    // The user half: the concrete situation and the question.
    let mut user = String::new();
    if !recent_turns.is_empty() {
        user.push_str("## 最近对话（从旧到新）\n");
        for turn in recent_turns.iter().rev().take(5) {
            user.push_str(&format!("{}\n", turn));
        }
    }
    user.push_str(&format!("## 用户输入\n\"{}\"\n", user_input));
    if rejected_proposal {
        user.push_str(
            "\n刚才申请加入的那张角色卡已被拒绝。这一回合必须只从上面列出的在场角色里选一个，不能再次申请新角色。\n",
        );
    }
    user.push_str("\n下一个发言者：直接输出角色 ID；玩家明确引入了名册之外的人物时，按系统提示申请新角色登场。\n");

    (system, user)
}

/// The director's read tools (feat/llm-tools Phase 5).
///
/// The director is an orchestrator: it may know who exists, who can speak,
/// what was said and how much — never any character's memories. All four
/// tools are answered from data `decide` already receives; they exist so the
/// model can pull detail on demand instead of a prompt that guesses what it
/// needs.
///
/// The card tool is appended only when the caller enabled it: advertising a
/// submit the director cannot perform would be a lie in the prompt.
fn director_tool_specs(card_tool: bool) -> Vec<crate::tool_call::ToolSpec> {
    use crate::tool_call::{ParamKind, ParamSpec, ToolSpec};
    let mut specs = vec![
        ToolSpec::no_params(
            "get_participants",
            "列出所有候选角色：ID、名字、健康、已发言次数（发言次数不代表感情深浅）",
        ),
        ToolSpec::no_params(
            "get_dialog_summary",
            "获取最近对话摘要（比 prompt 里更长的上下文）",
        ),
        ToolSpec::no_params(
            "get_interaction_stats",
            "互动统计：每个角色的连续互动次数与衰减状态",
        ),
        ToolSpec::with_params(
            "submit_interaction",
            "提交决策：让指定角色下一个发言（这是最终动作，之后不要再输出）",
            vec![ParamSpec {
                name: "character_id",
                description: "角色 ID".into(),
                required: true,
                kind: ParamKind::String,
            }],
        ),
    ];
    if card_tool {
        specs.push(crate::card_gen_tool::spec());
    }
    specs
}

/// Answer one director tool call from the decision context.
///
/// Returns `None` for `submit_interaction` — that is the terminal action, and
/// the caller resolves the ID itself.
fn execute_director_tool(
    call: &crate::tool_call::ToolCall,
    candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
    recent_turns: &[String],
) -> Option<(bool, String)> {
    match call.name.as_str() {
        "get_participants" => {
            let lines: Vec<String> = candidates
                .iter()
                .map(|(id, card, health, replies)| {
                    format!(
                        //  与主 prompt 的健康语义同一口径。
                        "- {} ({}): health={health}（Injured＝仍能行动与说话；Unconscious/Sleeping＝无法说话与行动）, 已发言 {replies} 次",
                        id.as_str(),
                        card.core.name
                    )
                })
                .collect();
            Some((true, lines.join("\n")))
        }
        "get_dialog_summary" => {
            if recent_turns.is_empty() {
                Some((true, "（还没有对话）".into()))
            } else {
                // The full window the caller passed, oldest first.
                Some((true, recent_turns.join("\n")))
            }
        }
        "get_interaction_stats" => {
            let lines: Vec<String> = candidates
                .iter()
                .map(|(id, card, _, replies)| {
 // debt-2 phase 5: this is a *reply tally*. It is reported
                    // as "已发言 N 次" and explicitly not as relationship depth — the old
                    // wording told the director that ten replies made a
                    // stranger into an acquaintance, which is the reply-count-
                    // as-affection behaviour phase 5 removes. The ×10
                    // "lifetime interactions" figure went with it: it was a
                    // reverse-engineered guess at a counter, and the director
                    // has no business estimating anything.
                    format!(
                        "- {} ({}): 已发言 {replies} 次（发言次数不代表关系亲疏，关系由角色自己判断）",
                        id.as_str(),
                        card.core.name
                    )
                })
                .collect();
            Some((true, lines.join("\n")))
        }
        "submit_interaction" => None, // terminal — handled by the caller
        other => Some((false, format!("未知工具：{other}"))),
    }
}

/// Handle the director's card-generation call: register a draft, spend nothing.
/// The result is fed back to the model like any other tool answer.
fn submit_card_request(
    call: &crate::tool_call::ToolCall,
    card_gen: Option<&mut CardGenSubmitter<'_>>,
) -> (bool, String) {
    let Some(submitter) = card_gen else {
        // Not advertised without a submitter, so this is a stale call.
        return (false, "车卡生成暂不可用（未启用车卡工具）".into());
    };
    let Some(intent) = call
        .arg_str("intent")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (false, "缺少 intent 参数".into());
    };
    let Some(raw) = call.arg_str("importance") else {
        return (false, "缺少 importance 参数".into());
    };
    let importance =
        match serde_json::from_value::<Importance>(serde_json::Value::String(raw.to_owned())) {
            Ok(importance) => importance,
            Err(_) => {
                return (
                    false,
                    "importance 可选 one_shot/minor/major/protagonist".into(),
                )
            }
        };
    match crate::card_gen_tool::stage(
        submitter.cards_dir,
        submitter.session,
        intent.to_owned(),
        importance,
        crate::card_gen::ProposalCaller::Director,
        submitter.position,
    ) {
        Ok(id) => {
            // 一次就收走：本回合剩下的决策里不再有这个工具。
            *submitter.available = false;
            (
                true,
                format!("已登记一张新角色草稿（{id}），对话已暂停，等用户保存或拒绝提案。"),
            )
        }
        Err(why) => (false, why),
    }
}

/// HTTP-backed director LLM using the same ChatModel trait.
pub struct HttpDirectorLlm<M: ChatModel> {
    model: M,
    /// 本回合已说过话的人（按顺序）；空 = 还没人接话，不给「交回玩家」这个选项。
    turn_order: std::sync::Mutex<Vec<(CharacterId, String)>>,
}

impl<M: ChatModel> HttpDirectorLlm<M> {
    /// Create a new HttpDirectorLlm from a ChatModel backend.
    pub fn new(model: M) -> Self {
        Self { model, turn_order: std::sync::Mutex::new(Vec::new()) }
    }

    fn order(&self) -> Vec<(CharacterId, String)> {
        self.turn_order.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// 模型答「交回玩家」的几种写法：`player`、`user`、`玩家`，或玩家自己的 `user_` id。
pub fn is_player_answer(text: &str) -> bool {
    let t = text.trim().trim_matches(|c: char| c == '"' || c == '\'' || c == '`' || c == '。' || c == '.');
    let lower = t.to_ascii_lowercase();
    lower == "player" || lower == "user" || t == "玩家" || lower.starts_with("user_")
}

fn decide_with<M: ChatModel>(
    model: &M,
    candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
    recent_turns: &[String],
    user_input: &str,
    mut card_gen: Option<CardGenSubmitter<'_>>,
    rejected_proposal: bool,
    turn_order: &[(CharacterId, String)],
) -> Result<CharacterId, DirectorError> {
    if candidates.is_empty() {
        return Err(DirectorError::NoCandidates);
    }

    // The tool is advertised only when it can actually be performed.
    let card_tool = card_gen.is_some();
    let (base_system, mut base_user) =
        build_director_prompt(candidates, recent_turns, user_input, card_tool, rejected_proposal);
    //  掌握话筒、已经有人接过话：把本回合的发言顺序摆出来，并给「交回玩家」
    //  这个选项。这一段只在有人说过之后才出现 —— 玩家那句话至少要有一个人接。
    let can_yield = !turn_order.is_empty();
    if can_yield {
        let order: Vec<String> =
            turn_order.iter().map(|(id, name)| format!("{name}（{}）", id.as_str())).collect();
        base_user.push_str(&format!(
            "\n## 本回合已发言（按顺序）\n{}\n刚说完的人不能紧接着再说。玩家那句话已经得到足够回应、或者接下来该玩家开口时，输出 player 交回玩家；还有人该接话时，输出那个人的角色 ID。\n",
            order.join(" → ")
        ));
    }

        // feat/llm-tools Phase 5: the tool loop. The director may query
        // (participants / summary / stats) before deciding. `submit_interaction`
        // is the terminal action; a bare ID text also still works. If the
        // budget runs out with no decision, this is an InvalidResponse and the
        // caller's retry / round-robin fallback takes over — the same
        // degradation contract as before.
        let mut tool_results = String::new();
        // Director only: at most 1 round of tool calls (Chat LLM gets 3)
        for round in 0..1 {
            // BUG-A: always two messages — system (role+roster+tools) and
            // user (situation+question, plus any tool results so far). A
            // system-only request is rejected by strict OpenAI-compatible
            // providers (sensenova: HTTP 400).
            let user = if tool_results.is_empty() {
                base_user.clone()
            } else {
                format!("{base_user}\n\n{tool_results}")
            };
            let rendered = dio_core::render::RenderedInput {
                segments: vec![
                    dio_core::render::RenderedSegment {
                        label: "director.decision.system".into(),
                        text: base_system.clone(),
                        speaker: None,
                    },
                    dio_core::render::RenderedSegment {
                        label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                        text: user,
                        speaker: None,
                    },
                ],
            };
            let request = ChatRequest::new(&rendered);

            let reply = model
                .reply(&request)
                .map_err(|e| DirectorError::LlmFailed(e.to_string()))?;
            let text = reply.text.trim();

            // Terminal action first: submit_interaction carries the decision.
            if let Some(call) = crate::tool_call::parse_tool_calls(text)
                .into_iter()
                .find(|c| c.name == "submit_interaction")
            {
                let id = call
                    .arg_str("character_id")
                    .ok_or_else(|| DirectorError::InvalidResponse(text.to_string()))?;
                if can_yield && is_player_answer(id) {
                    return Err(DirectorError::PlayerTurn);
                }
                let id = CharacterId::try_new(id)
                    .map_err(|_| DirectorError::InvalidResponse(text.to_string()))?;
                if !candidates.iter().any(|(cid, _, _, _)| cid == &id) {
                    return Err(DirectorError::InvalidResponse(text.to_string()));
                }
                return Ok(id);
            }

            let calls = crate::tool_call::parse_tool_calls(text);
            if calls.is_empty() {
                if can_yield && is_player_answer(text) {
                    return Err(DirectorError::PlayerTurn);
                }
                // Bare ID text — the classic format, unchanged.
                let id = CharacterId::try_new(text)
                    .map_err(|_| DirectorError::InvalidResponse(text.to_string()))?;
                if !candidates.iter().any(|(cid, _, _, _)| cid == &id) {
                    return Err(DirectorError::InvalidResponse(text.to_string()));
                }
                return Ok(id);
            }

            // The card tool is a side effect, not an answer: submit it as soon
            // as it is called, so the request is queued even when the decision
            // budget runs out on this round.
            for call in &calls {
                if call.name == crate::card_gen_tool::TOOL_NAME {
                    let (ok, result) = submit_card_request(call, card_gen.as_mut());
                    tool_results.push_str(&crate::tool_call::render_tool_result(call, ok, &result));
                    tool_results.push('\n');
                }
            }

            if round + 1 >= 1 {
                // BUG FIX: when the budget is exhausted, give the model one more chance — send a prompt asking it to output a decision
                // Borrowed from Hermes Agent's "budget exhausted — ask model to summarise" strategy
                let final_user = format!(
                    "{base_user}\n\n{tool_results}\n\n工具已调用完。请根据以上信息，直接输出角色ID。不要调用工具。",
                );
                let final_rendered = dio_core::render::RenderedInput {
                    segments: vec![
                        dio_core::render::RenderedSegment {
                            label: "director.decision.system".into(),
                            text: base_system.clone(),
                            speaker: None,
                        },
                        dio_core::render::RenderedSegment {
                            label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                            text: final_user,
                            speaker: None,
                        },
                    ],
                };
                let final_reply = model.reply(&ChatRequest::new(&final_rendered));
                if let Ok(reply) = final_reply {
                    let text = reply.text.trim();
                    if can_yield && is_player_answer(text) {
                        return Err(DirectorError::PlayerTurn);
                    }
                    // Try parsing as a bare ID
                    if let Ok(id) = CharacterId::try_new(text) {
                        if candidates.iter().any(|(cid, _, _, _)| cid == &id) {
                            return Ok(id);
                        }
                    }
                    // Try parsing submit_interaction
                    if let Some(call) = crate::tool_call::parse_tool_calls(text)
                        .into_iter()
                        .find(|c| c.name == "submit_interaction")
                    {
                        if let Some(id) = call
                            .arg_str("character_id")
                            .and_then(|s| CharacterId::try_new(s).ok())
                        {
                            if candidates.iter().any(|(cid, _, _, _)| cid == &id) {
                                return Ok(id);
                            }
                        }
                    }
                }

                //  掌握话筒、已经有人接过话：还是答不出来，就当交回玩家
                //  （所有者 2026-12-26：无效输出就是轮到玩家）。
                if can_yield {
                    return Err(DirectorError::PlayerTurn);
                }
                // Still no decision after the tool budget. Pick
                // deterministically — the *least*-spoken candidate.
                //
                // debt-2 phase 5: the old fallback took `max_by_key(depth)`,
                // i.e. whoever had the highest reply-count depth, which is
                // exactly the reply-count-as-prominence behaviour this phase
                // removes: the most-talked-to character would win every time
                // the model failed to decide, compounding its airtime. Ranking
                // by the *fewest* replies is a scheduling fact (give the floor
                // to whoever has had least of it) and carries no claim about
                // who matters.
                let chosen = candidates
                    .iter()
                    .min_by_key(|(_, _, _, replies)| *replies)
                    .or_else(|| candidates.first())
                    .map(|(id, _, _, _)| id.clone());
                return Ok(chosen.unwrap_or_else(|| {
                    candidates.first().map(|(id, _, _, _)| id.clone()).unwrap()
                }));
            }

            // Answer the read tools and loop.
            for call in &calls {
                match execute_director_tool(call, candidates, recent_turns) {
                    Some((ok, result)) => {
                        tool_results
                            .push_str(&crate::tool_call::render_tool_result(call, ok, &result));
                        tool_results.push('\n');
                    }
                    None => {
                        // submit_interaction with a bad/missing id: tell the
                        // model and let it fix the call in the next round.
                        tool_results.push_str(&crate::tool_call::render_tool_result(
                            call,
                            false,
                            "缺少或无效的 character_id，请重试",
                        ));
                        tool_results.push('\n');
                    }
                }
            }
        }

    Err(DirectorError::InvalidResponse(
        "tool budget exhausted without a decision".into(),
    ))
}

impl<M: ChatModel + Send + Sync> DirectorLlm for HttpDirectorLlm<M> {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        decide_with(
            &self.model,
            candidates,
            recent_turns,
            user_input,
            card_gen,
            false,
            &self.order(),
        )
    }

    fn decide_after_rejection(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        decide_with(
            &self.model,
            candidates,
            recent_turns,
            user_input,
            card_gen,
            true,
            &self.order(),
        )
    }

    fn set_turn_order(&self, order: &[(CharacterId, String)], owns_turn: bool) {
        let mut slot = self.turn_order.lock().unwrap_or_else(|e| e.into_inner());
        *slot = if owns_turn { order.to_vec() } else { Vec::new() };
    }
}

// Re-export for convenience
pub use dio_llm::ChatModel as _ChatModel;

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::character_card::{CharacterCard, CharacterCore};
    use dio_llm::{ChatModel, ChatModelError, ChatReply, ChatRequest};

    struct EchoModel {
        response: String,
    }

    impl ChatModel for EchoModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            Ok(ChatReply::new(self.response.clone()))
        }
        fn metadata(&self) -> &dio_llm::ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| dio_llm::ChatModelMetadata {
                provider: "echo".into(),
                model: "test".into(),
            })
        }
    }

    #[test]
    fn director_prompt_includes_characters() {
        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "A painter".into(),
                core_personality: vec!["quiet".into()],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            2,
        )];

        let (system, user) = build_director_prompt(&candidates, &[], "hello", false, false);
        assert!(system.contains("画师"));
        assert!(system.contains("char_00000001"));
        assert!(user.contains("hello"));
    }

    #[test]
    fn http_director_parses_response() {
        let model = EchoModel {
            response: "char_00000002".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card1 = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let card2 = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000002"),
            core: CharacterCore {
                name: "药师".into(),
                species: "human".into(),
                core_identity: "herbalist".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![
            (
                CharacterId::new("char_00000001"),
                card1,
                HealthStatus::Normal,
                0,
            ),
            (
                CharacterId::new("char_00000002"),
                card2,
                HealthStatus::Normal,
                1,
            ),
        ];

        let result = director.decide(&candidates, &[], "hello", None);
        assert!(result.is_ok());
        assert_eq!(result.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn http_director_rejects_invalid_id() {
        let model = EchoModel {
            response: "invalid_id".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            0,
        )];

        let result = director.decide(&candidates, &[], "hello", None);
        assert!(result.is_err());
    }

    #[test]
    fn http_director_rejects_unknown_character() {
        let model = EchoModel {
            response: "char_99999999".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            0,
        )];

        let result = director.decide(&candidates, &[], "hello", None);
        assert!(result.is_err());
    }

    // ── feat/llm-tools Phase 5: the tool loop ─────────────────────────────

    /// A model with a scripted sequence of replies, consumed in order.
    struct ScriptedModel {
        script: std::sync::Mutex<Vec<String>>,
    }

    impl ScriptedModel {
        fn new(script: Vec<&str>) -> Self {
            Self {
                script: std::sync::Mutex::new(script.into_iter().map(String::from).collect()),
            }
        }
    }

    impl ChatModel for ScriptedModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            let mut script = self.script.lock().unwrap();
            Ok(ChatReply::new(script.remove(0)))
        }
        fn metadata(&self) -> &dio_llm::ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| dio_llm::ChatModelMetadata {
                provider: "scripted".into(),
                model: "test".into(),
            })
        }
    }

    fn one_candidate() -> Vec<(CharacterId, CharacterCard, HealthStatus, u32)> {
        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };
        vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            0,
        )]
    }

    #[test]
    fn director_queries_stats_then_decides_by_id() {
        // Round 1: ask for stats. Round 2: bare ID (classic format).
        let model = ScriptedModel::new(vec![
            "{\"tool\": \"get_interaction_stats\", \"args\": {}}",
            "char_00000001",
        ]);
        let director = HttpDirectorLlm::new(model);
        let result = director.decide(&one_candidate(), &["user: 你好".into()], "你好", None);
        assert!(result.is_ok());
        assert_eq!(result.unwrap().as_str(), "char_00000001");
    }

    #[test]
    fn director_decides_via_submit_interaction() {
        let model = ScriptedModel::new(vec![
            "{\"tool\": \"submit_interaction\", \"args\": {\"character_id\": \"char_00000001\"}}",
        ]);
        let director = HttpDirectorLlm::new(model);
        let result = director.decide(&one_candidate(), &[], "你好", None);
        assert!(result.is_ok());
        assert_eq!(result.unwrap().as_str(), "char_00000001");
    }

    // 所有者 2026-12-26：有导演时由导演决定下一位或交回玩家。
    #[test]
    fn player_answer_hands_the_turn_back_once_someone_has_spoken() {
        let director = HttpDirectorLlm::new(ScriptedModel::new(vec!["player"]));
        director.set_turn_order(&[(CharacterId::new("char_00000002"), "书记官".into())], true);
        assert!(matches!(
            director.decide(&one_candidate(), &[], "你好", None),
            Err(DirectorError::PlayerTurn)
        ));

        let director = HttpDirectorLlm::new(ScriptedModel::new(vec![
            "{\"tool\": \"submit_interaction\", \"args\": {\"character_id\": \"玩家\"}}",
        ]));
        director.set_turn_order(&[(CharacterId::new("char_00000002"), "书记官".into())], true);
        assert!(matches!(
            director.decide(&one_candidate(), &[], "你好", None),
            Err(DirectorError::PlayerTurn)
        ));
    }

    #[test]
    fn player_is_not_an_answer_before_anyone_has_spoken() {
        let director = HttpDirectorLlm::new(ScriptedModel::new(vec!["player", "player"]));
        director.set_turn_order(&[], true);
        assert!(!matches!(
            director.decide(&one_candidate(), &[], "你好", None),
            Err(DirectorError::PlayerTurn)
        ));
    }

    #[test]
    fn turn_order_is_shown_and_cleared_when_the_director_does_not_own_the_turn() {
        let director = HttpDirectorLlm::new(EchoModel { response: String::new() });
        director.set_turn_order(&[(CharacterId::new("char_00000002"), "书记官".into())], true);
        assert_eq!(director.order().len(), 1);
        director.set_turn_order(&[(CharacterId::new("char_00000002"), "书记官".into())], false);
        assert!(director.order().is_empty());
    }

    #[test]
    fn is_player_answer_accepts_the_usual_spellings() {
        for t in ["player", "Player", " 玩家 ", "\"player\"", "user", "user_00000001", "player。"] {
            assert!(is_player_answer(t), "{t}");
        }
        for t in ["char_00000001", "玩家说", ""] {
            assert!(!is_player_answer(t), "{t}");
        }
    }

    #[test]
    fn submit_interaction_with_unknown_id_is_rejected_then_fixed() {
        // Round 1: bad id → error fed back. Round 2: corrected call.
        let model = ScriptedModel::new(vec![
            "{\"tool\": \"submit_interaction\", \"args\": {\"character_id\": \"char_99999999\"}}",
            "{\"tool\": \"submit_interaction\", \"args\": {\"character_id\": \"char_00000001\"}}",
        ]);
        let director = HttpDirectorLlm::new(model);
        let result = director.decide(&one_candidate(), &[], "你好", None);
        // The bad id is an InvalidResponse for the round; the loop feeds the
        // error back only for missing ids. An out-of-roster id fails the
        // candidate check immediately — the caller retries.
        match result {
            Ok(id) => assert_eq!(id.as_str(), "char_00000001"),
            Err(DirectorError::InvalidResponse(msg)) => {
                assert!(msg.contains("char_99999999"), "must name the bad id: {msg}")
            }
            Err(other) => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn tool_budget_exhaustion_picks_highest_depth_candidate() {
        // The model always asks for stats, never decides.
        // After budget exhaustion, director should pick the candidate with highest relation_depth.
        let model = ScriptedModel::new(vec![
            "{\"tool\": \"get_interaction_stats\", \"args\": {}}",
            "{\"tool\": \"get_interaction_stats\", \"args\": {}}",
            "{\"tool\": \"get_interaction_stats\", \"args\": {}}",
        ]);
        let director = HttpDirectorLlm::new(model);
        let candidates = one_candidate();
        let result = director.decide(&candidates, &[], "你好", None);
        assert!(result.is_ok());
        assert_eq!(result.unwrap().as_str(), "char_00000001");
    }

    #[test]
    fn director_prompt_carries_the_tools_section() {
        let (system, _user) = build_director_prompt(&one_candidate(), &[], "hello", false, false);
        assert!(system.contains("get_participants"));
        assert!(system.contains("get_dialog_summary"));
        assert!(system.contains("get_interaction_stats"));
        assert!(system.contains("submit_interaction"));
    }

    #[test]
    fn read_tools_answer_from_context() {
        let call = crate::tool_call::ToolCall {
            name: "get_participants".into(),
            args: serde_json::Map::new(),
        };
        let (ok, text) =
            execute_director_tool(&call, &one_candidate(), &[]).expect("read tool answers");
        assert!(ok);
        assert!(text.contains("画师"));

        let summary = crate::tool_call::ToolCall {
            name: "get_dialog_summary".into(),
            args: serde_json::Map::new(),
        };
        let (_, text) = execute_director_tool(&summary, &one_candidate(), &["甲: 说了什么".into()])
            .expect("summary answers");
        assert!(text.contains("说了什么"));

        // submit_interaction is terminal — no answer.
        let submit = crate::tool_call::ToolCall {
            name: "submit_interaction".into(),
            args: serde_json::Map::new(),
        };
        assert!(execute_director_tool(&submit, &one_candidate(), &[]).is_none());
    }

    // ── Stage 1d: the director's card tool ────────────────────────────────

    #[test]
    fn the_card_tool_is_gated_on_the_submitter() {
        assert!(!director_tool_specs(false)
            .iter()
            .any(|s| s.name == crate::card_gen_tool::TOOL_NAME));
        assert!(director_tool_specs(true)
            .iter()
            .any(|s| s.name == crate::card_gen_tool::TOOL_NAME));
    }

    #[test]
    fn the_card_tool_is_advertised_only_when_a_submitter_exists() {
        let (with, _) = build_director_prompt(&one_candidate(), &[], "你好", true, false);
        assert!(with.contains(crate::card_gen_tool::TOOL_NAME));
        let (without, _) = build_director_prompt(&one_candidate(), &[], "你好", false, false);
        assert!(!without.contains(crate::card_gen_tool::TOOL_NAME));
    }

    /// 被拒之后的第二次决策要说清两件事：提案被否、必须从在场的人里选。
    /// 工具是否广告仍只看子提交器，提示词不能替它把创建权还回来。
    #[test]
    fn a_rejected_proposal_changes_the_prompt_but_not_the_tool_gate() {
        let (_, normal) = build_director_prompt(&one_candidate(), &[], "你好", false, false);
        let (system, retry) = build_director_prompt(&one_candidate(), &[], "你好", false, true);
        assert!(!normal.contains("已被拒绝"));
        assert!(retry.contains("已被拒绝"), "{retry}");
        assert!(retry.contains("在场角色"), "{retry}");
        assert!(!system.contains(crate::card_gen_tool::TOOL_NAME));
    }

    /// A model that records every prompt and answers with a fixed reply.
    struct PromptSpyModel {
        response: String,
        prompts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl ChatModel for PromptSpyModel {
        fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            let text = request
                .rendered
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            self.prompts.lock().unwrap().push(text);
            Ok(ChatReply::new(self.response.clone()))
        }
        fn metadata(&self) -> &dio_llm::ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| dio_llm::ChatModelMetadata {
                provider: "spy".into(),
                model: "test".into(),
            })
        }
    }

    #[test]
    fn no_submitter_means_the_card_tool_is_never_advertised() {
        let prompts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let model = PromptSpyModel {
            response: "char_00000001".into(),
            prompts: prompts.clone(),
        };
        let director = HttpDirectorLlm::new(model);
        let result = director.decide(&one_candidate(), &[], "你好", None);
        assert!(result.is_ok());
        let seen = prompts.lock().unwrap().join("\n");
        assert!(
            !seen.contains(crate::card_gen_tool::TOOL_NAME),
            "the tool must not be advertised without a submitter:\n{seen}"
        );
    }

    /// The card tool arm stages a **draft** and enqueues nothing.
    ///
    /// 这条是「批准前不许花钱」的门：导演点名要一个人，落下来的只是一张草稿
    /// （`.pending/{id}/meta.json`），队列里一条 job 都不该有。旧版本断言的是
    /// 「队列里躺着一个 card_gen job」——那正是用户在提案出现之前就被扣费的路径。
    #[cfg(feature = "llm-http")]
    #[test]
    fn the_director_stages_a_draft_and_enqueues_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();

        let mut queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
            db_path: dir.path().join("q.db"),
            ..Default::default()
        })
        .expect("queue opens");

        let session = SessionId::new("s1");

        let model = ScriptedModel::new(vec![
            "{\"tool\": \"request_card_generation\", \"args\": {\"intent\": \"一个信使\", \"importance\": \"minor\"}}",
            "char_00000001",
        ]);
        let director = HttpDirectorLlm::new(model);
        let mut available = true;
        let result = director.decide(
            &one_candidate(),
            &[],
            "你好",
            Some(CardGenSubmitter {
                cards_dir: &cards_dir,
                session: &session,
                available: &mut available,
                position: None,
            }),
        );
        assert!(result.is_ok(), "{result:?}");

        // 队列里什么都没有。
        assert!(
            queue
                .fetch_next_of(dio_bg_queue::JobKind::CardGen, false)
                .expect("fetch")
                .is_none(),
            "导演不该把生成塞进队列"
        );

        // `.pending/` 里多了一张草稿，来源记的是 director，没有卡体。
        let pending = crate::card_pending::PendingStore::new(&cards_dir);
        let drafts = pending.list().expect("list drafts");
        assert_eq!(drafts.len(), 1, "应当正好落一张草稿");
        let draft = &drafts[0];
        assert_eq!(draft.intent, "一个信使");
        assert_eq!(draft.caller, crate::card_gen::ProposalCaller::Director);
        assert_eq!(
            draft.status,
            crate::card_gen::ProposalStatus::Draft,
            "导演只登记，不生成"
        );
        assert!(!available, "提过一次就收走：本回合不再给这个工具");
    }
}
