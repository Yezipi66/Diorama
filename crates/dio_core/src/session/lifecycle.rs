//! Per-binding cold-start lifecycle mode and manual runtime state.
//!
//! Each `(SessionId, CharacterId)` binding freezes exactly one mutually
//! exclusive [`LifecycleMode`] at bind time, derived from the card
//! [`ExpiryPolicy`]. There is no hot switching after conversation start: the
//! kernel exposes no setter for a binding's mode.

use serde::{Deserialize, Serialize};

use crate::character_card::ExpiryPolicy;

/// The frozen, mutually exclusive cold-start lifecycle mode of one binding.
///
/// This mirrors the card [`ExpiryPolicy`] variants but drops `Custom`'s
/// authoring parameters: B5a only records *which* mode is frozen, never
/// interprets custom params (no evaluator). `Manual` is one selected mode here,
/// not an override layered over another mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum LifecycleMode {
    /// Expire once the owning character's completed-turn count reaches `n`.
    AfterTurns(u32),
    /// Retire only by explicit manual action (see [`ManualRuntime`]).
    Manual,
    /// Expire once the first relationship memory forms (no B5a producer).
    OnFirstRelationshipMemory,
    /// Expire once relationship state leaves the initial state (no B5a producer).
    OnLeaveInitialState,
    /// Custom strategy (no B5a evaluator).
    Custom,
}

impl LifecycleMode {
    /// Freeze the lifecycle mode from a card expiry policy. `Custom`'s params
    /// are intentionally discarded — B5a records the mode only.
    pub fn from_expiry_policy(policy: &ExpiryPolicy) -> Self {
        match policy {
            ExpiryPolicy::AfterTurns(n) => LifecycleMode::AfterTurns(*n),
            ExpiryPolicy::Manual => LifecycleMode::Manual,
            ExpiryPolicy::OnFirstRelationshipMemory => LifecycleMode::OnFirstRelationshipMemory,
            ExpiryPolicy::OnLeaveInitialState => LifecycleMode::OnLeaveInitialState,
            ExpiryPolicy::Custom { .. } => LifecycleMode::Custom,
        }
    }

    /// Whether this is the `Manual` mode.
    pub fn is_manual(&self) -> bool {
        matches!(self, LifecycleMode::Manual)
    }

    /// Whether this mode waits for the first relationship memory to form.
    pub fn is_on_first_relationship_memory(&self) -> bool {
        matches!(self, LifecycleMode::OnFirstRelationshipMemory)
    }
}

/// Live manual-lifecycle state, meaningful **only** under [`LifecycleMode::Manual`].
///
/// It carries the same two-state semantics as the B4
/// [`crate::projection::ManualState`]: while `Active`, cold start keeps being
/// included; nothing automatic retires it. It ends only when the user
/// explicitly retires it (`Retired`). Experimental `Retired -> Active`
/// reactivation is an advanced, auditable operation (see the kernel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ManualRuntime {
    /// Manual cold start is active: keep including until explicitly retired.
    Active,
    /// The user explicitly retired cold start: stay retired.
    Retired,
}
