//! The lorebook: the world's own rules, as chapters and entries, and the chain
//! of versions they have been through.
//!
//! # What this is
//!
//! A lorebook is **one world's canon**. A world is a session: each session has
//! its own chain and its own entry switches, and two worlds do not read each
//! other's rules — the page calls them worlds, and a canon that could not be
//! told apart per world would make "世界设定" a lie.
//!
//! It is still **not per character and not per scene**: two people standing in
//! the same room read the same laws, and a design that made the rules depend on
//! who was asking would make them different laws in the same room. The chain
//! consequently has no character key anywhere in it, which is why
//! [`LorebookStore::read_lorebook`] takes a [`SessionId`] and no `CharacterId`.
//!
//! # Chapters and entries
//!
//! [`Lorebook`] is a list of [`Chapter`]s, each a titled list of
//! [`LoreEntry`]s. The split is not cosmetic:
//!
//! - A **chapter** is how the author organises the world. "地理", "势力",
//!   "禁忌" are questions, not content, and an author writing a second one
//!   should not have to restate the first.
//! - An **entry** is one rule, with the words that trigger it. `keys` is the
//!   retrieval surface — what a later matching pass looks for — and `content`
//!   is what it would be told.
//!
//! Chapters are **not** consulted at injection time. This layer renders every
//! enabled entry; deciding *which* ones a turn is about is a matching policy
//! that lives above it and does not exist yet. That is why
//! [`Lorebook::is_empty`] asks about entries and not about titles: a chapter
//! with no entries says nothing, however good its name is.
//!
//! # `enabled` is runtime state, and not part of the chain
//!
//! An entry carries an [`LoreEntry::enabled`] flag, and it means exactly one
//! thing: **is this entry injected**. It is read by every injection pass and
//! ignored by every query — [`LorebookStore::read_lorebook`] returns the world
//! as written, entries off and on, because a reader that hid disabled entries
//! could not tell "the author turned this off" from "it was never written".
//!
//! The flag is deliberately **not** stored in the version chain. Toggling an
//! entry is not an edit to the world: nothing was rewritten, and a version
//! recorded for it would put "author toggled 地理 off" beside "author rewrote
//! 地理" in the one list that answers "what did we change our minds about".
//! Instead it is a runtime override keyed by entry id, held by
//! [`EnabledOverrideStore`] — a separate table with its own writer, which is
//! why this crate declares the trait and `dio_store` implements it.
//!
//! That split is also why entry ids have to be stable across versions. A
//! toggle names an entry, not a version of it; an id that moved when the prose
//! did would leave the override pointing at nothing, or worse at a different
//! entry. [`Lorebook::entry`] is the lookup, and [`Lorebook::set_enabled`] is
//! the change — neither goes through a revision.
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

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// The world's rules as they stand at one version.
///
/// Bilingual-ready: chapters and entries are rendered into the prompt by the
/// caller, so the field names themselves are internal and carry no
/// user-visible text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lorebook {
    /// The chapters, in the order the author wrote them.
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

impl Lorebook {
    /// A lorebook with no chapters at all.
    #[must_use]
    pub fn new() -> Self {
        Self {
            chapters: Vec::new(),
        }
    }

    /// A lorebook holding one entry under an untitled chapter.
    ///
    /// The convenience constructor for the two writers that have a single rule
    /// and no structure to give it — `lore set --text` and the world page's
    /// save. It is deliberately the *only* convenience here: a caller that
    /// wants chapters has to say so, because a default chapter title would be
    /// prose the author never wrote.
    #[must_use]
    pub fn with_entry(entry: LoreEntry) -> Self {
        Self {
            chapters: vec![Chapter {
                id: entry.id.clone(),
                title: String::new(),
                entries: vec![entry],
            }],
        }
    }

    /// One entry by id, wherever it sits in the chapter tree.
    #[must_use]
    pub fn entry(&self, id: &str) -> Option<&LoreEntry> {
        self.chapters
            .iter()
            .find_map(|c| c.entries.iter().find(|e| e.id == id))
    }

    /// One entry by id, mutably.
    fn entry_mut(&mut self, id: &str) -> Option<&mut LoreEntry> {
        self.chapters
            .iter_mut()
            .find_map(|c| c.entries.iter_mut().find(|e| e.id == id))
    }

    /// Every entry, in chapter order then entry order.
    ///
    /// Flattened rather than nested because every consumer of the world — the
    /// injector, the page, a later matching pass — reads it as one list. The
    /// chapters still exist for the author and for the page's outline; this
    /// iterator is what a renderer that has no use for the grouping asks for.
    pub fn entries(&self) -> impl Iterator<Item = &LoreEntry> {
        self.chapters.iter().flat_map(|c| c.entries.iter())
    }

    /// Whether this lorebook says anything at all.
    ///
    /// The distinction this preserves: a world nobody has written yet is
    /// **absent**, while a world whose entries are all blank was written and
    /// says nothing. Collapsing them would make "the author has not started"
    /// indistinguishable from "the author deliberately wrote a blank world",
    /// and only the first is a state a caller can do something about.
    ///
    /// It asks about entries and not about chapters. A chapter with no entries
    /// contributes nothing to a prompt, so counting it would make a book of
    /// empty headings look like a world. An entry with content counts even when
    /// its name is blank — content is what the model is told, and a rule with no
    /// heading is still a rule.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries().all(|e| e.content.trim().is_empty())
    }

    /// Flip one entry's runtime switch.
    ///
    /// The change is made in place on the in-memory value and is *not* a
    /// version: the caller persists it through [`EnabledOverrideStore`]. This
    /// method exists so a caller never has to reach into the chapter tree to
    /// find the entry, and so the one place that mutates `enabled` is the place
    /// that documents why it is not history.
    ///
    /// Returns whether an entry with that id existed. An unknown id is not an
    /// error — a stale id from a deleted entry is a toggle that has nothing to
    /// toggle — but it is not a silent success either.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        match self.entry_mut(id) {
            Some(e) => {
                e.enabled = enabled;
                true
            }
            None => false,
        }
    }

    /// Read the effective `enabled` of every entry, applying `overrides`.
    ///
    /// `overrides` is the persisted runtime map (entry id → enabled). An entry
    /// with no override is **on**, which is why the map holds only the entries
    /// someone has turned off or back on: a book nobody has touched reads as
    /// entirely enabled, and a migration that seeded a row per entry would be
    /// writing a fact nobody asserted.
    #[must_use]
    pub fn effective_enabled(&self, overrides: &HashMap<String, bool>) -> Vec<(String, bool)> {
        self.entries()
            .map(|e| {
                let on = overrides.get(&e.id).copied().unwrap_or(true);
                (e.id.clone(), on)
            })
            .collect()
    }

    /// The entries that should be injected, given the persisted overrides.
    ///
    /// This is the whole of the `enabled` policy, in one place: filtering here
    /// means no caller can inject a disabled entry by forgetting to ask, and
    /// no caller can hide a disabled entry from a *query* by reusing it. A
    /// query wants [`Lorebook::entries`]; an injection wants this.
    pub fn enabled_entries<'a>(
        &'a self,
        overrides: &'a HashMap<String, bool>,
    ) -> impl Iterator<Item = &'a LoreEntry> + 'a {
        self.entries()
            .filter(|e| overrides.get(&e.id).copied().unwrap_or(true))
    }
}

impl Default for Lorebook {
    fn default() -> Self {
        Self::new()
    }
}

/// One chapter: a titled group of entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Stable within the book, and unique among its siblings' entries.
    ///
    /// The chapter id is not shown to the model and is not used to match
    /// anything. It exists so the page can address a chapter — collapse it,
    /// rename it, delete it — without parsing its title, and so an entry's id
    /// can be scoped to it without inventing a second global counter.
    pub id: String,
    /// The chapter's own heading, in the author's words.
    ///
    /// May be empty: a single-chapter book written through
    /// [`Lorebook::with_entry`] has no title to give, and forcing one would be
    /// prose the author never wrote.
    #[serde(default)]
    pub title: String,
    /// The entries, in the order the author wrote them.
    #[serde(default)]
    pub entries: Vec<LoreEntry>,
}

/// One rule of the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreEntry {
    /// Stable across versions, and unique within the book.
    ///
    /// The stability is the point, not a convenience: [`LoreEntry::enabled`] is
    /// a runtime override keyed by this id, so an id that changed when the
    /// prose did would leave the override addressing nothing. Callers writing a
    /// new version must carry the id over for an entry they are editing.
    pub id: String,
    /// What the rule is called. Rendered as a heading, never matched on.
    pub name: String,
    /// The rule itself, in the author's words.
    pub content: String,
    /// The words that should bring this entry to mind.
    ///
    /// A retrieval surface, not a condition. Nothing in this crate consults it:
    /// the current policy injects every enabled entry, and a later matching
    /// pass will read this list to decide which of them a turn is about. It is
    /// stored now so that pass does not have to be invented alongside the
    /// storage.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Whether this entry is injected.
    ///
    /// Runtime state, **not** versioned: see the module docs. Default `true`,
    /// so an entry read from a store that predates the flag is on rather than
    /// silently dropped.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

impl LoreEntry {
    /// One entry.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
        keys: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            content: content.into(),
            keys,
            enabled: true,
        }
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
/// Every method is **scoped to one world (session)**, and deliberately takes no
/// character. The session is an explicit parameter rather than a second store:
/// a caller that had to remember which world a handle belonged to could write
/// into the wrong one, and the mistake would look like a successful save.
/// A signature that accepted a `CharacterId` would invite a store keyed by
/// character, and the per-character chains it produced would all pass a test
/// written against one of them while giving two people in one room different
/// laws.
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
    ///
    /// Returns **every** entry, enabled or not. `enabled` decides what is
    /// injected, not what exists; a reader that filtered here would make a
    /// disabled entry indistinguishable from a deleted one, and the page could
    /// no longer offer to turn it back on.
    fn read_lorebook(&self, session: &SessionId) -> Result<Lorebook, LoreError>;

    /// One version by number, or `Ok(None)` if the chain does not reach it.
    fn read_lorebook_version(
        &self,
        session: &SessionId,
        version: u64,
    ) -> Result<Option<Lorebook>, LoreError>;

    /// Every version, oldest first.
    fn load_lore_revisions(&self, session: &SessionId) -> Result<Vec<LoreRevision>, LoreError>;

    /// Append `lore` as the next version and persist it.
    ///
    /// Atomic, and the version number is the store's to hand out — a caller
    /// that chose its own could collide with an existing one, and a rollback
    /// that guessed would silently become a no-op.
    fn write_lorebook(
        &self,
        session: &SessionId,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError>;

    /// Append a version restoring `target`, keeping the version it replaces.
    /// Arm a one-shot replay of the world into `session`'s next turn.
    ///
    /// The signature takes no owner. That is not an oversight to be fixed by a
    /// later caller who happens to have one — it is the point: the plan puts
    /// the permission decision and the write in one step, and the existing
    /// marker mechanism in `chat_tools` already rebinds the authoriser from the
    /// caller's context rather than from anything the text carries. A lorebook
    /// author is the person holding the project, not a character in it, so this
    /// is a user command rather than a tool, and the user is the authority.
    /// `character` is required: there is no "everyone" shorthand here, and the
    /// reserved value `'*'` is what the session-wide caller passes. A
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
        session: &SessionId,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError>;
}

/// Persistence for the runtime `enabled` overrides.
///
/// # Why this is a separate trait from [`LorebookStore`]
///
/// Because it is a separate *kind* of fact, and mixing them would put two
/// answers in one place.
///
/// A revision says "the world was edited". An override says "the author does
/// not want this entry read right now". The first is history: append-only,
/// versioned, reversible by appending. The second is present tense: one value
/// per entry, overwritten on every toggle, with no past worth keeping — a
/// log of every time someone switched an entry off would be a history of
/// clicks, and it would grow without bound beside a chain that exists to answer
/// questions.
///
/// The consequence is the reason for the split rather than a tidiness
/// argument: an override must **survive a rollback**. Restoring version 0 and
/// then losing the fact that 地理 is switched off would silently change what
/// the model is told while the version number says nothing moved.
///
/// # Why the key is an entry id and not a revision
///
/// [`LoreEntry::id`] is stable across versions, which is what makes the
/// override addressable at all. Keying it by `(version, entry)` would leave a
/// toggle with nothing to attach to after the next edit, and keying it by
/// position would attach it to whatever entry happened to sit there.
pub trait EnabledOverrideStore {
    /// The persisted override for one entry, or `None` when nobody has toggled
    /// it — which reads as **enabled**, the default.
    ///
    /// `None` and `Some(true)` are the same effective answer and are kept
    /// apart anyway: the first is "never touched", the second is "turned back
    /// on after being off", and a store that collapsed them would make it
    /// impossible to tell a toggle that happened from one that did not.
    fn read_entry_enabled(
        &self,
        session: &SessionId,
        entry_id: &str,
    ) -> Result<Option<bool>, LoreError>;

    /// Every override, as entry id → enabled.
    ///
    /// Only the entries someone has toggled appear. A book nobody has touched
    /// yields an empty map, which every consumer reads as "all entries on".
    fn load_entry_enabled(&self, session: &SessionId) -> Result<HashMap<String, bool>, LoreError>;

    /// Persist one entry's switch.
    ///
    /// Upsert: toggling twice is one row, not two, and the second write wins.
    /// There is no history to keep and no version to advance.
    fn write_entry_enabled(
        &self,
        session: &SessionId,
        entry_id: &str,
        enabled: bool,
    ) -> Result<(), LoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, content: &str) -> LoreEntry {
        LoreEntry::new(id, id, content, vec!["钥匙".to_owned()])
    }

    fn book() -> Lorebook {
        Lorebook {
            chapters: vec![
                Chapter {
                    id: "ch_geo".to_owned(),
                    title: "地理".to_owned(),
                    entries: vec![entry("e_1", "北境多山。"), entry("e_2", "南方水路纵横。")],
                },
                Chapter {
                    id: "ch_power".to_owned(),
                    title: "势力".to_owned(),
                    entries: vec![entry("e_3", "魏国危在旦夕。")],
                },
            ],
        }
    }

    #[test]
    fn a_book_is_empty_when_it_has_no_entries_however_many_chapters() {
        // A chapter title is not content. Counting chapters would make a book of
        // empty headings look like a world, and the injector would spend tokens
        // on headings that say nothing.
        let titled = Lorebook {
            chapters: vec![Chapter {
                id: "ch".to_owned(),
                title: "地理".to_owned(),
                entries: vec![],
            }],
        };
        assert!(titled.is_empty(), "headings alone are not a world");
        assert!(Lorebook::new().is_empty());
    }

    #[test]
    fn a_blank_entry_is_not_a_world() {
        let mut b = book();
        for e in b.chapters.iter_mut().flat_map(|c| c.entries.iter_mut()) {
            e.content.clear();
        }
        assert!(b.is_empty());
    }

    #[test]
    fn entries_are_flattened_in_chapter_order() {
        // The injector renders one list; this is the order it reads. Chapter
        // boundaries are the author's organisation, not a rendering instruction.
        let b = book();
        let ids: Vec<&str> = b.entries().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e_1", "e_2", "e_3"]);
    }

    #[test]
    fn entry_ids_are_the_address_a_toggle_uses() {
        let mut b = book();
        assert!(b.set_enabled("e_2", false));
        assert!(!b.entry("e_2").expect("the entry is there").enabled);
        assert!(b.entry("e_1").expect("untouched").enabled);
        assert!(
            !b.set_enabled("nope", false),
            "an unknown id is not a silent success"
        );
    }

    #[test]
    fn enabled_filters_injection_and_queries_still_see_everything() {
        // The whole of the policy, and the reason `read_lorebook` must not
        // filter: a query that hid disabled entries could not tell "turned
        // off" from "never written".
        let mut b = book();
        b.set_enabled("e_2", false);
        let overrides = b.effective_enabled(&HashMap::new());
        assert_eq!(overrides.len(), 3, "a query sees all three entries");

        let off: HashMap<String, bool> = HashMap::from([("e_2".to_owned(), false)]);
        let injected: Vec<&str> = b.enabled_entries(&off).map(|e| e.id.as_str()).collect();
        assert_eq!(injected, vec!["e_1", "e_3"]);
    }

    #[test]
    fn an_absent_override_means_enabled() {
        // The migration path and the common case are the same: a book nobody
        // has touched is entirely on. A store that seeded a row per entry would
        // be writing a fact nobody asserted.
        let b = book();
        let on: Vec<bool> = b
            .enabled_entries(&HashMap::new())
            .map(|e| e.enabled)
            .collect();
        assert_eq!(on, vec![true, true, true]);
    }

    #[test]
    fn overrides_are_keyed_by_id_so_a_rewrite_does_not_lose_them() {
        // The property the whole design rests on: the entry id survives an
        // edit, so the toggle still addresses the same rule.
        //
        // The persisted override is what the store holds, so that is what is
        // built here — not the in-memory flag, which a rewrite would carry over
        // by accident and which is therefore not the thing being tested.
        let mut v0 = book();
        v0.set_enabled("e_1", false);
        let overrides = HashMap::from([("e_1".to_owned(), false)]);

        // The author rewrites the prose, carrying the id over.
        let mut v1 = book();
        v1.entry_mut("e_1").expect("id survives").content = "北境多山，且常年积雪。".to_owned();
        let injected: Vec<&str> = v1
            .enabled_entries(&overrides)
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(injected, vec!["e_2", "e_3"]);
    }

    #[test]
    fn the_first_revision_has_no_parent() {
        let r = LoreRevision::initial(book(), 1_000);
        assert_eq!(r.version, 0);
        assert_eq!(r.parent, None);
        assert_eq!(r.reason, "as authored");
    }

    #[test]
    fn a_single_entry_book_is_the_shape_the_writers_build() {
        let b = Lorebook::with_entry(entry("e_1", "魏国危在旦夕。"));
        assert_eq!(b.chapters.len(), 1);
        assert_eq!(b.chapters[0].title, "", "no title the author never wrote");
        assert_eq!(b.entries().count(), 1);
        assert!(!b.is_empty());
    }
}
