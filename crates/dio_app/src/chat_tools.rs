//! The chat LLM's tools (feat/llm-tools Phase 4).
//!
//! The chat LLM plays one character. Until now it could only answer from what
//! the composer put in its prompt; if it needed a fact the prompt did not
//! carry — who else is in the room, what someone remembers, what its own body
//! is doing — it guessed. These tools are the "raise a hand" channel: read
//! tools answer questions about the world *as this character can perceive it*,
//! write tools express intent that other LLMs (state, memory) arbitrate.
//!
//! # Perspective is enforced here, not promised to the model
//!
//! The chat LLM plays one character, and the split is the whole design:
//!
//! * `get_own_card` / `get_own_state` / `recall_memories` read **the
//!   character's own** long-term model, current state, and memory. The card is
//!   its own; reading it is not a privilege, it is identity.
//! * `observe_target` and `perceive_nearby` **observe other characters**. They
//!   return bodies, positions, and what a character could see or hear — never a
//!   card, never an identity, never an interior. The retirements of
//!   `get_character_public` and `get_character_state` are what make that
//!   structural: those two handed out the target's card summary at a "visibility
//!   depth" that was raised by *counting replies*, so ten replies unlocked a
//!   stranger's personality and twenty unlocked their principles. Reply count is
//!   not affection, and it is no longer a key to anybody's head.
//!
//! A model cannot ask its way out of its character's skin, and it cannot ask its
//! way into anybody else's card.
//!
//! # State writes are self-owned
//!
//! `mark_for_memory` drops a hint the write LLM weighs on its next pass; it
//! cannot insert a memory. `set_own_state` validates and returns an action for
//! the chat loop to apply to the current character's health immediately. The
//! legacy `propose_state_change` call is not advertised and is rejected if an
//! older model still emits it. State LLM remains end-of-round settlement; a
//! character action never creates a per-character State LLM proposal job.

use dio_core::card_field::{MACHINE_MAX_LIST_ELEMENTS, MACHINE_MAX_VALUE_CHARS};
use dio_core::expression::STANDARD_EXPRESSION_LABELS;
use dio_core::memory::ActiveMemoryHeadSource;
use dio_core::projection::{core_summary, render_cold_start_text};
use dio_core::scope::EvolvedField;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId, SessionKernel};
use dio_core::CharacterCard;
use dio_lorebook::roleworld::RoleWorldStore;
use dio_retrieval::lexical::{prepare_query, score_document};
use dio_store::SqliteCharacterMemoryRepository;

use crate::config::Settings;
use crate::tool_call::{ParamKind, ParamSpec, ToolCall, ToolSpec};

/// How many memories `recall_memories` returns at most.
pub const RECALL_LIMIT: usize = 3;
/// The hard ceiling on the `limit` argument a model may pass.
pub const RECALL_LIMIT_MAX: usize = 5;

/// Everything a chat tool may touch. Borrowed for the duration of one
/// dispatch — tools are synchronous and side-effect-light by design.
pub struct ChatToolContext<'a> {
    /// The story this conversation belongs to.
    pub session: &'a SessionId,
    /// The character whose reply is being generated (the observer).
    pub self_id: &'a CharacterId,
    /// The full roster with current positions and health.
    pub roster: &'a [(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    /// Live session kernel: positions, health, bindings.
    pub kernel: &'a SessionKernel,
    /// The store memories are read from / marks are filed into.
    pub repo: &'a SqliteCharacterMemoryRepository,
    /// The seq of the user turn this reply answers — marks anchor to it.
    pub current_seq: u64,
    /// The background queue, for tools that *submit* work rather than doing it.
    ///
    /// Present only for tools that hand a job to a background lane, and
    /// added for `reconsider_the_world` rather than for the read-only tools
    /// above. It is an `Option` because a session can run with no queue at all —
    /// the same store path that fails to open leaves these tools unable to
    /// submit, and they must say so rather than pretend to have acted.
    pub queue: Option<&'a mut dio_bg_queue::Queue>,
    /// The directory generated card proposals are staged in.
    ///
    /// Carried on the context rather than threaded through a special dispatch
    /// arm: the card tool is one of the tools, and every other tool reaches its
    /// own dependencies the same way — through the context the chat loop builds
    /// once per turn.
    pub cards_dir: &'a str,
    /// The resolved runtime configuration, for tools whose behaviour is
    /// configuration-gated. The card tool refuses when its role is not
    /// configured rather than handing a job to a lane that can only fail.
    pub settings: &'a Settings,
    /// 本回合还能不能提「加人」。owner 定：一个用户回合只有一次。
    ///
    /// 只读：提案出现后回合就停了，恢复时由循环把它置成 `false`；工具本身不能
    /// 把它改回来。广告与执行都看这一格，否则恢复之后同一个回合能再提一张。
    pub card_request_available: &'a bool,
    /// 本回合的玩家（用户扮演的那个人）。角色可以把玩家当作关系对象、记忆里
    /// 的另一方 —— 玩家不在名册里，没有这一格，两个写入工具会把玩家当成
    /// 「不在场的人」拒掉（2026-12-26 实测：角色永远记不下玩家做过的事）。
    pub player: Option<&'a CharacterId>,
}

/// The legal `status` strings, in the order the model is told about them.
const LEGAL_STATUSES: &str = "normal/injured/unconscious/dead/sleeping";

/// Strict status parser: no silent mapping, no fuzzy matching.
///
/// An unknown status is rejected with the legal values spelled out, never guessed.
/// Strict, case-insensitive health parser shared with the approval path.
///
/// Proposal values come from the model as lowercase (`injured`), while stored
/// rows spell them capitalized (`Injured`). Both must resolve to the same
/// status or an approved proposal would silently land as `Normal`.
pub fn parse_health_status(raw: &str) -> Option<HealthStatus> {
    match raw.trim().to_lowercase().as_str() {
        "normal" => Some(HealthStatus::Normal),
        "injured" => Some(HealthStatus::Injured),
        "unconscious" => Some(HealthStatus::Unconscious),
        "dead" => Some(HealthStatus::Dead),
        "sleeping" => Some(HealthStatus::Sleeping),
        _ => None,
    }
}

/// When a self-state action takes effect relative to the reply it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfStateTiming {
    /// Apply while the reply is still being produced; the remaining model
    /// output is discarded (a character that just died does not finish the
    /// sentence).
    Now,
    /// Apply only after the final reply is accepted and the character turn is
    /// persisted.
    AfterReply,
}

/// A validated self-state request the chat LLM raised about *itself*.
///
/// This is deliberately not a `StateChange` and not a queue job: the chat LLM
/// is a witness, and a witness may not move anyone — least of all itself. The
/// only self-owned state a model may change is its own body, and only through
/// this narrow, validated channel. The tool returns the action as a delimited
/// marker (see [`SELF_STATE_MARKER_OPEN`]) rather than touching the kernel,
/// so `ChatToolContext` stays immutable and no second LLM is involved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfStateAction {
    /// Always the observer — the tool refuses any other target.
    pub character: CharacterId,
    /// The new health status, already validated.
    pub health: HealthStatus,
    /// When to apply it.
    pub timing: SelfStateTiming,
    /// The model's own account of why.
    pub reason: String,
}

/// feat/worldview slice 4: the character asks for its own reading of the
/// world to be refreshed.
///
/// The **second** of the two triggers; the round counter in
/// `role_world_counter` is the first. They converge on the same queue, so a
/// reading arrives on whichever fires first and the other is a no-op until the
/// next interval.
///
/// # What this does and does not do
///
/// It submits. The generation happens on the write lane, and the character
/// keeps speaking in this turn — deliberately, because a synchronous generation
/// would put a model round trip inside a turn the user is waiting on, and would
/// buy no consistency: asking the same model the same question twice gives two
/// answers, not one.
///
/// # The prompt is frozen here
///
/// Assembled now, from the character's card, the world's rules and the recent
/// window, and carried in the payload. A character asking "given what I have
/// just seen" is answering about *this* moment; a handler reading the store a
/// minute later would be answering about another. See `role_world_job`.
///
/// # Who may call it
///
/// Only the observer, and only for itself — the same rule the self-write tools
/// use. A model that filled in a `target_id` is accepted only when it names the
/// observer, so it is told plainly that it cannot aim this at someone else.
fn reconsider_the_world(ctx: &mut ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
    if let Some(target) = call.arg_str("target_id") {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                REFUSE_FOREIGN.replace("{self_id}", ctx.self_id.as_str()),
            );
        }
    }

    // Built **before** the queue is borrowed. The two borrows of `ctx` are
    // otherwise mutually exclusive — the queue is `&mut`, the prompt assembly
    // needs `&` — so the order here is load-bearing, not stylistic.
    let prompt = match build_role_world_prompt(ctx) {
        Some(p) => p,
        None => {
            return (
                false,
                "你还看不清这个世界的规则，暂时想不出自己的理解".into(),
            )
        }
    };

    let Some(queue) = ctx.queue.as_deref_mut() else {
        // A refusal, not a silent success. Telling the model it worked would
        // leave a character convinced it had reconsidered, with nothing
        // reconsidered and nothing queued to do it later.
        return (false, "这个世界理解暂时无法提交（后台队列不可用）".into());
    };

    match crate::role_world_tool::submit_role_world(
        queue,
        ctx.session.as_str(),
        ctx.self_id.as_str(),
        &prompt,
        // `Initial`, not `Periodic`: the character asked, rather than a
        // schedule firing. The distinction is recorded on the stored reading so
        // an operator can tell a position the character arrived at on its own
        // from one it was asked for.
        dio_lorebook::roleworld::RoleWorldSource::Initial,
        ctx.current_seq as i64,
    ) {
        Ok(_) => (true, crate::role_world_tool::acknowledgement_result()),
        // Reported as a failure so the model can retry, and so the round
        // counter — cleared only on a confirmed submit — stays armed. A
        // character that believes it succeeded when nothing was queued would
        // stop asking, and the reading would silently never happen.
        Err(why) => (false, format!("这个世界理解没能提交：{why}")),
    }
}

/// Assemble what this character has to base a reading on.
///
/// A delegation, not a second implementation. The scheduled trigger in
/// `chat.rs` assembles its prompt through `role_world_tool::assemble_prompt`,
/// and the two must produce the same text: both readings land in the same
/// column, and a difference between them would be invisible in the data and
/// impossible to reason about later.
fn build_role_world_prompt(ctx: &ChatToolContext<'_>) -> Option<String> {
    use dio_core::session::SessionId;
    use dio_core::CharacterId;

    let session = SessionId::new(ctx.session.as_str());
    let character = CharacterId::new(ctx.self_id.as_str());
    let card = ctx
        .roster
        .iter()
        .find(|(id, ..)| id == ctx.self_id)
        .map(|(_, card, ..)| card);
    crate::role_world_tool::assemble_prompt(ctx.repo, &session, &character, card)
}

/// Opening delimiter of the internal action marker.
pub const SELF_STATE_MARKER_OPEN: &str = "[[DIO_SELF_STATE:";
/// Closing delimiter of the internal action marker.
pub const SELF_STATE_MARKER_CLOSE: &str = "]]";

/// A validated self-owned relationship update the chat LLM raised about
/// *itself*.
///
/// This is the relationship counterpart of [`SelfStateAction`], and it obeys the
/// same ownership rule: the owner is the caller, taken from the tool context
/// and never from a parameter, so there is no argument a model can pass to
/// write somebody else's feeling. `target_id` is the *subject* of the
/// feeling — writing "I distrust the healer" necessarily names the healer — and
/// it must be a different, bound character.
///
/// The tool returns the action as a delimited marker (see
/// [`SELF_RELATIONSHIP_MARKER_OPEN`]) rather than touching the kernel, so
/// `ChatToolContext` stays immutable and the write lands through the one
/// reviewed boundary in `chat.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfRelationshipAction {
    /// Always the observer — the tool refuses any other owner.
    pub owner: CharacterId,
    /// Who the owner's feeling is about. Never the owner.
    pub target: CharacterId,
    /// The owner's own words for what it now feels.
    pub summary: String,
}

/// Opening delimiter of the internal relationship marker.
pub const SELF_RELATIONSHIP_MARKER_OPEN: &str = "[[DIO_SELF_RELATIONSHIP:";
/// Closing delimiter of the internal relationship marker.
pub const SELF_RELATIONSHIP_MARKER_CLOSE: &str = "]]";

/// A validated self-owned update to one evolvable interior field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvolvedAction {
    /// Always the observer — the tool refuses any other owner.
    pub owner: CharacterId,
    /// Which interior field this write is for.
    ///
    /// Carried rather than implied by the tool name, because one marker serves
    /// all three tools and a reader of the transcript has to be able to tell
    /// which field a character just claimed to have changed.
    pub field: EvolvedField,
    /// The owner's own words for what it has become.
    pub values: Vec<String>,
}

/// Opening delimiter of the internal evolved-interior marker.
pub const SELF_EVOLVED_MARKER_OPEN: &str = "[[DIO_SELF_EVOLVED:";
/// Closing delimiter of the internal evolved-interior marker.
pub const SELF_EVOLVED_MARKER_CLOSE: &str = "]]";

/// Bilingual-ready: why a value was refused, one constant per message.
const REFUSE_BLANK: &str = "value 不能为空：写下你此刻的样子（例如：健谈 / 先问再说 / 离开长安）\
     (value must not be empty: write down what you have become, in your own words)";
/// Bilingual-ready: why another character was refused.
const REFUSE_FOREIGN: &str = "你只能写自己（你是 {self_id}）；别人的内心不是你能书写的 \
     (you can only write your own; another character's interior is not yours to record)";
/// Bilingual-ready: why a value was too long or had too many elements.
const REFUSE_TOO_LARGE: &str =
    "value 太长了：这一栏最多 {chars} 字、{elements} 项，因为每轮都会被读一遍 \
     (value is too large: at most {chars} characters and {elements} elements, \
     because it is read on every turn from here on)";

/// Render a self-evolved action as the marker `chat.rs` intercepts.
///
/// The owner is *not* serialized, exactly as in
/// [`self_emotional_marker`]: the marker is only ever parsed back against the
/// character that produced it, so an owner field would be a payload nothing
/// reads — and a field a future refactor might start trusting.
pub fn self_evolved_marker(action: &EvolvedAction) -> Option<String> {
    Some(format!(
        "{SELF_EVOLVED_MARKER_OPEN}{}{SELF_EVOLVED_MARKER_CLOSE}",
        serde_json::json!({
            "field": action.field.card_path(),
            "value": action.values.join(EVOLVED_VALUE_SEPARATOR),
        })
    ))
}

/// The separator a model-supplied value is split on.
///
/// `"; "` because that is what the character card renders a list with, so a
/// model shown a card can copy the shape it has already seen.
const EVOLVED_VALUE_SEPARATOR: &str = "; ";

/// Split a model-supplied interior value into its elements.
///
/// A blank element is dropped, and so is one that is *only* separators:
/// splitting `"; ;"` on `"; "` leaves a lone `;` behind, and a personality
/// consisting of a semicolon is a separator the model mistyped for a value — not
/// something anybody wrote. The same rule runs on the way in and on the way out
/// of the marker, because a round trip that changed the value would make a
/// character disagree with itself for no reason.
fn split_evolved_value(raw: &str) -> Vec<String> {
    raw.split(EVOLVED_VALUE_SEPARATOR)
        .map(str::trim)
        .filter(|element| !is_blank_element(element))
        .map(str::to_string)
        .collect()
}

/// Whether an element carries no content at all — blank, or nothing but the
/// separators themselves.
fn is_blank_element(element: &str) -> bool {
    element.is_empty() || element.chars().all(|c| c == ';' || c.is_whitespace())
}

/// Parse an internal evolved-interior marker back into an action, binding it to
/// `self_id`.
///
/// `expected` is the field the tool that produced the marker writes. It is
/// checked rather than trusted: the marker body names a field path, and a body
/// naming a *different* evolvable field is either a bug in this module or a
/// model that emitted a marker it was never offered. Refusing is cheaper than
/// letting a mismatched payload land on the wrong field.
///
/// `self_id` is the authority on who the owner is, and the body has no owner
/// field at all, so a marker cannot express another character's action.
///
/// Returns `None` when the text is not a marker, the body is not the expected
/// shape, or the field is not the one expected: an unparseable marker is never
/// applied.
pub fn parse_self_evolved_marker(
    text: &str,
    self_id: &CharacterId,
    expected: EvolvedField,
) -> Option<EvolvedAction> {
    let start = text.find(SELF_EVOLVED_MARKER_OPEN)? + SELF_EVOLVED_MARKER_OPEN.len();
    // rfind, for the same reason as the other markers: the value is free text
    // and may itself contain "]]".
    let end = start + text[start..].rfind(SELF_EVOLVED_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let field = EvolvedField::from_card_path(body.get("field")?.as_str()?)?;
    if field != expected {
        return None;
    }
    let values = split_evolved_value(body.get("value")?.as_str()?);
    if values.is_empty() {
        return None;
    }
    Some(EvolvedAction {
        owner: self_id.clone(),
        field,
        values,
    })
}

/// A validated self-owned emotional-state update the chat LLM raised about
/// *itself*.
///
/// The third owner-only write, and it obeys the same rule as
/// [`SelfStateAction`] and [`SelfRelationshipAction`]: the owner is the caller,
/// taken from the tool context and never from a parameter, so there is no
/// argument a model can pass to write somebody else's feeling. The owner
/// parameter is not even present.
///
/// It exists because `AdaptiveInterface::default_emotional_state` had a
/// baseline and nothing could ever record a current value against it, so the
/// divergence counter had to declare `emotional_state` undefined forever. The
/// value is free text in the owner's own words, for the same reason
/// [`DirectedRelationship::summary`] is: an enum here would smuggle in a fixed
/// emotional vocabulary that no card schema declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfEmotionalAction {
    /// Always the observer — the tool refuses any other owner.
    pub owner: CharacterId,
    /// The owner's own words for what it now feels.
    pub emotional_state: String,
}

/// Opening delimiter of the internal emotional-state marker.
pub const SELF_EMOTIONAL_MARKER_OPEN: &str = "[[DIO_SELF_EMOTIONAL:";
/// Closing delimiter of the internal emotional-state marker.
pub const SELF_EMOTIONAL_MARKER_CLOSE: &str = "]]";

/// Render a self-emotional action as the marker `chat.rs` intercepts.
///
/// The owner is *not* serialized, exactly as in
/// [`self_relationship_marker`]: the marker is only ever parsed back against
/// the character that produced it, so an owner field would be a payload nothing
/// reads — and a field a future refactor might start trusting.
pub fn self_emotional_marker(action: &SelfEmotionalAction) -> Option<String> {
    Some(format!(
        "{SELF_EMOTIONAL_MARKER_OPEN}{}{SELF_EMOTIONAL_MARKER_CLOSE}",
        serde_json::json!({ "emotional_state": action.emotional_state })
    ))
}

/// Parse an internal emotional-state marker back into an action, binding it to
/// `self_id`.
///
/// `self_id` is the authority on who the owner is, and a marker whose body named
/// a different owner cannot be expressed — the body has no owner field. A marker
/// parsed against another character is refused outright, so an emotional state
/// can never be applied on somebody else's behalf.
///
/// Returns `None` when the text is not a marker or the body is not the expected
/// shape: an unparseable marker is never applied.
pub fn parse_self_emotional_marker(
    text: &str,
    self_id: &CharacterId,
) -> Option<SelfEmotionalAction> {
    let start = text.find(SELF_EMOTIONAL_MARKER_OPEN)? + SELF_EMOTIONAL_MARKER_OPEN.len();
    // rfind, for the same reason as the other two markers: the value is
    // free text and may itself contain "]]".
    let end = start + text[start..].rfind(SELF_EMOTIONAL_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let emotional_state = body.get("emotional_state")?.as_str()?.trim().to_string();
    if emotional_state.is_empty() {
        return None;
    }
    Some(SelfEmotionalAction {
        owner: self_id.clone(),
        emotional_state,
    })
}

/// Render a self-relationship action as the marker `chat.rs` intercepts.
///
/// The owner is *not* serialized. The marker is only ever parsed back against
/// the character that produced it (see [`parse_self_relationship_marker`]), so
/// putting the owner in the payload would be a field nothing reads — and a
/// field a future refactor might start trusting.
pub fn self_relationship_marker(action: &SelfRelationshipAction) -> Option<String> {
    Some(format!(
        "{SELF_RELATIONSHIP_MARKER_OPEN}{}{SELF_RELATIONSHIP_MARKER_CLOSE}",
        serde_json::json!({
            "target_id": action.target.as_str(),
            "summary": action.summary,
        })
    ))
}

/// Parse an internal relationship marker back into an action, binding it to
/// `self_id`.
///
/// `self_id` is the authority on who the owner is. A marker whose body names a
/// different owner cannot be expressed — the body has no owner field — and a
/// marker parsed against a character other than the one that produced it is
/// refused outright, so a relationship can never be applied on another
/// character's behalf.
///
/// Returns `None` when the text is not a marker, or the body is not the
/// expected shape: an unparseable marker is never applied.
pub fn parse_self_relationship_marker(
    text: &str,
    self_id: &CharacterId,
) -> Option<SelfRelationshipAction> {
    let start = text.find(SELF_RELATIONSHIP_MARKER_OPEN)? + SELF_RELATIONSHIP_MARKER_OPEN.len();
    // rfind, for the same reason as the self-state marker: a summary may
    // itself contain "]]", and the delimiter is the last one.
    let end = start + text[start..].rfind(SELF_RELATIONSHIP_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let target = CharacterId::new(body.get("target_id")?.as_str()?);
    let summary = body.get("summary")?.as_str()?.trim().to_string();
    if summary.is_empty() || target == *self_id {
        return None;
    }
    Some(SelfRelationshipAction {
        owner: self_id.clone(),
        target,
        summary,
    })
}

/// The wire spelling of a health status, or `None` for a variant this build
/// does not know.
///
/// `HealthStatus` is `#[non_exhaustive]`: a future core variant must be
/// *refused* here, never silently mapped onto a legal value. Returning `None`
/// turns "we don't have a name for that" into a rejection at the gate.
pub fn format_health_status(health: HealthStatus) -> Option<&'static str> {
    Some(match health {
        HealthStatus::Normal => "normal",
        HealthStatus::Injured => "injured",
        HealthStatus::Unconscious => "unconscious",
        HealthStatus::Dead => "dead",
        HealthStatus::Sleeping => "sleeping",
        _ => return None,
    })
}

/// Render a self-state action as the internal marker the chat loop parses.
///
/// The marker is not a promise to the model: `chat.rs` intercepts it before
/// the text reaches the transcript, replacing it with a short acknowledgement.
///
/// `None` when the health variant has no wire spelling — the caller rejects
/// rather than emitting a marker it could not itself parse back.
pub fn self_state_marker(action: &SelfStateAction) -> Option<String> {
    let timing = match action.timing {
        SelfStateTiming::Now => "now",
        SelfStateTiming::AfterReply => "after_reply",
    };
    let status = format_health_status(action.health)?;
    Some(format!(
        "{SELF_STATE_MARKER_OPEN}{}{SELF_STATE_MARKER_CLOSE}",
        serde_json::json!({
            "status": status,
            "timing": timing,
            "reason": action.reason,
        })
    ))
}

/// Opening delimiter of the internal move marker.
pub const SELF_POSITION_MARKER_OPEN: &str = "[[DIO_SELF_POSITION:";
/// Closing delimiter of the internal move marker.
pub const SELF_POSITION_MARKER_CLOSE: &str = "]]";

/// Opening delimiter of the cross-character state proposal marker.
/// Unlike `set_own_*`, a proposal never writes state itself — it is staged
/// for the owner to allow, edit, reject, or hand to the state model.
pub const STATE_PROPOSAL_MARKER_OPEN: &str = "[[DIO_STATE_PROPOSAL:";
/// Closing delimiter of the cross-character state proposal marker.
pub const STATE_PROPOSAL_MARKER_CLOSE: &str = "]]";

/// Which objective field a proposal asks to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateProposalField {
    /// 健康：提议把目标改成另一档健康值。
    Health,
    /// 位置：提议把目标移到另一个地点。
    Position,
}

impl StateProposalField {
    /// 存进 pending 表的字段名：health / position。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Health => "health",
            Self::Position => "position",
        }
    }

    /// 严格解析字段名，未知值一律拒绝。
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "health" => Some(Self::Health),
            "position" => Some(Self::Position),
            _ => None,
        }
    }
}

/// One character's proposal to change another character's state.
///
/// The proposer is not part of the JSON body: the parser binds it to the
/// speaking character, so a forged marker cannot claim somebody else asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateProposalAction {
    /// 被提议改动的对象。
    pub target: CharacterId,
    /// 被提议改动的字段。
    pub field: StateProposalField,
    /// 改动前的客观值。
    pub before: String,
    /// 提议改成的客观值。
    pub after: String,
    /// 角色给出的理由。
    pub reason: String,
}

/// Render a proposal as the marker the engine intercepts.
pub fn state_proposal_marker(action: &StateProposalAction) -> Option<String> {
    if action.before.trim().is_empty() || action.after.trim().is_empty() {
        return None;
    }
    Some(format!(
        "{STATE_PROPOSAL_MARKER_OPEN}{}{STATE_PROPOSAL_MARKER_CLOSE}",
        serde_json::json!({
            "target_id": action.target.as_str(),
            "field": action.field.as_str(),
            "before": action.before,
            "after": action.after,
            "reason": action.reason,
        })
    ))
}

/// Parse a proposal marker back into an action. `self_id` is ignored as a
/// target: a character cannot propose a change to its own state this way.
pub fn parse_state_proposal_marker(
    text: &str,
    self_id: &CharacterId,
) -> Option<StateProposalAction> {
    let start = text.find(STATE_PROPOSAL_MARKER_OPEN)? + STATE_PROPOSAL_MARKER_OPEN.len();
    let end = start + text[start..].rfind(STATE_PROPOSAL_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let target = CharacterId::new(body.get("target_id")?.as_str()?);
    if target == *self_id {
        return None;
    }
    let field = StateProposalField::parse(body.get("field")?.as_str()?)?;
    let before = body.get("before")?.as_str()?.trim().to_string();
    let after = body.get("after")?.as_str()?.trim().to_string();
    if before.is_empty() || after.is_empty() {
        return None;
    }
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Some(StateProposalAction {
        target,
        field,
        before,
        after,
        reason,
    })
}

/// A character's request to stand somewhere.
///
/// The counterpart of [`SelfStateAction`]: the model says where it is going,
/// and the engine decides whether it can go there yet. The decision is not the
/// tool's, because the tool has no way to write a position and the engine
/// does — and because "can it go there" is a question about the map, which
/// changes under the tool's feet.
///
/// # Why the whole path travels, and not a scene id
///
/// The engine has to be able to *ask the user* about a place that does not
/// exist yet ("she wants to go to 冥界/渡口/岸边 — approve?"). A scene id
/// cannot be produced for a place that is not on the map, so the request
/// carries the names and the engine resolves them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfPositionAction {
    /// Always the observer — the tool refuses any other target.
    pub character: CharacterId,
    /// The realm the character names.
    pub realm: String,
    /// The zone the character names.
    pub zone: String,
    /// The scene the character names.
    pub scene: String,
    /// What within the scene, if anything.
    pub detail: Option<String>,
    /// The model's own account of why it moved.
    pub reason: String,
}

/// Render a move request as the marker the engine intercepts.
///
/// `None` when any name is blank: a move to a nameless place is not a move,
/// and a marker the engine cannot act on is worse than a refusal.
pub fn self_position_marker(action: &SelfPositionAction) -> Option<String> {
    if action.realm.trim().is_empty()
        || action.zone.trim().is_empty()
        || action.scene.trim().is_empty()
    {
        return None;
    }
    Some(format!(
        "{SELF_POSITION_MARKER_OPEN}{}{SELF_POSITION_MARKER_CLOSE}",
        serde_json::json!({
            "realm": action.realm,
            "zone": action.zone,
            "scene": action.scene,
            "detail": action.detail,
            "reason": action.reason,
        })
    ))
}

/// Parse an internal move marker back into a request.
///
/// Returns `None` when the text is not a marker or does not carry all three
/// names — an unparseable marker is never applied, the same rule
/// [`parse_self_state_marker`] follows.
pub fn parse_self_position_marker(text: &str, self_id: &CharacterId) -> Option<SelfPositionAction> {
    let start = text.find(SELF_POSITION_MARKER_OPEN)? + SELF_POSITION_MARKER_OPEN.len();
    // rfind, not find: a model's free-text `reason` may itself contain
    // "]]", and the first one is not the end of the marker.
    let end = start + text[start..].rfind(SELF_POSITION_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let realm = body.get("realm")?.as_str()?.trim().to_string();
    let zone = body.get("zone")?.as_str()?.trim().to_string();
    let scene = body.get("scene")?.as_str()?.trim().to_string();
    if realm.is_empty() || zone.is_empty() || scene.is_empty() {
        return None;
    }
    let detail = body
        .get("detail")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Some(SelfPositionAction {
        character: self_id.clone(),
        realm,
        zone,
        scene,
        detail,
        reason,
    })
}

/// Parse an internal self-state marker back into an action.
///
/// Returns `None` when the text is not a marker or does not carry a strictly
/// valid status/timing — an unparseable marker is never applied.
pub fn parse_self_state_marker(text: &str, self_id: &CharacterId) -> Option<SelfStateAction> {
    let start = text.find(SELF_STATE_MARKER_OPEN)? + SELF_STATE_MARKER_OPEN.len();
    // rfind, not find: a model's free-text `reason` may itself contain
    // "]]" (a code fence closing, a bracketed aside), and the first one is
    // not the end of the marker. The delimiter is the *last* one, and the
    // JSON body between them is validated anyway.
    let end = start + text[start..].rfind(SELF_STATE_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let health = parse_health_status(body.get("status")?.as_str()?)?;
    let timing = match body
        .get("timing")
        .and_then(|v| v.as_str())
        .unwrap_or("after_reply")
    {
        "now" => SelfStateTiming::Now,
        "after_reply" => SelfStateTiming::AfterReply,
        _ => return None,
    };
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Some(SelfStateAction {
        character: self_id.clone(),
        health,
        timing,
        reason,
    })
}

/// The eight tools, as the prompt renders them.
///
/// feat/llm-tools Phase 9: `listen_to` — cross-scene perception attempt.
/// The CoC-style listen check: same zone, different scene → roll for clarity.
/// Success = you hear the conversation; failure = muffled fragments (randomly
/// redacted); critical failure = nothing at all.
/// `current_user_turn` is how many user turns this session has had, and
/// `unlock_at` is the threshold — zero for either disables the gate.
///
/// Both are parameters rather than read here from settings and the
/// environment. An earlier version read the threshold from inside this
/// function, and the tests that pinned the gate therefore had to set a process
/// environment variable to say anything at all — which does not work under
/// `cargo test`'s default threading, where one test's `set_var` and another
/// test's `remove_var` interleave and the gate opens or shuts at random. The
/// symptom was a test that passed alone and failed in the suite.
///
/// The caller resolves configuration exactly once and passes the number down,
/// which is also the only way two callers can be sure they are looking at the
/// same threshold. The first user turn on which the
/// `set_own_role_anchors` tool appears. Before it, the model has no way to
/// write the role it has moved into, which is the intent: a story does not
/// tell a character who it is in the first few lines, and a value the model
/// invents early is one it then has to defend for the rest of the session.
/// Every other field is available from turn one — this is the only gated one,
/// and it is gated by configuration rather than by a constant.
pub fn chat_tool_specs(current_user_turn: u32, unlock_at: u32) -> Vec<ToolSpec> {
    vec![
        ToolSpec::no_params(
            "perceive_nearby",
            "观察周围：列出你能感知到的其他角色（同场景可见，同区域仅见身影，更远则感知不到）",
        ),
        ToolSpec::with_params(
            "observe_target",
            "观察某个角色：只返回你能看见或听见的（种族、伤势、位置、外在表现），不会返回对方的名字、角色卡或内心",
            vec![ParamSpec {
                name: "target_id",
                description: "角色 ID（如 char_00000101）".into(),
                required: true,
                kind: ParamKind::String,
            }],
        ),
        ToolSpec::no_params(
            "get_own_card",
            "读取你自己的角色卡（长期核心、性格、原则、关系基线；只有你自己能读。优先用 get_own_state 读当前状态，只在需要确认长期设定时才用此工具）",
        ),
        ToolSpec::with_params(
            "get_own_state",
            "读取你自己的当前状态（健康、位置、你的内在定位、你自己的关系与情绪）。这是你了解自己的首选方式",
            vec![ParamSpec {
                name: "target_id",
                description: "可选；若填写必须是你自己的角色 ID".into(),
                required: false,
                kind: ParamKind::String,
            }],
        ),
        ToolSpec::with_params(
            "recall_memories",
            "搜索你自己的记忆（角色经历过的往事）",
            vec![
                ParamSpec {
                    name: "query",
                    description: "关键词".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "limit",
                    description: "最多返回几条（1-5，默认 3）".into(),
                    required: false,
                    kind: ParamKind::Number,
                },
            ],
        ),
        // The design intent's second lorebook tool: after the opening window
        // stops injecting the world's rules, this is how a character reads its
        // own understanding of them back. It reads the **role-world** — the
        // state slot the background lane fills at the fifth round — not the
        // lorebook, and that split is the whole reason the two are separate
        // stores: the rules are the world's, the understanding is the
        // character's, and a tool that returned the first would be a second
        // injection path for something the opening window already said.
        ToolSpec::no_params(
            "recall_world_lorebook",
            "读回你自己对世界的理解（你在这个故事里形成的立场与结论；还没有形成时它会直说）",
        ),
        ToolSpec::with_params(
            "mark_for_memory",
            "标记当前对话中值得记住的内容（是否真正入记忆由记忆系统判断）",
            vec![
                ParamSpec {
                    name: "text",
                    description: "要记住的原文片段".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "为什么值得记".into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "listen_to",
            "试图听清另一个场景的对话（必须同区域不同场景；成功=听清，失败=片段，大失败=无声）",
            vec![ParamSpec {
                name: "target_scene",
                description: "目标场景名称（如 大厅、后院）".into(),
                required: true,
                kind: ParamKind::String,
            }],
        ),
        ToolSpec::with_params(
            "set_own_state",
            "改变你自己的健康状态（只能是你自己；现在=立刻生效并中断本句，之后=说完再结算）",
            vec![
                ParamSpec {
                    name: "status",
                    description: "目标状态：normal/injured/unconscious/dead/sleeping".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "你身上发生了什么".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "timing",
                    description: "now 或 after_reply（默认 after_reply）".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "propose_character_state",
            "提议改变另一个角色的健康或位置（只登记，等待主人审核；不能改自己）",
            vec![
                ParamSpec {
                    name: "target_id",
                    description: "要改的角色 ID（如 char_00000102）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "field",
                    description: "字段：health（健康）或 position（位置）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "before",
                    description: "改动前的值；健康写 normal/injured 等，位置写 界/域/场".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "after",
                    description: "提议改成的值，格式与 before 相同".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "为什么提议这次改动".into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_position",
            "移动你自己到另一个位置（只能是你自己）。三段都要写：界/域/场，\\
             例如 冥界/渡口/石阶。如果那个地方还不存在，需要主人同意之后地图上才会有它，\
             在那之前你并没有过去。",
            vec![
                ParamSpec {
                    name: "realm",
                    description: "第一段：界（例如 冥界）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "zone",
                    description: "第二段：域（例如 渡口）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "scene",
                    description: "第三段：场（例如 石阶）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "detail",
                    description: "可选：场里的具体位置（例如 井边）".into(),
                    required: false,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "你为什么走到那里".into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_emotional_state",
            "记录你自己此刻的情绪（只能写你自己的；用你自己的话写，它不告诉任何人）",
            vec![
                ParamSpec {
                    name: "emotional_state",
                    description: format!("你此刻的心情，写成「标准情绪标签：补充」的短值；标签从下列 28 种选择：{}。补充可留空。例如：anger：被误会后仍压着火 / joy：终于重逢。旧文本仍可原样兼容", STANDARD_EXPRESSION_LABELS.join("、")),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_personality",
            "记录你自己现在的性格（只能写你自己的；用你自己的话写，它不告诉任何人）",
            vec![
                ParamSpec {
                    name: "value",
                    description: "你现在的性格，多项用「; 」分开（例如：健谈; 护短）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_role_anchors",
            "记录你在这个故事里现在扮演的角色（只能写你自己的；用你自己的话写，它不告诉任何人）",
            vec![
                ParamSpec {
                    name: "value",
                    description: "你现在扮演的角色，多项用「; 」分开（例如：妖修; 寻人者; 债主）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_principles",
            "记录你自己现在遵循的原则（只能写你自己的；用你自己的话写，它不告诉任何人）",
            vec![
                ParamSpec {
                    name: "value",
                    description: "你现在坚持的原则，多项用「; 」分开（例如：先问再说; 不欠人情）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_long_term_goals",
            "记录你自己现在的长期目标（只能写你自己的；用你自己的话写，它不告诉任何人）",
            vec![
                ParamSpec {
                    name: "value",
                    description: "你现在的长期目标，多项用「; 」分开（例如：离开长安; 把画完成）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "target_id",
                    description: "可选；若填写必须是你自己的角色 ID".into(),
                    required: false,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "write_own_memory",
            "记下你自己刚经历的一件事（只有你能写，事后不可改；用角色 ID 指人，不要用名字）",
            vec![
                ParamSpec {
                    name: "actor_id",
                    description: "这件事里另一个角色的 ID（如 char_00000102）：用 ID 不用名字，\
                                  因为名字会重复也会改，只有 ID 认得出是哪一个人；玩家写 player"
                        .into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "action",
                    description: "他做了什么（有动作，不是性格、不是评价、不是心情）：\
                                  例如「替我挡下了一箭」"
                        .into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "outcome",
                    description: "能看见或听见的结果（例如「箭擦着肩膀钉进木柱」），不要只写情绪"
                        .into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "set_own_relationship",
            "记录你自己对某个角色或玩家的关系（只能写你自己的感觉；用你自己的话写，对方怎么想与你无关）",
            vec![
                ParamSpec {
                    name: "target_id",
                    description: "你所指的另一个角色 ID（不能是你自己）；玩家写 player".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "summary",
                    description: "你此刻对这个角色的感觉，用你自己的话（例如：并肩同行 / 尚有戒心）"
                        .into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        // The card tool lives in its own module; the spec is included here so
        // the prompt and the wire are rendered from one list.
        crate::card_gen_tool::spec(),
    ]
    .into_iter()
    // The gate. Below the unlock turn the tool is not in the list at all,
    // which is the whole point: an offered tool is an invitation, and this one
    // is withheld until the story has run long enough for a role to have
    // changed into. `role_anchor_unlock_turn == 0` disables the gate, which is
    // what a caller that has no turn count (tests, one-shot tool inspection)
    // wants.
    .filter(|spec| {
        spec.name != "set_own_role_anchors" || current_user_turn == 0 || current_user_turn >= unlock_at
    })
    .collect()
}

/// The tool surface as the standard protocol spells it.
///
/// One conversion, from the same [`ToolSpec`] list the prompt renderer reads,
/// so the `tools` field and the text fallback can never describe different
/// tools. Argument names, required-ness and defaults come straight across: a
/// schema that disagreed with the prompt example would reintroduce exactly the
/// mismatch this move exists to remove.
pub fn chat_tool_definitions() -> Vec<dio_llm::ToolDefinition> {
    chat_tool_specs(0, 0)
        .iter()
        .map(|spec| dio_llm::ToolDefinition {
            name: spec.name.to_owned(),
            description: spec.description.clone(),
            parameters: parameters_schema(&spec.params),
        })
        .collect()
}

/// Whether a tool survives the card-tool switch.
///
/// The one predicate behind [`chat_tool_specs_gated`] and
/// [`chat_tool_definitions_gated`], so the prompt text and the wire can never
/// disagree about whether the card tool exists.
fn card_tool_advertised(card_tool: bool, name: &str) -> bool {
    card_tool || name != crate::card_gen_tool::TOOL_NAME
}

/// [`chat_tool_specs`], with the card tool withheld when the switch is off.
pub fn chat_tool_specs_gated(
    current_user_turn: u32,
    unlock_at: u32,
    card_tool: bool,
) -> Vec<ToolSpec> {
    chat_tool_specs(current_user_turn, unlock_at)
        .into_iter()
        .filter(|spec| card_tool_advertised(card_tool, spec.name))
        .collect()
}

/// [`chat_tool_definitions`], with the card tool withheld when the switch is off.
pub fn chat_tool_definitions_gated(card_tool: bool) -> Vec<dio_llm::ToolDefinition> {
    chat_tool_definitions()
        .into_iter()
        .filter(|def| card_tool_advertised(card_tool, &def.name))
        .collect()
}

/// `set_own_companion`：追随者结束追随、寄宿者现身 / 隐去。
///
/// 不在 [`chat_tool_specs`] 的固定清单里：只有此刻真能用它的角色（追随着且主人
/// 允许离开，或寄宿着且主人允许自行现身）才看得见它 —— 见
/// [`crate::companion::self_tool_available`]。广告与线协议都从这一份派生。
pub fn companion_tool_spec() -> ToolSpec {
    ToolSpec::with_params(
        crate::companion::SELF_TOOL_NAME,
        "改你自己的随身状态：leave = 不再跟随；manifest = 现身（在场的人看得见、听得见你）；hide = 隐去（只有宿主看得见、听得见你）。只能改你自己。",
        vec![
            ParamSpec {
                name: "action",
                description: "leave / manifest / hide".into(),
                required: true,
                kind: ParamKind::String,
            },
            ParamSpec {
                name: "reason",
                description: "你为什么这么做".into(),
                required: false,
                kind: ParamKind::String,
            },
        ],
    )
}

/// [`companion_tool_spec`] 的线协议形状。
pub fn companion_tool_definition() -> dio_llm::ToolDefinition {
    let spec = companion_tool_spec();
    dio_llm::ToolDefinition {
        name: spec.name.to_owned(),
        description: spec.description.clone(),
        parameters: parameters_schema(&spec.params),
    }
}

/// JSON Schema for one tool's arguments.
///
/// `required` lists only the mandatory parameters, because a provider reads
/// that list as "these must be present" — putting optional ones there is how a
/// tool that works from a prompt starts failing on a real schema.
fn parameters_schema(params: &[ParamSpec]) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    for p in params {
        properties.insert(
            p.name.to_owned(),
            serde_json::json!({
                "type": match p.kind {
                    ParamKind::Number => "number",
                    ParamKind::Bool => "boolean",
                    // A list of strings is a string array on the wire; a model
                    // handed `"string"` for one asked to send three has to be
                    // persuaded into a comma-joined string by the prompt, which
                    // is the negotiation this protocol removes.
                    ParamKind::StringArray => "array",
                    ParamKind::String => "string",
                },
                "description": p.description,
                "items": if p.kind == ParamKind::StringArray {
                    Some(serde_json::json!({"type": "string"}))
                } else {
                    None
                },
            }),
        );
    }
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": params
            .iter()
            .filter(|p| p.required)
            .map(|p| p.name)
            .collect::<Vec<_>>(),
    })
}

/// Dispatch one tool call. Returns `(ok, result_text)`; errors are messages
/// the model can act on ("no such character: X"), never panics.
pub fn execute_chat_tool(ctx: &mut ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
    match call.name.as_str() {
        "perceive_nearby" => perceive_nearby(ctx),
        "observe_target" => match call.arg_str("target_id") {
            Some(id) => observe_target(ctx, id),
            None => (false, "缺少 target_id 参数".into()),
        },
        "get_own_card" => get_own_card(ctx, call.arg_str("target_id")),
        "get_own_state" => get_own_state(ctx, call.arg_str("target_id")),
        "get_character_public" | "get_character_state" => {
            reject_retired_character_query(&call.name)
        }
        "recall_memories" => match call.arg_str("query") {
            Some(q) => recall_memories(ctx, q, call.arg_usize("limit")),
            None => (false, "缺少 query 参数".into()),
        },
        "recall_world_lorebook" => recall_world_lorebook(ctx),
        "mark_for_memory" => match (call.arg_str("text"), call.arg_str("reason")) {
            (Some(text), Some(reason)) => mark_for_memory(ctx, text, reason),
            _ => (false, "缺少 text 或 reason 参数".into()),
        },
        "propose_state_change" => reject_legacy_state_proposal(),
        "listen_to" => match call.arg_str("target_scene") {
            Some(scene) => listen_to(ctx, scene),
            None => (false, "缺少 target_scene 参数".into()),
        },
        "set_own_state" => match (call.arg_str("status"), call.arg_str("reason")) {
            (Some(status), Some(reason)) => set_own_state(
                ctx,
                status,
                call.arg_str("target_id"),
                call.arg_str("timing"),
                reason,
            ),
            _ => (false, "缺少 status 或 reason 参数".into()),
        },
        "propose_character_state" => match (
            call.arg_str("target_id"),
            call.arg_str("field"),
            call.arg_str("before"),
            call.arg_str("after"),
            call.arg_str("reason"),
        ) {
            (Some(target), Some(field), Some(before), Some(after), Some(reason)) => {
                propose_character_state(ctx, target, field, before, after, reason)
            }
            _ => (
                false,
                "缺少 target_id、field、before、after 或 reason 参数".into(),
            ),
        },
        "set_own_position" => match (
            call.arg_str("realm"),
            call.arg_str("zone"),
            call.arg_str("scene"),
            call.arg_str("reason"),
        ) {
            (Some(realm), Some(zone), Some(scene), Some(reason)) => {
                set_own_position(ctx, realm, zone, scene, call.arg_str("detail"), reason)
            }
            _ => (false, "缺少 realm、zone、scene 或 reason 参数".into()),
        },
        "set_own_emotional_state" => match call.arg_str("emotional_state") {
            Some(state) => set_own_emotional_state(ctx, state, call.arg_str("target_id")),
            None => (false, "缺少 emotional_state 参数".into()),
        },
        "set_own_personality" => set_own_evolved(
            ctx,
            EvolvedField::Personality,
            call.arg_str("value"),
            call.arg_str("target_id"),
        ),
        // The same writer as the two fields beside it. The gate is on the
        // *tool being offered*, not on the write being rejected: a model that
        // cannot see the tool never asks, so there is nothing to refuse and no
        // refusal text that could leak the existence of a field it was not
        // meant to know about yet.
        "set_own_role_anchors" => set_own_evolved(
            ctx,
            EvolvedField::RoleAnchors,
            call.arg_str("value"),
            call.arg_str("target_id"),
        ),
        "set_own_principles" => set_own_evolved(
            ctx,
            EvolvedField::Principles,
            call.arg_str("value"),
            call.arg_str("target_id"),
        ),
        "set_own_long_term_goals" => set_own_evolved(
            ctx,
            EvolvedField::LongTermGoals,
            call.arg_str("value"),
            call.arg_str("target_id"),
        ),
        "set_own_relationship" => match (call.arg_str("target_id"), call.arg_str("summary")) {
            (Some(target), Some(summary)) => set_own_relationship(ctx, target, summary),
            _ => (false, "缺少 target_id 或 summary 参数".into()),
        },
        crate::self_write::WRITE_OWN_MEMORY => write_own_memory(ctx, call),
        // feat/worldview slice 4: the second of the two role-world triggers.
        // Synchronous by design — it only *submits*, so it costs a queue write
        // and not a model round trip, and the character's own reply is not held
        // up by the generation it schedules.
        crate::role_world_tool::TOOL_NAME => reconsider_the_world(ctx, call),
        // Stage 1d: the card tool submits to its own lane, exactly like the
        // role-world tool above — the model loop runs in `bg_jobs`, not here.
        crate::card_gen_tool::TOOL_NAME => crate::card_gen_tool::execute(ctx, call),
        //  追随 / 寄宿 / 现身的自我决定。直接写库（随身关系没有 kernel 副本），
        //  只能改 `ctx.self_id` 自己，受主人的两个开关约束。
        crate::companion::SELF_TOOL_NAME => match call.arg_str("action") {
            Some(action) => {
                crate::companion::self_decide(ctx.repo, ctx.session, ctx.self_id, action)
            }
            None => (false, "缺少 action 参数（leave / manifest / hide）".into()),
        },
        other => (false, format!("未知工具：{other}")),
    }
}

/// Who is in the observer's scene / zone, as the observer could tell.
///
/// Shares [`observe`] with `observe_target`, so the same character seen through
/// the room scan and through a direct question is described the same way. That
/// matters more than it looks: two tools that disagreed on what a stranger looks
/// like would be a way to smuggle a second, looser visibility rule back in.
/// 这个世界的随身关系，读不出来就当作空表。
///
/// 空表的方向：没有隐身寄宿者 —— 那会让一个隐身者暂时被看见，而不是让谁凭空
/// 消失。读失败是存储的问题，不是剧情，所以只打一行日志。
fn companion_book(ctx: &ChatToolContext<'_>) -> dio_core::session::CompanionBook {
    ctx.repo
        .all_companion_states(ctx.session)
        .unwrap_or_else(|e| {
            eprintln!("⚠ 读取随身关系失败：{e}");
            Default::default()
        })
}

/// 这个世界是不是一屋：地图完全为空（[`dio_core::session::scene_map`]）。
///
/// 一屋里扫四周、观察、可指代的距离都不按地点算 —— 场景页上一个地方都没有，
/// 站位列里那些地图之外的地点（或者空站位）不能把人隔开。读不出地图按「有
/// 地图」算：那是原来的规则，不是新放开的口子。
fn is_one_room(ctx: &ChatToolContext<'_>) -> bool {
    ctx.repo
        .scene_map_is_empty(ctx.session.as_str())
        .unwrap_or(false)
}

fn perceive_nearby(ctx: &ChatToolContext<'_>) -> (bool, String) {
    let one_room = is_one_room(ctx);
    let self_pos = ctx.kernel.position(ctx.self_id).ok();
    let book = companion_book(ctx);
    let mut lines = Vec::new();
    for (id, card, pos, health) in ctx.roster {
        if id == ctx.self_id {
            continue;
        }
        //  隐身寄宿者对宿主以外的人不存在：扫四周扫不到它，连「一个身影」
        //  都没有。
        if !book.can_perceive(ctx.self_id, id) {
            continue;
        }
        // No observer position → nobody is perceived, not everybody.
        // 一屋除外：没有地点可站，所有人本来就在一起。
        let nowhere = CharacterPosition::new("", "", "");
        let sp = match self_pos.as_ref() {
            Some(sp) => sp,
            None if one_room => &nowhere,
            None => break,
        };
        //  看得清脸的人，给出**世界名册里的写法**：id + 名字。
        //
        //  这是「认得出的人」与「认不出的人」的分界：同一场景里你看得见脸，
        //  叫得出名字；隔一道墙只看得见一个身影，叫不出。
        //
        //  给的是**名字**，不是**卡**：目标的性格、原则、关系、内心一概不给。
        //  名字是这个世界名册里的一行字（id + 显示名），不是目标的设定。
        //
        //  为什么只有「扫四周」给、`observe_target` 不给：前者问的是「屋里都
        //  有谁」，后者问的是「这个人现在什么样」。同一个动词问两遍，不该一个
        //  说得出名字、一个说不出 —— 那等于给了一个更松的可见性规则。
        let reference = Some(dio_core::placeholder::reference(
            id,
            Some(card.core.name.as_str()),
        ));
        if let Some(seen) = observe(
            one_room,
            sp,
            pos,
            *health,
            Some(card.core.species.as_str()),
            reference,
        ) {
            lines.push(match seen.reference {
                Some(reference) => format!("{reference} | {}", seen.line),
                None => seen.line,
            });
        }
        // Different zone or unknown position: not perceived at all.
    }
    if lines.is_empty() {
        (true, "周围没有你能感知到的人。".into())
    } else {
        (true, lines.join("\n"))
    }
}

/// One character's externally observable state, as the observer sees it.
///
/// Two things travel together: the **description** (what the body looks like
/// from here) and the **reference** (how this person is written when the
/// observer can recognise them).
///
/// The reference is present only for the clear range — the same scene, where
/// a face is visible and the person can be named. One scene away the observer
/// sees a silhouette: the body is still a fact, the identity is not, so the
/// line stays nameless and the reference is absent.
///
/// # Why the description is identical in both tools
///
/// `perceive_nearby` and `observe_target` share this function so the same
/// character seen through the room scan and through a direct question is
/// described in the same words. Two tools that disagreed about what a stranger
/// looks like would be a way to smuggle a second, looser visibility rule
/// back in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Observation {
    /// The external description — species, health, position, range.
    line: String,
    /// `{{id:名字}}` when the observer can recognise this person; `None`
    /// when they cannot (a silhouette in another room).
    reference: Option<String>,
}

/// One character's externally observable state, as the observer sees it, or
/// `None` when the observer cannot perceive them at all.
///
/// This is the *only* way one character learns anything about another, and it
/// reads exactly the three fields whose
/// [`StateReadPolicy`](dio_core::scope::StateReadPolicy) is `Observable`:
/// `species`, `health` and `position`. It has no path to the target's
/// `core_identity`, personality, principles, goals, relationships, emotional
/// state, or cold start — and the rest is the target's own business.
///
/// # The name is a separate question from the body
///
/// The old rule here was "a name is not a physical fact", and that rule still
/// holds: **nothing but the name** is read out of the target's card, and no
/// interior ever is.
///
/// What changed is that a name is not only what an *acquaintance* knows.
/// The observer can see a face in the same room. A person whose face you can
/// see is a person you can call by name — the name comes from the world's
/// roster (the id plus the display name), not from the target's card. So the
/// same-scene range carries a reference, and the one-scene-away range does
/// not: there you see a silhouette, and a silhouette has no name.
///
/// Species is the one field phase 2 added here, and it is D0 in the same sense
/// health is: you can see what someone is. A tool that reports an injury across
/// a wall but refuses to say the person is a smith is not being careful, it is
/// being useless.
///
/// Health is always reported, including across scenes. Position degrades with
/// distance: exact in the same scene, the zone one scene away, unknown beyond
/// that. The species survives every distance at which the character is
/// perceived at all, because it does not get less visible with range.
///
/// One scene away, the observer learns the **zone** and nothing finer. The
/// pre-phase-2 line ended with "一个身影（在{scene}，看不清）" — which named the
/// scene it had just said was not legible, so a character could walk to the
/// exact room it had never entered. A degradation step that still prints the
/// detail it is degrading is not a degradation step.
///
/// 一屋（`one_room`，地图完全为空）里所有人都「就在你面前」：没有地点就没有
/// 距离。位置一栏不写 —— 站位列在这时要么是空的，要么是地图之外的地点，写出来
/// 就是把一个场景页上不存在的地方当成事实交给模型。
fn observe(
    one_room: bool,
    observer: &CharacterPosition,
    target: &CharacterPosition,
    health: HealthStatus,
    species: Option<&str>,
    reference: Option<String>,
) -> Option<Observation> {
    // An empty species is "not known", not "no species": rendering `种族：` with
    // nothing after it would be a blank fact.
    let species = species.map(str::trim).filter(|s| !s.is_empty());
    let (line, reference) = if one_room {
        let species = species.map(|s| format!("种族：{s} | ")).unwrap_or_default();
        (
            format!("{species}状态：{health} | 就在你面前，看得清"),
            reference,
        )
    } else if observer.shares_scene(target) {
        let species = species.map(|s| format!("种族：{s} | ")).unwrap_or_default();
        (
            format!("{species}状态：{health} | 位置：{target} | 就在你面前，看得清"),
            // 看得清脸 ⇒ 认得出人 ⇒ 给 id + 名字。
            reference,
        )
    } else if observer.shares_zone(target) {
        let species = species.map(|s| format!("种族：{s} | ")).unwrap_or_default();
        (
            format!(
                "{species}状态：{health} | 位置：{}（同区域，不同场景，具体位置看不清） | 一个身影",
                target.zone
            ),
            //  看不见脸 ⇒ 认不出人 ⇒ **不给 id**。
            //
            //  规格说「认得出的人给占位符，认不出的人不给 id」。这一档就是
            //  「认不出」：一个身影没有名字，给了 id 就等于凭空给了身份，
            //  而且模型会拿它去调 `observe_target` —— 那一档同样不会给名字，
            //  于是模型拿到一个 id 却永远对不上脸。
            //
            //  代价是明确的：同区域不同场景的人，模型**连 id 都拿不到**，
            //  也就没法单独观察他。这是「不凭空造身份」与「可以逐个观察」
            //  之间的取舍，这里选前者 —— 因为规格把「不给 id」写成了硬规则，
            //  而把观察做窄只是少一个功能。
            None,
        )
    } else {
        return None;
    };
    Some(Observation { line, reference })
}

/// Observe one other character, by id.
///
/// Refuses the observer's own id: it does not observe itself. Self-knowledge goes
/// through `get_own_card` (the long-term model) and `get_own_state` (the current
/// moment), and routing both through the observation path would lose exactly the
/// distinction those two tools exist to keep.
fn observe_target(ctx: &ChatToolContext<'_>, target: &str) -> (bool, String) {
    if target.trim() == ctx.self_id.as_str() {
        return (
            false,
            format!(
                "你不观察自己（你是 {}）：你自己的角色卡用 get_own_state 读当前状态，用 get_own_card 读长期设定",
                ctx.self_id
            ),
        );
    }
    let Some((target_id, card, pos, health)) =
        ctx.roster.iter().find(|(id, ..)| id.as_str() == target)
    else {
        return (false, format!("没有这个角色：{target}"));
    };
    //  隐身寄宿者：和「不在感知范围内」同一句话 —— 不能用另一种措辞暗示
    //  「这里有一个你看不见的人」。
    if !companion_book(ctx).can_perceive(ctx.self_id, target_id) {
        return (false, format!("{target} 不在你的感知范围内"));
    }
    let one_room = is_one_room(ctx);
    let self_pos = match ctx.kernel.position(ctx.self_id).ok() {
        Some(p) => p,
        //  一屋里不需要知道自己站在哪：所有人都在一起。
        None if one_room => CharacterPosition::new("", "", ""),
        None => return (false, "你没有确定的位置，无法观察".into()),
    };
    // Only the species is read out of the target's card, and only because it
    // is observable. Nothing else on that card is reachable from here, which is
    // the structural half of the rule the prose above states.
    //  `observe_target` **不给名字**：它问的是「这个人现在什么样」，不是
    //  「这是谁」。一个角色被点名观察时，模型已经知道 id 了（它是自己传的
    //  参数），再回一个名字只会变成第二份真相。
    //
    //  代价要说清：模型如果**只**调 `observe_target`（没调
    //  `perceive_nearby`），它拿到的仍然是没有名字的描述，无法在台词里
    //  用占位符指代这个人。规格定的路径是「扫四周 → 拿到 id+名字 →
    //  再逐个观察」，这条路是通的。
    match observe(
        one_room,
        &self_pos,
        pos,
        *health,
        Some(card.core.species.as_str()),
        None,
    ) {
        Some(seen) => (true, seen.line),
        None => (false, format!("{target} 不在你的感知范围内")),
    }
}

/// Read the observer's own character card.
///
/// This is the character's own long-term model: core identity, personality,
/// principles, role anchors, and its cold-start material. It is *its* to read —
/// which is why the tool takes no target at all. The optional `target_id` exists
/// only so a model that fills in every field it sees is told plainly that it
/// cannot name somebody else here, rather than getting a confusing
/// unknown-parameter error.
///
/// The card is not injected into the dialogue automatically; it arrives here, or
/// not at all.
fn get_own_card(ctx: &ChatToolContext<'_>, target_id: Option<&str>) -> (bool, String) {
    if let Some(target) = target_id {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                format!(
                    "角色卡只有你自己能读（你是 {}）；想观察别人请用 observe_target，它不会返回对方的角色卡",
                    ctx.self_id
                ),
            );
        }
    }
    let Some((_, card, _, _)) = ctx.roster.iter().find(|(id, ..)| id == ctx.self_id) else {
        return (false, "找不到你自己的角色卡".into());
    };
    // Depth 2 without exception: this is the character's own interior, and it is
    // the one caller entitled to the whole of it.
    let mut sections = vec![core_summary(&card.core, 2)];
    if let Some(cold) = &card.cold_start {
        let text = render_cold_start_text(cold);
        if !text.is_empty() {
            sections.push(text);
        }
    }
    (true, sections.join("\n"))
}

/// Read the observer's own current state: identity, interior, body, and its own
/// feelings.
///
/// Debt-2 phase 2 is what makes this the route to the interior. The state
/// carries the seven card fields, and before this the only way a character could
/// read `core_identity` was `get_own_card` — which returns the card, and the card
/// is the long-term model. The state is what the character *is right now*, and a
/// character that cannot ask "what am I, at this moment?" is guessing.
///
/// The cold start is deliberately absent. It is initialization material with its
/// own lifecycle: it reaches the character through `get_own_card` and through the
/// Composer's gated projection, and putting it in the current state would hand
/// it out forever, long after the opening it was written for.
///
/// The optional `target_id` may only name the observer, for the same reason
/// `get_own_card` tolerates it.
fn get_own_state(ctx: &ChatToolContext<'_>, target_id: Option<&str>) -> (bool, String) {
    if let Some(target) = target_id {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                format!(
                    "你只能读取自己的状态（你是 {}）；别人的状态只能观察，请用 observe_target",
                    ctx.self_id
                ),
            );
        }
    }
    let state = match ctx.kernel.character_state(ctx.self_id) {
        Ok(s) => s,
        Err(_) => return (false, "找不到你自己的状态".into()),
    };
    // The interior is the character's **own** current value, not the card's:
    // it has evolved since the bind-time baseline, and reading the card here
    // would tell a character it had just become something it had not become.
    // Only the four fields nothing else can write are filled in from the card —
    // and that card is the roster's, which the bind path converged onto this
    // session's instance, so the identity a character reads is the one this
    // conversation is talking to rather than the global chain head.
    let card = ctx
        .roster
        .iter()
        .find(|(id, ..)| id == ctx.self_id)
        .map(|(_, card, ..)| card);
    let state = match card {
        Some(card) => {
            let mut with_identity = state;
            with_identity.apply_card_identity(card);
            with_identity
        }
        None => state,
    };

    let mut lines = vec![format!("状态：{}", state.health)];
    //  位置没有记录就直说没有记录。打印 `位置：//` 是谎报，整行不提是让一个
    //  **主动来问**的角色自己猜 —— 两边都不选。
    match state.position.as_ref().filter(|p| p.is_placed()) {
        Some(pos) => lines.push(format!("位置：{pos}")),
        None => lines.push("位置：还没有记录你在哪里。".to_string()),
    }
    if let Some(name) = state.name.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("你是 {name}"));
    }
    if let Some(species) = state.species.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("种族：{species}"));
    }
    if let Some(identity) = state
        .core_identity
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!("自我定位：{identity}"));
    }
    for (label, values) in [
        ("性格", &state.personality),
        ("原则", &state.principles),
        ("角色锚点", &state.role_anchors),
        ("长期目标", &state.long_term_goals),
    ] {
        let rendered: Vec<&str> = values
            .iter()
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !rendered.is_empty() {
            lines.push(format!("{label}：{}", rendered.join("；")));
        }
    }
    if let Some(emotion) = state
        .emotional_state
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!("你此刻的情绪：{emotion}"));
    }
    for rel in &state.relationships {
        lines.push(format!("你对 {}：{}", rel.target_id, rel.summary));
    }
    (true, lines.join("\n"))
}

/// Refuse a retired character-query tool, naming its replacement.
///
/// A model trained on the old tool list will keep emitting these names for a
/// while. "未知工具" would be a dead end; the useful answer says what to call
/// instead and, just as importantly, that the card is no longer on the table.
fn reject_retired_character_query(name: &str) -> (bool, String) {
    (
        false,
        format!(
            "{name} 已停用：角色的角色卡不再对其他角色开放。请用 observe_target 观察对方的外在表现；读自己的角色卡用 get_own_card，读自己的状态用 get_own_state"
        ),
    )
}

/// Lexical search over the observer's own memories.
fn recall_memories(ctx: &ChatToolContext<'_>, query: &str, limit: Option<usize>) -> (bool, String) {
    let limit = limit.unwrap_or(RECALL_LIMIT).clamp(1, RECALL_LIMIT_MAX);
    let scope =
        dio_core::memory::CharacterMemoryScope::new(ctx.session.clone(), ctx.self_id.clone());
    let heads = match ctx.repo.active_memory_heads_for(&scope) {
        Ok(h) => h,
        Err(e) => return (false, format!("记忆读取失败：{e}")),
    };
    if heads.is_empty() {
        return (true, "你还没有任何记忆。".into());
    }
    let grams = match prepare_query(query) {
        Ok(g) => g,
        Err(_) => return (false, "查询词无法解析".into()),
    };
    let mut scored: Vec<(f64, String)> = heads
        .into_iter()
        .filter_map(|head| {
            // Ok(None) = no overlap; Err = unmatchable query. Both mean "not
            // this memory" for our purposes. Score = containment ratio.
            let evidence = score_document(&grams, &head.content.body).ok()??;
            let score = evidence.inter as f64 / evidence.q_total.max(1) as f64;
            Some((score, head.content.body))
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    if scored.is_empty() {
        return (true, "没有相关记忆。".into());
    }
    let lines: Vec<String> = scored
        .into_iter()
        .take(limit)
        .map(|(_, body)| format!("- {body}"))
        .collect();
    (true, lines.join("\n"))
}

/// Read the observer's own current understanding of the world.
///
/// The design intent's second lorebook tool: after the opening window stops
/// injecting the world's rules (`lorebook_inject`), this is how a character
/// reads its own understanding of them back. It reads the **role-world** — the
/// state slot the background lane fills at `role_world_counter::FIRST_INTERVAL`
/// — and not the lorebook, which is the world's rules rather than the
/// character's reading of them.
///
/// # Why this is not redundant with the per-turn injection
///
/// `role_world_inject` renders the reading into every turn, so a character that
/// is paying attention already holds it. What the tool adds is the *active*
/// half: a character can ask for its own position on purpose — to quote it, to
/// reason from it explicitly, to check whether it still holds — rather than
/// only ever receiving it as context. The design intent asks for exactly that
/// channel ("角色可经 recall_world_lorebook 工具返回来读"), and the cost of
/// offering it is one line in the tool list.
///
/// # Why it takes no target
///
/// Self-owned like every other read of the character's own interior
/// (`get_own_card`, `get_own_state`, `recall_memories`): the owner is the
/// caller, and a parameter would be a way to aim at somebody else. The
/// role-world is keyed by `(session, character)`, so there is no second
/// character's reading to reach even by accident.
///
/// Absent is not blank. A character that has not formed a view is told so,
/// because "has no position" and "holds a position that says nothing" are
/// different states and only the first is one a caller can act on — the same
/// distinction `RoleWorld::is_empty` draws.
fn recall_world_lorebook(ctx: &ChatToolContext<'_>) -> (bool, String) {
    match ctx.repo.read_role_world(ctx.session, ctx.self_id) {
        Ok(Some(reading)) => {
            let text = reading.content.trim();
            if text.is_empty() {
                (true, NO_READING.into())
            } else {
                (true, format!("你对这个世界的理解：\n{text}"))
            }
        }
        Ok(None) => (true, NO_READING.into()),
        Err(e) => (false, format!("读取失败：{e}")),
    }
}

/// What a character is told when it has not formed a view of the world yet.
///
/// Bilingual-ready: the string reaches the model through the tool result.
const NO_READING: &str = "你还没有对这个世界形成自己的看法。";

/// Drop a hint for the write LLM. Never writes a memory directly.
fn mark_for_memory(ctx: &ChatToolContext<'_>, text: &str, reason: &str) -> (bool, String) {
    match ctx
        .repo
        .save_marked_memory(ctx.session, ctx.self_id, text, reason, ctx.current_seq)
    {
        Ok(()) => (true, "已标记（记忆系统会在下次回想时评估）".into()),
        Err(e) => (false, format!("标记失败：{e}")),
    }
}

/// Stage a proposal to change another character's objective state.
///
/// This tool never writes state — it only returns a marker the chat loop
/// intercepts and files as a pending change. The owner decides: allow (write
/// the `after` value directly), edit then allow, reject, or hand to the state
/// model for a fresh review. Keeping the write out of the tool is what makes
/// "a character cannot change another character" still true at this layer.
fn propose_character_state(
    ctx: &ChatToolContext<'_>,
    target_id: &str,
    field: &str,
    before: &str,
    after: &str,
    reason: &str,
) -> (bool, String) {
    let target = CharacterId::new(target_id.trim());
    if target == *ctx.self_id {
        return (
            false,
            "不能提议改变自己的状态；修改自己请用 set_own_state".into(),
        );
    }
    if !ctx.roster.iter().any(|(id, ..)| *id == target) {
        return (false, format!("这个角色不在当前场景：{target}"));
    }
    let Some(parsed_field) = StateProposalField::parse(field) else {
        return (
            false,
            format!("无效字段 '{field}'；只能是 health 或 position"),
        );
    };
    match parsed_field {
        StateProposalField::Health => {
            if parse_health_status(before).is_none() || parse_health_status(after).is_none() {
                return (false, format!("无效状态值；合法值：{LEGAL_STATUSES}"));
            }
        }
        StateProposalField::Position => {
            let valid = |v: &str| {
                let parts: Vec<&str> = v.trim().split('/').collect();
                (3..=4).contains(&parts.len()) && parts.iter().take(3).all(|p| !p.trim().is_empty())
            };
            if !valid(before) || !valid(after) {
                return (
                    false,
                    "位置须写成 界/域/场 或 界/域/场/处，前三段不能为空".into(),
                );
            }
        }
    }
    let action = StateProposalAction {
        target,
        field: parsed_field,
        before: before.trim().to_string(),
        after: after.trim().to_string(),
        reason: reason.trim().to_string(),
    };
    match state_proposal_marker(&action) {
        Some(marker) => (true, marker),
        None => (false, "当前构建无法表示该提议".into()),
    }
}

/// Reject the retired other-character proposal path without creating a job.
///
/// Keeping this explicit rejection makes stale model output harmless while
/// removing it from the advertised tool surface. Durable State LLM jobs from
/// older versions remain readable and executable in the queue; only this new
/// Chat-side creation path is closed.
fn reject_legacy_state_proposal() -> (bool, String) {
    (
        false,
        "propose_state_change 已停用：角色不能修改其他角色；改变自己的健康状态请用 set_own_state"
            .into(),
    )
}

/// Change the observer's own health, as an internal action marker.
///
/// Three gates, all before anything is returned:
/// 1. `status` must be one of the six legal values — strict, no mapping.
/// 2. `target_id`, if given, must equal the observer's own ID. Another
///    character is always rejected; the retired proposal tool is not a fallback.
/// 3. `timing`, if given, must be `now` or `after_reply`.
///
/// On success the result text *is* the marker; `chat.rs` intercepts it. The
/// model is told only that its own body changed — never a queue ticket, never
/// another character's state.
fn set_own_state(
    ctx: &ChatToolContext<'_>,
    status: &str,
    target_id: Option<&str>,
    timing: Option<&str>,
    reason: &str,
) -> (bool, String) {
    let Some(health) = parse_health_status(status) else {
        return (
            false,
            format!("无效状态 '{status}'，合法值：{LEGAL_STATUSES}"),
        );
    };
    if let Some(target) = target_id {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                format!(
                    "你只能改变自己的状态（你是 {}）；不能通过旧提议工具修改其他角色",
                    ctx.self_id
                ),
            );
        }
    }
    let timing = match timing.map(str::trim).filter(|t| !t.is_empty()) {
        None | Some("after_reply") => SelfStateTiming::AfterReply,
        Some("now") => SelfStateTiming::Now,
        Some(other) => {
            return (
                false,
                format!("无效 timing '{other}'，合法值：now/after_reply"),
            )
        }
    };
    let action = SelfStateAction {
        character: ctx.self_id.clone(),
        health,
        timing,
        reason: reason.to_string(),
    };
    match self_state_marker(&action) {
        Some(marker) => (true, marker),
        None => (
            false,
            format!("当前构建无法表示状态 '{status}'，合法值：{LEGAL_STATUSES}"),
        ),
    }
}

/// Record the model's request to move itself somewhere.
///
/// The tool does not move the character: it validates the request and hands
/// it to the engine as a marker. The engine resolves the names against the
/// map, and either moves the character (the place is on the map) or queues a
/// proposal (it is not), because those two need the kernel and the store —
/// neither of which the tool may write through.
///
/// # The realm is not checked against a map node
///
/// The one realm a world has is named after the world, and a character calls
/// it by its own name; the realm a request names is therefore taken as a
/// label, and the zone and scene are what the map is asked about. The engine
/// resolves it the same way, so the two never disagree about which realm a
/// request means.
fn set_own_position(
    ctx: &ChatToolContext<'_>,
    realm: &str,
    zone: &str,
    scene: &str,
    detail: Option<&str>,
    reason: &str,
) -> (bool, String) {
    //  拴在玩家身上的角色不能自己走开：寄宿者的位置就是宿主的位置；追随者要
    //  主人开了「可自行离开」才能走 —— 走了就不再追随。
    match ctx.repo.load_companion_state(ctx.session, ctx.self_id) {
        Ok(mut bond) => {
            if bond.reside.is_some() {
                return (
                    false,
                    "你寄宿在宿主身上，宿主在哪里你就在哪里，不能自己走开".to_string(),
                );
            }
            if bond.follow.is_some() {
                if bond.leave_by_self().is_err() {
                    return (false, "你正跟在别人身边，不能自行离开".to_string());
                }
                //  回复还没落库，来源由聊天循环在回复落库后补上（`attach_state_journal_orphans`）。
                let source = dio_store::StateSource::new(
                    dio_store::StateActor::SelfWrite,
                    Vec::<String>::new(),
                );
                if let Err(e) =
                    ctx.repo
                        .save_companion_state_by(ctx.session, ctx.self_id, &bond, &source)
                {
                    return (false, format!("没能记下你的离开：{e}"));
                }
            }
        }
        Err(e) => eprintln!("⚠ 读取随身关系失败：{e}"),
    }
    let action = SelfPositionAction {
        character: ctx.self_id.clone(),
        realm: realm.trim().to_string(),
        zone: zone.trim().to_string(),
        scene: scene.trim().to_string(),
        detail: detail
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        reason: reason.trim().to_string(),
    };
    match self_position_marker(&action) {
        Some(marker) => (true, marker),
        None => (
            false,
            "三段都要写：界、域、场（例如 冥界/渡口/石阶）；缺一段就不是一次移动".to_string(),
        ),
    }
}

/// How long an emotional state may be, in `char`s.
///
/// The field is a *state*, and a state is short. The observed failure was a
/// model handing this tool the whole paragraph it had just written as the
/// character's line:
///
/// ```text
/// card baseline: 防备 | current: 她来管闲事。我靠在檐下。箭还在坛里。空坛压了三年。
/// ```
///
/// Nothing downstream could recover from that. A paragraph is never going to
/// equal a two-character baseline, so `emotional_state` was divergent by
/// construction, the counter fired on schedule, the streak cleared, and the next
/// interval did it again — 40 evaluations of one character in one session, each
/// asking the same unanswered question.
///
/// 32 characters. A mood is a phrase — 隐忍, 悲恸, 如释重负, 如鲠在喉，说不出话, a
/// quiet settled certainty — and 32 leaves room for an English one-liner without
/// leaving room for a run of them.
///
/// Length alone is *not* what separates the two kinds of value, and a first
/// attempt at this fix that used only a length cap proved it: the observed
/// paragraph is 20 characters, so a 64-character cap accepted every one of the
/// forty bad writes this exists to stop. See
/// [`looks_like_a_sentence`] for the check that actually does the work; this cap
/// is the backstop for a single run-on clause with no punctuation in it.
pub const EMOTIONAL_STATE_MAX_CHARS: usize = 32;

/// Whether this value reads as sentences rather than as a phrase.
///
/// The check that actually refuses the observed failure, and the reason it is
/// a check on punctuation rather than on length: the paragraph the model handed
/// this tool was 20 characters long. A cap could not tell it from a mood. What it
/// *does* have is four sentence terminators in it, and no mood does — a mood is
/// a noun phrase or a short clause, and this is the character's line, which is
/// exactly what the field's own description tells the model not to write here.
///
/// Deliberately narrow: only the terminators that end a sentence, in both
/// scripts, plus the ASCII set an English reply would use. A comma or a dash
/// does not count, because 如鲠在喉，说不出话 is a mood and refusing it would be
/// the cap-too-tight failure this is written to avoid.
fn looks_like_a_sentence(value: &str) -> bool {
    value.contains(['。', '！', '？', '!', '?', '.'])
}

/// Record the observer's own emotional state, as an internal action marker.
///
/// Three gates, all before anything is returned:
/// 1. `emotional_state` must be non-empty after trimming. A blank emotion is not
///    a feeling — it would render in the owner's own state as a mood with no
///    content, and it would compare against a card baseline as a match against
///    nothing.
/// 2. It must fit in [`EMOTIONAL_STATE_MAX_CHARS`]. See that constant for the
///    observed failure this refuses. The refusal is bilingual-ready because the
///    model reads it and has to be able to act on it.
/// 3. `target_id`, if given, must equal the observer's own ID. There is
///    deliberately no owner parameter, so a model cannot name whose emotion it is
///    writing; the optional self-check exists only so a model that fills in
///    every field it sees is told plainly that it cannot aim here.
///
/// On success the result text *is* the marker; `chat.rs` intercepts it and
/// applies it to the kernel once the reply is on disk.
fn set_own_emotional_state(
    ctx: &ChatToolContext<'_>,
    emotional_state: &str,
    target_id: Option<&str>,
) -> (bool, String) {
    let emotional_state = emotional_state.trim();
    if emotional_state.is_empty() {
        return (
            false,
            "emotional_state 不能为空：用你自己的话写下你此刻的心情".into(),
        );
    }
    if looks_like_a_sentence(emotional_state) {
        return (
            false,
            "emotional_state 写的是一整段话，不是一个心情：这里只记你此刻的感觉（几个词），\
             不要把你说过的台词写进来。 That is a line of dialogue, not a mood — \
             write the feeling in a few words."
                .into(),
        );
    }
    if emotional_state.chars().count() > EMOTIONAL_STATE_MAX_CHARS {
        return (
            false,
            format!(
                "emotional_state 太长了（上限 {EMOTIONAL_STATE_MAX_CHARS} 字）：这里只写你此刻的心情，\
                 几个词或一句话，不是你说过的那些话。 This field is your present mood in a few words \
                 (up to {EMOTIONAL_STATE_MAX_CHARS} characters), not the line you just said."
            ),
        );
    }
    if let Some(target) = target_id {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                format!(
                    "你只能写自己的情绪（你是 {}）；别人的内心不是你能记录的",
                    ctx.self_id
                ),
            );
        }
    }
    let action = SelfEmotionalAction {
        owner: ctx.self_id.clone(),
        emotional_state: emotional_state.to_string(),
    };
    match self_emotional_marker(&action) {
        Some(marker) => (true, marker),
        None => (false, "当前构建无法表示这个情绪".into()),
    }
}

/// Record the observer's own current value for one evolvable interior field,
/// as an internal action marker.
///
/// This is the writer that makes the divergence counter for these three
/// fields mean anything. Until it existed the state's only value for them was a
/// per-round copy of the card, so comparing it against the card was an identity
/// rather than an observation — the counters read zero for a reason that had
/// nothing to do with the character.
///
/// Three gates, all before anything is returned:
/// 1. `value` must yield at least one non-empty element. An empty interior is a
///    value nobody wrote, and it would render in the owner's own state as a
///    personality with no content.
/// 2. `target_id`, if given, must equal the observer's own id. There is
///    deliberately no owner parameter, so a model cannot name whose interior it
///    is writing; the optional self-check exists only so a model that fills in
///    every field it sees is told plainly that it cannot aim here.
/// 3. The value must fit the same caps the card's own machine-write rule
///    applies, because it is rendered into the prompt on every turn from here on
///    — an unbounded personality is paid for by every future turn of the story.
///
/// On success the result text *is* the marker; `chat.rs` intercepts it and
/// applies it to the kernel and the store once the reply is on disk.
fn set_own_evolved(
    ctx: &ChatToolContext<'_>,
    field: EvolvedField,
    value: Option<&str>,
    target_id: Option<&str>,
) -> (bool, String) {
    let Some(value) = value else {
        return (false, "缺少 value 参数".into());
    };
    let values = split_evolved_value(value);
    if values.is_empty() {
        return (false, REFUSE_BLANK.to_string());
    }
    if let Some(target) = target_id {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                REFUSE_FOREIGN.replace("{self_id}", ctx.self_id.as_str()),
            );
        }
    }
    if values.len() > MACHINE_MAX_LIST_ELEMENTS
        || values.iter().map(|v| v.chars().count()).sum::<usize>() > MACHINE_MAX_VALUE_CHARS
    {
        return (
            false,
            REFUSE_TOO_LARGE
                .replace("{chars}", &MACHINE_MAX_VALUE_CHARS.to_string())
                .replace("{elements}", &MACHINE_MAX_LIST_ELEMENTS.to_string()),
        );
    }
    let action = EvolvedAction {
        owner: ctx.self_id.clone(),
        field,
        values,
    };
    match self_evolved_marker(&action) {
        Some(marker) => (true, marker),
        None => (false, "当前构建无法表示这个值".into()),
    }
}

/// 把模型写的「对方」解析成一个 id：名册里的角色、本回合的玩家，或 `player`
/// / `玩家` 这两个别名（模型手里没有玩家的 id，历史台词前缀只有名字）。
///
/// 返回 `None` 表示这个人不在场。自己不在这里判 —— 两个调用方各自有更准
/// 的拒绝理由。
fn resolve_other(ctx: &ChatToolContext<'_>, raw: &str) -> Option<CharacterId> {
    let t = raw.trim();
    if let Some(player) = ctx.player {
        let lower = t.to_ascii_lowercase();
        if lower == "player" || lower == "user" || t == "玩家" || t == player.as_str() {
            return Some(player.clone());
        }
    }
    ctx.roster
        .iter()
        .find(|(id, ..)| id.as_str() == t)
        .map(|(id, ..)| id.clone())
}

/// Record the observer's own relationship toward another character, as an
/// internal action marker.
///
/// Two gates, both before anything is returned:
/// 1. `target_id` must name a *different* character that is actually in this
///    session. Self has no referent; an unbound id has none either, and storing
///    it would defer the error to whoever reads it next.
/// 2. `summary` must be non-empty. A blank row is not a relationship — it would
///    render in the owner's own state as a feeling with no content.
///
/// There is deliberately no owner parameter. The owner is `ctx.self_id`, so a
/// model cannot name whose feeling it is writing; the tool's whole authority is
/// "you may write about yourself". Nothing here is a proposal about *another*
/// character: what the target feels is not the observer's to record, and
/// `observe_target` is how the observer learns about the target at all.
///
/// On success the result text *is* the marker; `chat.rs` intercepts it and
/// applies it to the kernel and the store once the reply is on disk.
fn set_own_relationship(
    ctx: &ChatToolContext<'_>,
    target_id: &str,
    summary: &str,
) -> (bool, String) {
    let target = target_id.trim();
    if target.is_empty() {
        return (false, "target_id 不能为空".into());
    }
    if target == ctx.self_id.as_str() {
        return (
            false,
            format!("你不能对自己建立关系（你是 {}）", ctx.self_id),
        );
    }
    let Some(target_id) = resolve_other(ctx, target) else {
        return (false, format!("这个角色不在当前场景：{target}"));
    };
    let summary = summary.trim();
    if summary.is_empty() {
        return (
            false,
            "summary 不能为空：用你自己的话写下你此刻的感受".into(),
        );
    }
    let action = SelfRelationshipAction {
        owner: ctx.self_id.clone(),
        target: target_id,
        summary: summary.to_string(),
    };
    match self_relationship_marker(&action) {
        Some(marker) => (true, marker),
        None => (false, "当前构建无法表示这条关系".into()),
    }
}

/// Opening delimiter of the self-written-memory marker.
///
/// The same shape as the other self-owned markers, for the same reason: the
/// write is an instruction to the engine and never transcript text. It is
/// **not** written at dispatch time — the marker is what `chat.rs` intercepts,
/// and the store write happens there, after the reply is on disk. A memory
/// recorded for a reply that is then discarded would be a memory of something
/// the user never saw.
pub const SELF_MEMORY_MARKER_OPEN: &str = "[[DIO_SELF_MEMORY:";
/// Closing delimiter of the self-written-memory marker.
pub const SELF_MEMORY_MARKER_CLOSE: &str = "]]";

/// A validated self-written memory the chat LLM raised about itself.
///
/// Carries the storage body rather than the fields it came from: the gate
/// (`crate::self_write::audit`) has already decided the three parts are a real
/// event, and re-deriving the sentence from them at the far end would give two
/// places to disagree about what a body looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfMemoryWrite {
    /// Always the observer — the tool refuses any other owner.
    pub owner: CharacterId,
    /// The storage body, ids included.
    pub body: String,
}

/// Render a self-written memory as the marker `chat.rs` intercepts.
pub fn self_memory_marker(write: &SelfMemoryWrite) -> String {
    format!(
        "{SELF_MEMORY_MARKER_OPEN}{}{SELF_MEMORY_MARKER_CLOSE}",
        serde_json::json!({ "body": write.body })
    )
}

/// Parse an internal self-memory marker back into a write, bound to `self_id`.
///
/// `self_id` is the authority on who the owner is and the body has no owner
/// field, so a marker cannot express another character's memory — the same rule
/// the other four markers obey.
///
/// Returns `None` when the text is not a marker or the body is blank: an
/// unparseable marker is never stored, because a memory is permanent and a
/// half-read one is worse than none.
pub fn parse_self_memory_marker(text: &str, self_id: &CharacterId) -> Option<SelfMemoryWrite> {
    let start = text.find(SELF_MEMORY_MARKER_OPEN)? + SELF_MEMORY_MARKER_OPEN.len();
    // rfind, as in every other marker: a body may itself contain "]]".
    let end = start + text[start..].rfind(SELF_MEMORY_MARKER_CLOSE)?;
    let body: serde_json::Value = serde_json::from_str(&text[start..end]).ok()?;
    let body = body.get("body")?.as_str()?.trim().to_owned();
    if body.is_empty() {
        return None;
    }
    Some(SelfMemoryWrite {
        owner: self_id.clone(),
        body,
    })
}

/// Record one of the observer's own memories, as an internal action marker.
///
/// The seventh self-owned tool and the first one that **writes a long-term
/// memory**. Every other write tool records a fact about the character's
/// present — health, mood, a feeling, a value — and all of them go through a
/// marker `chat.rs` applies after the reply is on disk. This one is the same
/// shape for a different reason: a memory is permanent, so it must not be
/// written for a reply that gets thrown away.
///
/// Three gates, in the order they can be decided:
///
/// 1. **Mechanical repair first.** A truncated object, a stray comma, a
///    single-quoted string is a container fault, and it is fixed here rather
///    than refused — see [`crate::self_write::salvage_call`] for why refusing
///    teaches the model the tool is unreliable.
/// 2. **Then content.** [`crate::self_write::audit`] decides whether the three
///    fields describe something that happened. A refusal here carries the
///    reason, so the model knows which part to fix rather than being told
///    "不合格" and repeating itself.
/// 3. **Then ownership.** The owner is `ctx.self_id` and never a parameter, so
///    a model cannot write into somebody else's memory.
fn write_own_memory(ctx: &ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
    let raw = crate::self_write::RawSelfWrite::from_args(&call.args);
    // A model that fills in every field it sees may also hand a `target_id`; it
    // is accepted only when it names the observer, exactly as the other self
    // writers accept it, so a model is told plainly that it cannot aim here.
    if let Some(target) = call.arg_str("target_id") {
        if target.trim() != ctx.self_id.as_str() {
            return (
                false,
                REFUSE_FOREIGN.replace("{self_id}", ctx.self_id.as_str()),
            );
        }
    }
    //  玩家写 player/玩家 时，先换成玩家真正的 id 再过闸：记忆正文里存的是
    //  id，别名进了记忆就再也认不出是谁。
    let mut raw = raw;
    if raw.actor_id.trim() != ctx.self_id.as_str() {
        if let Some(actor) = resolve_other(ctx, &raw.actor_id) {
            raw.actor_id = actor.as_str().to_owned();
        }
    }
    let known = |id: &str| resolve_other(ctx, id).is_some() || id.trim() == ctx.self_id.as_str();
    match crate::self_write::audit(&raw, ctx.self_id, &known) {
        crate::self_write::AuditOutcome::Accepted(write) => (
            true,
            self_memory_marker(&SelfMemoryWrite {
                owner: write.owner,
                body: write.body,
            }),
        ),
        crate::self_write::AuditOutcome::Repaired { write, note } => {
            // The repair is reported to the *model* alongside the success, so
            // a model that keeps truncating its object can see that the write
            // landed anyway and has no reason to think the tool is broken.
            let ack = self_memory_marker(&SelfMemoryWrite {
                owner: write.owner,
                body: write.body,
            });
            (true, format!("{ack} {}", note.note()))
        }
        crate::self_write::AuditOutcome::Refused { message, .. } => (false, message),
    }
}

/// Phase 9: cross-scene perception attempt (CoC-style listen check).
///
/// Preconditions:
/// - Observer must have a known position.
/// - Target scene must exist in the same zone as the observer.
/// - Observer's current scene != target scene (same scene → perceive_nearby).
///
/// Outcome (roll d100 against difficulty 70):
/// - 1..=35: Clear — you hear who is there and what they're discussing.
/// - 36..=70: Fragment — muffled, some words are randomly redacted.
/// - 71..=100: Nothing — silence.
fn listen_to(ctx: &ChatToolContext<'_>, target_scene: &str) -> (bool, String) {
    use rand::Rng;

    //  一屋（地图完全为空）：没有别处可听，所有人都在这里。
    if is_one_room(ctx) {
        return (
            false,
            "这里没有别的地方可听：所有人都在同一处，直接\"观察周围\"即可".into(),
        );
    }

    let self_pos = match ctx.kernel.position(ctx.self_id).ok() {
        Some(p) => p,
        None => return (false, "你没有确定的位置，无法尝试聆听".into()),
    };

    // Already in the same scene → should use perceive_nearby instead.
    if self_pos.scene.as_str() == target_scene {
        return (false, "你就在这个场景里，直接\"观察周围\"即可".into());
    }

    // Find characters in the target scene (same zone only).
    let book = companion_book(ctx);
    let target_others: Vec<_> = ctx
        .roster
        .iter()
        .filter_map(|(id, card, pos, health)| {
            if id == ctx.self_id || !book.can_perceive(ctx.self_id, id) {
                return None;
            }
            if pos.realm == self_pos.realm
                && pos.zone == self_pos.zone
                && pos.scene.as_str() == target_scene
            {
                Some((id.as_str(), card.core.name.clone(), *health))
            } else {
                None
            }
        })
        .collect();

    if target_others.is_empty() {
        // Distinguish "same zone, nobody there" from "different zone": check whether the target scene exists in another zone
        let scene_in_other_zone = ctx.roster.iter().any(|(_, _, pos, _)| {
            pos.scene.as_str() == target_scene
                && (pos.realm != self_pos.realm || pos.zone != self_pos.zone)
        });
        if scene_in_other_zone {
            return (false, "距离太远，你无法听清那边的情况".into());
        }
        return (true, format!("{}那边没有任何人。", target_scene));
    }

    // Roll against difficulty 70.
    let roll = rand::thread_rng().gen_range(1..=100);
    const DIFFICULTY: i32 = 70;

    if roll <= DIFFICULTY / 2 {
        // Critical failure: nothing.
        let who: Vec<_> = target_others
            .iter()
            .map(|(_, name, _)| name.clone())
            .collect();
        (
            true,
            format!(
                "你凑近{}的方向——万籁俱寂，什么也没有听到。那边有：{}。",
                target_scene,
                who.join("、")
            ),
        )
    } else if roll <= DIFFICULTY {
        // Fragment: muffled, random redaction.
        // Probability of a character being redacted = (DIFFICULTY - roll) / DIFFICULTY
        // roll=36 → ~49% redacted, roll=70 → 0% redacted (close to success)
        let redaction_prob = (DIFFICULTY - roll) as f64 / DIFFICULTY as f64;
        let atmosphere = if target_others.iter().any(|(_, _, h)| {
            matches!(
                h,
                HealthStatus::Injured | HealthStatus::Unconscious | HealthStatus::Dead
            )
        }) {
            "似乎有痛苦的气息"
        } else if target_others.len() > 1 {
            "隐约有交谈声"
        } else {
            "有人在那边"
        };
        let redacted = atmosphere
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() && rand::thread_rng().gen_bool(redaction_prob) {
                    '█'
                } else {
                    c
                }
            })
            .collect::<String>();
        (
            true,
            format!("你竖起耳朵——{}那边传来：{}", target_scene, redacted),
        )
    } else {
        // Success: clear.
        let who: Vec<_> = target_others
            .iter()
            .map(|(id, name, health)| format!("{}({})[{}]", name, id, health))
            .collect();
        (
            true,
            format!(
                "你听清了——{}那边有：{}。他们在交谈（具体内容感知中未捕获，但你知道他们在场）。",
                target_scene,
                who.join("、")
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::LifecycleMode;
    use dio_core::transcript::InMemoryTranscript;
    use serde_json::json;

    fn card(name: &str) -> CharacterCard {
        serde_json::from_value(serde_json::json!({
            "schema_version": "v0",
            "character_id": "char_00000101",
            "core": {
                "name": name,
                "species": "人类",
                "core_identity": "游方画师",
                "core_personality": ["沉静"],
                "core_principles": ["不伤人"],
                "role_anchors": ["画师"]
            }
        }))
        .unwrap()
    }

    type Setup = (
        SqliteCharacterMemoryRepository,
        SessionKernel,
        Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
    );

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        // The tempdir must outlive the repo's pool; leak it for the test.
        std::mem::forget(dir);
        //  地图上有这两个地方：这些测试判的是「有地图时」的距离。地图完全
        //  为空是一屋，另有测试（`an_empty_map_*`）。
        seed_tavern_map(&repo);

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new("char_00000101");
        let healer = CharacterId::new("char_00000102");
        let same_scene = CharacterPosition::new("长安", "酒馆", "大厅");
        let other_scene = CharacterPosition::new("长安", "酒馆", "后院");

        for (id, pos) in [
            (painter.clone(), same_scene.clone()),
            (healer.clone(), other_scene.clone()),
        ] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, pos)
                .unwrap();
        }

        let roster = vec![
            (
                painter.clone(),
                card("画师"),
                same_scene,
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card("药师"),
                other_scene,
                HealthStatus::Injured,
            ),
        ];
        (repo, kernel, roster)
    }

    fn seed_tavern_map(repo: &SqliteCharacterMemoryRepository) {
        use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};
        ensure_session(repo);
        repo.insert_map_state("s1", LAYER_REALM, "r", None, "长安", None, "test")
            .unwrap();
        repo.insert_map_state("s1", LAYER_ZONE, "z", Some("r"), "酒馆", None, "test")
            .unwrap();
        for (id, name) in [("s_hall", "大厅"), ("s_yard", "后院")] {
            repo.insert_map_state("s1", LAYER_SCENE, id, Some("z"), name, None, "test")
                .unwrap();
        }
    }

    fn ensure_session(repo: &SqliteCharacterMemoryRepository) {
        let mut repo = repo.clone();
        dio_core::transcript::TranscriptStore::ensure_session(
            &mut repo,
            &SessionId::new("s1"),
            "世界1",
        )
        .unwrap();
    }

    /// A shared default configuration for the fixture. `OnceLock` so the
    /// `&'static` borrow outlives the `ChatToolContext` built from it.
    fn test_settings() -> &'static Settings {
        static SETTINGS: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
        SETTINGS.get_or_init(Settings::default)
    }

    fn ctx<'a>(
        repo: &'a SqliteCharacterMemoryRepository,
        kernel: &'a SessionKernel,
        roster: &'a [(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
        session: &'a SessionId,
        self_id: &'a CharacterId,
    ) -> ChatToolContext<'a> {
        ChatToolContext {
            session,
            self_id,
            roster,
            kernel,
            repo,
            current_seq: 7,
            // A test fixture has no background queue, so a tool that submits
            // work refuses in-character rather than reporting a success that
            // queued nothing.
            queue: None,
            // No cards directory is exercised by these tests; the card tool
            // refuses earlier, on the queue being absent.
            cards_dir: "",
            settings: test_settings(),
            card_request_available: &true,
            player: None,
        }
    }

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            args: args.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn perceive_nearby_shows_same_scene_and_hides_far() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // The healer is in the same zone but a different scene: a figure only.
        let (ok, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
        assert!(ok);
        assert!(
            text.contains("身影"),
            "same-zone different-scene shows a figure: {text}"
        );
        assert!(!text.contains("药师"), "no identity across scenes: {text}");
    }
    /// 地图完全为空的世界（只有空白 / 占位节点）里的一套站位：画师被状态结算
    /// 挪到了地图之外的「长安/酒馆/大厅」，药师在「洛阳/客栈/客房」，
    /// 学徒根本没有位置。
    fn setup_with_an_empty_map() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        std::mem::forget(dir);
        //  只有一个没名字的占位节点：场景页上仍然一个地方都没有。
        ensure_session(&repo);
        repo.insert_map_state(
            "s1",
            dio_store::map_path::LAYER_REALM,
            "blank",
            None,
            " ",
            None,
            "test",
        )
        .unwrap();

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();
        let cast = [
            (
                "char_00000101",
                "画师",
                CharacterPosition::new("长安", "酒馆", "大厅"),
            ),
            (
                "char_00000102",
                "药师",
                CharacterPosition::new("洛阳", "客栈", "客房"),
            ),
            ("char_00000103", "学徒", CharacterPosition::new("", "", "")),
        ];
        let mut roster = Vec::new();
        for (id, name, pos) in cast {
            let id = CharacterId::new(id);
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, pos.clone())
                .unwrap();
            roster.push((id, card(name), pos, HealthStatus::Normal));
        }
        (repo, kernel, roster)
    }

    /// owner：「如果场景完全为空（无实际有意义的内容），就没有任何视角阻断了」。
    /// 修之前画师扫四周得到「周围没有你能感知到的人」（药师在别的 zone，学徒
    /// 没位置），学徒连自己都定不了位。
    #[test]
    fn an_empty_map_lets_everyone_perceive_everyone() {
        let (repo, kernel, roster) = setup_with_an_empty_map();
        let session = SessionId::new("s1");
        for (me, others) in [
            ("char_00000101", ["药师", "学徒"]),
            ("char_00000103", ["画师", "药师"]),
        ] {
            let me = CharacterId::new(me);
            let mut c = ctx(&repo, &kernel, &roster, &session, &me);
            let (ok, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
            assert!(ok);
            for other in others {
                assert!(text.contains(other), "{me} 应该看得见 {other}：{text}");
            }
            assert!(!text.contains("身影"), "一屋里没有隔墙的身影：{text}");
            assert!(!text.contains("洛阳"), "地图之外的地点不当事实给出：{text}");
        }

        let apprentice = CharacterId::new("char_00000103");
        let mut c = ctx(&repo, &kernel, &roster, &session, &apprentice);
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_00000102"})),
        );
        assert!(ok, "{text}");
        assert!(text.contains("就在你面前"), "{text}");

        let (ok, text) =
            execute_chat_tool(&mut c, &call("listen_to", json!({"target_scene": "客房"})));
        assert!(!ok);
        assert!(text.contains("观察周围"), "{text}");
    }

    /// 一屋不绕过隐身寄宿：看不见的人仍然看不见。
    #[test]
    fn an_empty_map_still_hides_a_hidden_resident() {
        let (repo, kernel, roster) = setup_with_an_empty_map();
        let session = SessionId::new("s1");
        let mut bond = dio_core::session::CompanionState::default();
        bond.set_residence(CharacterId::new("user_00000001"));
        repo.save_companion_state(&session, &CharacterId::new("char_00000102"), &bond)
            .unwrap();
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);
        let (ok, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
        assert!(ok);
        assert!(text.contains("学徒"), "{text}");
        assert!(!text.contains("药师"), "隐身寄宿者对旁人不存在：{text}");
    }

    /// 隐身寄宿者对第三人不存在：扫四周扫不到（连身影都没有），单独观察也
    /// 只得到和「不在感知范围内」一样的话。现身之后一切照常。随身关系的标签
    /// 在哪一个工具结果里都不出现。
    #[test]
    fn a_hidden_resident_is_not_perceived_by_a_third_character() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let healer = CharacterId::new("char_00000102");
        let mut bond = dio_core::session::CompanionState::default();
        bond.set_residence(CharacterId::new("user_00000001"));
        repo.save_companion_state(&session, &healer, &bond).unwrap();

        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);
        let (ok, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
        assert!(ok);
        assert!(!text.contains("身影") && !text.contains("药师"), "{text}");
        assert!(!text.contains("寄宿") && !text.contains("追随"), "{text}");
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_00000102"})),
        );
        assert!(!ok);
        assert!(text.contains("不在你的感知范围内"), "{text}");
        assert!(!text.contains("寄宿"), "{text}");

        // 现身之后，旁人照常看得见（同区域不同场景 → 一个身影）。
        bond.set_manifested(true).unwrap();
        repo.save_companion_state(&session, &healer, &bond).unwrap();
        let (_, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
        assert!(text.contains("身影"), "{text}");
        assert!(!text.contains("寄宿") && !text.contains("现身"), "{text}");
    }

    /// 追随者想自己走开：主人没允许就被拒；允许了就能走，走了就不再追随。
    /// 寄宿者永远不能自己走开。
    #[test]
    fn a_follower_leaves_only_when_the_owner_allows_it() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut bond = dio_core::session::CompanionState::default();
        bond.set_follow(CharacterId::new("user_00000001"));
        repo.save_companion_state(&session, &painter, &bond)
            .unwrap();
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);
        let walk = call(
            "set_own_position",
            json!({"realm": "长安", "zone": "酒馆", "scene": "后院", "reason": "去看看"}),
        );
        let (ok, text) = execute_chat_tool(&mut c, &walk);
        assert!(!ok, "{text}");
        let (ok, _) = execute_chat_tool(
            &mut c,
            &call("set_own_companion", json!({"action": "leave"})),
        );
        assert!(!ok);

        bond.may_leave = true;
        repo.save_companion_state(&session, &painter, &bond)
            .unwrap();
        let (ok, text) = execute_chat_tool(&mut c, &walk);
        assert!(ok, "{text}");
        assert!(repo
            .load_companion_state(&session, &painter)
            .unwrap()
            .follow
            .is_none());

        let mut resident = dio_core::session::CompanionState::default();
        resident.set_residence(CharacterId::new("user_00000001"));
        repo.save_companion_state(&session, &painter, &resident)
            .unwrap();
        let (ok, _) = execute_chat_tool(&mut c, &walk);
        assert!(!ok, "寄宿者不能自己走开");
    }

    #[test]
    fn observe_target_rejects_unknown_id() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_999"})),
        );
        assert!(!ok);
        assert!(text.contains("没有这个角色"));
    }

    /// The other character's card is not reachable through the observation path,
    /// at any depth. Depth used to come from the reply counter; there is no
    /// depth here to raise.
    #[test]
    fn observe_target_never_shows_the_targets_card() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_00000102"})),
        );
        assert!(ok, "{text}");
        assert!(!text.contains("Name:"), "no card summary: {text}");
        assert!(!text.contains("Personality"), "no interior: {text}");
        assert!(!text.contains("药师"), "no name across scenes: {text}");
    }

    /// Health stays D0 even one scene away, and the position degrades to the
    /// zone: a body fact is audible through a wall, an address is not.
    #[test]
    fn observe_target_health_always_visible() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // Different scene, but health is D0 — always visible.
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_00000102"})),
        );
        assert!(ok, "{text}");
        assert!(text.contains("受伤"), "health is D0: {text}");
        assert!(
            text.contains("同区域"),
            "position is coarse, across scenes: {text}"
        );
    }

    #[test]
    fn observe_target_refuses_the_observers_own_id() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("observe_target", json!({"target_id": "char_00000101"})),
        );
        assert!(!ok, "a character does not observe itself: {text}");
        assert!(text.contains("get_own_state"), "{text}");
    }

    #[test]
    fn the_retired_query_tools_are_refused_with_the_replacement_named() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        for legacy in ["get_character_public", "get_character_state"] {
            let (ok, text) =
                execute_chat_tool(&mut c, &call(legacy, json!({"target_id": "char_00000102"})));
            assert!(!ok, "{legacy} must be refused: {text}");
            assert!(text.contains("observe_target"), "{legacy}: {text}");
            assert!(
                !text.contains("药师") && !text.contains("Personality"),
                "a retired query leaks nothing: {text}"
            );
        }
    }

    #[test]
    fn get_own_card_returns_the_full_card_and_nobody_elses() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(&mut c, &call("get_own_card", json!({})));
        assert!(ok, "{text}");
        assert!(text.contains("Name: 画师"), "{text}");
        assert!(text.contains("Personality"), "own interior: {text}");
        assert!(text.contains("Principles"), "own principles: {text}");

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("get_own_card", json!({"target_id": "char_00000102"})),
        );
        assert!(!ok, "another character's card: {text}");
        assert!(!text.contains("药师"), "{text}");
    }

    #[test]
    fn get_own_state_reports_body_place_and_own_relationships() {
        let (repo, mut kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let healer = CharacterId::new("char_00000102");
        kernel
            .set_relationship(&painter, &healer, "欠他一条命")
            .unwrap();
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(&mut c, &call("get_own_state", json!({})));
        assert!(ok, "{text}");
        assert!(text.contains("状态：正常"), "{text}");
        assert!(text.contains("位置："), "{text}");
        assert!(
            text.contains("欠他一条命"),
            "the character's own relationship state is readable: {text}"
        );

        // …and the other direction is not, because it is not its state.
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("get_own_state", json!({"target_id": "char_00000102"})),
        );
        assert!(!ok, "{text}");
    }

    #[test]
    fn recall_memories_reports_empty_for_a_fresh_character() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) =
            execute_chat_tool(&mut c, &call("recall_memories", json!({"query": "刀"})));
        assert!(ok);
        assert!(text.contains("还没有任何记忆"));
    }

    #[test]
    fn mark_for_memory_lands_in_the_table() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "mark_for_memory",
                json!({"text": "刀是遗物", "reason": "亲口说的"}),
            ),
        );
        assert!(ok, "{text}");
        let pending = repo.pending_marks_for(&session, &painter, 8).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].body, "刀是遗物");
        assert_eq!(pending[0].turn_seq, 7, "anchored to the current turn");
    }

    #[test]
    fn legacy_propose_state_change_is_rejected_without_enqueueing() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "propose_state_change",
                json!({"target_id": "char_00000102", "proposed_status": "injured", "reason": "被刺"}),
            ),
        );
        assert!(
            !ok,
            "legacy other-character state writes must be rejected: {text}"
        );
        assert!(text.contains("set_own_state"), "{text}");
    }

    #[test]
    fn unknown_tool_is_reported_not_panicked() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(&mut c, &call("explode", json!({})));
        assert!(!ok);
        assert!(text.contains("未知工具"));
    }

    #[test]
    fn specs_expose_self_state_but_not_legacy_other_character_proposals() {
        let specs = chat_tool_specs(0, 0);
        // The surface went 9 → 10 with `set_own_emotional_state`, then
        // 10 → 13 with the three evolvable-interior writers. The rule this test
        // guards is unchanged and is the reason the count moved rather than a
        // rewrite: every advertised tool is either perception (externally
        // observable only) or self-owned. A tool that let a model name another
        // character's interior does not belong in this list, which is why the
        // retired names below stay out.
        //
        // The three interior writers are the tools that make the divergence
        // counters for personality, principles and long-term goals able to read
        // anything at all: without a writer outside the card, the state's value
        // for those fields was a copy of the baseline it was compared against.
        // 14 → 15 with the role-anchor writer, 15 → 16 with the move, 16 → 17
        // with `request_card_generation`, 17 → 18 with `recall_world_lorebook`
        // (the read-back channel for the stance a character wrote itself — a
        // writer with no reader is a memory nobody consults), 18 → 19 with
        // `propose_character_state` (a proposal about someone else, staged for
        // the owner — not a state write). Literal on purpose: see
        // `pre_speech_self_check.rs` for why a count derived from a production
        // constant could not catch the commit that added this tool.
        assert_eq!(specs.len(), 19);
        for name in [
            "perceive_nearby",
            "observe_target",
            "get_own_card",
            "get_own_state",
            "recall_memories",
            "mark_for_memory",
            "listen_to",
            "set_own_state",
            "set_own_relationship",
            "set_own_emotional_state",
            "write_own_memory",
            "set_own_personality",
            "set_own_principles",
            "set_own_long_term_goals",
            "set_own_position",
            "propose_character_state",
        ] {
            assert!(specs.iter().any(|s| s.name == name), "missing spec {name}");
        }
        for retired in [
            "propose_state_change",
            "get_character_public",
            "get_character_state",
        ] {
            assert!(
                !specs.iter().any(|s| s.name == retired),
                "{retired} must not be advertised"
            );
        }
    }

    #[test]
    fn set_own_state_returns_a_marker_the_loop_can_parse() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_state",
                json!({"status": "injured", "reason": "被刀划伤", "timing": "now"}),
            ),
        );
        assert!(ok, "{text}");
        assert!(text.starts_with(SELF_STATE_MARKER_OPEN), "{text}");

        let action = parse_self_state_marker(&text, &painter).expect("marker must round-trip");
        assert_eq!(action.character, painter);
        assert_eq!(action.health, HealthStatus::Injured);
        assert_eq!(action.timing, SelfStateTiming::Now);
        assert_eq!(action.reason, "被刀划伤");
    }

    #[test]
    fn a_cross_character_proposal_stages_a_marker_without_writing_state() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let other = CharacterId::new("char_00000102");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "propose_character_state",
                json!({
                    "target_id": other.as_str(), "field": "health",
                    "before": "normal", "after": "injured", "reason": "他挡了一箭"
                }),
            ),
        );
        assert!(ok, "{text}");
        assert!(text.starts_with(STATE_PROPOSAL_MARKER_OPEN), "{text}");

        let action =
            parse_state_proposal_marker(&text, &painter).expect("proposal marker must round-trip");
        assert_eq!(action.target, other);
        assert_eq!(action.field, StateProposalField::Health);
        assert_eq!(action.before, "normal");
        assert_eq!(action.after, "injured");
        assert_eq!(action.reason, "他挡了一箭");

        // The tool itself wrote nothing: the repo is a read-only reference,
        // and the marker is only staged for the chat loop to file.
        assert!(
            repo.list_pending_state_changes(session.as_str())
                .map(|rows| rows.is_empty())
                .unwrap_or(false),
            "the tool must not write pending directly"
        );
    }

    #[test]
    fn a_proposal_cannot_target_self_or_use_an_unknown_field() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let other = CharacterId::new("char_00000102");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, _) = execute_chat_tool(
            &mut c,
            &call(
                "propose_character_state",
                json!({
                    "target_id": painter.as_str(), "field": "health",
                    "before": "normal", "after": "injured", "reason": "自己"
                }),
            ),
        );
        assert!(!ok, "self-target must be refused");

        let (ok, _) = execute_chat_tool(
            &mut c,
            &call(
                "propose_character_state",
                json!({
                    "target_id": other.as_str(), "field": "memory",
                    "before": "a", "after": "b", "reason": "未知字段"
                }),
            ),
        );
        assert!(!ok, "unknown field must be refused");
    }

    #[test]
    fn set_own_state_defaults_to_after_reply() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_state",
                json!({"status": "sleeping", "reason": "撑不住了"}),
            ),
        );
        assert!(ok, "{text}");
        let action = parse_self_state_marker(&text, &painter).unwrap();
        assert_eq!(
            action.timing,
            SelfStateTiming::AfterReply,
            "no timing means after_reply: the character finishes its line"
        );
    }

    #[test]
    fn set_own_state_rejects_another_character() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // The healer exists in the roster, so this is not an unknown-id error:
        // it is the "you may only change yourself" gate.
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_state",
                json!({"status": "dead", "target_id": "char_00000102", "reason": "想害他"}),
            ),
        );
        assert!(!ok, "another character must be refused: {text}");
        assert!(text.contains("只能改变自己"), "{text}");
        assert!(
            !text.contains(SELF_STATE_MARKER_OPEN),
            "no marker on rejection: {text}"
        );
    }

    #[test]
    fn set_own_state_accepts_own_target_id() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_state",
                json!({"status": "unconscious", "target_id": "char_00000101", "reason": "晕了"}),
            ),
        );
        assert!(ok, "{text}");
        assert_eq!(
            parse_self_state_marker(&text, &painter).unwrap().health,
            HealthStatus::Unconscious
        );
    }

    #[test]
    fn set_own_state_rejects_bad_status_strictly() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        for bad in ["Healed", "昏倒", "very_hurt", ""] {
            let (ok, text) = execute_chat_tool(
                &mut c,
                &call("set_own_state", json!({"status": bad, "reason": "x"})),
            );
            assert!(!ok, "status '{bad}' must be rejected, got {text}");
            assert!(text.contains("合法值"), "{text}");
        }
    }

    #[test]
    fn set_own_state_rejects_unknown_timing() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_state",
                json!({"status": "dead", "reason": "x", "timing": "later"}),
            ),
        );
        assert!(!ok, "{text}");
        assert!(text.contains("无效 timing"), "{text}");
    }

    #[test]
    fn set_own_state_needs_status_and_reason() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) =
            execute_chat_tool(&mut c, &call("set_own_state", json!({"status": "dead"})));
        assert!(!ok);
        assert!(text.contains("缺少"), "{text}");
    }

    #[test]
    fn a_marker_with_an_illegal_body_is_not_parsed() {
        let painter = CharacterId::new("char_00000101");
        // Hand-forged markers: the parser is the last gate before the kernel.
        assert!(
            parse_self_state_marker("[[DIO_SELF_STATE:{\"status\":\"healed\"}]]", &painter)
                .is_none()
        );
        assert!(parse_self_state_marker(
            "[[DIO_SELF_STATE:{\"status\":\"dead\",\"timing\":\"eventually\"}]]",
            &painter
        )
        .is_none());
        assert!(parse_self_state_marker("普通回复，没有 marker", &painter).is_none());
        // Another character's id inside the body is ignored: the target is
        // always the observer the caller passed in.
        let forged = parse_self_state_marker(
            "[[DIO_SELF_STATE:{\"status\":\"dead\",\"target\":\"char_00000102\"}]]",
            &painter,
        )
        .unwrap();
        assert_eq!(forged.character, painter);
    }

    #[test]
    fn marker_round_trip_survives_awkward_reason_text() {
        let painter = CharacterId::new("char_00000101");
        let action = SelfStateAction {
            character: painter.clone(),
            health: HealthStatus::Dead,
            timing: SelfStateTiming::AfterReply,
            reason: "刀上有毒 \"quoted\" ]] not a marker".into(),
        };
        let text = self_state_marker(&action).expect("known status renders a marker");
        assert_eq!(parse_self_state_marker(&text, &painter).unwrap(), action);
    }

    #[test]
    fn listen_to_shows_silence_when_target_empty() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("listen_to", json!({"target_scene": "空房间"})),
        );
        assert!(ok);
        assert!(text.contains("没有任何人"));
    }

    #[test]
    fn listen_to_rejects_same_scene() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // Painter is in 大厅; listening to 大厅 should be rejected.
        let (ok, text) =
            execute_chat_tool(&mut c, &call("listen_to", json!({"target_scene": "大厅"})));
        assert!(!ok);
        assert!(text.contains("观察周围"));
    }

    #[test]
    fn listen_to_blocks_cross_zone() {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        std::mem::forget(dir);
        seed_tavern_map(&repo);

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new("char_00000101");
        let far_char = CharacterId::new("char_00000102");
        let home = CharacterPosition::new("长安", "酒馆", "大厅");
        let far_zone = CharacterPosition::new("洛阳", "客栈", "客房");

        for (id, pos) in [
            (painter.clone(), home.clone()),
            (far_char.clone(), far_zone.clone()),
        ] {
            kernel
                .bind_character(id, LifecycleMode::Manual, pos)
                .unwrap();
        }

        let roster = vec![
            (painter.clone(), card("画师"), home, HealthStatus::Normal),
            (far_char, card("药师"), far_zone, HealthStatus::Normal),
        ];

        let session = SessionId::new("s1");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // Target is in 洛阳, self is in 长安 → different zone → blocked
        let (ok, text) =
            execute_chat_tool(&mut c, &call("listen_to", json!({"target_scene": "客房"})));
        assert!(!ok, "cross-zone should be blocked: {text}");
        assert!(
            text.contains("距离太远"),
            "cross-zone should say too far: {text}"
        );
    }

    #[test]
    fn listen_to_yields_one_of_three_outcomes() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // Healer is in 后院; listener in 大厅. Same zone, different scene.
        // Run multiple times to cover all three branches.
        let mut saw_clear = false;
        let mut saw_fragment = false;
        let mut saw_nothing = false;

        for _ in 0..200 {
            let (ok, text) =
                execute_chat_tool(&mut c, &call("listen_to", json!({"target_scene": "后院"})));
            assert!(ok);
            if text.contains("听清了") {
                saw_clear = true;
            }
            if text.contains("竖起耳朵") {
                saw_fragment = true;
            }
            if text.contains("万籁俱寂") {
                saw_nothing = true;
            }
            if saw_clear && saw_fragment && saw_nothing {
                break;
            }
        }

        assert!(saw_clear, "never saw clear outcome in 200 rolls");
        assert!(saw_fragment, "never saw fragment outcome in 200 rolls");
        assert!(saw_nothing, "never saw nothing outcome in 200 rolls");
    }

    // Silence unused warnings for fixtures the kernel requires.
    #[allow(dead_code)]
    fn _transcript_type_check(t: &InMemoryTranscript) -> usize {
        use dio_core::transcript::TranscriptStore;
        t.recent_turns(&SessionId::new("s1"), 1)
            .map(|v| v.len())
            .unwrap_or(0)
    }

    /// 2026-12-26 实测：角色永远记不下玩家做过的事 —— 玩家不在名册里，
    /// 两个写入工具把玩家当成「不在场的人」拒掉。玩家写 player 也行，写
    /// 玩家真正的 id 也行；落到关系与记忆里的都是玩家的 id。
    #[test]
    fn the_player_can_be_a_relationship_target_and_a_memory_actor() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let player = CharacterId::new("user_00000009");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);
        c.player = Some(&player);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_relationship",
                json!({"target_id": "player", "summary": "愿意信他一次"}),
            ),
        );
        assert!(ok, "player alias accepted: {text}");
        assert!(
            text.contains("user_00000009"),
            "stored under the player's id: {text}"
        );

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_relationship",
                json!({"target_id": "user_00000009", "summary": "尚有戒心"}),
            ),
        );
        assert!(ok, "player id accepted: {text}");

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "write_own_memory",
                json!({"actor_id": "玩家", "action": "把一根羽毛递到我手里", "outcome": "羽毛还带着体温"}),
            ),
        );
        assert!(ok, "player alias accepted as actor: {text}");
        assert!(
            text.contains("user_00000009"),
            "the body names the player by id: {text}"
        );
        assert!(
            !text.contains("玩家"),
            "the alias never reaches the memory: {text}"
        );

        //  没有玩家（旁观、测试夹具）时别名照旧拒绝，不编一个 id。
        c.player = None;
        let (ok, _) = execute_chat_tool(
            &mut c,
            &call(
                "set_own_relationship",
                json!({"target_id": "player", "summary": "x"}),
            ),
        );
        assert!(!ok, "no player this turn → the alias is refused");
    }
}
