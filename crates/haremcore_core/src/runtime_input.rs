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
//! B1 contains NO Composer behavior: no U-shape ordering, no compression, no
//! provider rendering. The only traversal here is [`RuntimeInput::axis_report`],
//! which walks nodes in **structural** order (explicitly not priority order).

use serde::{Deserialize, Serialize};

use crate::axes::{Compressibility, Priority};
use crate::scope::{CharacterScope, ConversationScope, SystemScope, UserScope, WorldScope};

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
}

fn axis_line(path: &str, priority: Priority, compressibility: Compressibility) -> String {
    format!("{path} | {priority:?} | {compressibility:?}")
}

impl RuntimeInput {
    /// Structural-order axis report: one `path | Priority | Compressibility`
    /// line per annotated renderable node.
    ///
    /// IMPORTANT: this walks the tree in fixed **structural** order. It is NOT
    /// the U-shape priority ordering — that belongs to the Composer (B3) and is
    /// out of scope for B1. This method exists only to make the three-axis
    /// annotation observable and golden-testable.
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
        out.push(axis_line(
            "character.character_core",
            self.character.character_core.priority,
            self.character.character_core.compressibility,
        ));
        if let Some(state) = &self.character.character_state {
            out.push(axis_line(
                "character.character_state",
                state.priority,
                state.compressibility,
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
                out.push(axis_line(
                    "conversation.recent_context",
                    rc.priority,
                    rc.compressibility,
                ));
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
