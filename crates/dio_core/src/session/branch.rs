//! Branch state/provenance contract.
//!
//! A [`SessionSnapshot`] captures a session's inheritable state at a point:
//! phase, per-character bindings (including their completed-turn counts, frozen
//! mode, manual state, and the metadata-only attempt ledger), and the
//! continuous-recording cursor. A branch is a new session that deep-copies a
//! snapshot and evolves independently.
//!
//! **Honest provenance:** B5a has no historical checkpoint store, so it can only
//! guarantee a snapshot taken from a live kernel (`kernel.snapshot()`) and
//! validate *self-consistency* + parent identity. It cannot prove that an
//! externally supplied snapshot is a genuine past state; [`BranchProvenance`]
//! records the *claimed* branch point as audit metadata, not a proof.

use serde::{Deserialize, Serialize};

use super::binding::CharacterBinding;
use super::error::{InvalidBranchReason, SessionError, SessionResult};
use super::ids::SessionId;
use super::phase::SessionPhase;
use super::recording::ContinuousRecordingState;

/// Provenance linking a branch to its parent and the claimed branch point.
///
/// `branch_point_label` is an optional caller-supplied audit marker; B5a does
/// not (and cannot) verify it describes a real historical state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchProvenance {
    /// The parent session this branch was derived from.
    pub parent: SessionId,
    /// An optional human/audit marker for the claimed branch point.
    pub branch_point_label: Option<String>,
}

/// An inheritable snapshot of a session's branch-relevant state.
///
/// Transient output state is intentionally excluded: a branch always starts
/// with no attempt in flight.
///
/// Only `PartialEq`, not `Eq`: the bindings may carry card instances, whose
/// cards are not `Eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    /// The session this snapshot was taken from (checked against the parent).
    pub source_session: SessionId,
    /// The display name at the branch point.
    pub display_name: String,
    /// The phase at the branch point.
    pub phase: SessionPhase,
    /// The bindings at the branch point, each carrying its own ledger.
    pub bindings: Vec<CharacterBinding>,
    /// The continuous-recording cursor at the branch point.
    pub recording: ContinuousRecordingState,
}

impl SessionSnapshot {
    /// Validate self-consistency and that this snapshot was taken from `parent`.
    ///
    /// This is the *only* honesty B5a can offer: it proves the snapshot is
    /// internally coherent and belongs to the named parent, **not** that it is a
    /// genuine historical checkpoint.
    pub fn validate_against(&self, parent: &SessionId) -> SessionResult<()> {
        if &self.source_session != parent {
            return Err(SessionError::InvalidBranchPoint {
                reason: InvalidBranchReason::ParentMismatch,
            });
        }
        for binding in &self.bindings {
            if !binding.manual_is_consistent() {
                return Err(SessionError::InvalidBranchPoint {
                    reason: InvalidBranchReason::ManualModeInconsistent {
                        character: binding.character.clone(),
                    },
                });
            }
        }
        for binding in &self.bindings {
            for record in &binding.attempts {
                let owner_bound = self.bindings.iter().any(|b| b.character == record.owner);
                if !owner_bound {
                    return Err(SessionError::InvalidBranchPoint {
                        reason: InvalidBranchReason::UnknownAttemptOwner {
                            character: record.owner.clone(),
                        },
                    });
                }
            }
        }
        Ok(())
    }
}
