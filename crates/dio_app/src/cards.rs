//! Reading character cards off the disk.
//!
//! # Why this is in `dio_app` and not next to [`CharacterCard`]
//!
//! `dio_core::character_card` is types-and-serde only, and `dio_core` performs
//! no file I/O anywhere in `src`. That is worth keeping: it is why the whole
//! core can be tested by constructing values, with no fixture directory and no
//! temp files. Reading the outside world is this crate's job, for the same
//! reason [`crate::config`] owns the environment read.
//!
//! # Why a loader exists at all, now that the type is the gate
//!
//! Since `CharacterCard.character_id` became a `CharacterId`, a card carrying a
//! malformed id already fails to deserialize. So this module is deliberately
//! **not** a second validator — re-checking the id here would only create a
//! place for the two rules to drift apart.
//!
//! What it adds is the three things `serde_json::from_str` at a call site
//! cannot do:
//!
//! - **Say which file was wrong.** A parse error on its own names a line and a
//!   column in a document whose identity has already been thrown away.
//! - **Catch two cards claiming one id.** No amount of per-file validation sees
//!   this, because each file is individually perfect. It is also the worst
//!   quiet failure available here: `character_id` is the memory-scope key, so
//!   two cards under one id means two characters sharing one memory, each
//!   reading the other's past as their own.
//! - **Load in a fixed order.** `read_dir` yields entries in whatever order the
//!   filesystem feels like, so without sorting, which of two conflicting cards
//!   is reported as "first" would vary between machines.
//!
//! # Why the writing half is here too
//!
//! A new character needs a number, and the only safe source of one is a record
//! of the numbers already handed out — not a look at the numbers currently in
//! use. Those two are different the moment anybody deletes a card, and the
//! difference costs a character their memories. That record is a file, the
//! cards are files, and the two have to travel together, so both halves live in
//! the module that owns this directory.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use dio_core::character_card::{AdaptiveInterface, CharacterCore, Extensions, CARD_SCHEMA_VERSION};
use dio_core::session::CharacterId;
use dio_core::CharacterCard;

/// Extension a file must have to be considered a card.
///
/// Everything else in the directory is ignored rather than rejected, so a
/// `README`, an editor's swap file, or a `.bak` left over from hand-editing
/// cannot stop the cast from loading.
pub const CARD_EXTENSION: &str = "json";

/// A card together with where it came from.
///
/// The path is kept after loading, not just during it: a card cannot say which
/// file it came from, and "which file is this character" is the question asked
/// the moment one of them needs fixing.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedCard {
    /// File the card was read from.
    pub path: PathBuf,
    /// The parsed card.
    pub card: CharacterCard,
}

/// Everything that can go wrong between a directory and a cast.
///
/// Only `PartialEq` and `Eq` are derived, not the card itself: every field here
/// is a path, a string, or an id.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardLoadError {
    /// The directory could not be listed.
    DirectoryUnreadable {
        /// The directory.
        path: PathBuf,
        /// What the filesystem said.
        cause: String,
    },
    /// A card file could not be read.
    Unreadable {
        /// The file.
        path: PathBuf,
        /// What the filesystem said.
        cause: String,
    },
    /// A card file could not be parsed, or carried a value the schema rejects
    /// — including an id that does not meet the [`CharacterId`] spec.
    Malformed {
        /// The file.
        path: PathBuf,
        /// What serde said, including the position.
        cause: String,
    },
    /// The card's `schema_version` is outside the range this build migrates,
    /// or is not a `vN` string at all.
    ///
    /// Its own variant rather than folded into [`Self::Malformed`], because the
    /// two call for opposite responses. A malformed file is somebody's typo and
    /// they should edit it. An unsupported one is a file from a build newer than
    /// this one, and editing it would be the wrong move entirely — the fix is
    /// to upgrade, and telling them "invalid card" sends them to a text editor
    /// with a file that is perfectly valid. `cause` is the migration error's own
    /// message, verbatim, because this layer adds no diagnosis it cannot
    /// support: it knows which file, not what the version means.
    UnsupportedSchema {
        /// The file.
        path: PathBuf,
        /// What the file's `schema_version` said, exactly.
        found: String,
        /// What the migration said about it.
        cause: String,
    },
    /// Two files claim the same `character_id`.
    ///
    /// Refused rather than resolved. Every available tie-break — first wins,
    /// last wins, newest wins — silently discards a character somebody wrote,
    /// and the way they would find out is by noticing that character
    /// remembering someone else's past.
    DuplicateId {
        /// The contested id.
        id: CharacterId,
        /// The file that claimed it first in sorted order.
        first: PathBuf,
        /// The file that claimed it again.
        second: PathBuf,
    },
    /// A card carries no name.
    ///
    /// Its own variant rather than folded into [`Self::Malformed`], because
    /// the two call for opposite responses. A malformed file is a typo and
    /// its author should edit it. This one is *well-formed* JSON carrying a
    /// value that has no meaning: the file parses, the id is legal, and
    /// `core.name` is blank or whitespace.
    ///
    /// Refused rather than loaded, and the refusal takes the whole directory
    /// with it. The owner's rule is that an empty name is refused at the
    /// point of writing, and the interface already does that — but a file
    /// edited by hand goes around the interface, and a card with no name is
    /// not a character anybody can be introduced to. It would render as a
    /// blank row in the cast, and every later feature that keys off the name
    /// — the reference form, the speaker prefix, the user's own view — would
    /// have nothing to key off.
    ///
    /// A directory with one nameless card in it does not open. That is
    /// deliberate: a cast is one thing, and a cast that is missing a name is
    /// not the cast its author believes they wrote.
    Nameless {
        /// The file.
        path: PathBuf,
        /// The id the card claims, so the author knows *which* character.
        id: CharacterId,
    },
}

impl fmt::Display for CardLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DirectoryUnreadable { path, cause } => {
                write!(f, "cannot read card directory {}: {cause}", path.display())
            }
            Self::Unreadable { path, cause } => {
                write!(f, "cannot read card {}: {cause}", path.display())
            }
            Self::Malformed { path, cause } => {
                write!(f, "invalid card {}: {cause}", path.display())
            }
            Self::UnsupportedSchema { path, found, cause } => write!(
                f,
                "card {} declares schema_version {found:?}, which this build does \
                 not read: {cause}",
                path.display()
            ),
            Self::DuplicateId { id, first, second } => write!(
                f,
                "character_id {id} is claimed by two cards: {} and {}",
                first.display(),
                second.display()
            ),
            Self::Nameless { path, id } => write!(
                f,
                "card {} names no character: {id} has an empty name, and a card \
                 without a name cannot be introduced to anybody",
                path.display()
            ),
        }
    }
}

impl std::error::Error for CardLoadError {}

/// Read one card file and bring it to the current schema version.
///
/// # Why the migration is here and not in the caller
///
/// A card is a file a person wrote, and the version on it says which shape it
/// is in. Every path into the system — the library, the long-term evaluation's
/// baseline, a card arriving in a background job's payload — has to apply the
/// same migration, and a caller that forgot would be the only place a card from
/// an older version was read as if it were current. So the migration is where
/// the bytes are, and it is applied on the way in.
///
/// The **file is not rewritten**. A read is not an edit: the authoring file is
/// what a person wrote, and overwriting it would destroy the version they wrote
/// with no way back. The migrated card lives in memory and, once a character has
/// a version chain, as a `v0` baseline recorded from it.
pub fn load_card(path: impl AsRef<Path>) -> Result<CharacterCard, CardLoadError> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|e| CardLoadError::Unreadable {
        path: path.to_path_buf(),
        cause: e.to_string(),
    })?;
    let mut card = load_card_text(path, &text)?;
    // Identity belongs to the file name, not the card body. When the name is a
    // valid id, it is authoritative: a copied file *is* a new character under
    // its new name, and a body hand-edited to claim another id is ignored.
    //
    // A name that is not an id (hand-written fixtures, legacy files) falls back
    // to whatever the body declares, so the old behaviour still works for those.
    if let Some(id) = id_from_file_name(path) {
        card.character_id = id;
    }
    Ok(card)
}

/// The id a card file carries, when its file name is one.
///
/// Returns `None` for a name that is not a valid character id, which is how a
/// hand-authored fixture keeps using the id it declares in its body.
fn id_from_file_name(path: &Path) -> Option<CharacterId> {
    let stem = path.file_stem().and_then(|s| s.to_str())?;
    CharacterId::try_new(stem).ok()
}

/// Serialize a card for its on-disk authoring file.
///
/// The body carries no identity: `character_id` is the file name and the
/// library key. Dropping it here means a copied file takes the new name's id
/// and a hand-edited body cannot smuggle a second identity into the library.
/// The revision store keeps the id (revisions are addressed by character), so
/// only the authoring file omits it.
pub(crate) fn card_json_for_disk(card: &CharacterCard) -> Result<String, String> {
    let mut value = serde_json::to_value(card).map_err(|e| e.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.remove("character_id");
    }
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// The migration, over text already in hand.
///
/// Split from [`load_card`] so a card arriving from somewhere other than a file
/// — a queue payload, a test — goes through the same classification and gets
/// the same refusals, without a temp file to make the same mistake twice.
fn load_card_text(path: &Path, text: &str) -> Result<CharacterCard, CardLoadError> {
    let to_path = || path.to_path_buf();
    let migration = dio_core::card_schema::migrate_card_json(text).map_err(|e| match e {
        // A shape problem and a version problem are the same thing to this
        // layer — a file it cannot hand on — but the caller needs them apart,
        // so the variant follows the migration error rather than flattening it.
        dio_core::card_schema::CardSchemaError::Malformed { cause } => CardLoadError::Malformed {
            path: to_path(),
            cause,
        },
        other => CardLoadError::UnsupportedSchema {
            path: to_path(),
            found: found_version(text),
            cause: other.to_string(),
        },
    })?;
    Ok(migration.card)
}

/// The `schema_version` a document declares, for a refusal that has to quote it.
///
/// Read back out of the text rather than carried out of the migration error
/// because the error says what it *is* ("a card this build does not read") and
/// the report needs what the file *said*. Returns a placeholder rather than an
/// `Option` because a document with no version at all is migrated, not refused —
/// this is only ever called on a refusal, which means a version was there and
/// was unreadable.
fn found_version(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            v.get("schema_version")
                .and_then(|s| s.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "(missing)".to_string())
}

/// Every card found in one directory, keyed by id.
///
/// A `BTreeMap` rather than a `HashMap` so iteration is ordered by id: a
/// listing that reshuffles itself between runs is one nobody can diff.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CardLibrary {
    cards: BTreeMap<CharacterId, LoadedCard>,
}

impl CardLibrary {
    /// Load every `*.json` file directly inside `dir`.
    ///
    /// Not recursive. Nested directories are a plausible way to organise a
    /// growing cast, but they are also how somebody ends up loading their
    /// backup folder and being told their own characters collide with
    /// themselves. That choice can be made when there is a real library to
    /// organise; until then the shallow rule is the one that surprises nobody.
    ///
    /// Stops at the first problem rather than collecting every problem: a
    /// broken card means the cast is not what its author believes it is, and
    /// continuing would build a runtime on top of that gap.
    pub fn load_dir(dir: impl AsRef<Path>) -> Result<Self, CardLoadError> {
        let dir = dir.as_ref();
        let entries = std::fs::read_dir(dir).map_err(|e| CardLoadError::DirectoryUnreadable {
            path: dir.to_path_buf(),
            cause: e.to_string(),
        })?;

        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| CardLoadError::DirectoryUnreadable {
                path: dir.to_path_buf(),
                cause: e.to_string(),
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) == Some(CARD_EXTENSION) {
                paths.push(path);
            }
        }
        // The one line that makes a duplicate report reproducible.
        paths.sort();

        let mut cards: BTreeMap<CharacterId, LoadedCard> = BTreeMap::new();
        for path in paths {
            let card = load_card(&path)?;
            // A card with no name is refused here, at the point where the
            // directory is read, and not at the point where the name is
            // needed. The interface already refuses an empty name on the
            // way in; this closes the other way in, which is a file somebody
            // edited by hand. The alternative — loading it and skipping it
            // later — would leave a character that exists on disk and in
            // nobody's cast, and the first thing anybody would notice is a
            // reference with no name beside it.
            if card.core.name.trim().is_empty() {
                return Err(CardLoadError::Nameless {
                    path,
                    id: card.character_id,
                });
            }
            if let Some(existing) = cards.get(&card.character_id) {
                return Err(CardLoadError::DuplicateId {
                    id: card.character_id.clone(),
                    first: existing.path.clone(),
                    second: path,
                });
            }
            cards.insert(card.character_id.clone(), LoadedCard { path, card });
        }
        Ok(Self { cards })
    }

    /// Look one character up.
    pub fn get(&self, id: &CharacterId) -> Option<&LoadedCard> {
        self.cards.get(id)
    }

    /// Every loaded card, ordered by id.
    pub fn iter(&self) -> impl Iterator<Item = &LoadedCard> {
        self.cards.values()
    }

    /// Every `(id, card)` in the library, ordered by id.
    ///
    /// `iter` hands back cards without their ids, which is fine when the
    /// caller already knows who it asked for and wrong when the caller is
    /// building a lookup from the whole cast. The id is the key, not a detail
    /// of the card, so a sweep needs it and `iter` cannot supply it.
    pub fn entries(&self) -> impl Iterator<Item = (&CharacterId, &CharacterCard)> {
        self.cards.iter().map(|(id, loaded)| (id, &loaded.card))
    }

    /// How many cards were loaded.
    pub fn len(&self) -> usize {
        self.cards.len()
    }

    /// Whether the directory held no cards at all.
    ///
    /// Not an error: "no cards yet" is a real state for a project somebody just
    /// started, and the caller is better placed than the loader to decide
    /// whether it can proceed from there.
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }
}

/// A loaded cast is what turns an identity in a memory body back into a name.
///
/// The trait is declared in `dio_core` and implemented here, which is the only
/// way round that works: `dio_core` holds the memories and must not learn that
/// a cast happens to be a directory of JSON files.
///
/// `None` is not a failure. It means the card is no longer on file, and the
/// reader falls back to the name written beside the id — a memory belonging to
/// somebody else must survive the removal of a character it happens to
/// mention.
impl dio_core::placeholder::NameSource for CardLibrary {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.get(id).map(|loaded| loaded.card.core.name.as_str())
    }
}

impl CardLibrary {
    /// The cast as a value, for handing across a crate boundary.
    ///
    /// The prompt layer and the chat backend both need a **name** beside every
    /// identity they write out, and the only place a name lives is here. They
    /// cannot read a directory, so the cast travels as a value.
    ///
    /// A card with a blank name is skipped: a blank name is not a name, and
    /// the reference form needs one.
    pub fn cast_names(&self) -> dio_core::placeholder::CastNames {
        dio_core::placeholder::CastNames::of(
            self.entries()
                .map(|(id, card)| (id.clone(), card.core.name.clone())),
        )
    }

    /// The cast **this world may name**, and nobody else.
    ///
    /// # Why the card directory is not the cast
    ///
    /// The card directory holds every character anybody ever wrote down. The
    /// model in this world may only name the people who are *in* it, and the
    /// owner's rule is explicit: the system prompt must not carry a map of
    /// the whole library, and a candidate set is "the people in this world
    /// who this speaker could perceive this turn" — not the world, and
    /// certainly not the library.
    ///
    /// So this is built from **two lanes**, and the two are different
    /// questions:
    ///
    /// | lane | whose id | whose name |
    /// |---|---|---|
    /// | the roster | the ids in this world's `character_states` | each one's own card |
    /// | the player | `user` — the persona the human side speaks as | the persona's own card |
    ///
    /// The player is **not** in `character_states`, and that is right: that
    /// table records a character's state in the world — health, position,
    /// interior, mood — and the player has none of those. The player is the
    /// narrator's voice, heard by everyone, and inventing a state row for
    /// them would be making one up.
    ///
    /// # What an id with no card costs
    ///
    /// A roster member whose card is gone has no name, and the reference
    /// form says so rather than inventing one. The name is a display layer:
    /// it is replaceable the moment the card comes back.
    pub fn world_names(
        &self,
        roster: &[CharacterId],
        user: &CharacterId,
    ) -> dio_core::placeholder::CastNames {
        self.world_names_with(roster, user, &[])
    }

    /// The same cast, plus names the caller already holds.
    ///
    /// `known` is for a caller that travels with a card of its own — the
    /// background write job carries the card of the character it writes
    /// for, and that card is the truth about that name even if the file on
    /// disk has since been torn up. A name in `known` **wins** over the
    /// card directory, because it is the fresher of the two.
    pub fn world_names_with(
        &self,
        roster: &[CharacterId],
        user: &CharacterId,
        known: &[(CharacterId, String)],
    ) -> dio_core::placeholder::CastNames {
        let mut entries: Vec<(CharacterId, String)> = Vec::new();
        for id in roster {
            // A name the caller already holds wins: it is the card as it was
            // when the job was made, and the file on disk may be gone.
            if let Some((_, name)) = known.iter().find(|(known_id, _)| known_id == id) {
                entries.push((id.clone(), name.clone()));
                continue;
            }
            // A roster member with no card on file contributes no name. It is
            // still *in* the world, so it is still somebody the model may
            // refer to — and the reference will say it has no name.
            if let Some(loaded) = self.get(id) {
                entries.push((id.clone(), loaded.card.core.name.clone()));
            }
        }
        // The player's own card, on the player's own lane. `is_user` is what
        // makes this the player and not a cast member: the two share one
        // counter and one card format, and only the namespace tells them
        // apart.
        if user.is_user() {
            if let Some(loaded) = self.get(user) {
                entries.push((user.clone(), loaded.card.core.name.clone()));
            }
        }
        dio_core::placeholder::CastNames::of(entries)
    }
}

/// Render a library as one line per card: id, name, and file name.
pub fn render(library: &CardLibrary) -> String {
    if library.is_empty() {
        return "no cards found\n".to_string();
    }
    let mut out = String::new();
    for loaded in library.iter() {
        let file = loaded
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "{}  {}  ({file})\n",
            loaded.card.character_id, loaded.card.core.name
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Handing out the next number
// ---------------------------------------------------------------------------

/// File inside a card directory recording how many ids it has ever issued.
///
/// Deliberately not a `*.json` name: [`CardLibrary::load_dir`] treats every
/// `*.json` file in the directory as a card, and bookkeeping that loaded as a
/// character would be a strange character indeed.
///
/// It lives *in* the directory rather than in a database elsewhere so that a
/// cast and its counter are copied, moved and backed up as one thing. A counter
/// stored somewhere else is a counter that eventually describes a different
/// directory than the one it is consulted for.
pub const SEQ_FILE: &str = ".character-seq";

/// Everything that can go wrong between "a new character" and a file.
///
/// A separate enum from [`CardLoadError`] rather than more variants on it:
/// these are failures of *writing*, and which of the two came back is how a
/// caller tells the halves apart without reading variant names.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MintError {
    /// The existing cast could not be read, so nothing can be added to it.
    Load(CardLoadError),
    /// The directory already holds cards, but has no counter.
    ///
    /// Refused rather than repaired, and the obvious repair is the exact bug
    /// this file exists to prevent: take the largest id present and add one,
    /// and then deleting the newest character makes the largest id drop back,
    /// so the next character born is issued a dead one's number — and inherits
    /// its memory scope. What was handed out is not something the directory can
    /// be asked; someone has to say.
    WatermarkMissing {
        /// The directory.
        dir: PathBuf,
        /// How many cards were found in it.
        cards: usize,
    },
    /// The counter file exists but could not be read.
    WatermarkUnreadable {
        /// The counter file.
        path: PathBuf,
        /// What the filesystem said.
        cause: String,
    },
    /// The counter file did not hold a single decimal number.
    ///
    /// Not treated as zero. A counter that reads as zero when it is damaged
    /// would re-issue the whole cast from the beginning.
    WatermarkMalformed {
        /// The counter file.
        path: PathBuf,
        /// What was in it, trimmed.
        text: String,
    },
    /// A card already present carries a number the counter has not reached.
    ///
    /// The counter has gone backwards — restored from an older copy, or edited.
    /// Note the direction of the check: the largest id present is used to
    /// *disprove* the counter, never to stand in for it.
    WatermarkBehind {
        /// The counter file.
        path: PathBuf,
        /// What the counter said.
        watermark: u64,
        /// The card that is already past it.
        id: CharacterId,
        /// That card's sequence number.
        seq: u64,
    },
    /// The counter could not be advanced on disk.
    ///
    /// Raised before any id is returned, on purpose: a number handed out but
    /// not written down is a number that will be handed out twice.
    WatermarkUnwritable {
        /// The counter file.
        path: PathBuf,
        /// What the filesystem said.
        cause: String,
    },
    /// Every id in the namespace has been issued.
    Exhausted {
        /// The counter's final value.
        watermark: u64,
    },
    /// The card file already sits where the new card would go.
    CardExists {
        /// The occupied path.
        path: PathBuf,
    },
    /// The card was to be written with no name.
    ///
    /// Refused **before** an id is issued, so a refused write does not burn
    /// a number out of the one counter every character shares. A name is not
    /// optional: a card without one cannot be loaded back, and
    /// [`CardLibrary::load_dir`] refuses such a card on the way in.
    Nameless,
    /// The new card could not be written.
    CardUnwritable {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        cause: String,
    },
}

impl fmt::Display for MintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(e) => write!(f, "{e}"),
            Self::WatermarkMissing { dir, cards } => write!(
                f,
                "{} holds {cards} card(s) but no {SEQ_FILE}, so there is no record of \
                 which ids have already been issued; write the highest one ever \
                 issued into {}/{SEQ_FILE} before minting another",
                dir.display(),
                dir.display()
            ),
            Self::WatermarkUnreadable { path, cause } => {
                write!(f, "cannot read {}: {cause}", path.display())
            }
            Self::WatermarkMalformed { path, text } => write!(
                f,
                "{} must hold one decimal number, found {text:?}",
                path.display()
            ),
            Self::WatermarkBehind {
                path,
                watermark,
                id,
                seq,
            } => write!(
                f,
                "{} says {watermark}, but {id} is already number {seq}; the counter has \
                 gone backwards, and minting from it would re-issue a live id",
                path.display()
            ),
            Self::WatermarkUnwritable { path, cause } => write!(
                f,
                "cannot advance {}: {cause} (no id was issued)",
                path.display()
            ),
            Self::Exhausted { watermark } => {
                write!(f, "the character namespace is full at {watermark}")
            }
            Self::CardExists { path } => write!(f, "{} already exists", path.display()),
            Self::Nameless => write!(
                f,
                "a card needs a name: an empty one cannot be loaded back, so it \
                 would be written and then refused"
            ),
            Self::CardUnwritable { path, cause } => {
                write!(f, "cannot write card {}: {cause}", path.display())
            }
        }
    }
}

impl std::error::Error for MintError {}

impl From<CardLoadError> for MintError {
    fn from(e: CardLoadError) -> Self {
        MintError::Load(e)
    }
}

/// Read the counter. `None` means the file is not there at all.
fn read_watermark(path: &Path) -> Result<Option<u64>, MintError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(MintError::WatermarkUnreadable {
                path: path.to_path_buf(),
                cause: e.to_string(),
            })
        }
    };
    let trimmed = text.trim();
    trimmed
        .parse::<u64>()
        .map(Some)
        .map_err(|_| MintError::WatermarkMalformed {
            path: path.to_path_buf(),
            text: trimmed.to_owned(),
        })
}

/// Advance the counter on disk.
///
/// Written to a neighbouring temporary file and renamed over the old one:
/// `rename` within a directory is atomic, an in-place `write` is not, and a
/// counter caught half-written is a counter that reads as some other number.
fn write_watermark(path: &Path, value: u64) -> Result<(), MintError> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, format!("{value}\n")).map_err(|e| MintError::WatermarkUnwritable {
        path: path.to_path_buf(),
        cause: e.to_string(),
    })?;
    std::fs::rename(&temp, path).map_err(|e| MintError::WatermarkUnwritable {
        path: path.to_path_buf(),
        cause: e.to_string(),
    })
}

/// Issue the next character id for `dir`.
///
/// The counter only ever rises, and it rises *before* the id is returned. A
/// crash in between burns a number, which costs nothing: there are 2^40 of
/// them and a number means nothing on its own. The other order would issue one
/// number twice, and two characters under one id share a memory scope — each
/// reading the other's past as their own.
///
/// Numbers are never reclaimed, including from characters that have been
/// deleted. That is deliberate: reissuing a dead character's number is how a
/// stranger inherits their memories, and keeping the number is what keeps two
/// forgotten people two people.
pub fn mint_character_id(dir: impl AsRef<Path>) -> Result<CharacterId, MintError> {
    mint_id(dir, IdNamespace::Cast)
}

/// Which namespace an issued id is spelled in.
///
/// Not two allocators. The cast and the persona draw from **one** counter, as
/// [`CharacterId::user_from_seq`] says in as many words, so `char_00000004` and
/// `user_00000004` can never both exist and be told apart only by their prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdNamespace {
    /// Somebody in the cast — `char_…`.
    Cast,
    /// The author's own persona — `user_…`.
    User,
}

impl IdNamespace {
    /// Spell `seq` in this namespace, or `None` if the numbering is exhausted.
    fn spell(self, seq: u64) -> Option<CharacterId> {
        match self {
            IdNamespace::Cast => CharacterId::from_seq(seq).ok(),
            IdNamespace::User => CharacterId::user_from_seq(seq).ok(),
        }
    }
}

/// Issue the next id for `dir`, spelled in `namespace`.
///
/// Everything the doc above says about crashes and about counters that have
/// fallen behind applies here unchanged, because there is only the one counter.
/// The watermark check below is correct for a persona card without being aware
/// that personas exist: it compares sequence numbers, which is the thing both
/// namespaces share.
pub fn mint_id(dir: impl AsRef<Path>, namespace: IdNamespace) -> Result<CharacterId, MintError> {
    let dir = dir.as_ref();
    let library = CardLibrary::load_dir(dir)?;
    let seq_path = dir.join(SEQ_FILE);

    let watermark = match read_watermark(&seq_path)? {
        Some(value) => value,
        // No counter and no cards is simply a directory nobody has used yet.
        None if library.is_empty() => 0,
        None => {
            return Err(MintError::WatermarkMissing {
                dir: dir.to_path_buf(),
                cards: library.len(),
            })
        }
    };

    // The only use of the largest id present: to catch a counter that lies.
    if let Some(loaded) = library
        .iter()
        .find(|loaded| loaded.card.character_id.seq() > watermark)
    {
        return Err(MintError::WatermarkBehind {
            path: seq_path,
            watermark,
            id: loaded.card.character_id.clone(),
            seq: loaded.card.character_id.seq(),
        });
    }

    let next = watermark.saturating_add(1);
    let id = namespace
        .spell(next)
        .ok_or(MintError::Exhausted { watermark })?;
    write_watermark(&seq_path, next)?;
    Ok(id)
}

/// Issue an id and write a new card carrying it.
///
/// The three core fields are arguments rather than defaults because the schema
/// refuses to default them, and it is right to: a card writer that filled in a
/// species and an identity would be inventing a character on its author's
/// behalf.
///
/// The file is named after the id, not the character, so two characters with
/// one name cannot fight over a filename and "which file is this id" needs no
/// search.
pub fn create_card(
    dir: impl AsRef<Path>,
    name: &str,
    species: &str,
    core_identity: &str,
) -> Result<LoadedCard, MintError> {
    create_card_in(dir, IdNamespace::Cast, name, species, core_identity)
}

/// Create a character card with all 8 CharacterCore fields populated.
///
/// Unlike [`create_card`], which leaves personality/principles/role_anchors/
/// long_term_goals empty and gender as `Unspecified`, this function accepts
/// the full set of core fields so callers can populate them at creation time.
/// 创建一张卡（全部核心字段一次给齐）。
#[allow(clippy::too_many_arguments)] // 参数面就是卡的核心字段清单，收成结构体会与卡模型重复
pub fn create_card_full(
    dir: impl AsRef<Path>,
    name: &str,
    species: &str,
    core_identity: &str,
    core_personality: Vec<String>,
    core_principles: Vec<String>,
    role_anchors: Vec<String>,
    long_term_goals: Vec<String>,
    gender: dio_core::character_card::Gender,
) -> Result<LoadedCard, MintError> {
    // Checked **before** the id is issued, so a nameless card does not burn
    // a number out of the counter every character shares — and does not
    // leave a file on disk that the loader would refuse to read back.
    if name.trim().is_empty() {
        return Err(MintError::Nameless);
    }
    let dir = dir.as_ref();
    let id = mint_id(dir, IdNamespace::Cast)?;
    let card = CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_owned(),
        character_id: id.clone(),
        core: CharacterCore {
            name: name.to_owned(),
            species: species.to_owned(),
            core_identity: core_identity.to_owned(),
            core_personality,
            core_principles,
            role_anchors,
            long_term_goals,
            gender,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface::default(),
        extensions: Extensions::default(),
    };

    let path = dir.join(format!("{id}.{CARD_EXTENSION}"));
    if path.exists() {
        return Err(MintError::CardExists { path });
    }
    let json = card_json_for_disk(&card).map_err(|cause| MintError::CardUnwritable {
        path: path.clone(),
        cause,
    })?;
    std::fs::write(&path, format!("{json}\n")).map_err(|e| MintError::CardUnwritable {
        path: path.clone(),
        cause: e.to_string(),
    })?;
    Ok(LoadedCard { path, card })
}

/// Issue an id in `namespace` and write a new card carrying it.
///
/// The persona is written by this same function rather than by a second one. A
/// card is a card: the author's side of the conversation has a name, a species
/// and a core identity for exactly the reasons the cast does, and the only
/// thing that differs is which prefix its number is spelled with. A separate
/// `create_persona` would be the same file format, the same counter and the
/// same failure modes, kept in step by hand.
pub fn create_card_in(
    dir: impl AsRef<Path>,
    namespace: IdNamespace,
    name: &str,
    species: &str,
    core_identity: &str,
) -> Result<LoadedCard, MintError> {
    // Checked before the id is issued, for the reason
    // [`create_card_full`] gives: a nameless card would be written and then
    // refused by the loader, and it would have burned a number on the way.
    if name.trim().is_empty() {
        return Err(MintError::Nameless);
    }
    let dir = dir.as_ref();
    let id = mint_id(dir, namespace)?;
    let card = CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_owned(),
        character_id: id.clone(),
        core: CharacterCore {
            name: name.to_owned(),
            species: species.to_owned(),
            core_identity: core_identity.to_owned(),
            core_personality: Vec::new(),
            core_principles: Vec::new(),
            role_anchors: Vec::new(),
            long_term_goals: Vec::new(),
            // Not guessed. A generated card that inferred this from the name
            // would then have the system address its own invention with a
            // pronoun nobody chose, and `create_card` has no way to ask.
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        // No cold start: a relationship premise is something an author decides,
        // and a generated one would put words in their mouth.
        cold_start: None,
        adaptive_interface: AdaptiveInterface::default(),
        extensions: Extensions::default(),
    };

    let path = dir.join(format!("{id}.{CARD_EXTENSION}"));
    if path.exists() {
        return Err(MintError::CardExists { path });
    }
    let json = card_json_for_disk(&card).map_err(|cause| MintError::CardUnwritable {
        path: path.clone(),
        cause,
    })?;
    std::fs::write(&path, format!("{json}\n")).map_err(|e| MintError::CardUnwritable {
        path: path.clone(),
        cause: e.to_string(),
    })?;
    Ok(LoadedCard { path, card })
}
