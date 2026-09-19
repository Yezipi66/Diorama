//! State LLM: manages dynamic state changes for characters and world.
//!
//! Unlike the director LLM (who speaks next) and chat LLM (roleplay),
//! the state LLM decides when character/world state should evolve:
//! health changes, position shifts, card mutations, scene transitions.
//!
//! Philosophy:
//! - State changes are quasi-real-time but non-blocking
//! - MCP/harness interfaces reserved as independent switches
//! - COC-style对抗系统 (disguise vs observation)预留接口
//! - Each module enabled independently via feature flags

use dio_core::character_card::CharacterCard;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;

/// A state change proposal from the state LLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateChange {
    /// Health transition (Normal → Injured, etc.)
    SetHealth {
        character: CharacterId,
        health: HealthStatus,
    },
    /// Position change (moving through the world)
    SetPosition {
        character: CharacterId,
        realm: String,
        zone: String,
        scene: String,
        detail: Option<String>,
    },
    /// Character card mutation (rare, significant events)
    MutateCard {
        character: CharacterId,
        /// What aspect of the card changed
        field: CardField,
        value: String,
    },
    /// Scene-level event affecting all present characters
    SceneEvent {
        description: String,
        affected: Vec<CharacterId>,
    },
}

/// Fields on a character card that the state LLM can mutate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardField {
    CorePersonality,
    CurrentSituation,
    Outfit,
    Custom(String),
}

impl std::fmt::Display for CardField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CardField::CorePersonality => write!(f, "core_personality"),
            CardField::CurrentSituation => write!(f, "current_situation"),
            CardField::Outfit => write!(f, "outfit"),
            CardField::Custom(s) => write!(f, "{}", s),
        }
    }
}

/// The state LLM decides when world/character state evolves.
///
/// Called at decision points (end of round, after N interactions, on keyword trigger).
/// Returns a batch of state changes to apply.
pub trait StateLlm: Send + Sync {
    /// Evaluate current conversation context and propose state changes.
    ///
    /// Returns empty vec when nothing needs to change.
    /// Errors mean the state LLM was unavailable — the conversation continues unchanged.
    fn evaluate_state(
        &self,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        recent_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError>;

    /// Confirm or reject a proposed state change (two-phase commit).
    ///
    /// Gives the state LLM a chance to veto its own proposals
    /// based on additional context (e.g., consistency checks).
    fn confirm_state_change(&self, change: &StateChange) -> Result<bool, StateError>;
}

/// Errors that can occur during state evaluation.
#[derive(Debug, Clone)]
pub enum StateError {
    /// LLM call failed
    LlmFailed(String),
    /// LLM response could not be parsed into state changes
    InvalidResponse(String),
    /// Proposed change violates invariants
    InvalidChange(String),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::LlmFailed(msg) => write!(f, "state LLM call failed: {}", msg),
            StateError::InvalidResponse(msg) => write!(f, "invalid state change: {}", msg),
            StateError::InvalidChange(msg) => write!(f, "rejected: {}", msg),
        }
    }
}

impl std::error::Error for StateError {}

/// Stub state LLM that proposes no changes (offline/testing).
pub struct StubStateLlm;

impl StateLlm for StubStateLlm {
    fn evaluate_state(
        &self,
        _characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        _recent_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError> {
        Ok(Vec::new())
    }

    fn confirm_state_change(&self, _change: &StateChange) -> Result<bool, StateError> {
        Ok(false)
    }
}

/// Apply a batch of state changes to the kernel.
///
/// Returns the number of changes actually applied.
/// Invalid changes are silently skipped (logged at debug level).
pub fn apply_state_changes(
    kernel: &mut dio_core::session::SessionKernel,
    changes: Vec<StateChange>,
) -> Result<usize, String> {
    let mut applied = 0;

    for change in changes {
        match change {
            StateChange::SetHealth { character, health } => {
                match kernel.set_health(&character, health) {
                    Ok(()) => applied += 1,
                    Err(e) => eprintln!("skip health change for {character}: {e}"),
                }
            }
            StateChange::SetPosition {
                character,
                realm,
                zone,
                scene,
                detail,
            } => {
                let pos =
                    dio_core::session::position::CharacterPosition::new(&realm, &zone, &scene);
                let pos = if let Some(d) = detail {
                    pos.with_detail(d)
                } else {
                    pos
                };
                match kernel.set_position(&character, pos) {
                    Ok(()) => applied += 1,
                    Err(e) => eprintln!("skip position change for {character}: {e}"),
                }
            }
            StateChange::MutateCard { .. } => {
                // Card mutations require mutable card storage (future work)
                eprintln!("card mutation deferred: not yet implemented");
            }
            StateChange::SceneEvent { .. } => {
                // Scene events are informational — they trigger state LLM re-evaluation
                // but don't directly modify kernel state
                applied += 1;
            }
        }
    }

    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_state_llm_proposes_nothing() {
        let llm = StubStateLlm;
        let result = llm.evaluate_state(&[], &[]).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn card_field_display() {
        assert_eq!(CardField::CorePersonality.to_string(), "core_personality");
        assert_eq!(CardField::Outfit.to_string(), "outfit");
        assert_eq!(CardField::Custom("scars".into()).to_string(), "scars");
    }
}
