//! The lorebook: the world's own rules, and the chain of versions they have
//! been through.
//!
//! # What this is
//!
//! A lorebook is **one world's canon**, shared. It is not per character, not
//! per session, and not per scene: two people standing in the same room are
//! reading the same laws, and a design that made the rules depend on who was
//! asking would make them different laws in the same room. The chain
//! consequently has no character key anywhere in it, which is why
//! [`LorebookStore::read_lorebook`] takes no `CharacterId`.
//!
//! # Canon and rules
//!
//! Two fields, and the split is the design:
//!
//! - [`Lorebook::canon`] is the baseline every character is expected to know.
//!   It is *not* a summary of the setting; it is the part that is true for
//!   everyone at all times, and it overrides the model's own knowledge of how
//!   the world works. A world written to resemble reality would not need it.
//! - [`Lorebook::rules`] is optional detail that is true but not everyone has a
//!   reason to hold it.
//!
//! Canon **overrides** rather than supplements, and the distinction is not
//! cosmetic. Given "Wei is on the brink of destruction" the model already knows the Three Kingdoms
//! ended differently; a lorebook that merely adds to its knowledge is a
//! suggestion it will average with the wrong one. The caller renders canon as a
//! replacement, not as an aside — see the callers in `dio_app::chat`.
//!
//! # Why a version chain
//!
//! The same shape as a character card's, and for the same reason: an author who
//! rewrites the world's rules needs to be able to see what changed and to put
//! it back. The chain is append-only for the same reason a card's is — a
//! rollback that deleted what it reverted would leave "what did we change our
//! minds about" unanswerable.
//!
//! What the lorebook does **not** share with a card is its lifecycle. A card is
//! authored once and then revised by its owner; a lorebook is revised by the
//! author, and a character in it has no standing to change it at all. That
//! restriction is enforced above this module — nothing here can tell an
//! author's edit from a character's, because by the time a version is being
//! written the question has already been answered.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The world's rules as they stand at one version.
///
/// Bilingual-ready: `canon` and `rules` are rendered into the prompt under
/// both-language headings by the caller, so the field names themselves are
/// internal and carry no user-visible text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lorebook {
    /// The baseline every character shares. Overrides the model's own
    /// knowledge of the world; see the module docs for why that matters.
    pub canon: String,
    /// Optional detail that is true but not universally held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
}

impl Lorebook {
    /// A lorebook with no detail beyond its canon.
    ///
    /// Bilingual-ready: the refusal string below is user-visible, so it is
    /// written to be translatable and kept in one place.
    #[must_use]
    pub fn new(canon: impl Into<String>) -> Self {
        Self {
            canon: canon.into(),
            rules: None,
        }
    }

    /// Whether this lorebook says anything at all.
    ///
    /// The distinction this preserves: a world nobody has written yet is
    /// **absent**, while a world whose canon is the empty string was written
    /// and says nothing. Collapsing them would make "the author has not started"
    /// indistinguishable from "the author deliberately wrote a blank world", and
    /// only the first is a state a caller can do something about.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.canon.trim().is_empty() && self.rules.as_deref().unwrap_or_default().trim().is_empty()
    }
}

/// One version of the lorebook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreRevision {
    /// Position in the world's single line of versions, from 0.
    pub version: u64,
    /// The version this one replaced. `None` only for version 0.
    pub parent: Option<u64>,
    /// The world's rules as they read at this version.
    pub lore: Lorebook,
    /// Why this version exists, in the author's own words.
    pub reason: String,
    /// When it was recorded, as epoch milliseconds.
    pub recorded_at: i64,
}

impl LoreRevision {
    /// The first version: the lorebook as authored, with no parent and no
    /// reason beyond "this is how the world was written".
    ///
    /// Recorded rather than implied so that "restore the world as authored" is
    /// expressible — it is the same reasoning as a card's baseline.
    #[must_use]
    pub fn initial(lore: Lorebook, recorded_at: i64) -> Self {
        Self {
            version: 0,
            parent: None,
            lore,
            reason: "as authored".to_owned(),
            recorded_at,
        }
    }
}

/// Why a lorebook operation could not be performed.
///
/// Bilingual-ready: `Display` output reaches a user, so each message names
/// the situation rather than the mechanism.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoreError {
    /// No lorebook has been written yet.
    NoLorebook,
    /// A rollback named a version the chain does not have.
    NoSuchVersion(u64),
    /// The write would have left two versions claiming to be current.
    BrokenChain {
        version: u64,
        parent: Option<u64>,
        head: Option<u64>,
    },
    /// The lorebook says nothing.
    Empty,
    /// The store failed.
    Store(String),
}

impl fmt::Display for LoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLorebook => write!(f, "这个项目还没有设定集"),
            Self::NoSuchVersion(v) => write!(f, "设定集里没有第 {v} 版"),
            Self::BrokenChain {
                version,
                parent,
                head,
            } => write!(
                f,
                "设定集第 {version} 版声明的上一版是 {parent:?}，但当前版本是 {head:?}：\
                 设定集的版本是一条线，分叉之后「哪一版是当前」就没有答案"
            ),
            Self::Empty => write!(f, "设定集是空的"),
            Self::Store(e) => write!(f, "设定集存储失败：{e}"),
        }
    }
}

impl std::error::Error for LoreError {}

impl From<LoreError> for String {
    fn from(e: LoreError) -> Self {
        e.to_string()
    }
}

/// Persistence for the world's own version chain.
///
/// Every method is **global to the world**, and deliberately takes no
/// character. A signature that accepted a `CharacterId` would invite a store
/// keyed by character, and the per-character chains it produced would all pass a
/// test written against one of them while giving two people in one room
/// different laws.
use dio_core::session::SessionId;

/// The reserved character for a session-wide replay.
///
/// Not a valid character id — ids are `char_NNNNNNNN` — so no real actor can
/// collide with it, and a caller cannot accidentally target it by mistyping.
pub const REPLAY_ALL: &str = "*";

pub trait LorebookStore {
    /// The current version of the world's rules.
    ///
    /// [`LoreError::NoLorebook`] when nothing has been written, which is a
    /// state rather than a failure.
    fn read_lorebook(&self) -> Result<Lorebook, LoreError>;

    /// One version by number, or `Ok(None)` if the chain does not reach it.
    fn read_lorebook_version(&self, version: u64) -> Result<Option<Lorebook>, LoreError>;

    /// Every version, oldest first.
    fn load_lore_revisions(&self) -> Result<Vec<LoreRevision>, LoreError>;

    /// Append `lore` as the next version and persist it.
    ///
    /// Atomic, and the version number is the store's to hand out — a caller
    /// that chose its own could collide with an existing one, and a rollback
    /// that guessed would silently become a no-op.
    fn write_lorebook(
        &self,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError>;

    /// Append a version restoring `target`, keeping the version it replaces.
    /// Arm a one-shot replay of the world into `session`'s next turn.
    ///
    /// The signature takes no owner. That is not an oversight to be fixed by
    /// a later caller who happens to have one — it is the point: the plan puts
    /// the permission decision and the write in one step, and the existing
    /// marker mechanism in `chat_tools` already rebinds the authoriser from the
    /// caller's context rather than from anything the text carries. A lorebook
    /// author is the person holding the project, not a character in it, so this
    /// is a user command rather than a tool, and the user is the authority.
    /// `character` is required: there is no "everyone" shorthand here, and
    /// the reserved value `'*'` is what the session-wide caller passes. A
    /// default that guessed "all characters on stage" would have to keep being
    /// correct as a cast grows, and a guess that silently succeeds is worse
    /// than one that refuses.
    ///
    /// `payload` is `None` to inject the lorebook as it stands, or `Some(text)`
    /// to inject exactly that for one turn. `Some("")` is refused by the caller
    /// rather than stored — an empty injection is indistinguishable from none.
    fn arm_lore_replay(
        &self,
        session: &SessionId,
        character: &str,
        payload: Option<&str>,
        armed_at: i64,
    ) -> Result<(), LoreError>;

    /// Take the replay flag for `session`, removing it.
    ///
    /// Returns `true` when a flag was armed. The removal is part of the read
    /// rather than a separate call so that "armed" and "already spent" cannot
    /// The return has three states, and they are not decoration:
    /// `None` means nothing was armed, `Some(None)` means "inject the
    /// lorebook", `Some(Some(text))` means "inject exactly this". Collapsing
    /// the two `Some`s into one would make "replay the world" and "inject
    /// nothing" the same call, which is the failure a caller cannot detect.
    ///
    /// Falls back to the session-wide `'*'` row when `character` has none, so a
    /// caller does not need two calls to cover both grains.
    ///
    /// drift: a caller that armed and then failed to clear would replay the
    /// world on every later turn, which is the opposite of what was asked for
    /// and costs tokens silently.
    fn take_lore_replay(
        &self,
        session: &SessionId,
        character: &str,
    ) -> Result<Option<Option<String>>, LoreError>;

    fn rollback_lorebook(
        &self,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError>;
}
