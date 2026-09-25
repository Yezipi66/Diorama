//! Per-`(Session, Character)` binding: the sole owner of a character's turn
//! count, frozen lifecycle mode, manual state, position in the world,
//! relationship depth, directed relationship records, and metadata-only attempt
//! ledger.

use serde::{Deserialize, Serialize};

use super::ids::CharacterId;
use super::lifecycle::{LifecycleMode, ManualRuntime};
use super::output::AttemptRecord;
use super::position::{CharacterPosition, HealthStatus};
use crate::scope::DirectedRelationship;

/// The honest cold-start facts B5a owns for one binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartFacts {
    AfterTurns { completed_turns: u32 },
    Manual { state: ManualRuntime },
    OnFirstRelationshipMemory { formed: bool },
    OnLeaveInitialStateUnknown,
    CustomUnsupported,
}

/// One character's binding within a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterBinding {
    pub character: CharacterId,
    pub completed_turns: u32,
    pub mode: LifecycleMode,
    pub manual: Option<ManualRuntime>,
    pub relationship_memory_formed: Option<bool>,
    pub attempts: Vec<AttemptRecord>,
    pub position: CharacterPosition,
    pub health: HealthStatus,
    /// Compatibility counter only. It is a *reply tally*, kept because existing
    /// sessions record it; it is not a measure of affection and no longer
    /// decides what one character may observe of another. See
    /// [`SessionKernel::set_relationship`] for the real relationship state.
    pub relation_depth: u32,
    pub interaction_count: u32,
    /// This character's own directed relationship records, one row per target.
    /// A row always names this binding's character as `owner_id`, so A → B and
    /// B → A are two rows in two bindings and can never be one value.
    #[serde(default)]
    pub relationships: Vec<DirectedRelationship>,
}

pub fn relation_depth_to_visibility_depth(relation_depth: u32) -> u32 {
    match relation_depth {
        0 => 0, // Stranger: name + species + identity only
        1 => 1, // Acquaintance: + personality
        _ => 2, // Close: full disclosure (principles, role anchors)
    }
}

impl CharacterBinding {
    pub fn new(character: CharacterId, mode: LifecycleMode, position: CharacterPosition) -> Self {
        let manual = if mode.is_manual() {
            Some(ManualRuntime::Active)
        } else {
            None
        };
        Self {
            character,
            completed_turns: 0,
            mode,
            manual,
            relationship_memory_formed: None,
            attempts: Vec::new(),
            position,
            health: HealthStatus::Normal,
            relation_depth: 0,
            interaction_count: 0,
            relationships: Vec::new(),
        }
    }

    pub fn manual_is_consistent(&self) -> bool {
        self.manual.is_some() == self.mode.is_manual()
    }

    pub fn cold_start_facts(&self) -> ColdStartFacts {
        match self.mode {
            LifecycleMode::AfterTurns(_) => ColdStartFacts::AfterTurns {
                completed_turns: self.completed_turns,
            },
            LifecycleMode::Manual => ColdStartFacts::Manual {
                state: self.manual.unwrap_or(ManualRuntime::Active),
            },
            LifecycleMode::OnFirstRelationshipMemory => ColdStartFacts::OnFirstRelationshipMemory {
                formed: self.relationship_memory_formed.unwrap_or(false),
            },
            LifecycleMode::OnLeaveInitialState => ColdStartFacts::OnLeaveInitialStateUnknown,
            LifecycleMode::Custom => ColdStartFacts::CustomUnsupported,
        }
    }
}
