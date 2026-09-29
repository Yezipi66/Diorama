//! Role-world: one character's own understanding of the world's rules.
//!
//! # What it is
//!
//! A conclusion the character drew, not an observation about them.
//!
//! `CharacterState` answers "where is this person and how are they". A role-world
//! answers "what has this person worked out about how the world runs". The first
//! is a fact any observer in the room would agree on; the second is a reading,
//! and it may be wrong. That difference is the whole reason this is a separate
//! type instead of three more columns: putting an opinion next to the
//! coordinates would make the two indistinguishable to every reader.
//!
//! # Generated from the lorebook, and not the same thing
//!
//! A role-world is *derived* from the lorebook plus what this character has
//! lived, which is what makes it a character's rather than the world's. Two
//! people in one room can read the same rule and draw opposite conclusions, and
//! both are behaving correctly — that disagreement is the character.
//!
//! Because it is derived, it cannot contradict its own source without the
//! source changing under it, and there is nothing to arbitrate between them at
//! read time. The precedence rule — the lorebook wins — applies to *rendering*:
//! when both are in the prompt, the rules come first and the character's
//! understanding reads as their reading of them.
//!
//! # No history
//!
//! Each regeneration overwrites. What the character used to believe is a fact
//! about the past, and the memory system already holds the events it was
//! derived from — a second copy here would be a history nothing queries, and
//! one that could disagree with the memories behind it.

use std::fmt;

use serde::{Deserialize, Serialize};

use dio_core::session::{CharacterId, SessionId};

/// Where a character's current understanding came from.
///
/// Recorded so an operator can tell an opinion the model drew from one the user
/// typed, and so a periodic regeneration is distinguishable from a first one
/// when reading a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleWorldSource {
    /// The first understanding, formed at the session's first evaluation.
    Initial,
    /// A scheduled regeneration.
    Periodic,
    /// Written by the user, which no automatic pass overwrites.
    Manual,
}

impl fmt::Display for RoleWorldSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Initial => write!(f, "initial"),
            Self::Periodic => write!(f, "periodic"),
            Self::Manual => write!(f, "manual"),
        }
    }
}

/// A character's current understanding of the world's rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleWorld {
    /// Whose understanding this is.
    pub character: CharacterId,
    /// The session it was formed in. Part of the identity, not incidental: the
    /// same character in another story has lived another life.
    pub session: SessionId,
    /// The reading itself, in the character's voice. Short by design — this is
    /// rendered every turn, and a summary that grew without bound would turn
    /// into the very prose the lorebook avoids.
    pub content: String,
    /// How many times this understanding has been written. The store's to
    /// advance, never the caller's.
    pub version: u64,
    /// What produced this reading.
    pub source: RoleWorldSource,
    /// When it was written, as epoch milliseconds.
    pub generated_at: i64,
}

impl RoleWorld {
    /// Whether this reading says anything.
    ///
    /// The distinction it preserves: a character who has formed no view reads as
    /// **absent**, while blank text is the engine asserting a view nobody holds.
    /// Only the first is a state a caller can act on.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.content.trim().is_empty()
    }
}

/// Why a role-world operation could not be performed.
///
/// ⭐ Bilingual-ready: `Display` output reaches a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleWorldError {
    /// A write with nothing in it.
    Empty,
    /// The store failed.
    Store(String),
}

impl fmt::Display for RoleWorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "这个角色还没有对世界形成任何看法"),
            Self::Store(e) => write!(f, "角色立场存储失败：{e}"),
        }
    }
}

impl std::error::Error for RoleWorldError {}

impl From<RoleWorldError> for String {
    fn from(e: RoleWorldError) -> Self {
        e.to_string()
    }
}

/// Persistence for per-character readings of the world.
///
/// ⭐ Keyed by `(session, character)`, unlike [`crate::lorebook::LorebookStore`]
/// which is keyed by nothing. Both choices are the same reasoning applied in
/// opposite directions: the world's rules are shared, and a character's reading
/// of them is not — it is a product of what happened to that character, in that
/// story. Keying this by character alone would let one story's conclusions
/// answer for another.
pub trait RoleWorldStore {
    /// The character's current understanding, or `None` if none has been formed.
    fn read_role_world(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<RoleWorld>, RoleWorldError>;

    /// Record `content` as the character's current understanding.
    ///
    /// Overwrites and advances the version. Atomic, and the version number is
    /// the store's to hand out.
    fn write_role_world(
        &self,
        session: &SessionId,
        character: &CharacterId,
        content: &str,
        source: RoleWorldSource,
        generated_at: i64,
    ) -> Result<RoleWorld, RoleWorldError>;
}

/// Persistence for the round count toward a character's next reading.
///
/// ⭐ Lives here rather than in the app crate for the only reason that matters:
/// the SQLite implementation is in `dio_store`, which cannot depend on
/// `dio_app`. A trait the store cannot name is a trait the store cannot
/// implement.
///
/// ⭐ And it reuses the existing `divergence_counters` table — `(session,
/// character, field)` with `field` pinned to [`COUNTER_FIELD`] — rather than
/// adding a third table for a per-character integer. That table is already the
/// home of exactly this shape of data, and a new table would be a second place
/// a round count lives.
pub trait RoleWorldCounterStore {
    /// The stored count, or `None` when this character has never been counted.
    ///
    /// `None` and `Some(0)` are different: the first means "this character has
    /// not been here", the second means "here, and the interval was just
    /// closed". Restoring one as the other would push the first reading a whole
    /// interval later for a character who was counted from the start.
    fn load_role_world_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<u32>, String>;

    /// Store `count` for `character`.
    fn store_role_world_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
        count: u32,
    ) -> Result<(), String>;
}

/// The `divergence_counters.field` value role-world counts are stored under.
///
/// A namespace, not a name: that table is shared with per-field divergence
/// counts, so the value has to be one no card field can collide with.
pub const COUNTER_FIELD: &str = "role_world";
