//! Per-`(Session, Character)` binding: the sole owner of a character's turn
//! count, frozen lifecycle mode, manual state, and metadata-only attempt ledger.
//!
//! There is deliberately no session-global character turn counter: `AfterTurns`
//! reads only this binding's `completed_turns`.

use serde::{Deserialize, Serialize};

use super::ids::CharacterId;
use super::lifecycle::{LifecycleMode, ManualRuntime};
use super::output::AttemptRecord;

/// The honest cold-start facts B5a owns for one binding.
///
/// This is a thin *boundary* read-model, not a duplicate of state: it pairs the
/// frozen [`LifecycleMode`] with the single live fact it owns (or an explicit
/// unknown), so B5b has one honest source and cannot read a fabricated `false`
/// for an unsupported producer. B5a never constructs a
/// [`crate::projection::ColdStartRuntime`] itself (that derivation is B5b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartFacts {
    /// `AfterTurns` mode: the owning character's completed-turn count is fully
    /// known. B5b maps this to `ColdStartRuntime::AfterTurns(completed_turns)`.
    AfterTurns {
        /// This binding's completed-turn count.
        completed_turns: u32,
    },
    /// `Manual` mode: the live manual state is fully known. B5b maps this to
    /// `ColdStartRuntime::Manual(..)`.
    Manual {
        /// The live manual runtime state.
        state: ManualRuntime,
    },
    /// `OnFirstRelationshipMemory` mode: the owning binding's relationship
    /// memory signal is fully known. B5b maps this to
    /// `ColdStartRuntime::OnFirstRelationshipMemory(Some(formed))`.
    OnFirstRelationshipMemory {
        /// Whether a relationship memory has been recorded.
        formed: bool,
    },
    /// `OnLeaveInitialState` mode: no relationship-state producer, so honestly
    /// **unknown**. B5b maps this to `OnLeaveInitialState(None)`.
    OnLeaveInitialStateUnknown,
    /// `Custom` mode: unsupported in B5a. B5b maps this to
    /// `ColdStartRuntime::Custom` → `Unresolved(UnsupportedPolicy)`.
    CustomUnsupported,
}

/// One character's binding within a session.
///
/// Fields are public so a [`super::branch::SessionSnapshot`] can carry and
/// reconstruct binding state for audit and branching; the *runtime* invariant
/// that only `complete_output` advances `completed_turns` is enforced by the
/// kernel, which exposes no direct turn setter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterBinding {
    /// The bound character.
    pub character: CharacterId,
    /// Completed turns for this character in this session (advanced only by a
    /// completed output; never decremented).
    pub completed_turns: u32,
    /// The frozen lifecycle mode (set at bind time, never hot-switched).
    pub mode: LifecycleMode,
    /// Live manual state — `Some` iff `mode` is `Manual`.
    pub manual: Option<ManualRuntime>,
    /// For `OnFirstRelationshipMemory` mode: has a relationship memory formed?
    /// `None` for other modes.
    pub relationship_memory_formed: Option<bool>,
    /// Immutable, append-only ledger of finalized attempts for this character.
    pub attempts: Vec<AttemptRecord>,
}

impl CharacterBinding {
    /// Create a fresh binding with zero turns and an empty ledger. `manual` is
    /// initialised to `Active` iff the mode is `Manual`.
    pub fn new(character: CharacterId, mode: LifecycleMode) -> Self {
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
        }
    }

    /// Whether the binding's manual state is structurally consistent with its
    /// mode (`Some` iff `Manual`). Used by snapshot validation.
    pub fn manual_is_consistent(&self) -> bool {
        self.manual.is_some() == self.mode.is_manual()
    }

    /// The honest cold-start facts for this binding.
    pub fn cold_start_facts(&self) -> ColdStartFacts {
        match self.mode {
            LifecycleMode::AfterTurns(_) => ColdStartFacts::AfterTurns {
                completed_turns: self.completed_turns,
            },
            LifecycleMode::Manual => ColdStartFacts::Manual {
                // `Active` is a safe honest default only if the invariant holds;
                // bindings always carry `Some` under `Manual`.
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
