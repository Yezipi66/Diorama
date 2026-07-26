//! Minimal continuous chapter-recording cursor.
//!
//! B5a implements only the slice of chapter recording a branch must inherit: a
//! typed cursor that is either off or pointing at a target chapter node. The
//! 3-level node tree, record→node assignment, unique-ownership conflict
//! validation, the starting-record selection, multi-selection preview, and
//! record moving all belong to a dedicated chapter/record task.
//!
//! Modelling this as a typed state (rather than a `bool` + `Option`) makes the
//! invalid combinations `active && target == None` and `!active && target.is_some()`
//! unrepresentable.

use serde::{Deserialize, Serialize};

use super::ids::ChapterNodeId;

/// The continuous-recording cursor state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContinuousRecordingState {
    /// Not recording.
    Inactive,
    /// Recording into `target`. The starting-record identity and the actual
    /// record→node assignment are owned by the future chapter task, not B5a.
    Active {
        /// The chapter node subsequent records are routed to.
        target: ChapterNodeId,
    },
}

impl ContinuousRecordingState {
    /// Whether recording is currently active.
    pub fn is_active(&self) -> bool {
        matches!(self, ContinuousRecordingState::Active { .. })
    }

    /// The current target node, if recording.
    pub fn target(&self) -> Option<&ChapterNodeId> {
        match self {
            ContinuousRecordingState::Active { target } => Some(target),
            ContinuousRecordingState::Inactive => None,
        }
    }
}
