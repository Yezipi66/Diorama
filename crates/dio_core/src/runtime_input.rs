//! `RuntimeInput` top-level Scope skeleton — B1.
//!
//! The top level is a fixed struct (not a single Scope enum): the Scope tree is
//! a fixed skeleton, and struct fields express the fixed positions of
//! System / World / Scene / Character / Conversation / User / Runtime.
//! MVP-unimplemented scopes are `Option` placeholders (JI-8).
//!
//! Memory Scope is machinery and is NOT rendered, so it is not a field here; its
//! only B1 presence is the Character Memory *candidates* projection slot inside
//! [`crate::scope::CharacterScope`].
//!
//! This module itself contains NO Composer behavior: no U-shape ordering, no
//! compression, no provider rendering. Its only traversal is
//! [`RuntimeInput::axis_report`], which walks nodes in **structural** order
//! (explicitly not priority order). The U-shape ordering pipeline lives in
//! [`crate::composer`] (B3a). Note `axis_report` is the stable B1 interface and
//! deliberately does NOT include the B3a-added `generation_policy` nor the two
//! tail rows that came after it (the tool list, the pre-speech self-check); the
//! Composer traversal (`composer::flatten`) is the only one that sees them.

use serde::{Deserialize, Serialize};

use crate::axes::{Annotated, Compressibility, Priority};
use crate::scope::{CharacterScope, ConversationScope, SystemScope, UserScope, WorldScope};

/// Generation policy — a runtime tail control position (A2 §7 row 17).
///
/// A newtype (not a bare `String`) so future generation controls can grow
/// structured fields without a breaking change. B3a only carries its `text`
/// verbatim into the ordered node list; it evaluates nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationPolicy {
    pub text: String,
}

/// Tool list — the tail reference the model reads when it decides whether to
/// call anything, after the generation policy.
///
/// A newtype for the same reason [`GenerationPolicy`] is one: the list is a
/// rendered body today, and a future per-tool annotation needs structured fields
/// rather than a string surgery. Nothing here evaluates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInventory {
    pub text: String,
}

/// The pre-speech self-check — one conditional sentence, after the tool list.
///
/// [`crate::self_check`] decides *whether* a character is asked to carry what
/// it already witnessed into how it speaks; this is the ask itself, so its
/// position comes from the Composer's table like every other standing segment.
/// Nothing here evaluates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreSpeechSelfCheck {
    pub text: String,
}

/// Scene Scope — MVP reserved, NOT implemented (JI-8). Present-but-empty
/// placeholder; deserializing an empty `{}` must never fabricate a default scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneScopePlaceholder {}

/// Runtime Scope (visibility / broadcast / director / runtime_state) — MVP
/// reserved, NOT implemented (JI-8). Present-but-empty placeholder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeScopePlaceholder {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeInput {
    pub system: SystemScope,
    #[serde(default)]
    pub world: Option<WorldScope>,
    #[serde(default)]
    pub scene: Option<SceneScopePlaceholder>,
    pub character: CharacterScope,
    #[serde(default)]
    pub conversation: Option<ConversationScope>,
    pub user: UserScope,
    #[serde(default)]
    pub runtime: Option<RuntimeScopePlaceholder>,
    /// Optional tail generation-control position (A2 §7 row 17). `serde(default)`
    /// keeps pre-B3a fixtures parsing as `None`; `skip_serializing_if` keeps a
    /// `None` from emitting a `null` key, so existing B1/B2 roundtrip/golden
    /// tests are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_policy: Option<Annotated<GenerationPolicy>>,
    /// Optional tail tool list, ordered after `generation_policy`. Same `serde`
    /// treatment as it: a fixture that predates this parses as `None`, and a
    /// `None` emits no key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Annotated<ToolInventory>>,
    /// Optional one-sentence self-examination, ordered after the tool list —
    /// it is about the utterance about to happen, so it is the last thing read
    /// before it. Same `serde` treatment; absent whenever nobody else is on
    /// stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_check: Option<Annotated<PreSpeechSelfCheck>>,
}

fn axis_line(path: &str, priority: Priority, compressibility: Compressibility) -> String {
    format!("{path} | {priority:?} | {compressibility:?}")
}

impl RuntimeInput {
    /// Structural-order axis report: one `path | Priority | Compressibility`
    /// line per annotated renderable node.
    ///
    /// IMPORTANT: this walks the tree in fixed **structural** order. It is NOT
    /// the U-shape priority ordering — that belongs to the Composer
    /// ([`crate::composer`], B3a). This method exists only to make the
    /// three-axis annotation observable and golden-testable.
    ///
    /// It intentionally does NOT include the B3a-added `generation_policy`, the
    /// tool list or the pre-speech self-check: this is the frozen B1 interface
    /// whose golden must stay stable. The Composer's own traversal is the only
    /// one that includes them.
    #[must_use]
    #[allow(clippy::vec_init_then_push)] // node count varies with optional scopes
    pub fn axis_report(&self) -> Vec<String> {
        let mut out = Vec::new();

        // System (all required)
        out.push(axis_line(
            "system.handshake_protocol",
            self.system.handshake_protocol.priority,
            self.system.handshake_protocol.compressibility,
        ));
        out.push(axis_line(
            "system.rp_system_contract",
            self.system.rp_system_contract.priority,
            self.system.rp_system_contract.compressibility,
        ));
        out.push(axis_line(
            "system.response_policy",
            self.system.response_policy.priority,
            self.system.response_policy.compressibility,
        ));
        out.push(axis_line(
            "system.output_format_contract",
            self.system.output_format_contract.priority,
            self.system.output_format_contract.compressibility,
        ));

        // World (optional)
        if let Some(world) = &self.world {
            out.push(axis_line(
                "world.world_canon",
                world.world_canon.priority,
                world.world_canon.compressibility,
            ));
            if let Some(rules) = &world.world_rules {
                out.push(axis_line(
                    "world.world_rules",
                    rules.priority,
                    rules.compressibility,
                ));
            }
        }

        // Character
        // The long-term model is optional: a dialogue prompt normally carries
        // the current state and leaves the card to `get_own_card`. An absent
        // card is reported by its absence, not by an invented axis line.
        if let Some(core) = &self.character.character_core {
            out.push(axis_line(
                "character.character_core",
                core.priority,
                core.compressibility,
            ));
        }
        if let Some(state) = &self.character.character_state {
            out.push(axis_line(
                "character.character_state",
                state.priority,
                state.compressibility,
            ));
        }
        // feat/worldview slice 5. Reported because a node that composes but
        // does not report is invisible in a dump, and a dump is where "the
        // reading is missing" gets diagnosed.
        if let Some(reading) = &self.character.role_world {
            out.push(axis_line(
                "character.role_world",
                reading.priority,
                reading.compressibility,
            ));
        }
        for (i, cand) in self
            .character
            .character_memory_candidates
            .iter()
            .enumerate()
        {
            out.push(format!(
                "character.character_memory_candidates[{i}] | {:?} | {:?}",
                cand.priority, cand.compressibility
            ));
        }

        // Conversation (optional)
        if let Some(conv) = &self.conversation {
            if let Some(rc) = &conv.recent_context {
                for (i, _) in rc.node.iter().enumerate() {
                    out.push(format!(
                        "conversation.recent_context[{i}] | {:?} | {:?}",
                        rc.priority, rc.compressibility
                    ));
                }
            }
            if let Some(cue) = &conv.conversation_cue {
                out.push(axis_line(
                    "conversation.conversation_cue",
                    cue.priority,
                    cue.compressibility,
                ));
            }
        }

        // User current input — non-Annotated newtype; fixed type-level axes.
        out.push(axis_line(
            "user.current_user_input",
            self.user.current_user_input.priority(),
            self.user.current_user_input.compressibility(),
        ));

        out
    }
}
