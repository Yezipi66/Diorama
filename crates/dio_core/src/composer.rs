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
use crate::session::position::{filter_witness_view, is_audible, CharacterPosition, HealthStatus};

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
        70 => (Priority::HeadP2, Compressibility::Low),       // character.character_state
        // feat/worldview slice 5: the character's own reading of the world.
        // Head P2 like the other character facts, and **after** character_state
        // (70) so the world is settled before the character's interpretation of
        // it. `Compressible`, not `Low`: this is the one character node that
        // grows with the story, and it is the right thing to summarise first
        // when a prompt is tight — a position in one line beats a whole room
        // description. Slot 75 is between state and memory on purpose: it is a
        // standing fact, not a remembered one.
        75 => (Priority::HeadP2, Compressibility::Compressible), // character.role_world
        80 => (Priority::Middle, Compressibility::Summarizable), // memory_candidates[i]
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
        150 => (Priority::Tail, Compressibility::Forbidden),     // user.current_user_input
        170 => (Priority::Tail, Compressibility::Low),           // generation_policy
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

/// Push one block of the conversation window — an optional scene stamp
/// wherever the line's room differs, then the line itself.
///
/// # Why a stamp exists at all
///
/// Neither block is guaranteed to hold lines from one room. `own_turns` is
/// everything the observer said, wherever it stood — the visibility rule lets
/// its own words through regardless of place. `other_turns` is worse: it is
/// filtered by `is_audible` against the observer's **current** position, so a
/// line said three rooms ago by somebody who has since walked back in reads
/// exactly like a line said here a minute ago. Without a stamp the model takes
/// 「我在后巷说的那句」 for 「我在这里刚说的」 and continues from it.
///
/// # Why once per change, not once per line
///
/// * Per line, one place name repeats a dozen times inside a single exchange —
///   noise that competes with the words themselves.
/// * Never, the reader cannot rebuild the path: a line in 甲, then one in 乙,
///   then back to 甲 reads as three consecutive sentences in one room.
/// * One banner at the top saying 「你现在在 X」 answers a different question. It
///   cannot say whether *this* line was said here just now or elsewhere last
///   month, which is the only thing that matters about an old line.
///
/// # The seed, and what it does not cover
///
/// `here` is the observer's current scene, and it seeds `shown` so the
/// **opening** run needs no stamp: `Position:` in the character-state block has
/// already said where the character is. That is the whole reach of the seed.
/// Every later change of room is stamped, including a change that comes back to
/// `here` — the stamp marks the boundary between runs, and suppressing the
/// return would leave the reader in the room the previous run named. A → B → A
/// is therefore two stamps, not one.
///
/// An empty `scene` never stamps. Being unable to name a place is not the same
/// as being somewhere else, and 「（以下是在 说的）」 is worse than silence.
fn push_turn_block<T>(
    nodes: &mut Vec<RenderNode>,
    slot: u16,
    path_prefix: &str,
    turns: &[(usize, ConversationTurn)],
    here: &str,
    start: usize,
    annotated: &Annotated<T>,
) -> Result<(), ComposeError> {
    let (priority, compressibility) = static_annotation(slot);
    let mut cursor = start;
    let mut shown = here.to_string();
    for (i, turn) in turns {
        if !turn.scene.is_empty() && turn.scene != shown {
            nodes.push(RenderNode {
                sort_key: SortKey {
                    slot,
                    sub_index: cursor,
                },
                path: format!("{path_prefix}.scene[{i}]"),
                text: format!("（以下是在 {} 说的）", turn.scene),
                priority,
                compressibility,
                speaker: None,
            });
            cursor += 1;
            shown = turn.scene.clone();
        }
        let path = format!("{path_prefix}[{i}]");
        push_turn(nodes, slot, cursor, &path, turn, annotated)?;
        cursor += 1;
    }
    Ok(())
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
    let placed = state
        .position
        .as_ref()
        .is_some_and(|pos| pos.is_placed());
    if !placed && state.relationships.is_empty() && state.emotional_state.is_none()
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
/// With an `observer`, the conversation window is judged against it: a
/// character's turn reaches the prompt only when `is_audible` says so — the
/// three tiers (realm/zone/scene) match, **and** both positions are actually
/// known. Anything else leaves the window whole, rather than being stripped down
/// to its dialogue. A turn by the observer itself, or by the user, is not
/// position-dependent and always stays.
///
/// Without an `observer` there is nobody to be in or out of, so nothing is
/// judged: the window stays the one flat list it was before perspectives existed
/// and `speaker_positions` is only used for the old action-stripping.
///
/// # Parameters
/// - `input`: the runtime input scope tree
/// - `target_position`: position of the character whose prompt is being assembled
/// - `speaker_positions`: map of character positions (for the presence check)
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

    // Character state (the current projection). Slot 70: head arm, after the
    // long-term model and the cold-start material, before memory — a body fact
    // the character is supposed to act on outranks a remembered one. An
    // all-default state lowers to nothing and is skipped, so a state region
    // never appears empty.
    if let Some(state) = &input.character.character_state {
        let text = render_character_state(&state.node);
        if !text.is_empty() {
            push_annotated(&mut nodes, 70, 0, "character.character_state", text, state)?;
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

    // Character memory candidates: slot 80, sub_index = i (collision-free).
    // `i` (a `usize` from `enumerate`) is passed directly — no lossy cast — so
    // the complete matched candidate set injects and orders correctly for any N
    // (B6c1 §8: removes the old `i as u16` wraparound).
    for (i, cand) in input
        .character
        .character_memory_candidates
        .iter()
        .enumerate()
    {
        let path = format!("character.character_memory_candidates[{i}]");
        push_annotated(&mut nodes, 80, i, &path, cand.node.text.clone(), cand)?;
    }

    // perception: reserved → skip.

    // Conversation (optional).
    if let Some(conv) = &input.conversation {
        // Turns: slot 110, sub_index = i (collision-free, exactly like the
        // memory candidates at slot 80). An empty turn list contributes no
        // nodes at all rather than one empty node — empty is empty (JI-8).
        if let Some(rc) = &conv.recent_context {
            // ── 两块，不是一条平铺的列表（#45 B）──────────────────────────
            //
            // 原来所有轮次平铺在一个列表里，只靠 `{{id:名字}}：` 前缀区分谁
            // 说的。那在「谁说的」这个层面上是对的，但它回答不了更要紧的那
            // 个问题：**哪些是我自己说的**。而 #45 的现场里，鬼差正是因为分
            // 不清这件事，才把别人说的话（「我是鬼差」）和它自己说的
            // （「我是收簿子的」）混成一团，然后从那一团里推出了一个错的身份。
            //
            // 所以这里分成两块。分块本身就是在告诉模型一件事，不需要另写解
            // 释：「这一段是你自己说的」。
            //
            // **跨场景的人说的话，不出现。** 不是被过滤成只剩对白 —— 是整
            // 段不给。理由：一个人的视角里没有它不在场时发生的事，而对白本
            // 身就是内容（「我是鬼差」是对白，不是动作）。只删动作、留下对
            // 白，等于把它不在场时听到的传言原样递给它，却把说话的场合拿掉
            // 了 —— 那比全给更糟，因为它看起来像事实。
            //
            // 两个块标题都写得很直白（「下面这些是你自己说过的」），不修饰、
            // 不用比喻：它们是给模型读的操作说明，不是给读者读的散文。
            //  没有观察者就没有视角：那些调用方（composer 的 golden、读路径）
            //  拿到的是**原来的形状** —— 一列 `recent_context`，不分块。分块
            //  是"我知道这是谁在说话"的产物，不知道就别假装知道。
            if observer.is_none() {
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
                    };
                    push_turn(&mut nodes, 110, i, &path, &filtered, rc)?;
                }
            } else {
            let eye_position = target_position;
            let mut mine: Vec<(usize, ConversationTurn)> = Vec::new();
            let mut others: Vec<(usize, ConversationTurn)> = Vec::new();

            for (i, turn) in rc.node.iter().enumerate() {
                //  「自己说的」= 说话人就是观察者本人。用户的话**永远**算别人
                //  说的 —— 它不是这个角色说的。没有 observer 时（旧调用方、
                //  测试）分块退化成"全部算别人"，因为那是改动之前的语义：
                //  一列没有分块的轮次。
                let own = match (&turn.speaker, observer) {
                    (TurnSpeaker::Character { id }, Some(obs)) => id == obs,
                    _ => false,
                };
                // 谁的台词：用户句永远算「别人」——它不是这个角色说的。
                let speaker_pos = match &turn.speaker {
                    TurnSpeaker::Character { id } => speaker_positions.and_then(|m| m.get(id)),
                    _ => None,
                };
                //  在场判断，一次做完。三支里有两支跟位置无关：
                //  - 用户句：用户就在场，否则它不会在跟这个角色说话。
                //  - 自己说的话：角色知道自己说过什么，即使我们说不出它站在
                //    哪。位置未知就把它自己的台词也丢掉，是让一个角色忘掉自己
                //    的台词 —— 那是另一种谎。
                //  其余（别人说的话）交给 `is_audible`：三级对不上、**或者位置
                //  取不到**，都整段不给。步骤 2 之前"取不到"这一支走的是
                //  `_ => turn.text.clone()`，于是说不出自己站在哪的说话人反而
                //  对所有人都听得见 —— 那道泄漏就是这一支。
                let is_user = matches!(&turn.speaker, TurnSpeaker::User { .. });
                if !(is_user || own || is_audible(speaker_pos, eye_position)) {
                    continue;
                }
                //  走到这里的人都在同一个场景里（或是用户、或是它自己），而
                //  `filter_witness_view` 对同场景是恒等 —— 原文照给，不必再剪。
                //  所以这一份叫 `kept`：它是"决定给"的那一步，不是"剪过"的。
                let kept = ConversationTurn {
                    speaker: turn.speaker.clone(),
                    text: turn.text.clone(),
                    scene: turn.scene.clone(),
                };
                if own {
                    mine.push((i, kept));
                } else {
                    others.push((i, kept));
                }
            }

            // 块一：你自己说过的。
            if !mine.is_empty() {
                nodes.push(RenderNode {
                    sort_key: SortKey {
                        slot: 108,
                        sub_index: 0,
                    },
                    path: "conversation.own_turns.header".to_string(),
                    text: "下面这些是你在这次对话里自己说过的话。它们是你说的，\
                           不是别人说的 —— 别人说的话在下一段。"
                        .to_string(),
                    priority: Priority::Low,
                    compressibility: Compressibility::Compressible,
                    speaker: None,
                });
                //  自己的话可能是在别处说的 —— 可见性判定把「自己说的」整条
                //  放行，与它当时站在哪无关。段头的规则见 `push_turn_block`。
                let here = eye_position.map(|p| p.scene_path()).unwrap_or_default();
                push_turn_block(&mut nodes, 109, "conversation.own_turns", &mine, &here, 0, rc)?;
            }

            // 块二：在场的其他人说过的。
            if !others.is_empty() {
                nodes.push(RenderNode {
                    sort_key: SortKey {
                        slot: 110,
                        sub_index: 0,
                    },
                    path: "conversation.other_turns.header".to_string(),
                    text: "下面这些是别人说的。它们不是你自己的话，即使里面有人在\
                           谈论你、或者用第一人称谈到一个身份 —— 那也是他的话，\
                           不是你的。"
                        .to_string(),
                    priority: Priority::Low,
                    compressibility: Compressibility::Compressible,
                    speaker: None,
                });
                //  这一块同样会在几个地点之间跳。`is_audible` 判的是说话人
                //  **现在**站在哪，不是这句话当时说在哪 —— 三句之前离开了这间
                //  屋子、后来又走回来的人，它早先那些话照样在这里，不标地点就
                //  读成「刚才在这儿说的」。规则与 `own_turns` 同一份，见
                //  `push_turn_block`。
                //  110 与 header 同一个 slot，sub_index 从 1 起，让 header
                //  排在自己的行前面。
                let here = eye_position.map(|p| p.scene_path()).unwrap_or_default();
                push_turn_block(
                    &mut nodes,
                    110,
                    "conversation.other_turns",
                    &others,
                    &here,
                    1,
                    rc,
                )?;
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
