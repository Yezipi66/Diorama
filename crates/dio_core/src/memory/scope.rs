//! Target ownership scope for Character Memory (B6aR).
//!
//! [`CharacterMemoryScope`] is the single authoritative target-ownership
//! boundary: exactly one Character Memory fact-space namespace for one
//! [`CharacterId`] inside one [`SessionId`]. It replaces bare `CharacterId`
//! ownership so the *same* character in different Sessions never shares Memory,
//! and a new Session inherits nothing.
//!
//! It represents **only** a Memory fact-space boundary. It is **not** Session
//! lifecycle, Session existence, Prewarm/Active state, Cold Start state, Session
//! persistence, or Scene memory.
//!
//! It is deliberately kept separate from [`super::source::SourceRef`]:
//! `SourceRef` records which Session / [`crate::session::OutputAttemptId`] /
//! speaking character *produced* source material, whereas
//! `CharacterMemoryScope` records *where* the resulting Proposal/Memory belongs.
//! During hot-start migration the two Sessions differ; the target scope is never
//! derived from `SourceRef.session`.

use serde::{Deserialize, Serialize};

use crate::session::{CharacterId, SessionId};

/// The authoritative target ownership boundary for one Character Memory
/// namespace: one character inside one Session fact space.
///
/// Serializes to a nested shape:
///
/// ```json
/// { "session": "session-a", "character": "character-alice" }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CharacterMemoryScope {
    /// The Session fact space that owns the Memory.
    pub session: SessionId,
    /// The single internal character owner within that Session.
    pub character: CharacterId,
}

impl CharacterMemoryScope {
    /// Build a scope from an explicit target Session and character owner.
    pub fn new(session: SessionId, character: CharacterId) -> Self {
        Self { session, character }
    }

    /// The owning Session fact space.
    pub fn session(&self) -> &SessionId {
        &self.session
    }

    /// The owning character within the Session.
    pub fn character(&self) -> &CharacterId {
        &self.character
    }
}
