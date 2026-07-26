//! Output-attempt state machine and the metadata-only attempt ledger.
//!
//! A single output attempt is in flight per session at a time (an intentional
//! B5a scheduling limitation, not a permanent product invariant — see the
//! kernel docs). An attempt is *finalized* exactly once into an immutable
//! [`AttemptRecord`]; only a `Completed` outcome advances the owning
//! character's turn.
//!
//! B5a stores **no** message text, chunk stream, byte/length count, timestamp,
//! or Provider payload. Partial-content preservation and the yellow-warning
//! surface are record-layer concerns; the ledger is the identity spine a later
//! record store attaches text to via [`OutputAttemptId`].

use serde::{Deserialize, Serialize};

use super::ids::{CharacterId, OutputAttemptId};

/// Why a non-completed attempt was finalized as `Failed`.
///
/// System failure and user stop have identical (zero) counting behaviour but
/// distinct typed reasons; user stop is its own [`OutputOutcome::UserStopped`]
/// variant, so `FailureReason` describes only the `Failed` (system) path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum FailureReason {
    /// The generation attempt failed for a system/backend reason.
    System,
}

/// The terminal outcome of a finalized output attempt.
///
/// Only [`OutputOutcome::Completed`] advances a character turn; every other
/// outcome preserves the attempt in the ledger and advances nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum OutputOutcome {
    /// The attempt completed successfully (advances the owner by one turn).
    Completed,
    /// The attempt failed for a system reason (no turn advance).
    Failed(FailureReason),
    /// The attempt was interrupted (no turn advance).
    Interrupted,
    /// The user explicitly stopped the attempt (no turn advance).
    UserStopped,
}

impl OutputOutcome {
    /// Whether this outcome advances the owning character's turn count.
    /// True only for `Completed`.
    pub fn advances_turn(&self) -> bool {
        matches!(self, OutputOutcome::Completed)
    }
}

/// The current output-attempt state of a session.
///
/// This is transient runtime state and is intentionally **not** part of a
/// [`super::branch::SessionSnapshot`]: a branch always starts `Idle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputState {
    /// No attempt in flight.
    Idle,
    /// An attempt owned by `owner` is in flight under `id`.
    Active {
        /// The active attempt's id.
        id: OutputAttemptId,
        /// The character that owns the active attempt.
        owner: CharacterId,
    },
}

/// An immutable, metadata-only record of one finalized output attempt.
///
/// Appended once at finalization and never mutated or rewound: deleting or
/// hiding a completed output later does not remove its record or roll back its
/// turn. It carries identity and typed outcome only — no content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRecord {
    /// The finalized attempt's id.
    pub id: OutputAttemptId,
    /// The character that owned the attempt.
    pub owner: CharacterId,
    /// The terminal outcome.
    pub outcome: OutputOutcome,
}
