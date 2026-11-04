//! `.char` — one character, one file, ready to send to somebody.
//!
//! # What this format is for
//!
//! A card on disk is one file among a cast, numbered by a counter that only
//! means something inside one project's directory. Neither half of that travels:
//! the number is a memory-scope key (see [`crate::cards`]), and the directory is
//! somebody's filing decision. So sharing a character has always meant "here is
//! a JSON file, good luck with the id", and the id is the part that cannot be
//! guessed at.
//!
//! This module is the sharing path. It is an **export/import format, not a
//! storage layout** — the cast stays `cards/card_xxxx.json` beside a SQLite
//! `card_revisions` chain, because editing and version history both depend on
//! that arrangement and moving them to satisfy a file-extension would break
//! both to serve nobody.
//!
//! # Why a zip and not a PNG with base64 in a metadata chunk
//!
//! The PNG route is what makes `.png` character cards interoperable with
//! SillyTavern, and it costs 33% of the file size on every byte plus a schema
//! change for every new kind of asset. A zip costs nothing per extra file: a
//! second expression, a voice line, an alternate portrait are all just files
//! added to a directory-shaped container, and a reader that meets an unknown one
//! ignores it. Interoperability with a different product is not a goal here.
//!
//! # The one rule the whole format turns on
//!
//! **`character_id` does not travel, and the id inside a package is never
//! trusted.** It is stripped on export and re-minted on import through
//! [`crate::cards::mint_id`], which draws from the watermark beside the target
//! cast. That is not a tidiness rule; it is the only way two people can each
//! have built the same character. Ids are issued from a counter, so two
//! independently authored casts both hold `char_00000001`, and a format that
//! shipped the id would hand the second import a collision it cannot resolve
//! without either refusing a legitimate character or silently merging two
//! people's memories into one scope.
//!
//! # What is deliberately absent
//!
//! No memory, no emotional state, no relationships, no divergence counts, no
//! health, no position. A card is who somebody *is*; all of the above is what
//! one particular story did to them, and shipping it would mean the recipient
//! opens a character who already carries a stranger's traumas. The version
//! chain *is* shipped, because a diff between two card versions is a statement
//! about the character rather than about the session — and the chain is what
//! lets the recipient choose a baseline.
//!
//! # Compression
//!
//! The container is a zip. Zip already applies deflate to every entry, so the
//! `history.json` a long chain would otherwise make 100x larger still ships in
//! a few kilobytes. No extra zstd layer on top: that would be a second
//! decompression pass for ~half again the size, and the reader would need the
//! codec in two places. The one codec already here (the one zip itself uses)
//! is the one the whole format stands on.
//!
//! # Conflict reporting
//!
//! Import never overwrites. A character that is *also in the target cast* gets
//! a freshly minted id and co-exists, and the receipt says so — it is the
//! reader's data that is being left alone. A package that smuggled a
//! `character_id` into its `card.json` (illegal — the id does not travel, see
//! the rule above) is detected through the `package_character_id` slot the
//! exporter writes empty, and the receipt names that too. Both cases burn no
//! number for nothing: detection happens before the id is issued.
//!
//! # What is in the container
//!
//! ```text
//! someone.char (zip)
//! ├── card.json       required — the card, with `character_id` removed
//! ├── history.json    required — every revision, as `{version, parent, reason,
//! │                              recorded_at, source_turn_ids, card}`.
//! │                              `diff` is *not* stored: it is derived from the
//! │                              two cards on the way in, and a stored copy
//! │                              could only ever disagree with them.
//! ├── portrait.png    optional
//! └── avatar.png      optional
//! ```
//!
//! `card.json` is the card **as of `baseline_version`**, not as of head, because
//! the package has to be able to carry a chain and still be usable if the reader
//! ignores the chain. The head is reachable: it is the last entry of
//! `history.json`. Default `baseline_version` is head, and the recipient may
//! point it at any revision they like.
//!
//! # Path traversal
//!
//! Every entry name is checked before a byte is read. `..`, a leading `/`, a
//! `\` and a Windows drive prefix are each refused outright. This is not
//! paranoia about a format we write ourselves: the reader of a `.char` is
//! explicitly a reader of **a file that arrived from somewhere else**, and
//! `zip::ZipArchive::by_name` is a lookup, not a sandbox. A name like
//! `../../.ssh/authorized_keys` is a perfectly ordinary string to a zip reader.

use std::fmt;
use std::io::{Read, Write};
use std::path::Path;

use dio_core::card_field::CardFieldDiff;
use dio_core::card_revision::{CardRevision, CardRevisionStore};
use dio_core::character_card::CharacterCard;
use dio_core::session::CharacterId;

use crate::cards::{self, IdNamespace, CARD_EXTENSION};

/// The entry every package must have.
pub const CARD_ENTRY: &str = "card.json";

/// The entry carrying the version chain.
pub const HISTORY_ENTRY: &str = "history.json";

/// The schema version a package that names none is taken to be written in.
fn current_schema_version() -> String {
    dio_core::character_card::CARD_SCHEMA_VERSION.to_owned()
}

/// The full-body artwork entry, when the character has any.
pub const PORTRAIT_ENTRY: &str = "portrait.png";

/// The square head-and-shoulders entry, when the character has one.
pub const AVATAR_ENTRY: &str = "avatar.png";

/// Everything that can go wrong between a file and a cast.
///
/// One enum for both directions because a round trip through an unknown build is
/// a single question — "did this package become a character?" — and splitting it
/// would leave a caller that had to match on both to find out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CharError {
    /// The package is not a readable zip.
    Unreadable {
        /// The file.
        path: String,
        /// What the zip reader said.
        cause: String,
    },
    /// An entry name is not a plain name inside the package.
    UnsafeEntry {
        /// The name as it appeared.
        name: String,
    },
    /// A required entry is absent.
    MissingEntry {
        /// What was looked for.
        wanted: String,
        /// What the package actually held.
        found: Vec<String>,
    },
    /// An entry's bytes could not be read.
    EntryUnreadable {
        /// The entry.
        name: String,
        /// What the reader said.
        cause: String,
    },
    /// An entry held something that is not the JSON it claimed to be.
    Malformed {
        /// The entry.
        name: String,
        /// What serde said.
        cause: String,
    },
    /// The card carries no `core.name`.
    ///
    /// Its own variant rather than folded into [`Self::Malformed`], because the
    /// response is not "fix the JSON". There is no character here to repair: an
    /// empty name renders as a blank row in the cast, and every later feature
    /// that keys off the name has nothing to key off.
    Nameless {
        /// The entry.
        name: String,
    },
    /// The named baseline is not a version in the chain.
    UnknownBaseline {
        /// What the package asked for.
        requested: u64,
        /// The versions it actually carried.
        available: Vec<u64>,
    },
    /// The package was well-formed but the character could not be added.
    Mint(cards::MintError),
    /// The character's own file could not be read for export.
    CardLoad(cards::CardLoadError),
    /// The version chain could not be read or written.
    History(String),
    /// The package could not be written.
    Unwritable {
        /// The file being written.
        path: String,
        /// What the filesystem said.
        cause: String,
    },
}

impl fmt::Display for CharError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, cause } => {
                write!(f, "cannot read {path} as a .char package: {cause}")
            }
            Self::UnsafeEntry { name } => write!(
                f,
                "the package contains an entry named {name:?}, which names a location \
                 outside the package; refusing it"
            ),
            Self::MissingEntry { wanted, found } => write!(
                f,
                "the package has no {wanted}; it holds [{}]",
                found.join(", ")
            ),
            Self::EntryUnreadable { name, cause } => {
                write!(f, "cannot read {name} from the package: {cause}")
            }
            Self::Malformed { name, cause } => {
                write!(f, "{name} in the package is not valid: {cause}")
            }
            Self::Nameless { name } => write!(
                f,
                "{name} declares no core.name, so there is no character here to import"
            ),
            Self::UnknownBaseline {
                requested,
                available,
            } => write!(
                f,
                "the package asks for baseline v{requested}, which is not one of its \
                 versions [{}]",
                available
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Mint(e) => write!(f, "{e}"),
            Self::CardLoad(e) => write!(f, "{e}"),
            Self::History(message) => write!(f, "the version chain could not be used: {message}"),
            Self::Unwritable { path, cause } => {
                write!(f, "cannot write {path}: {cause}")
            }
        }
    }
}

impl std::error::Error for CharError {}

impl From<cards::MintError> for CharError {
    fn from(e: cards::MintError) -> Self {
        Self::Mint(e)
    }
}

impl From<cards::CardLoadError> for CharError {
    fn from(e: cards::CardLoadError) -> Self {
        Self::CardLoad(e)
    }
}

// ---------------------------------------------------------------------------
// The package document
// ---------------------------------------------------------------------------

/// A card as it travels: the schema, minus the id.
///
/// `character_id` is absent by construction rather than nulled out. A
/// `#[serde(skip_serializing)]` field would still have to be *filled in* on the
/// way back, and a field that can be present-but-ignored is a field somebody
/// will eventually read. Making the type unable to hold one means the import
/// path has no branch where a package's id could survive.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PortableCard {
    /// The card's own schema version, carried so the migration on the way in is
    /// the same one a file on disk would get.
    ///
    /// Defaults to the current version rather than being required. A package
    /// that says nothing about its shape is describing a card as this build
    /// writes cards, and the schema this module hands to the store goes through
    /// the same migration either way — so the alternative is refusing a package
    /// over a field that changes nothing.
    #[serde(default = "current_schema_version")]
    pub schema_version: String,
    /// Who they are.
    ///
    /// Defaults rather than being required, so that a package with no `core`
    /// at all arrives at the *name* check and is refused as a nameless
    /// character. Without this, serde would fail first with "missing field
    /// `core`", and the one rule that matters — a card must have a name — would
    /// be reachable only in its narrowest spelling.
    #[serde(default)]
    pub core: PortableCore,
    /// Opening-scene material, if any.
    pub cold_start: Option<dio_core::character_card::ColdStart>,
    /// Which fields are declared mutable, and their authoring defaults.
    #[serde(default)]
    pub adaptive_interface: dio_core::character_card::AdaptiveInterface,
    /// References. Never a heavy asset body — those are separate entries.
    #[serde(default)]
    pub extensions: dio_core::character_card::Extensions,
    /// 违规包可能塞一个 id 进来。正常导出剥掉（字段不存在 → 默认空）；
    /// 一旦非空说明作者违规携带了 id，导入时忽略它并在回执里标注。
    #[serde(default)]
    pub package_character_id: String,
}

/// The core identity without an id attached to the document.
///
/// A separate type from [`dio_core::character_card::CharacterCore`] for one
/// reason only: this is the shape that crosses the trust boundary, and giving it
/// its own name means the id cannot be re-attached by a later refactor that
/// reaches for the shared type.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PortableCore {
    /// The one field a card cannot be without.
    pub name: String,
    /// What they are.
    pub species: String,
    /// The prose identity.
    pub core_identity: String,
    /// The personality list, as authored.
    #[serde(default)]
    pub core_personality: Vec<String>,
    /// The principles list, as authored.
    #[serde(default)]
    pub core_principles: Vec<String>,
    /// The role anchors list, as authored.
    #[serde(default)]
    pub role_anchors: Vec<String>,
    /// Long-term goal tendencies.
    #[serde(default)]
    pub long_term_goals: Vec<String>,
    /// Carried, not dropped.
    ///
    /// This struct is a reduced copy of [`CharacterCore`] for callers that
    /// should not hold a whole card. Gender is small and the system writes one
    /// line per silent turn using it, so leaving it here would mean an exported
    /// character silently loses the one field the system itself needs.
    #[serde(default)]
    pub gender: dio_core::character_card::Gender,
}

impl Default for PortableCore {
    /// Every field empty, which is a character with no name — the refusal, not
    /// a character anybody could want.
    fn default() -> Self {
        Self {
            name: String::new(),
            species: String::new(),
            core_identity: String::new(),
            core_personality: Vec::new(),
            core_principles: Vec::new(),
            role_anchors: Vec::new(),
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
        }
    }
}

impl PortableCard {
    fn of(card: &CharacterCard) -> Self {
        Self {
            schema_version: card.schema_version.clone(),
            core: PortableCore {
                name: card.core.name.clone(),
                species: card.core.species.clone(),
                core_identity: card.core.core_identity.clone(),
                core_personality: card.core.core_personality.clone(),
                core_principles: card.core.core_principles.clone(),
                role_anchors: card.core.role_anchors.clone(),
                long_term_goals: card.core.long_term_goals.clone(),
                gender: card.core.gender,
            },
            cold_start: card.cold_start.clone(),
            adaptive_interface: card.adaptive_interface.clone(),
            extensions: card.extensions.clone(),
            // 导出剥掉 id：正常包里这个字段为空（serde 会省略空字符串？不——
            // 显式写空串，导入侧才能用 is_empty 判定"没违规携带 id"）。
            package_character_id: String::new(),
        }
    }

    /// Re-attach a freshly minted identity, producing a real card.
    fn into_card(self, id: CharacterId) -> CharacterCard {
        CharacterCard {
            schema_version: self.schema_version,
            character_id: id,
            core: dio_core::character_card::CharacterCore {
                name: self.core.name,
                species: self.core.species,
                core_identity: self.core.core_identity,
                core_personality: self.core.core_personality,
                core_principles: self.core.core_principles,
                role_anchors: self.core.role_anchors,
                long_term_goals: self.core.long_term_goals,
                // Moved, not defaulted: this is the same character on the
                // other side of an exchange, and dropping the field here would
                // silently reset them to neutral.
                gender: self.core.gender,
            },
            cold_start: self.cold_start,
            adaptive_interface: self.adaptive_interface,
            extensions: self.extensions,
        }
    }

    /// The name, trimmed — the field a nameless character is caught on.
    fn declared_name(&self) -> &str {
        self.core.name.trim()
    }
}

/// One revision as it travels.
///
/// `diff` and `content_hash` are absent and neither is missed. Both are
/// statements *about* a pair of cards, and the store derives them on the way in
/// from the two cards it actually holds — the same reasoning
/// `crates/dio_store/src/sqlite/card_revisions.rs` gives for recomputing rather
/// than storing. A package that carried its own copy would be a package whose
/// diffs can disagree with its own cards, and there is no version of that worth
/// having.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PortableRevision {
    /// Position in this character's line, from 0.
    pub version: u64,
    /// The version this replaced, as the exporter numbered it.
    #[serde(default)]
    pub parent: Option<u64>,
    /// Why this version exists, in the proposer's own words.
    pub reason: String,
    /// Epoch milliseconds, as recorded.
    pub recorded_at: i64,
    /// The turns the change rests on.
    #[serde(default)]
    pub source_turn_ids: Vec<String>,
    /// The card as it read here.
    pub card: PortableCard,
}

impl PortableRevision {
    fn of(revision: &CardRevision) -> Self {
        Self {
            version: revision.version,
            parent: revision.parent,
            reason: revision.reason.clone(),
            recorded_at: revision.recorded_at,
            source_turn_ids: revision.source_turn_ids.clone(),
            card: PortableCard::of(&revision.card),
        }
    }
}

/// `card.json`: the character, plus which version of it the reader starts from.
///
/// A wrapper rather than the bare card because the baseline has to live somewhere
/// and the card's own top level is a fixed schema. Keeping it out of
/// `extensions` is deliberate: a baseline is a statement about *this package*,
/// not a property of the character, and a character that later changes baseline
/// should not have to rewrite the file that described it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct CardDocument {
    /// Which card this is. Present so a package that somehow holds two cards is
    /// still self-describing, not so a reader can use it as a filename hint.
    character: PortableCard,
    /// The version `character` is the content of. Defaults to the head.
    #[serde(default)]
    baseline_version: Option<u64>,
}

/// `history.json`: the chain, oldest first.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct HistoryDocument {
    revisions: Vec<PortableRevision>,
}

// ---------------------------------------------------------------------------
// Entry names
// ---------------------------------------------------------------------------

/// Whether an entry name stays inside the package.
///
/// Checked on **every** entry, not on the ones we expect. The check exists
/// because the reader is a reader of a foreign file, and a zip reader resolves
/// `by_name` against a table, not against a directory — so a traversal name is
/// only dangerous at the moment somebody starts honouring it. Refusing the whole
/// archive for one bad name is the stronger reading: a package carrying
/// `../../.ssh/id_rsa` is not a package with a bug in it, it is a package that
/// should not have been opened.
fn entry_is_safe(name: &str) -> bool {
    if name.is_empty() || name.contains('\0') {
        return false;
    }
    // A backslash is a separator on Windows and an ordinary character on Unix,
    // so a name that is safe here can be a traversal there. Refusing it in both
    // directions is what makes one rule rather than two platform rules.
    if name.contains('\\') {
        return false;
    }
    // `C:` and any other drive-relative spelling.
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return false;
    }
    if name.starts_with('/') {
        return false;
    }
    !name
        .split('/')
        .any(|segment| segment == ".." || segment == ".")
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// One character, written out as a `.char` file.
///
/// Paths are strings so the function stays usable from a Tauri command, where
/// the caller's path arrives as JSON and a `PathBuf` round trip buys nothing.
pub fn export_char(
    cards_dir: &str,
    store: &dyn CardRevisionStore,
    character: &CharacterId,
    out_path: &str,
) -> Result<ExportSummary, CharError> {
    let card =
        cards::load_card(Path::new(cards_dir).join(format!("{character}.{CARD_EXTENSION}")))?;
    let history = store
        .load_card_revisions(character)
        .map_err(CharError::History)?;

    // A character nobody has edited has no chain at all. That is not a failure
    // and not an empty chain: the package still has to describe somebody, and the
    // one version in it is the card as authored.
    let revisions: Vec<PortableRevision> = if history.is_empty() {
        vec![PortableRevision {
            version: 0,
            parent: None,
            reason: "初始版本：角色卡作者所写的样子。 (v0: the card as its author wrote it.)"
                .to_string(),
            recorded_at: 0,
            source_turn_ids: Vec::new(),
            card: PortableCard::of(&card),
        }]
    } else {
        history.iter().map(PortableRevision::of).collect()
    };

    // The baseline defaults to the head, and the head is the *last* entry
    // rather than the largest version number: a chain is a line, and the order
    // `load_card_revisions` returned it in is the one guaranteed to be that line.
    let baseline = revisions.last().map_or(0, |r| r.version);

    // `card.json` carries the card **as of the baseline**, which is the head —
    // and the head is not the authored file once anybody has edited the card.
    // Reading the file here would ship a package whose headline card is a
    // version the recipient cannot see anywhere in the chain, and a reader that
    // ignored `history.json` would get a stranger's first draft. With no chain
    // at all the one synthesized revision *is* the authored card, so the same
    // lookup serves both cases.
    let baseline_card = revisions
        .iter()
        .find(|r| r.version == baseline)
        .map_or_else(|| PortableCard::of(&card), |r| r.card.clone());

    let card_doc = CardDocument {
        character: baseline_card,
        baseline_version: Some(baseline),
    };
    let version_count = revisions.len();
    let history_doc = HistoryDocument { revisions };

    let file = std::fs::File::create(out_path).map_err(|e| CharError::Unwritable {
        path: out_path.to_owned(),
        cause: e.to_string(),
    })?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    write_json(&mut zip, CARD_ENTRY, &card_doc, options)?;
    write_json(&mut zip, HISTORY_ENTRY, &history_doc, options)?;

    // Artwork travels only if the card already says where it lives. The package
    // does not go looking for a portrait: a ref the author never set is not an
    // invitation to scan their disk.
    let mut assets = 0usize;
    if let Some(reference) = card.extensions.profile_image_ref.as_deref() {
        assets += copy_asset(&mut zip, PORTRAIT_ENTRY, cards_dir, reference, options)?;
    }
    // Read independently of the portrait. An avatar is something the author
    // framed out of a picture, not something derivable from one: writing the
    // portrait's bytes under both names would ship a full-body image wearing an
    // avatar's label, and a round trip would lose the crop for good.
    if let Some(reference) = card.extensions.avatar_ref.as_deref() {
        assets += copy_asset(&mut zip, AVATAR_ENTRY, cards_dir, reference, options)?;
    }

    zip.finish().map_err(|e| CharError::Unwritable {
        path: out_path.to_owned(),
        cause: e.to_string(),
    })?;

    Ok(ExportSummary {
        character: character.clone(),
        path: out_path.to_owned(),
        versions: version_count,
        baseline_version: baseline,
        assets,
    })
}

/// What an export produced, for a caller that has to report it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    /// Whose card it is — named here for the report only; the file does not
    /// carry it.
    pub character: CharacterId,
    /// Where it was written.
    pub path: String,
    /// How many versions the package carries.
    pub versions: usize,
    /// Which one the package nominates as the starting point.
    pub baseline_version: u64,
    /// How many image files went in.
    pub assets: usize,
}

fn write_json<T: serde::Serialize, W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    name: &str,
    value: &T,
    options: zip::write::SimpleFileOptions,
) -> Result<(), CharError> {
    let json = serde_json::to_string_pretty(value).map_err(|e| CharError::Malformed {
        name: name.to_owned(),
        cause: e.to_string(),
    })?;
    zip.start_file(name, options)
        .map_err(|e| CharError::Unwritable {
            path: name.to_owned(),
            cause: e.to_string(),
        })?;
    zip.write_all(json.as_bytes())
        .map_err(|e| CharError::Unwritable {
            path: name.to_owned(),
            cause: e.to_string(),
        })
}

/// Copy one referenced asset into the package, if it resolves to a file.
///
/// A ref is resolved relative to the cast directory and nowhere else, and only
/// as a plain relative name. An absolute ref or one that climbs out of the cast
/// directory is refused here as well as at import: the exporter is the first
/// reader of its own author's card, and a card is a file that arrived from
/// somewhere too.
fn copy_asset<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    entry: &str,
    cards_dir: &str,
    reference: &str,
    options: zip::write::SimpleFileOptions,
) -> Result<usize, CharError> {
    if !entry_is_safe(reference) {
        return Err(CharError::UnsafeEntry {
            name: reference.to_owned(),
        });
    }
    let path = Path::new(cards_dir).join(reference);
    let Ok(bytes) = std::fs::read(&path) else {
        // A dangling ref is a card whose picture was deleted, not a broken
        // package. The character is still shareable without it — but the
        // silence is the problem: the author set a ref, the file is gone, and
        // the export looks identical to one that never had a picture. Warn.
        eprintln!("warning: asset reference {reference:?} does not resolve to a file; skipping");
        return Ok(0);
    };
    zip.start_file(entry, options)
        .map_err(|e| CharError::Unwritable {
            path: entry.to_owned(),
            cause: e.to_string(),
        })?;
    zip.write_all(&bytes).map_err(|e| CharError::Unwritable {
        path: entry.to_owned(),
        cause: e.to_string(),
    })?;
    Ok(1)
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// A package, read and checked but not yet installed.
///
/// Split from [`import_char`] so the hard validation — the three rules that make
/// a package safe to open at all — can be exercised without a cast to write
/// into, and so a caller that wants to *show* somebody what they were sent can
/// read the package without minting an id for it. Minting is not free of
/// consequence: it advances the watermark, so a preview must not do it.
#[derive(Debug, Clone, PartialEq)]
pub struct CharPackage {
    /// The card as of [`Self::baseline_version`].
    pub character: PortableCard,
    /// Every version the package carries, oldest first.
    pub revisions: Vec<PortableRevision>,
    /// Which version [`Self::character`] is.
    pub baseline_version: u64,
    /// Image entries the package carried, by entry name.
    pub assets: Vec<String>,
    /// The bytes of each image entry, paired with its name. Read here so that
    /// [`import_char`] can land them without re-opening the archive.
    pub asset_bytes: Vec<(String, Vec<u8>)>,
}

/// Read and check a package, installing nothing.
///
/// # Errors
///
/// Every refusal is a hard one, and there are exactly three shapes of it:
/// a name that leaves the package, a required entry that is absent, and a card
/// with no name. The rest is malformation, reported with the entry it was found
/// in.
pub fn read_package(path: &str) -> Result<CharPackage, CharError> {
    let file = std::fs::File::open(path).map_err(|e| CharError::Unreadable {
        path: path.to_owned(),
        cause: e.to_string(),
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| CharError::Unreadable {
        path: path.to_owned(),
        cause: e.to_string(),
    })?;

    // The whole-archive name check, before a single entry is looked up.
    let names: Vec<String> = archive.file_names().map(str::to_owned).collect();
    for name in &names {
        if !entry_is_safe(name) {
            return Err(CharError::UnsafeEntry { name: name.clone() });
        }
    }

    if !names.iter().any(|n| n == CARD_ENTRY) {
        return Err(CharError::MissingEntry {
            wanted: CARD_ENTRY.to_owned(),
            found: names,
        });
    }

    let card_doc: CardDocument = read_json(&mut archive, CARD_ENTRY)?;
    if card_doc.character.declared_name().is_empty() {
        return Err(CharError::Nameless {
            name: CARD_ENTRY.to_owned(),
        });
    }

    // A package with no history is a character nobody has edited. The card is
    // then version 0 of a chain of one, which is what it is.
    let revisions: Vec<PortableRevision> = if names.iter().any(|n| n == HISTORY_ENTRY) {
        let history: HistoryDocument = read_json(&mut archive, HISTORY_ENTRY)?;
        history.revisions
    } else {
        vec![PortableRevision {
            version: 0,
            parent: None,
            reason: String::new(),
            recorded_at: 0,
            source_turn_ids: Vec::new(),
            card: card_doc.character.clone(),
        }]
    };

    // Every revision's card is checked, not just the baseline's. A chain whose
    // v3 has no name is a chain a reader could be walked into, and the whole
    // point of shipping the chain is that the recipient may pick any of them.
    for revision in &revisions {
        if revision.card.declared_name().is_empty() {
            return Err(CharError::Nameless {
                name: format!("{HISTORY_ENTRY} v{}", revision.version),
            });
        }
    }

    let available: Vec<u64> = revisions.iter().map(|r| r.version).collect();
    let head = available.last().copied().unwrap_or(0);
    let baseline = card_doc.baseline_version.unwrap_or(head);
    if !available.contains(&baseline) {
        return Err(CharError::UnknownBaseline {
            requested: baseline,
            available,
        });
    }

    let asset_names: Vec<String> = names
        .iter()
        .filter(|n| n.as_str() == PORTRAIT_ENTRY || n.as_str() == AVATAR_ENTRY)
        .cloned()
        .collect();

    // Read the bytes of every image entry now, while the archive is open.
    // import_char needs them to land the pictures in the cards directory;
    // reading them here means the archive is opened once, not twice.
    let mut asset_bytes = Vec::new();
    for name in &asset_names {
        let mut entry = archive
            .by_name(name)
            .map_err(|e| CharError::EntryUnreadable {
                name: name.clone(),
                cause: e.to_string(),
            })?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| CharError::EntryUnreadable {
                name: name.clone(),
                cause: e.to_string(),
            })?;
        asset_bytes.push((name.clone(), bytes));
    }

    Ok(CharPackage {
        character: card_doc.character,
        revisions,
        baseline_version: baseline,
        assets: asset_names,
        asset_bytes,
    })
}

fn read_json<T: serde::de::DeserializeOwned, R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<T, CharError> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| CharError::EntryUnreadable {
            name: name.to_owned(),
            cause: e.to_string(),
        })?;
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|e| CharError::EntryUnreadable {
            name: name.to_owned(),
            cause: e.to_string(),
        })?;
    serde_json::from_str(&text).map_err(|e| CharError::Malformed {
        name: name.to_owned(),
        cause: e.to_string(),
    })
}

/// Read a package and install it into `cards_dir` under a freshly minted id.
///
/// # The order of operations, and why it is this order
///
/// 1. **Read and check the whole package** — including the traversal check —
///    before any id is issued. Minting advances a watermark, and a watermark
///    advanced by a package that then turned out to be malformed is a number
///    burnt for nothing. Refusing first costs nothing.
/// 2. **Mint** through [`cards::mint_id`], in the cast namespace. Not the
///    package's id, and not "the next free number" by looking at the directory —
///    those are different the moment anybody deletes a card, and the difference
///    costs a character their memory scope.
/// 3. **Write the card file** named after the minted id.
/// 4. **Replay the chain** into the store, renumbered from 0 under the new id.
///
/// Step 4 renumbers rather than preserving versions. A version number is a
/// position in *one* line of history; two characters cannot both be at v7 of
/// their own past and still be comparable, and the store's own chain check
/// (`insert_revision` refuses a parent that is not the head) would reject the
/// alternative anyway. What is preserved is everything a reader can see: the
/// order, the parent links, the reasons, the timestamps, and the content of each
/// version.
/// 目标 cast 里现有角色的 core.name 列表（同名检测用）。
/// 读 cards_dir 下所有 .char/json 卡的 core.name；读不动的卡跳过（不影响导入）。
fn list_cast_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let Ok(v): Result<serde_json::Value, _> = serde_json::from_str(&text) else {
            continue;
        };
        if let Some(n) = v.get("core").and_then(|c| c.get("name")).and_then(|n| n.as_str()) {
            names.push(n.to_string());
        }
    }
    names
}

/// 包内 baseline 卡的名字（同名比较用）。
fn card_name_of(pkg: &CharPackage) -> &str {
    let baseline = pkg
        .revisions
        .iter()
        .find(|r| r.version == pkg.baseline_version)
        .map(|r| &r.card)
        .unwrap_or(&pkg.character);
    baseline.core.name.as_str()
}

/// 包的元数据：名字 + 版本数 + 基线，读完即弃，不安装任何东西。
///
/// 给导入页列目录预览用：把文件夹里的 `.char` 包逐个 `read_package`，
/// 显示"这是谁、几个版本"。读不出的包也报出来（原因在 `CharError` 里），
/// 用户看得见文件夹里到底有什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMeta {
    /// 包内 baseline 卡的名字（可能为空——无名的包会被导入时拒收）。
    pub name: String,
    /// 包携带的版本数。
    pub versions: usize,
    /// 包标称的基线版本。
    pub baseline_version: u64,
}

/// 读一个包的元数据（[read_package] 的瘦身版，不带 asset 字节的后续使用方）。
///
/// # Errors
///
/// 与 [`read_package`] 相同：名字越界、缺 `card.json`、卡无名、损坏的归档。
pub fn package_meta(path: &str) -> Result<PackageMeta, CharError> {
    let pkg = read_package(path)?;
    Ok(PackageMeta {
        name: card_name_of(&pkg).to_string(),
        versions: pkg.revisions.len(),
        baseline_version: pkg.baseline_version,
    })
}

pub fn import_char(
    cards_dir: &str,
    store: &dyn CardRevisionStore,
    package_path: &str,
) -> Result<ImportSummary, CharError> {
    let package = read_package(package_path)?;

    let dir = Path::new(cards_dir);

    // 冲突检测（在发号之前判断，回执才有得说）：
    // 1) 包内是否违规携带了 id（正常导出剥掉，携带即违规）
    let package_id_present = !package.character.package_character_id.is_empty();
    // 2) 目标 cast 是否已有同名角色（永不覆盖 → 并存，mint 一个全新号）
    let same_name_exists = list_cast_names(dir)
        .iter()
        .any(|n| *n == card_name_of(&package));
    let id = cards::mint_id(dir, IdNamespace::Cast)?;

    // The baseline is what the card file holds: the character as the package
    // says to start from, which is not necessarily the newest version.
    let baseline_card = package
        .revisions
        .iter()
        .find(|r| r.version == package.baseline_version)
        .map(|r| r.card.clone())
        .unwrap_or_else(|| package.character.clone());
    let card = baseline_card.into_card(id.clone());

    let path = dir.join(format!("{id}.{CARD_EXTENSION}"));
    let json = cards::card_json_for_disk(&card).map_err(|cause| CharError::Unwritable {
        path: path.display().to_string(),
        cause,
    })?;
    std::fs::write(&path, format!("{json}\n")).map_err(|e| CharError::Unwritable {
        path: path.display().to_string(),
        cause: e.to_string(),
    })?;

    // Land the package's images in the cards directory. The exporter wrote
    // them because the card's profile_image_ref / avatar_ref pointed at them;
    // the importer must put them back, or the pictures arrive and are lost.
    // Each name is checked with entry_is_safe before a byte is written — the
    // same check the whole-archive scan already ran, repeated here because
    // the writer is a different trust boundary from the reader.
    let mut landed_assets = 0usize;
    for (name, bytes) in &package.asset_bytes {
        if !entry_is_safe(name) {
            return Err(CharError::UnsafeEntry { name: name.clone() });
        }
        let asset_path = dir.join(name);
        std::fs::write(&asset_path, bytes).map_err(|e| CharError::Unwritable {
            path: asset_path.display().to_string(),
            cause: e.to_string(),
        })?;
        landed_assets += 1;
    }

    // Replay oldest first. Each insert re-parents onto whatever the store says
    // the head is, so the order is the only thing that has to be right.
    let mut replayed = 0usize;
    for (position, revision) in package.revisions.iter().enumerate() {
        let replay_card = revision.card.clone().into_card(id.clone());
        let stored = CardRevision {
            character: id.clone(),
            version: position as u64,
            parent: position.checked_sub(1).map(|p| p as u64),
            // Derived by the store from the two cards it holds; carried here
            // only because the struct has the field.
            content_hash: dio_core::card_field::card_content_hash(&replay_card),
            card: replay_card,
            diff: Vec::<CardFieldDiff>::new(),
            reason: revision.reason.clone(),
            source_turn_ids: revision.source_turn_ids.clone(),
            recorded_at: revision.recorded_at,
        };
        store
            .insert_card_revision(&stored)
            .map_err(CharError::History)?;
        replayed += 1;
    }

    let note = match (same_name_exists, package_id_present) {
        (true, true) => ImportNote::SameNameAndPackageId,
        (true, false) => ImportNote::SameNameCoexists,
        (false, true) => ImportNote::PackageIdIgnored,
        (false, false) => ImportNote::Clean,
    };

    Ok(ImportSummary {
        character: id,
        path: path.display().to_string(),
        versions: replayed,
        baseline_version: package.baseline_version,
        name: card.core.name,
        assets: landed_assets,
        note,
    })
}

/// 导入时发生的事。回执用，让 GUI 说清楚"发生了什么"而不是只报成功。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportNote {
    /// 干净导入：目标 cast 无同名、包内无违规 id。
    Clean,
    /// 目标 cast 已有同名角色 → 永不覆盖，作为新角色并存（mint 了新号）。
    SameNameCoexists,
    /// 包内违规携带了 character_id → 已忽略，本地重新发号。
    PackageIdIgnored,
    /// 同名 + 违规 id 同时发生。
    SameNameAndPackageId,
}

impl ImportNote {
    /// 中文回执短语。⭐ Bilingual-ready
    pub fn message_zh(&self) -> &'static str {
        match self {
            ImportNote::Clean => "正常导入",
            ImportNote::SameNameCoexists => "同名角色已并存导入（未覆盖原有）",
            ImportNote::PackageIdIgnored => "包内 ID 已忽略，本地重新发号",
            ImportNote::SameNameAndPackageId => "同名并存 + 包内 ID 已忽略",
        }
    }
}

/// What an import produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    /// The id the character was given — a new one, never the package's.
    pub character: CharacterId,
    /// Where its card file was written.
    pub path: String,
    /// How many versions were replayed.
    pub versions: usize,
    /// Which version in the new chain corresponds to the package's baseline.
    pub baseline_version: u64,
    /// The character's name, for a report.
    pub name: String,
    /// How many image files were landed in the cards directory.
    pub assets: usize,
    /// 导入时发生什么冲突/异常，供回执区分。
    pub note: ImportNote,
}

// ---------------------------------------------------------------------------
// Persistence — writing a character's own artwork into the cast
// ---------------------------------------------------------------------------
//
// `export_char` and `import_char` only ever carry whatever reference the card
// already holds; neither writes one. A portrait that lived solely in the
// browser's localStorage was therefore invisible to both: it could not be
// displayed anywhere but the panel that read localStorage, and it never
// travelled with a `.char`. Persisting the image here — a file in the cast,
// plus a reference on the card — makes it a first-class part of the character
// file. The export then bundles it for free, and every reader (chat, list,
// the panel) reads the same on-disk source.

/// Which card reference a written image belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortraitSlot {
    /// `extensions.profile_image_ref` — the full-body 立绘.
    Portrait,
    /// `extensions.avatar_ref` — the cropped 1:1 head.
    Avatar,
}

impl PortraitSlot {
    /// The filename label, so two slots on one character never share a name.
    fn label(self) -> &'static str {
        match self {
            PortraitSlot::Portrait => "portrait",
            PortraitSlot::Avatar => "avatar",
        }
    }
}

/// An image to write, already decoded to bytes.
///
/// The GUI layer owns the base64 → bytes step; this crate only touches the
/// cast. The extension is carried so a JPEG 立绘 keeps its type instead of
/// being relabelled `.png`.
pub struct PortraitImage {
    pub slot: PortraitSlot,
    /// File extension without the dot: `png`, `jpeg`, `webp`.
    pub ext: String,
    pub bytes: Vec<u8>,
}

/// What a save pointed the card's references at, for a report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PortraitSaveSummary {
    /// New value of `profile_image_ref`, or `None` when it was cleared.
    pub profile_image_ref: Option<String>,
    /// New value of `avatar_ref`, or `None` when it was cleared.
    pub avatar_ref: Option<String>,
}

/// Write a character's own artwork into the cast and point the card at it.
///
/// Each entry of `images` is written as `{id}_{slot}.{ext}` — not a bare
/// `portrait.png` — because two characters in the same cast both keep their
/// own image, and a shared flat name would let a later save clobber an
/// earlier character's picture. The reference is the exact name written,
/// resolved against the cast root like every other asset.
///
/// Every slot in `clear` has its reference dropped; that slot's previously
/// referenced file is removed too, but only when it still sits under the cast
/// root and is a plain, safe name — an author's hand-written reference
/// elsewhere is never touched, and a failed delete is not an error.
///
/// The card file is rewritten in place (`card_json_for_disk`), not appended to
/// the revision chain: extensions are on-disk card data, and no reader of the
/// references looks anywhere else.
pub fn save_portrait_assets(
    cards_dir: &str,
    character: &CharacterId,
    images: &[PortraitImage],
    clear: &[PortraitSlot],
) -> Result<PortraitSaveSummary, CharError> {
    use PortraitSlot::{Avatar, Portrait};

    let dir = Path::new(cards_dir);
    let card_path = dir.join(format!("{character}.{CARD_EXTENSION}"));
    let mut card = cards::load_card(&card_path).map_err(CharError::CardLoad)?;

    let mut profile_ref = card.extensions.profile_image_ref.clone();
    let mut avatar_ref = card.extensions.avatar_ref.clone();

    for image in images {
        let file_name = format!(
            "{character}_{}.{ext}",
            image.slot.label(),
            ext = image.ext
        );
        let asset_path = dir.join(&file_name);
        std::fs::write(&asset_path, &image.bytes).map_err(|e| CharError::Unwritable {
            path: asset_path.display().to_string(),
            cause: e.to_string(),
        })?;
        match image.slot {
            Portrait => profile_ref = Some(file_name),
            Avatar => avatar_ref = Some(file_name),
        }
    }

    for slot in clear {
        match slot {
            Portrait => {
                if let Some(reference) = profile_ref.take() {
                    remove_referenced_asset(dir, &reference);
                }
            }
            Avatar => {
                if let Some(reference) = avatar_ref.take() {
                    remove_referenced_asset(dir, &reference);
                }
            }
        }
    }

    card.extensions.profile_image_ref = profile_ref.clone();
    card.extensions.avatar_ref = avatar_ref.clone();

    let json = cards::card_json_for_disk(&card).map_err(|cause| CharError::Unwritable {
        path: card_path.display().to_string(),
        cause,
    })?;
    std::fs::write(&card_path, format!("{json}\n")).map_err(|e| CharError::Unwritable {
        path: card_path.display().to_string(),
        cause: e.to_string(),
    })?;

    Ok(PortraitSaveSummary {
        profile_image_ref: profile_ref,
        avatar_ref,
    })
}

/// Remove a cleared slot's image file.
///
/// Only a plain, safe name inside the cast is deleted; everything else is left
/// alone. Best effort by design — the reference is already dropped, so a file
/// that survives is at worst an orphan, never a broken card.
fn remove_referenced_asset(dir: &Path, reference: &str) {
    if !entry_is_safe(reference) {
        return;
    }
    let path = dir.join(reference);
    let _ = std::fs::remove_file(&path);
}
