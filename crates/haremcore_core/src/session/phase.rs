//! Session lifecycle phase.
//!
//! A session begins in [`SessionPhase::Prewarm`] (user-editable simulated
//! history) and performs exactly one explicit transition into
//! [`SessionPhase::Active`] (formal, model-driven conversation). Ordinary
//! `Active -> Prewarm` is unsupported; only branch/snapshot construction may
//! produce a `Prewarm`-phased session from inherited state.

use serde::{Deserialize, Serialize};

/// The two session phases. Closed set: there is no third phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionPhase {
    /// Editable pre-conversation authoring: user dialogue, authored character
    /// dialogue, narration, and record ordering. Advances no turn and consumes
    /// no cold start.
    Prewarm,
    /// Formal, model-driven conversation.
    Active,
}
