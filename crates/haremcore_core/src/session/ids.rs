//! Identity newtypes and the injected ID source for the B5a session kernel.
//!
//! Every runtime identity is a distinct newtype so a character key can never be
//! confused with a session id, an output-attempt id, a display name, or a
//! narrator marker at the type level. [`CharacterId`] is the real identity
//! boundary for characters; the authoring-time [`crate::character_card::CharacterCard`]
//! keeps its `character_id: String`, and conversion happens only at this
//! boundary (`from_card` / `new` in, `as_str` out).
//!
//! [`ChapterNodeId`] is a **reference-only** newtype: B5a stores a chapter-node
//! id supplied by the future chapter task but never mints one, so it is
//! deliberately absent from [`IdSource`].

use serde::{Deserialize, Serialize};

use crate::character_card::CharacterCard;

/// System-generated, stable internal session identity.
///
/// It exists for audit, provenance, management, branching, and future
/// persistence; it is never sent to a Provider merely because it exists.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId(String);

impl SessionId {
    /// Wrap a raw string as a session id (system/persistence use).
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// System-generated identity of a single output attempt.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OutputAttemptId(String);

impl OutputAttemptId {
    /// Wrap a raw string as an output-attempt id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The real character identity boundary.
///
/// Constructed from the card key on the way in and read back as `&str` on the
/// way out; the card's `character_id` representation stays `String`, so if it
/// later becomes its own newtype only these constructors change.
///
/// There is deliberately **no** narrator constructor: the narrator is a system
/// speaker with no binding and no turn, and can never be represented as a
/// `CharacterId`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CharacterId(String);

impl CharacterId {
    /// Wrap a raw character key.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Derive the id from a card's `character_id` (the single conversion path).
    pub fn from_card(card: &CharacterCard) -> Self {
        Self(card.character_id.clone())
    }

    /// Borrow the underlying key (used when matching against `card.character_id`).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Reference to a chapter-recording node owned by the future chapter task.
///
/// B5a only *references* this id (as a continuous-recording target); it never
/// creates chapter nodes, which is why [`IdSource`] cannot mint one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChapterNodeId(String);

impl ChapterNodeId {
    /// Wrap a raw chapter-node id supplied by the chapter task.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Injected source of system-generated ids.
///
/// The kernel never invents identity inline; it asks an `IdSource`, so ids are
/// system-generated *and* deterministic under test. It mints only the ids B5a
/// owns — sessions and output attempts — and deliberately **not** chapter-node
/// ids (§7 of the plan).
pub trait IdSource {
    /// Produce the next unique session id.
    fn next_session(&mut self) -> SessionId;

    /// Produce the next unique output-attempt id.
    fn next_output(&mut self) -> OutputAttemptId;
}

/// Deterministic sequential [`IdSource`] (no `uuid` dependency, reproducible
/// under test). Ids are `"{prefix}S-{n}"` / `"{prefix}O-{n}"`.
#[derive(Debug, Clone, Default)]
pub struct SequentialIds {
    prefix: String,
    session: u64,
    output: u64,
}

impl SequentialIds {
    /// A source with no prefix.
    pub fn new() -> Self {
        Self::default()
    }

    /// A source whose ids are prefixed (useful to keep parent/branch ids
    /// distinct in a deterministic test).
    pub fn with_prefix(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            session: 0,
            output: 0,
        }
    }
}

impl IdSource for SequentialIds {
    fn next_session(&mut self) -> SessionId {
        self.session += 1;
        SessionId::new(format!("{}S-{}", self.prefix, self.session))
    }

    fn next_output(&mut self) -> OutputAttemptId {
        self.output += 1;
        OutputAttemptId::new(format!("{}O-{}", self.prefix, self.output))
    }
}
