//! Composer ordering pipeline — B3a (A2 Step 3 + Step 4 only).
//!
//! B3a turns a [`RuntimeInput`] into an **effective three-axis annotation** and a
//! deterministic **U-shaped ordered [`RenderNode`] list**. It implements exactly
//! two steps of the Input Composer Contract (A2):
//! - Step 3 — resolve the *effective* three-axis annotation from the **static
//!   default table** (the single source of truth here);
//! - Step 4 — scatter nodes into the stable U-shape order.
//!
//! B3a does NOT render, does NOT compress, does NOT budget/truncate, does NOT
//! emit any provider input, and does NOT run Director / Memory / Perception /
//! CharacterCard projection. Those are later tasks (B3b+).
//!
//! ## Effective annotation is authoritative, not the input
//!
//! Priority / Compressibility are taken from [`static_annotation`], never
//! blindly copied from the incoming [`Annotated`] wrappers. If a carried
//! annotation disagrees with the static table, this module **fails fast** with
//! [`ComposeError::AnnotationConflict`] rather than silently trusting external
//! data. This keeps future external inputs from polluting the axes.
//!
//! ## Ordering key
//!
//! Ordering uses [`SortKey`] `(slot, sub_index)`, mapped from the A2 §7 U-shape
//! table — NOT the [`Priority`] enum (whose six bands are too coarse). `slot` is
//! the stable table row; `sub_index` disambiguates repeated nodes (e.g. memory
//! candidate `i`) so that having more than ten candidates can never collide with
//! the next slot.

use std::fmt;

use crate::axes::{Annotated, Compressibility, Priority};
use crate::runtime_input::RuntimeInput;
use crate::scope::{CharacterState, ColdStartMaterial, ConversationTurn, TurnSpeaker};
use crate::session::position::{filter_witness_view, CharacterPosition, HealthStatus};

/// Stable, collision-free ordering key mapped from the A2 §7 U-shape table.
///
/// `slot` is the table row (attention position in the final U-shape); `sub_index`
/// is the stable order *within* a slot for repeated nodes (memory candidate `i`).
/// Single-valued nodes use `sub_index = 0`. Ordering is `(slot, sub_index)`
/// ascending; this deliberately avoids a flat `slot + i` index, which could
/// collide with the next slot once there are more than ten sub-nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SortKey {
    pub slot: u16,
    /// Stable order *within* a slot for repeated nodes (memory candidate `i`).
    ///
    /// A `usize` because the position originates from `Vec::iter().enumerate()`
    /// (naturally `usize`) and `SortKey` is an internal, non-persisted, non-wire
    /// ordering key (no `Serialize`/`Deserialize`). Using `usize` and passing the
    /// enumeration index directly removes the historical `i as u16` wraparound
    /// (B6c1 §8): the old lossy cast could repeat a `sub_index` within one slot
    /// past 65_535 candidates and collide sort keys. Different slots never
    /// collide because `slot` is compared first and holds distinct table rows.
    pub sub_index: usize,
}

/// A single renderable node with its stable order key and *effective* axes.
///
/// `text` is a verbatim copy of the node's own content (a `String` node's value,
/// `character_core.summary`, a memory candidate's `text`, `current_user_input`'s
/// `text`, ...). B3a performs NO formatting, labelling, or assembly on it — that
/// is rendering (B3b). `priority` / `compressibility` are the *effective* values
/// from the static table, not whatever the input happened to carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderNode {
    pub sort_key: SortKey,
    pub path: String,
    pub text: String,
    pub priority: Priority,
    pub compressibility: Compressibility,
    /// Speaker attribution, present only on conversation turns.
    ///
    /// `None` for every other node — a system contract or a world fact has no
    /// speaker, and inventing one would be exactly the kind of fabrication B3a
    /// refuses elsewhere (JI-8). B3a still performs no formatting: it carries
    /// the attribution alongside the verbatim text rather than splicing a name
    /// into it.
    pub speaker: Option<TurnSpeaker>,
}

/// Errors from the ordering pipeline.
///
/// `#[non_exhaustive]` so later Composer steps can add failure modes (structural
/// errors, missing projections) without breaking downstream `match` arms. B3a's
/// only failure mode is a carried annotation disagreeing with the static table.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ComposeError {
    AnnotationConflict {
        path: String,
        expected: (Priority, Compressibility),
        found: (Priority, Compressibility),
    },
}

impl fmt::Display for ComposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ComposeError::AnnotationConflict {
                path,
                expected,
                found,
            } => write!(
                f,
                "annotation conflict at '{path}': static table expects {expected:?} \
                 but node carries {found:?}"
            ),
        }
    }
}

impl std::error::Error for ComposeError {}

/// The static default three-axis table (A2 §7). This is the single source of
/// truth for effective Priority / Compressibility, keyed by the node's `slot`.
///
/// Only implemented rows are present; reserved rows (perception, scene, runtime,
/// director) are skipped at traversal time and never looked up here.
fn static_annotation(slot: u16) -> (Priority, Compressibility) {
    match slot {
        10 => (Priority::HeadP0, Compressibility::Forbidden), // system.handshake_protocol
        20 => (Priority::HeadP0, Compressibility::Low),       // system.rp_system_contract
        30 => (Priority::HeadP1, Compressibility::Low),       // system.response_policy
        40 => (Priority::HeadP1, Compressibility::Forbidden), // system.output_format_contract
        50 => (Priority::HeadP1, Compressibility::Compressible), // world.world_canon
        55 => (Priority::HeadP1, Compressibility::Compressible), // world.world_rules
        60 => (Priority::HeadP2, Compressibility::Low),       // character.character_core
        65 => (Priority::HeadP2, Compressibility::Low),       // character.cold_start (DP3)
        // feat/worldview slice 5: the character's own reading of the world.
        // Head P2 like the other character facts. It used to sit right after
        // character_state (then 70, now 115 behind the history); it still
        // follows the world (50/55), so the world is settled before the
        // character's interpretation of it. `Compressible`, not `Low`: this is
        // the one character node that grows with the story, and it is the right
        // thing to summarise first when a prompt is tight — a position in one
        // line beats a whole room description. Slot 75 is before memory on
        // purpose: it is a standing fact, not a remembered one.
        75 => (Priority::HeadP2, Compressibility::Compressible), // character.role_world
        //  Memory candidates 挪到对话历史**之后**（#缓存 2026-12-09）：前缀缓存
        //  是逐 token 前缀匹配，检索结果每轮都不同——只要它排在历史前面，
        //  每轮一次检索就把 history 的全部命中打掉。slot 118 让
        //  system(10-40)/world(50-55)/character(60-75)/history(108-110) 成为
        //  稳定前缀：窗口不满时跨轮全命中，同轮多说话者间（后一人的请求 =
        //  前一人的 + 追加行）也命中。仍保持 Middle/Summarizable：检索片段
        //  是「之前发生的事」，与 120 的滚动摘要同区——近史在 108-110，语义
        //  回忆在 118，远史摘要在 120，最后才是 150 的当前输入。
        118 => (Priority::Middle, Compressibility::Summarizable), // memory_candidates[i]
        //  角色状态从 70 挪到 115（#缓存 2026-12-17）：健康、位置、情绪、关系
        //  每次结算都可能变，排在历史前面时，状态一改，后面整段历史的前缀缓存
        //  全部失效。115 让它落在对话历史（108-110）之后、检索记忆（118）之前：
        //  「身体事实先于回忆」这条原顺序不变，只是不再挡在历史前面。
        //  Middle：位置已在历史之后；Low：仍是要照着行动的事实，不压缩。
        115 => (Priority::Middle, Compressibility::Low), // character.character_state
        //  #45 B: the conversation window is two blocks, not one flat list.
        //  108 = the "these are your own lines" header, 109 = those lines.
        //  110 carries the "these are other people's lines" header and the
        //  lines themselves (it was `recent_context`'s slot when the window
        //  was a single list, and keeping it means the ordering of a prompt
        //  built before this change is unchanged relative to everything else).
        108 => (Priority::Low, Compressibility::Compressible), // conversation.own_turns.header
        109 => (Priority::Low, Compressibility::Compressible), // conversation.own_turns[i]
        110 => (Priority::Low, Compressibility::Compressible), // conversation.other_turns
        120 => (Priority::Middle, Compressibility::Compressible), // conversation.conversation_cue
        150 => (Priority::Tail, Compressibility::Forbidden),   // user.current_user_input
        170 => (Priority::Tail, Compressibility::Low),         // generation_policy
        //  工具清单（180）。排在 generation_policy 之后，字节顺序与它进表之前
        //  一致 —— `user.current_user_input` 仍是它前面那句用户话。
        //  Tail：它是模型决定「这一轮要不要调用工具」时读到的最后一段说明。
        //  `Forbidden`，不是 `Low`：工具名、参数名与调用格式是要逐字用出去的，
        //  一段被压缩或被摘要掉的清单等于模型不会正确调用工具 —— 它会把参数
        //  编出来，或者干脆不再调用，而这两种都比不调用更糟。跟 40 号
        //  `output_format_contract` 同一个道理：契约不能改写，只能整段给。
        //  它也不进 `axis_report`（B1 冻结接口），这里就是它唯一的位置声明。
        180 => (Priority::Tail, Compressibility::Forbidden), // tools.available
        //  开口前自查（185）：表上最后一行，压在清单之后。它讲的不是「有哪些
        //  工具」，而是「你即将说出口的那句话」，所以它挨着生成位，让模型带着
        //  它开口。这一段以前由 app 层手工 append，位置没有任何地方声明 ——
        //  清单进表后被默默挤到了清单后面，而手工拼接的顺序说不动就不动。
        //  `Forbidden`：它就是一句话，压缩它等于删掉它。
        185 => (Priority::Tail, Compressibility::Forbidden), // character.pre_speech_self_check
        other => unreachable!("no static annotation for slot {other}"),
    }
}

/// Validate a carried annotation against the static table and, on agreement,
/// push a `RenderNode` with the *effective* (static) axes.
fn push_annotated<T>(
    nodes: &mut Vec<RenderNode>,
    slot: u16,
    sub_index: usize,
    path: &str,
    text: String,
    annotated: &Annotated<T>,
) -> Result<(), ComposeError> {
    let (priority, compressibility) = static_annotation(slot);
    if annotated.priority != priority || annotated.compressibility != compressibility {
        return Err(ComposeError::AnnotationConflict {
            path: path.to_string(),
            expected: (priority, compressibility),
            found: (annotated.priority, annotated.compressibility),
        });
    }
    nodes.push(RenderNode {
        sort_key: SortKey { slot, sub_index },
        path: path.to_string(),
        text,
        priority,
        compressibility,
        speaker: None,
    });
    Ok(())
}

/// Push one conversation turn, validating the carried annotation exactly as
/// [`push_annotated`] does.
///
/// The axes come from the enclosing `Annotated<Vec<ConversationTurn>>` — one
/// annotation covers the whole history, matching the single static row 110.
/// Per-turn axes are deliberately not accepted: the static table is the source
/// of truth, so a per-turn value could only ever agree with it or be rejected.
fn push_turn<T>(
    nodes: &mut Vec<RenderNode>,
    slot: u16,
    sub_index: usize,
    path: &str,
    turn: &ConversationTurn,
    annotated: &Annotated<T>,
) -> Result<(), ComposeError> {
    let (priority, compressibility) = static_annotation(slot);
    if annotated.priority != priority || annotated.compressibility != compressibility {
        return Err(ComposeError::AnnotationConflict {
            path: path.to_string(),
            expected: (priority, compressibility),
            found: (annotated.priority, annotated.compressibility),
        });
    }
    nodes.push(RenderNode {
        sort_key: SortKey { slot, sub_index },
        path: path.to_string(),
        text: turn.text.clone(),
        priority,
        compressibility,
        speaker: Some(turn.speaker.clone()),
    });
    Ok(())
}

/// The single legend that opens the conversation column.
///
/// It is the whole vocabulary of the column: bold = the user, italics = the
/// observer itself, plain = everyone else, `---` = a boundary. Nothing else is
/// marked, so a reader who has this line needs no second key.
const CONVERSATION_LEGEND: &str = "【对话记录】按时间顺序排列，每条依次是用户或某个角色说的。以 --- 开头的行表示这里换了场景或在场的人变了。";

/// Whether two adjacent turns came from different clusters.
///
/// `cluster_id` is the fact; the fallback exists for callers (old data, hand
/// built fixtures) that only know the reason a segment opened. Within one
/// cluster both `scene` and `scene_opened_by` are constant, so the fallback
/// cannot fire in the middle of a run.
fn conversation_boundary(prev: &ConversationTurn, cur: &ConversationTurn) -> bool {
    if !prev.cluster_id.is_empty() && !cur.cluster_id.is_empty() {
        return prev.cluster_id != cur.cluster_id;
    }
    prev.scene_opened_by != cur.scene_opened_by || prev.scene != cur.scene
}

/// The one-line boundary marker for a cluster change, when the reason is known.
///
/// `start` and the empty string produce nothing: the opening segment has no
/// previous run to be separated from, and 「不知道」 must not be guessed into a
/// sentence.
fn conversation_transition(prev: &ConversationTurn, cur: &ConversationTurn) -> Option<String> {
    match cur.scene_opened_by.as_str() {
        "cast" => Some("--- 在场的人变了，场景未变".to_owned()),
        "scene" => Some(format!("--- 场景由 {} 切换至 {}", prev.scene, cur.scene)),
        "both" => Some(format!(
            "--- 在场的人变了；场景由 {} 切换至 {}",
            prev.scene, cur.scene
        )),
        _ => None,
    }
}

/// Lower a cold-start projection's materials into a single rendered text body.
///
/// B4 renders only [`ColdStartMaterial::Text`]. Future/unknown materials fall
/// through this `if let` and are skipped — never rendered, never faked (addendum
/// §8.2): the Composer can therefore never pretend to support a material it
/// cannot render. Multiple `Text` materials join with a newline. Returns an
/// empty string when there is nothing renderable.
fn lower_cold_start_text(materials: &[ColdStartMaterial]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for material in materials {
        // `ColdStartMaterial` is `#[non_exhaustive]` but currently has only `Text`
        // in this crate, so this pattern is irrefutable today. Kept as `if let` so
        // future/unknown variants fall through and are skipped, never faked (§8.2).
        #[allow(irrefutable_let_patterns)]
        if let ColdStartMaterial::Text(text) = material {
            parts.push(text.as_str());
        }
    }
    parts.join("\n")
}

/// Lower a [`CharacterState`] into the single rendered text body for the state
/// region.
///
/// # Only the owner's own rows
///
/// The relationship lines come from `state.relationships`, and every row in
/// there is owned by the character this scope belongs to — the kernel enforces
/// that on write, and there is no code path that puts somebody else's row in
/// here. So this renderer cannot leak another character's opinion of the reader:
/// it can only restate what the reader already thinks of them.
///
/// Deliberately absent, twice over:
///
/// * Any other character's health, position, card, or state. A fact about
///   somebody else belongs in `observe_target`, which gates it on where the
///   observer is standing. This function has no such gate because it never has
///   such a fact to gate.
/// * The card-derived fields `CharacterState` now carries — `name`,
///   `species`, `core_identity`, `personality`, `principles`, `role_anchors`,
///   `long_term_goals`. They are in the state so that a *divergence question*
///   has two sides, not so that the base prompt can carry the card. A card
///   sitting in the prompt is a card handed to the model every turn whether or
///   not the character asked, which is what makes `get_own_card` meaningless;
///   debt-2 phase 4 removed that and this renderer does not put it back. The
///   character reads its own interior through `get_own_state`.
///
/// Returns an empty string for an all-default state (nothing observed yet), so
/// the Composer skips the region rather than rendering an empty heading.
fn render_character_state(state: &CharacterState) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Health: {}", state.health));
    //  没有位子的角色**没有**位置行。`Position: //` 不是"不知道"的诚实写法，
    //  它是一行模型会当成事实读的字；而不写这一行，角色自己会说"我不知道我在
    //  哪"（#45）。
    if let Some(pos) = state.position.as_ref().filter(|p| p.is_placed()) {
        lines.push(format!("Position: {pos}"));
    }
    if let Some(species) = state.species.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("Species: {species}"));
    }
    if let Some(emotion) = state
        .emotional_state
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!("Your emotional state: {emotion}"));
    }
    for rel in &state.relationships {
        lines.push(format!(
            "Your relationship with {}: {}",
            rel.target_id, rel.summary
        ));
    }
    let placed = state.position.as_ref().is_some_and(|pos| pos.is_placed());
    if !placed
        && state.relationships.is_empty()
        && state.emotional_state.is_none()
        && state.health == HealthStatus::Normal
    {
        return String::new();
    }
    lines.join("\n")
}

/// Convenience for single-valued `Annotated<String>` nodes (system / world /
/// `conversation_cue`).
fn push_string(
    nodes: &mut Vec<RenderNode>,
    slot: u16,
    path: &str,
    annotated: &Annotated<String>,
) -> Result<(), ComposeError> {
    push_annotated(nodes, slot, 0, path, annotated.node.clone(), annotated)
}

/// Flatten a `RuntimeInput` into `RenderNode`s in **structural** discovery order.
///
/// # Who is believed to have said what
///
/// The composer does not decide that. With an `observer`, it splits the window
/// into "what I said" and "what everyone else said" — a labelling job, not a
/// judgement, because visibility has already been settled upstream by
/// [`crate::memory::judge_turns`]: that rule reads each turn's own frozen scene
/// against where the listener stood *at that seq*. Re-judging here, against
/// where the speaker stands **now**, gave every question two answers — see the
/// note at the split below for what it cost.
///
/// Without an `observer` there is nobody to split for, so the window stays the
/// one flat list it was before perspectives existed, and `speaker_positions` is
/// only used for the old action-stripping.
///
/// # Parameters
/// - `input`: the runtime input scope tree
/// - `target_position`: position of the character whose prompt is being assembled
/// - `speaker_positions`: map of character positions (for the witness view)
pub fn flatten_with_positions(
    input: &RuntimeInput,
    target_position: Option<&CharacterPosition>,
    speaker_positions: Option<
        &std::collections::HashMap<crate::session::ids::CharacterId, CharacterPosition>,
    >,
    observer: Option<&crate::session::ids::CharacterId>,
) -> Result<Vec<RenderNode>, ComposeError> {
    let mut nodes = Vec::new();

    // System (all four required).
    push_string(
        &mut nodes,
        10,
        "system.handshake_protocol",
        &input.system.handshake_protocol,
    )?;
    push_string(
        &mut nodes,
        20,
        "system.rp_system_contract",
        &input.system.rp_system_contract,
    )?;
    push_string(
        &mut nodes,
        30,
        "system.response_policy",
        &input.system.response_policy,
    )?;
    push_string(
        &mut nodes,
        40,
        "system.output_format_contract",
        &input.system.output_format_contract,
    )?;

    // World (optional).
    if let Some(world) = &input.world {
        push_string(&mut nodes, 50, "world.world_canon", &world.world_canon)?;
        if let Some(rules) = &world.world_rules {
            push_string(&mut nodes, 55, "world.world_rules", rules)?;
        }
    }

    // Character core (the long-term model). Present only when the caller chose
    // to project the card into this input; a `None` — or a `Some` with an empty
    // summary — contributes no node, so "the card is not in this prompt" is a
    // value the pipeline can actually express rather than an empty string the
    // model would read as "this character has no identity".
    if let Some(core) = &input.character.character_core {
        if !core.node.summary.is_empty() {
            push_annotated(
                &mut nodes,
                60,
                0,
                "character.character_core",
                core.node.summary.clone(),
                core,
            )?;
        }
    }

    // Character state (the current projection). Slot 115: after the
    // conversation window and before retrieved memory — a body fact the
    // character is supposed to act on still comes before a remembered one,
    // but it no longer sits in front of the history, where every settlement
    // that changed it would invalidate the history's prefix cache. An
    // all-default state lowers to nothing and is skipped, so a state region
    // never appears empty.
    if let Some(state) = &input.character.character_state {
        let text = render_character_state(&state.node);
        if !text.is_empty() {
            push_annotated(&mut nodes, 115, 0, "character.character_state", text, state)?;
        }
    }

    // The character's reading of the world (slice 5). Slot 75, pushed right
    // after `character_state` and before memory, so the ordering the plan asks
    // for falls out of the traversal: the world's rules (slot 50/55) are
    // pushed earlier still, and a reading is a character's interpretation of
    // them rather than a setting in its own right.
    //
    // Rendered in the character's own voice because that is what the stored
    // text is — a first-person account, not a summary the system wrote about
    // them. Wrapping it in a label would misattribute it.
    if let Some(reading) = &input.character.role_world {
        if !reading.node.trim().is_empty() {
            push_annotated(
                &mut nodes,
                75,
                0,
                "character.role_world",
                reading.node.clone(),
                reading,
            )?;
        }
    }

    // Cold-start projection (optional). Slot 65 (DP3): head arm, immediately after
    // character_core (60) and before memory (80). Empty materials → skip (JI-8 /
    // legacy `{}` compat): an empty cold-start node must never enter ordering.
    if let Some(cold_start) = &input.character.cold_start_projection {
        let text = lower_cold_start_text(&cold_start.materials);
        if !text.is_empty() {
            let (priority, compressibility) = static_annotation(65);
            nodes.push(RenderNode {
                sort_key: SortKey {
                    slot: 65,
                    sub_index: 0,
                },
                path: "character.cold_start".to_string(),
                text,
                priority,
                compressibility,
                speaker: None,
            });
        }
    }

    // Character memory candidates: slot 118, sub_index = i (collision-free).
    // 118 排在对话历史(108-110)之后：检索结果每轮都变，只有排在历史后面，
    // 历史才能作为稳定前缀命中 provider 的前缀缓存（见 static_annotation
    // 处的长注）。`i` (a `usize` from `enumerate`) is passed directly — no
    // lossy cast — so the complete matched candidate set injects and orders
    // correctly for any N (B6c1 §8: removes the old `i as u16` wraparound).
    for (i, cand) in input
        .character
        .character_memory_candidates
        .iter()
        .enumerate()
    {
        let path = format!("character.character_memory_candidates[{i}]");
        push_annotated(&mut nodes, 118, i, &path, cand.node.text.clone(), cand)?;
    }

    // perception: reserved → skip.

    // Conversation (optional).
    if let Some(conv) = &input.conversation {
        if let Some(rc) = &conv.recent_context {
            // ── 一列，按时间（#45 B → 簇 §5/§6）────────────────────────────
            //
            // #45 的现场里，鬼差把别人说的「我是鬼差」和自己说的「我是收簿
            // 子的」混成一团，然后从那一团里推出了一个错的身份。分块治的是
            // 这个：提示本身告诉它哪些话是它自己说的。
            //
            // 但两块打乱了时间：一段对白被拆成「我说过的」和「别人说过的」
            // 两段，模型读到的先后已经不是事情发生的先后。改成一条按时间排
            // 列的列表，靠标签保留归属（加粗=用户，斜体=自己，其余=别人），
            // 再用 `---` 行标出换场。图例就是标签的全部词表，不再另写解释。
            //
            // **跨场景的人说的话，不出现。** 不是被过滤成只剩对白 —— 是整
            // 段不给。这条职责在上游 `judge_turns`：`chat.rs` 先过滤再切窗，
            // 交到这里的一串已经只是这个角色听得见的。组装器不再判一次。
            //
            // 没有观察者就没有视角：那些调用方（composer 的 golden、读路径）
            // 拿到的是**原来的形状** —— 一列 `recent_context`，不带标签与
            // 换场行。标签是"我知道这是谁在说话"的产物，不知道就别假装知道。
            if observer.is_some() {
                if !rc.node.is_empty() {
                    // ── 一条发言一段，不再拼成一个整块 ────────────────────────
                    //
                    // 曾经是「图例 + 每行带归属标签」的一段 system 文本，理由写在
                    // 2026-11 的注释里：相邻 System 段会被空行连接，而这一列是连续
                    // 转录，不是段落。
                    //
                    // 现在改成分段，原因是**图片**：一条发言的图要挂在「它自己那条
                    // message」上。拼成一个 system 块之后，历史里的发言根本不存在
                    // 各自的 user / assistant 消息，图就没有位置 —— 只能发当前轮，
                    // 或者塞进文本（那是骗模型）。
                    //
                    // 归属不再写进文本：`speaker` 跟着段走，`to_messages` 据此给出
                    // User / Assistant，payload 层再按 speaker 加 `{{id:名}}：` 前缀。
                    // 图例因此只剩换场行需要解释。
                    let (priority, compressibility) = static_annotation(110);
                    nodes.push(RenderNode {
                        sort_key: SortKey {
                            slot: 110,
                            sub_index: 0,
                        },
                        path: "conversation.legend".to_string(),
                        text: CONVERSATION_LEGEND.to_string(),
                        priority,
                        compressibility,
                        speaker: None,
                    });

                    let mut previous: Option<&ConversationTurn> = None;
                    for (i, turn) in rc.node.iter().enumerate() {
                        // 换场行插在两条发言之间，自己一段：它是结构，不属于任何
                        // 一方说的话。（塞进下一条的开头会让「这句话说在哪」变成
                        // 那句话的一部分。）
                        if let Some(prev) = previous {
                            if conversation_boundary(prev, turn) {
                                if let Some(line) = conversation_transition(prev, turn) {
                                    nodes.push(RenderNode {
                                        sort_key: SortKey {
                                            slot: 110,
                                            sub_index: i * 2 + 1,
                                        },
                                        path: format!("conversation.transition[{i}]"),
                                        text: line,
                                        priority,
                                        compressibility,
                                        speaker: None,
                                    });
                                }
                            }
                        }
                        nodes.push(RenderNode {
                            sort_key: SortKey {
                                slot: 110,
                                sub_index: i * 2 + 2,
                            },
                            path: format!("conversation.recent_context[{i}]"),
                            text: turn.text.clone(),
                            priority,
                            compressibility,
                            speaker: Some(turn.speaker.clone()),
                        });
                        previous = Some(turn);
                    }
                }
            } else {
                for (i, turn) in rc.node.iter().enumerate() {
                    let path = format!("conversation.recent_context[{i}]");
                    let text = if let (Some(sp), Some(op)) = (
                        match &turn.speaker {
                            TurnSpeaker::Character { id } => {
                                speaker_positions.and_then(|m| m.get(id))
                            }
                            _ => None,
                        },
                        target_position,
                    ) {
                        filter_witness_view(&turn.text, sp, op)
                    } else {
                        turn.text.clone()
                    };
                    let filtered = ConversationTurn {
                        speaker: turn.speaker.clone(),
                        text,
                        scene: turn.scene.clone(),
                        scene_opened_by: turn.scene_opened_by.clone(),
                        cluster_id: turn.cluster_id.clone(),
                    };
                    push_turn(&mut nodes, 110, i, &path, &filtered, rc)?;
                }
            }
        }
        if let Some(cue) = &conv.conversation_cue {
            push_string(&mut nodes, 120, "conversation.conversation_cue", cue)?;
        }
    }

    // Current user input — special inclusion (JI-2). Not `Annotated`; its axes are
    // fixed at the type level (Tail / Forbidden) and match static row 150. Text is
    // copied verbatim; B3a never trims / normalizes / rewrites it.
    nodes.push(RenderNode {
        sort_key: SortKey {
            slot: 150,
            sub_index: 0,
        },
        path: "user.current_user_input".to_string(),
        text: input.user.current_user_input.text.clone(),
        priority: Priority::Tail,
        compressibility: Compressibility::Forbidden,
        speaker: None,
    });

    // Generation policy (optional tail control position).
    if let Some(gp) = &input.generation_policy {
        push_annotated(
            &mut nodes,
            170,
            0,
            "generation_policy",
            gp.node.text.clone(),
            gp,
        )?;
    }

    // Tool list (optional tail). The path is the label the caller used to hang
    // on this section by hand, so a dumped prompt reads the same before and
    // after; what changed is that its position now has a row here instead of
    // being an accident of string concatenation order.
    if let Some(tools) = &input.tools {
        push_annotated(
            &mut nodes,
            180,
            0,
            "tools.available",
            tools.node.text.clone(),
            tools,
        )?;
    }

    // Pre-speech self-check (optional tail, after the tool list). The label is
    // the one `crate::self_check` hands out, so a dumped prompt reads the same
    // as when this segment was appended by hand — what changed is that its
    // position now has a row here too.
    if let Some(check) = &input.self_check {
        push_annotated(
            &mut nodes,
            185,
            0,
            crate::self_check::PRE_SPEECH_SELF_CHECK_LABEL,
            check.node.text.clone(),
            check,
        )?;
    }

    Ok(nodes)
}

/// Effective three-axis annotation (A2 Step 3), in structural order.
///
/// One `path | Priority | Compressibility` line per included node, using the
/// *effective* (static-table) axes. Structural order — deliberately NOT the
/// U-shape order (that is [`ordered`]).
pub fn annotation_table(input: &RuntimeInput) -> Result<Vec<String>, ComposeError> {
    let nodes = flatten_with_positions(input, None, None, None)?;
    Ok(nodes
        .iter()
        .map(|n| format!("{} | {:?} | {:?}", n.path, n.priority, n.compressibility))
        .collect())
}

/// The deterministic U-shaped ordered node list (A2 Step 4).
///
/// Same `RuntimeInput` → same ordered list. Stable sort on `SortKey`
/// `(slot, sub_index)`.
pub fn ordered(input: &RuntimeInput) -> Result<Vec<RenderNode>, ComposeError> {
    let mut nodes = flatten_with_positions(input, None, None, None)?;
    nodes.sort_by_key(|n| n.sort_key);
    Ok(nodes)
}

/// The ordered node list, with the observer's perspective applied.
///
/// This is the production path: `render_binding_impl` has the character and the
/// kernel, and passes both down here so the conversation history can be split
/// into "what I said" and "what others said", and so turns from scenes this
/// character is not in do not reach it at all.
pub fn ordered_for_observer(
    input: &RuntimeInput,
    target_position: Option<&CharacterPosition>,
    speaker_positions: Option<
        &std::collections::HashMap<crate::session::ids::CharacterId, CharacterPosition>,
    >,
    observer: Option<&crate::session::ids::CharacterId>,
) -> Result<Vec<RenderNode>, ComposeError> {
    let mut nodes = flatten_with_positions(input, target_position, speaker_positions, observer)?;
    nodes.sort_by_key(|n| n.sort_key);
    Ok(nodes)
}

/// Golden-friendly view of [`ordered`]: one `slot.sub_index | path` line.
///
/// Deliberately omits `text` to avoid overlapping B3b rendering goldens; the
/// presence of the `user.current_user_input` line proves it is never dropped.
pub fn ordered_lines(input: &RuntimeInput) -> Result<Vec<String>, ComposeError> {
    let nodes = ordered(input)?;
    Ok(nodes
        .iter()
        .map(|n| format!("{}.{} | {}", n.sort_key.slot, n.sort_key.sub_index, n.path))
        .collect())
}

/// Backward-compatible wrapper: flatten without witness filtering.
pub fn flatten(input: &RuntimeInput) -> Result<Vec<RenderNode>, ComposeError> {
    flatten_with_positions(input, None, None, None)
}
