//! Typed domain errors for the session kernel.
//!
//! Human-readable [`std::fmt::Display`] strings are for presentation only; the
//! enum variants are the machine contract. No Provider-specific errors live
//! here (Provider integration is out of B5a scope).

use std::fmt;

use super::ids::{CharacterId, OutputAttemptId};
use super::phase::SessionPhase;

/// Result alias for kernel operations.
pub type SessionResult<T> = Result<T, SessionError>;

/// Why a manual operation was invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ManualOpError {
    /// The binding's frozen mode is not `Manual`.
    NotManualMode,
    /// Tried to retire a binding that is already retired.
    AlreadyRetired,
    /// Tried to reactivate a binding that is already active.
    AlreadyActive,
}

/// Why a supplied [`super::branch::SessionSnapshot`] is not a valid branch point.
///
/// B5a validates only *self-consistency* and parent identity; it cannot prove
/// that an externally supplied snapshot is a genuine historical state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidBranchReason {
    /// The snapshot's source session does not match the parent it was taken from.
    ParentMismatch,
    /// A binding's manual state and frozen mode disagree (manual state present
    /// iff mode is `Manual`).
    ManualModeInconsistent {
        /// The offending character binding.
        character: CharacterId,
    },
    /// A ledger record references an owner with no binding in the snapshot.
    UnknownAttemptOwner {
        /// The unknown owner id.
        character: CharacterId,
    },
}

/// The typed error set for real B5a kernel operations.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionError {
    /// An operation required a different session phase.
    InvalidPhase {
        /// The phase the operation required.
        expected: SessionPhase,
        /// The phase the session was actually in.
        actual: SessionPhase,
    },
    /// `begin_output` was called while an attempt was already active.
    OutputAlreadyActive {
        /// The id of the already-active attempt.
        active_id: OutputAttemptId,
    },
    /// A terminal output call was made with no attempt in flight.
    NoActiveOutput,
    /// A terminal output call named a different attempt than the active one.
    OutputIdMismatch {
        /// The active attempt's id.
        expected: OutputAttemptId,
        /// The id the caller provided.
        provided: OutputAttemptId,
    },
    /// An operation referenced a character not bound to this session.
    CharacterNotBound {
        /// The unbound character.
        character: CharacterId,
    },
    /// The same character was bound twice.
    DuplicateBinding {
        /// The character that was already bound.
        character: CharacterId,
    },
    /// A card-instance replacement named a binding with no instance yet.
    ///
    /// Taking the first snapshot is `initialize_instance`'s job: a replacement
    /// cannot invent the provenance a snapshot must carry.
    CardInstanceMissing {
        /// The bound character that has no card instance.
        character: CharacterId,
    },
    /// A manual operation was invalid for the binding.
    InvalidManualOperation {
        /// The character the operation targeted.
        character: CharacterId,
        /// The typed reason.
        reason: ManualOpError,
    },
    /// A supplied snapshot could not be accepted as a branch point.
    InvalidBranchPoint {
        /// The typed reason.
        reason: InvalidBranchReason,
    },
    /// A relationship was recorded toward the character that owns it.
    ///
    /// A character has no relationship row about itself: the owner and the
    /// target are two different people by definition, and storing the degenerate
    /// case would give the lookup a row it cannot distinguish from a real one.
    RelationshipSelfReference {
        /// The character that tried to relate to itself.
        character: CharacterId,
    },
    /// A relationship was recorded toward a character with no binding.
    RelationshipTargetUnbound {
        /// The character doing the relating.
        owner: CharacterId,
        /// The unbound target.
        target: CharacterId,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::InvalidPhase { expected, actual } => {
                write!(f, "invalid phase: expected {expected:?}, was {actual:?}")
            }
            SessionError::OutputAlreadyActive { active_id } => {
                write!(
                    f,
                    "an output attempt is already active: {}",
                    active_id.as_str()
                )
            }
            SessionError::NoActiveOutput => write!(f, "no output attempt is active"),
            SessionError::OutputIdMismatch { expected, provided } => write!(
                f,
                "output id mismatch: active is {}, got {}",
                expected.as_str(),
                provided.as_str()
            ),
            SessionError::CharacterNotBound { character } => {
                write!(f, "character not bound to session: {}", character.as_str())
            }
            SessionError::DuplicateBinding { character } => {
                write!(
                    f,
                    "character already bound to session: {}",
                    character.as_str()
                )
            }
            SessionError::CardInstanceMissing { character } => {
                write!(
                    f,
                    "character {} has no card instance to replace",
                    character.as_str()
                )
            }
            SessionError::InvalidManualOperation { character, reason } => {
                write!(
                    f,
                    "invalid manual operation on {}: {reason:?}",
                    character.as_str()
                )
            }
            SessionError::InvalidBranchPoint { reason } => {
                write!(f, "invalid branch point: {reason:?}")
            }
            SessionError::RelationshipSelfReference { character } => {
                write!(
                    f,
                    "{} cannot hold a relationship toward itself",
                    character.as_str()
                )
            }
            SessionError::RelationshipTargetUnbound { owner, target } => {
                write!(
                    f,
                    "{} cannot relate to {}, which is not bound to this session",
                    owner.as_str(),
                    target.as_str()
                )
            }
        }
    }
}

impl std::error::Error for SessionError {}
