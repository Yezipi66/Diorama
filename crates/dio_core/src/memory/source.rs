//! Source-Turn provenance, the trusted completed-turn trigger, and the
//! authoritative knowledge-visibility input (DP1, §3, §4b).
//!
//! Provenance reuses the **current authoritative runtime identities** from B5a —
//! [`SessionId`], [`OutputAttemptId`], and the source/speaking [`CharacterId`].
//! `OutputAttemptId` is the current finest-grained source identity (DP1). There
//! is deliberately **no** `ChapterNodeId`: chapter recording is an optional
//! *organizational* layer, not the authoritative source-record layer. When a
//! future record layer defines a real `SourceRecordId` (and possibly
//! `SourceRange`), B6 may extend provenance — B6a does not invent it now.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::session::{CharacterId, OutputAttemptId, SessionId};

/// A single source-Turn provenance reference (DP1).
///
/// Ordered/hashable so it can key the batch source set and the per-source
/// visibility map.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceRef {
    /// The session the source Turn belongs to.
    pub session: SessionId,
    /// The finest-grained current source identity (the completed attempt).
    pub attempt: OutputAttemptId,
    /// The source/speaking character of that Turn.
    pub speaker: CharacterId,
}

impl SourceRef {
    /// Build a source reference from its three authoritative identities.
    pub fn new(session: SessionId, attempt: OutputAttemptId, speaker: CharacterId) -> Self {
        Self {
            session,
            attempt,
            speaker,
        }
    }
}

/// A **trusted** completed-turn trigger supplied by the upstream runner (§4b).
///
/// The upstream runner observes B5a completed outputs and constructs this
/// trigger **after** B5a completion validation. The type carries **no**
/// `OutputOutcome`: B6a does not receive or re-check an outcome, and a
/// `Failed`/`Interrupted`/`UserStopped` attempt cannot be turned into a
/// `CompletedTurnTrigger` at that boundary, so a non-completed attempt is
/// unrepresentable as a normal Recorder source.
///
/// **Trust is a boundary contract, not a proof (M3):** correctness depends on
/// the trusted runner having validated completion. The missing outcome field is
/// a type-shape guard — it is **not** a claim that the trigger is
/// cryptographically or universally unforgeable. B6a adds no `SessionKernel`
/// monitoring, `AttemptRecord` lookup, scheduling, or outcome validation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CompletedTurnTrigger {
    /// The session the completed Turn belongs to.
    pub session: SessionId,
    /// The completed attempt's id.
    pub attempt: OutputAttemptId,
    /// The completed-turn speaker (validated upstream).
    pub speaker: CharacterId,
}

impl CompletedTurnTrigger {
    /// Build a trusted completed-turn trigger (upstream-runner responsibility).
    pub fn new(session: SessionId, attempt: OutputAttemptId, speaker: CharacterId) -> Self {
        Self {
            session,
            attempt,
            speaker,
        }
    }

    /// The 1:1 [`SourceRef`] this trigger maps to (§1).
    pub fn source_ref(&self) -> SourceRef {
        SourceRef::new(
            self.session.clone(),
            self.attempt.clone(),
            self.speaker.clone(),
        )
    }
}

/// The authoritative knowledge-visibility input for one source (§3).
///
/// This is a **consumed fact** (like B4's cold-start runtime): B6a never infers
/// visibility from session participants, display names, UI, or Recorder
/// reasoning. `visible_to` is the set of internal character ids authorized to
/// *know* this source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeVisibility {
    /// The source the visibility applies to.
    pub source: SourceRef,
    /// The internal character ids authorized to know this source.
    pub visible_to: BTreeSet<CharacterId>,
}

impl KnowledgeVisibility {
    /// Build a knowledge-visibility fact for a source.
    pub fn new(source: SourceRef, visible_to: BTreeSet<CharacterId>) -> Self {
        Self { source, visible_to }
    }
}
