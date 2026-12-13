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
//! ├── raw.png         optional — the untouched original upload
//! ├── portrait.png    optional — the framed 立绘
//! ├── avatar.png      optional — the cropped 1:1 head
//! └── old/v1/…        optional — every archived image generation, as
//!                                   `old/v{n}/raw|portrait|avatar.{ext}`
//! ```
//!
//! The image refs the card carries are id-free here — `raw.png`, not
//! `char_00000001_raw.png` — because the id does not travel (the rule above).
//! The importer re-attaches the freshly minted id to every reference, and lands
//! the matching bytes under the per-character names `save_portrait_revision`
//! writes. `old/` is carried whole, unreferenced, so a re-uploaded character
//! arrives with its full version chain intact.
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

use serde::Serialize;

use crate::cards::{self, IdNamespace, CARD_EXTENSION};

/// The entry every package must have.
pub const CARD_ENTRY: &str = "card.json";

/// The entry carrying the version chain.
pub const HISTORY_ENTRY: &str = "history.json";

/// The schema version a package that names none is taken to be written in.
fn current_schema_version() -> String {
    dio_core::character_card::CARD_SCHEMA_VERSION.to_owned()
}

/// The three image slots a character carries, and where each one lands:
/// on disk as `{id}_{label}.{ext}` inside the cast, and in a package as the
/// portable, id-free `{label}.{ext}`. The extension is whatever the author's
/// file used, so a JPEG 立绘 keeps its type end to end.
const RAW_LABEL: &str = "raw";
const PORTRAIT_LABEL: &str = "portrait";
const AVATAR_LABEL: &str = "avatar";

/// Where the id-free archive of a character's earlier image generations ships
/// in a package. On disk it is `{id}_old/v{n}/{label}.{ext}`; in a package it
/// is `old/v{n}/{label}.{ext}`.
pub const OLD_DIR: &str = "old";

/// The extension of a filename, or `png` for a name with none — the one a
/// freshly minted, extensionless reference would have.
fn ext_of(name: &str) -> &str {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png")
}

/// The on-disk directory holding a character's archived image generations.
fn archive_dir_name(character: &CharacterId) -> String {
    format!("{character}_old")
}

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

impl CharError {
    /// 稳定错误码：跨进程边界只传它，界面层据此生成中文句子。
    ///
    /// [`fmt::Display`] 的输出是给日志与排查用的英文散文，不是回执 ——
    /// 它一旦被原样显示，用户看到的就是一句英文。
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreadable { .. } => "unreadable",
            Self::UnsafeEntry { .. } => "unsafe_entry",
            Self::MissingEntry { .. } => "missing_entry",
            Self::EntryUnreadable { .. } => "entry_unreadable",
            Self::Malformed { .. } => "malformed",
            Self::Nameless { .. } => "nameless",
            Self::UnknownBaseline { .. } => "unknown_baseline",
            Self::Mint(_) => "mint",
            Self::CardLoad(_) => "card_load",
            Self::History(_) => "history",
            Self::Unwritable { .. } => "unwritable",
        }
    }

    /// 可以展示给用户的具体对象（条目名 / 文件路径 / 版本号）。
    ///
    /// 只放名词性信息：`cause` 是 zip 或 serde 的英文报错，属于日志，不进来。
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::UnsafeEntry { name }
            | Self::EntryUnreadable { name, .. }
            | Self::Malformed { name, .. } => Some(name.clone()),
            Self::MissingEntry { wanted, .. } => Some(wanted.clone()),
            Self::UnknownBaseline { requested, .. } => Some(format!("v{requested}")),
            // 只要文件名：回执行本身已经点过是哪个角色 / 哪个包，整条路径是噪音。
            Self::Unwritable { path, .. } => Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            _ => None,
        }
    }
}

/// 失败回执的机器可读形态。
///
/// 界面文案住在前端：这里只给稳定码与具体对象，不拼任何面向用户的句子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CharFailure {
    /// 稳定错误码，见 [`CharError::code`]。
    pub code: &'static str,
    /// 具体对象；没有时为 None。
    pub detail: Option<String>,
}

impl From<&CharError> for CharFailure {
    fn from(e: &CharError) -> Self {
        Self {
            code: e.code(),
            detail: e.detail(),
        }
    }
}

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
    /// 公开身份，原样带走。
    #[serde(default)]
    pub public_title: String,
    /// 称呼，原样带走。
    #[serde(default)]
    pub aliases: Vec<String>,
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
            public_title: String::new(),
            aliases: Vec::new(),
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
                public_title: card.core.public_title.clone(),
                aliases: card.core.aliases.clone(),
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
                public_title: self.core.public_title,
                aliases: self.core.aliases,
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

/// Whether an entry is one of the package's image entries, not its documents.
///
/// Two shapes, matching what [`export_char`] writes: a top-level
/// `{label}.{ext}` — the current generation's raw copy, framed 立绘, and
/// cropped head — and anything under `old/`, the carried archive. Everything
/// else is a document (`card.json`, `history.json`) or something we wrote and
/// do not recognise, which is neither.
fn is_portrait_asset_entry(name: &str) -> bool {
    if name.starts_with("old/") {
        return true;
    }
    matches!(
        name.split('.').next(),
        Some(RAW_LABEL) | Some(PORTRAIT_LABEL) | Some(AVATAR_LABEL)
    )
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

    // The image refs travel id-free: `{label}.{ext}`, never `{id}_{label}.{ext}`.
    // They are computed once, from the head card, and stamped onto every card in
    // the package — the baseline and each revision — because a recipient picks
    // any version and each must point at the same shipped art.
    let p_raw = portable_name(&card.extensions.raw_ref, RAW_LABEL);
    let p_profile = portable_name(&card.extensions.profile_image_ref, PORTRAIT_LABEL);
    let p_avatar = portable_name(&card.extensions.avatar_ref, AVATAR_LABEL);

    // A character nobody has edited has no chain at all. That is not a failure
    // and not an empty chain: the package still has to describe somebody, and the
    // one version in it is the card as authored.
    let revisions: Vec<PortableRevision> = if history.is_empty() {
        let mut card0 = PortableCard::of(&card);
        apply_portable_refs(&mut card0, &p_raw, &p_profile, &p_avatar);
        vec![PortableRevision {
            version: 0,
            parent: None,
            reason: "初始版本：角色卡作者所写的样子。 (v0: the card as its author wrote it.)"
                .to_string(),
            recorded_at: 0,
            source_turn_ids: Vec::new(),
            card: card0,
        }]
    } else {
        history
            .iter()
            .map(|revision| {
                let mut portable = PortableRevision::of(revision);
                apply_portable_refs(&mut portable.card, &p_raw, &p_profile, &p_avatar);
                portable
            })
            .collect()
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
    let mut baseline_card = revisions
        .iter()
        .find(|r| r.version == baseline)
        .map_or_else(|| PortableCard::of(&card), |r| r.card.clone());
    apply_portable_refs(&mut baseline_card, &p_raw, &p_profile, &p_avatar);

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
    // invitation to scan their disk. Each slot is read independently — a raw
    // copy, a framed 立绘, and a cropped head are three separate files, and one
    // the author never set must not be filled in from another.
    let mut assets = 0usize;
    if let (Some(name), Some(source)) = (p_raw.clone(), card.extensions.raw_ref.clone()) {
        assets += copy_asset(&mut zip, &name, cards_dir, &source, options)?;
    }
    if let (Some(name), Some(source)) =
        (p_profile.clone(), card.extensions.profile_image_ref.clone())
    {
        assets += copy_asset(&mut zip, &name, cards_dir, &source, options)?;
    }
    if let (Some(name), Some(source)) = (p_avatar.clone(), card.extensions.avatar_ref.clone()) {
        assets += copy_asset(&mut zip, &name, cards_dir, &source, options)?;
    }

    // The whole archive, unreferenced but carried: a re-uploaded character
    // arrives with its version chain intact, whatever the recipient does with it.
    assets += export_archive(&mut zip, cards_dir, character, options)?;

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

/// The id-free name a card reference ships under: `{label}.{ext}`.
///
/// The extension comes from the reference's own filename, so a JPEG keeps its
/// type. A reference that names no extension ships as `.png` — the default a
/// freshly minted reference carries — and a reader that meets it lands it as
/// such, which is the only sensible reading of a name with no extension.
fn portable_name(reference: &Option<String>, label: &str) -> Option<String> {
    reference
        .as_ref()
        .map(|name| format!("{label}.{}", ext_of(name)))
}

/// Stamp the id-free image references onto a card about to travel.
///
/// Ids do not cross the boundary (the rule the whole module turns on), so the
/// per-character `{id}_{label}.{ext}` names a card holds on disk are replaced
/// with the bare `{label}.{ext}` the package ships and the importer re-mints.
/// `None` means the slot was never set, and a `None` that stays `None` is what
/// a reader with no such image is owed.
fn apply_portable_refs(
    card: &mut PortableCard,
    raw: &Option<String>,
    profile: &Option<String>,
    avatar: &Option<String>,
) {
    card.extensions.raw_ref = raw.clone();
    card.extensions.profile_image_ref = profile.clone();
    card.extensions.avatar_ref = avatar.clone();
}

/// Ship a character's entire archive under `{OLD_DIR}/…`.
///
/// `{id}_old/v{n}/{label}.{ext}` on disk becomes `old/v{n}/{label}.{ext}` in
/// the package: the per-character prefix is dropped the way every image name is,
/// and the importer swaps it back for the minted id. The entries are carried,
/// not referenced — a version chain the recipient may or may not use — so a
/// generation directory that vanished mid-walk is skipped, not fatal.
fn export_archive<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    cards_dir: &str,
    character: &CharacterId,
    options: zip::write::SimpleFileOptions,
) -> Result<usize, CharError> {
    let base = Path::new(cards_dir).join(archive_dir_name(character));
    let Ok(generations) = std::fs::read_dir(&base) else {
        return Ok(0);
    };
    let mut count = 0usize;
    for generation in generations.flatten() {
        let generation_name = generation.file_name();
        let Some(name) = generation_name.to_str() else {
            continue;
        };
        if !name.starts_with("v") {
            continue;
        }
        let Ok(files) = std::fs::read_dir(generation.path()) else {
            continue;
        };
        for file in files.flatten() {
            let file_name_os = file.file_name();
            let Some(file_name) = file_name_os.to_str() else {
                continue;
            };
            let bytes = match std::fs::read(file.path()) {
                Ok(bytes) => bytes,
                // A file that disappears between listing and reading is not an
                // export failure; the rest of the archive still ships.
                Err(_) => continue,
            };
            let entry = format!("{OLD_DIR}/{name}/{file_name}");
            zip.start_file(&entry, options)
                .map_err(|e| CharError::Unwritable {
                    path: entry.to_owned(),
                    cause: e.to_string(),
                })?;
            zip.write_all(&bytes).map_err(|e| CharError::Unwritable {
                path: entry.to_owned(),
                cause: e.to_string(),
            })?;
            count += 1;
        }
    }
    Ok(count)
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
        .filter(|n| is_portrait_asset_entry(n))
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
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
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
        if let Some(n) = v
            .get("core")
            .and_then(|c| c.get("name"))
            .and_then(|n| n.as_str())
        {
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

/// The per-character, on-disk name a portable image reference lands under:
/// `{id}_{label}.{ext}`, the mirror of [`export_char`]'s id-free
/// `{label}.{ext}`. The extension is carried, not defaulted, so a JPEG that
/// shipped as `portrait.jpeg` lands as `{id}_portrait.jpeg`, not a relabelled
/// `portrait.png`.
fn localize_ref(id: &CharacterId, portable: &str) -> String {
    let ext = ext_of(portable);
    let label = portable
        .strip_suffix(&format!(".{ext}"))
        .unwrap_or(portable);
    format!("{id}_{label}.{ext}")
}

/// Re-attach the minted id to a card's three image references.
///
/// The package carries them id-free; the card that lands in the cast names
/// them per character, the way [`save_portrait_revision`] writes them, so that a
/// later re-export reads the same shapes back. A reference that was never set
/// stays unset.
fn localize_refs(card: &mut PortableCard, id: &CharacterId) {
    card.extensions.raw_ref = card
        .extensions
        .raw_ref
        .as_ref()
        .map(|reference| localize_ref(id, reference));
    card.extensions.profile_image_ref = card
        .extensions
        .profile_image_ref
        .as_ref()
        .map(|reference| localize_ref(id, reference));
    card.extensions.avatar_ref = card
        .extensions
        .avatar_ref
        .as_ref()
        .map(|reference| localize_ref(id, reference));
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

/// Import one `.char` package into a cards directory, appending its revisions
/// to the store's chain. Conflicts (same-name cards, illegal ids) are reported
/// in the summary rather than aborting the import.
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
    // says to start from, which is not necessarily the newest version. Its image
    // references still carry the exporter's id-free names, so the freshly
    // minted id is re-attached before the card is written — otherwise the file
    // would point at `raw.png`, which nobody named that here.
    let mut baseline_card = package
        .revisions
        .iter()
        .find(|r| r.version == package.baseline_version)
        .map(|r| r.card.clone())
        .unwrap_or_else(|| package.character.clone());
    localize_refs(&mut baseline_card, &id);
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

    // Land the package's images in the cards directory. A top-level
    // `{label}.{ext}` entry is a current-generation image: it is written under
    // the per-character name the card now references, so the reference and the
    // file agree. An entry under `old/` is an archived generation: its `old/`
    // is swapped for the minted id's `{id}_old/` so the version chain lands
    // beside the character it belongs to. Each name is checked with
    // entry_is_safe before a byte is written — the same check the whole-archive
    // scan already ran, repeated here because the writer is a different trust
    // boundary from the reader.
    let mut landed_assets = 0usize;
    for (name, bytes) in &package.asset_bytes {
        if !entry_is_safe(name) {
            return Err(CharError::UnsafeEntry { name: name.clone() });
        }
        let target = match name.strip_prefix("old/") {
            Some(rest) => dir.join(format!("{id}_old/{rest}")),
            None => dir.join(localize_ref(&id, name)),
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CharError::Unwritable {
                path: parent.display().to_string(),
                cause: e.to_string(),
            })?;
        }
        std::fs::write(&target, bytes).map_err(|e| CharError::Unwritable {
            path: target.display().to_string(),
            cause: e.to_string(),
        })?;
        landed_assets += 1;
    }

    // Replay oldest first. Each insert re-parents onto whatever the store says
    // the head is, so the order is the only thing that has to be right.
    let mut replayed = 0usize;
    for (position, revision) in package.revisions.iter().enumerate() {
        let mut replay_portable = revision.card.clone();
        localize_refs(&mut replay_portable, &id);
        let replay_card = replay_portable.into_card(id.clone());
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
    /// 稳定码：界面按它出中文短语，后端不拼句子。
    pub fn code(&self) -> &'static str {
        match self {
            ImportNote::Clean => "clean",
            ImportNote::SameNameCoexists => "same_name",
            ImportNote::PackageIdIgnored => "package_id_ignored",
            ImportNote::SameNameAndPackageId => "same_name_and_package_id",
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
    /// `extensions.raw_ref` — the untouched original upload.
    Raw,
    /// `extensions.profile_image_ref` — the framed 立绘.
    Portrait,
    /// `extensions.avatar_ref` — the cropped 1:1 head.
    Avatar,
}

impl PortraitSlot {
    /// The filename label, so two slots on one character never share a name.
    fn label(self) -> &'static str {
        match self {
            PortraitSlot::Raw => RAW_LABEL,
            PortraitSlot::Portrait => PORTRAIT_LABEL,
            PortraitSlot::Avatar => AVATAR_LABEL,
        }
    }
}

/// An image to write, already decoded to bytes.
///
/// The GUI layer owns the base64 → bytes step; this crate only touches the
/// cast. The extension is carried so a JPEG 立绘 keeps its type instead of
/// being relabelled `.png`.
pub struct PortraitImage {
    /// Which slot this image fills.
    pub slot: PortraitSlot,
    /// File extension without the dot: `png`, `jpeg`, `webp`.
    pub ext: String,
    /// The image bytes, already decoded from the data URL.
    pub bytes: Vec<u8>,
}

/// What a save pointed the card's references at, for a report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PortraitSaveSummary {
    /// New value of `raw_ref`, or `None` when it was cleared.
    pub raw_ref: Option<String>,
    /// New value of `profile_image_ref`, or `None` when it was cleared.
    pub profile_image_ref: Option<String>,
    /// New value of `avatar_ref`, or `None` when it was cleared.
    pub avatar_ref: Option<String>,
    /// The version this save became on the character's chain.
    pub version: u64,
}

/// One explicit save of a character's artwork.
///
/// 立绘操作是「改角色」：每一次保存都是版本链上一条 revision。`reason` 由调用方给出
/// （如「portrait: 保存立绘」），chain 的 `source_turn_ids` 标记为人操作。
///
/// `images` 是要写入的槽位（出现 = 写入/覆盖），`clear` 是要清空的槽位。取景框是
/// 该次保存的完整状态：`Some(v)` 写 `extensions.portrait_crop` / `avatar_crop`，
/// `None` = 移除该字段（全量状态，不是增量补丁）。
pub struct PortraitSave {
    /// Slots to write — an entry replaces whatever the slot held.
    pub images: Vec<PortraitImage>,
    /// Slots to clear — the ref drops and the referenced file is removed.
    pub clear: Vec<PortraitSlot>,
    /// New value for `extensions.portrait_crop`; `None` removes it.
    pub portrait_crop: Option<serde_json::Value>,
    /// New value for `extensions.avatar_crop`; `None` removes it.
    pub avatar_crop: Option<serde_json::Value>,
    /// Recorded on the revision this save becomes.
    pub reason: String,
    /// Milliseconds since the Unix epoch; caller supplies so both writes agree.
    pub recorded_at: i64,
}

/// What a save did, for the report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PortraitSaveOutcome {
    /// What the save pointed the card's references at.
    pub summary: PortraitSaveSummary,
    /// The archive directory the retired generation landed in (`v{n}`), if any.
    pub archived_into: Option<u64>,
}

/// Write a save's images into the cast, point the card at them, and record the
/// change as a revision on the character's chain — one atomic step from the
/// caller's point of view (disk and chain advance together or the call fails
/// loudly naming what did land).
///
/// Two writes, two sources of truth, both updated here:
///
/// - **The revision chain** (`card_revisions` table). The chain is the record
///   of "what this character was at each version"; the UI reads it for history
///   and rollback. The new revision is built from the *head* card with the
///   extensions replaced — field edits made after the last portrait save are
///   not lost, and the diff this save contributes is the extensions alone.
/// - **The authored file** (`{id}.json`). The image readers resolve refs from
///   it (`get_character_avatar` and friends); a chain that knows about the new
///   refs but an authored file that does not is a portrait that saved
///   everywhere except where it is read. The file is rewritten
///   surgically: only the `extensions` object is replaced, everything else —
///   `core`, `cold_start`, the human-authored prose — is left byte-for-byte.
///
/// The retired generation moves to `{id}_old/v{n}/` where `n` is the version
/// this save becomes (or the next free number if that name is taken by a
/// legacy archive), together with a `manifest.json` recording which revision
/// retired it and under which refs. Rollback restores the target generation
/// by matching refs against those manifests.
///
/// When the character has no chain yet, the authored card is first recorded as
/// version 0 (baseline) so that "restore the card as authored" stays
/// expressible; the save then becomes v1.
pub fn save_portrait_revision<S: dio_core::card_revision::CardRevisionStore + ?Sized>(
    store: &S,
    cards_dir: &str,
    character: &CharacterId,
    save: PortraitSave,
) -> Result<PortraitSaveOutcome, CharError> {
    use dio_core::card_field::{card_content_hash, diff_cards};

    let dir = Path::new(cards_dir);
    let card_path = dir.join(format!("{character}.{CARD_EXTENSION}"));
    let authored = cards::load_card(&card_path).map_err(CharError::CardLoad)?;

    // 立绘保存需要链：没有链的老角色先把「作者写下的卡（含当前资产指针）」记为 v0。
    crate::card_apply::seed_baseline(store, character, &authored, save.recorded_at)
        .map_err(|e| CharError::History(format!("{e}")))?;
    let head = crate::card_apply::head_revision(store, character)
        .map_err(|e| CharError::History(format!("{e}")))?;

    // 读图路径的来源是磁盘 extensions，链上可能是旧值（立绘一直没走链）。
    // 以磁盘 extensions 为基底，保存后链追上磁盘。
    let mut ext = authored.extensions.clone();

    // 记录 vN+1；归档目录名如有历史冲突，顺延到可用编号，manifest.card_version 如实记录。
    let version = head.version.saturating_add(1);
    let archived_into = archive_current_generation(
        dir,
        character,
        &authored,
        version,
        &save.reason,
        save.recorded_at,
    );

    // 写入 flat 文件，引用指向它们。
    let mut raw_ref = ext.raw_ref.clone();
    let mut profile_ref = ext.profile_image_ref.clone();
    let mut avatar_ref = ext.avatar_ref.clone();
    for image in &save.images {
        let file_name = format!("{character}_{}.{ext}", image.slot.label(), ext = image.ext);
        let asset_path = dir.join(&file_name);
        std::fs::write(&asset_path, &image.bytes).map_err(|e| CharError::Unwritable {
            path: asset_path.display().to_string(),
            cause: e.to_string(),
        })?;
        match image.slot {
            PortraitSlot::Raw => raw_ref = Some(file_name),
            PortraitSlot::Portrait => profile_ref = Some(file_name),
            PortraitSlot::Avatar => avatar_ref = Some(file_name),
        }
    }

    for slot in &save.clear {
        match slot {
            PortraitSlot::Raw => {
                if let Some(reference) = raw_ref.take() {
                    remove_referenced_asset(dir, &reference);
                }
            }
            PortraitSlot::Portrait => {
                if let Some(reference) = profile_ref.take() {
                    remove_referenced_asset(dir, &reference);
                }
            }
            PortraitSlot::Avatar => {
                if let Some(reference) = avatar_ref.take() {
                    remove_referenced_asset(dir, &reference);
                }
            }
        }
    }

    ext.raw_ref = raw_ref.clone();
    ext.profile_image_ref = profile_ref.clone();
    ext.avatar_ref = avatar_ref.clone();
    ext.portrait_crop = save.portrait_crop.clone();
    ext.avatar_crop = save.avatar_crop.clone();

    // Surgical disk rewrite: only the `extensions` object is replaced.
    replace_extensions_on_disk(&card_path, &ext)?;

    // 版本链：以 head 为底，仅 extensions 变化 → diff 如实记录。
    let new_card = dio_core::character_card::CharacterCard {
        extensions: ext,
        ..head.card.clone()
    };
    let diff = diff_cards(&head.card, &new_card);
    if save.images.is_empty() && save.clear.is_empty() && diff.is_empty() {
        // 没有任何槽位变化也没有裁剪框变化 —— 调用方应避免触发（前端已拦），这里兜底。
        return Err(CharError::History("立绘没有任何变化，无需保存".to_string()));
    }
    let revision = dio_core::card_revision::CardRevision {
        character: character.clone(),
        version,
        parent: Some(head.version),
        content_hash: card_content_hash(&new_card),
        card: new_card,
        diff,
        reason: save.reason.clone(),
        source_turn_ids: vec!["user:portrait-save".to_string()],
        recorded_at: save.recorded_at,
    };
    store.insert_card_revision(&revision).map_err(|message| {
        CharError::History(format!(
            "立绘已写入磁盘并归档，但链上未能记一笔：{message}。（归档目录：{}）",
            archived_into
                .map(|n| format!("v{n}"))
                .unwrap_or_else(|| "无".into())
        ))
    })?;

    // 孤儿平铺文件：{id}_{slot}.* 里不在新引用中的一律清掉。
    // 刚才归档的那几代文件已被移走；这里删的都是「从未被引用/已不再引用」的残留。
    sweep_stale_flat_assets(dir, character, &raw_ref, &profile_ref, &avatar_ref);

    Ok(PortraitSaveOutcome {
        summary: PortraitSaveSummary {
            raw_ref,
            profile_image_ref: profile_ref,
            avatar_ref,
            version,
        },
        archived_into,
    })
}

/// Move the card's current trio into an archive directory, and write the
/// manifest that makes the move auditable.
///
/// Each present reference is relocated — not copied — to
/// `{id}_old/v{n}/{label}.{ext}` where `n` is the version this save becomes
/// (or the next free number if that name is taken by a legacy archive). A
/// move that fails leaves the file where it is; the new write will then
/// overwrite the flat name, and a reference that simply wasn't set means
/// there was nothing of that slot to keep. Best effort by design, for the
/// same reason as [`remove_referenced_asset`]: an orphan is worse than a lost
/// version, not the other way round.
///
/// The manifest records which revision retired this generation and under
/// which refs — rollback locates the target by matching refs, not by guessing
/// which `v{n}` the target lived in.
///
/// Returns the archive directory number actually used (the caller reports it),
/// or `None` when there was nothing to archive.
fn archive_current_generation(
    dir: &Path,
    character: &CharacterId,
    card: &CharacterCard,
    version: u64,
    reason: &str,
    recorded_at: i64,
) -> Option<u64> {
    let slots: [(PortraitSlot, &Option<String>); 3] = [
        (PortraitSlot::Raw, &card.extensions.raw_ref),
        (PortraitSlot::Portrait, &card.extensions.profile_image_ref),
        (PortraitSlot::Avatar, &card.extensions.avatar_ref),
    ];
    let present: Vec<(PortraitSlot, String)> = slots
        .iter()
        .filter_map(|(slot, reference)| reference.as_ref().map(|name| (*slot, name.clone())))
        .collect();
    if present.is_empty() {
        return None;
    }

    let base = dir.join(archive_dir_name(character));
    let archive_version = next_free_archive(&base, version);
    let dest_dir = base.join(format!("v{archive_version}"));
    let _ = std::fs::create_dir_all(&dest_dir);

    let mut refs = serde_json::Map::new();
    for (slot, reference) in &present {
        let ext = ext_of(reference);
        let from = dir.join(reference);
        let to = dest_dir.join(format!("{}.{ext}", slot.label()));
        if std::fs::rename(&from, &to).is_ok() {
            refs.insert(
                slot.label().to_string(),
                serde_json::Value::String(reference.clone()),
            );
        }
    }

    let manifest = serde_json::json!({
        "archive": archive_version,
        "card_version": version,
        "reason": reason,
        "recorded_at": recorded_at,
        "refs": refs,
    });
    if let Ok(json) = serde_json::to_string_pretty(&manifest) {
        let _ = std::fs::write(dest_dir.join("manifest.json"), format!("{json}\n"));
    }
    Some(archive_version)
}

/// Replace the `extensions` object in the authored file on disk, leaving
/// everything else — `core`, `cold_start`, the human-authored prose — byte-for-byte.
///
/// 读图路径（`get_character_avatar` 们）从磁盘解析 ref，链上只有审计/回滚读得到。
/// 立绘保存必须让磁盘跟上。全文件重写会覆盖作者的散文（card_apply 明确禁止），
/// 所以只替换 extensions 一个顶层键。
fn replace_extensions_on_disk(
    card_path: &Path,
    extensions: &dio_core::character_card::Extensions,
) -> Result<(), CharError> {
    let content = std::fs::read_to_string(card_path).map_err(|e| CharError::Unwritable {
        path: card_path.display().to_string(),
        cause: e.to_string(),
    })?;
    let mut root: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| CharError::Malformed {
            name: card_path.display().to_string(),
            cause: e.to_string(),
        })?;
    let ext_value = serde_json::to_value(extensions).map_err(|e| CharError::Malformed {
        name: card_path.display().to_string(),
        cause: e.to_string(),
    })?;
    let Some(root_object) = root.as_object_mut() else {
        return Err(CharError::Malformed {
            name: card_path.display().to_string(),
            cause: "card is not a JSON object".to_string(),
        });
    };
    root_object.insert("extensions".to_string(), ext_value);
    let json = serde_json::to_string_pretty(&root).map_err(|e| CharError::Malformed {
        name: card_path.display().to_string(),
        cause: e.to_string(),
    })?;
    let tmp = card_path.with_extension(format!("{}.tmp", CARD_EXTENSION));
    std::fs::write(&tmp, format!("{json}\n")).map_err(|e| CharError::Unwritable {
        path: tmp.display().to_string(),
        cause: e.to_string(),
    })?;
    std::fs::rename(&tmp, card_path).map_err(|e| CharError::Unwritable {
        path: card_path.display().to_string(),
        cause: e.to_string(),
    })?;
    Ok(())
}

/// Sweep stale flat `{id}_{slot}.*` files that the (new) card does not reference.
///
/// The retired generation's files were moved into the archive, so what remains
/// flat and unreferenced is residue from earlier builds or failed renames —
/// the exact class of orphan that used to pile up beside the current refs.
/// Only `{id}_{label}.*` flat files are touched, and only when a plain safe
/// name; anything the new card references is skipped by construction.
fn sweep_stale_flat_assets(
    dir: &Path,
    character: &CharacterId,
    raw_ref: &Option<String>,
    profile_ref: &Option<String>,
    avatar_ref: &Option<String>,
) {
    use std::collections::HashSet;
    let keep: HashSet<&str> = [raw_ref, profile_ref, avatar_ref]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(&format!("{character}_")) {
            continue;
        }
        let flat_label = name[format!("{character}_").len()..].split('.').next();
        if !matches!(flat_label, Some("raw" | "portrait" | "avatar")) {
            continue;
        }
        if keep.contains(name) {
            continue;
        }
        let _ = std::fs::remove_file(entry.path());
    }
}

/// The smallest archive number at or after `version` that is not taken yet.
/// 全卡回滚 + 立绘恢复：与现有 `rollback_card_version` 同语义（追加一条新
/// revision，不抹掉历史），但保证目标版本的立绘回来了。
///
/// 为什么需要这条路径：立绘资产被链上的 refs 指着，而回滚会把 refs 写回目标值。
/// 若中间有人换过立绘，目标世代的文件早已被归档（甚至被删除），回滚后 refs 会
/// 指向不存在的 flat 名——头像要么显示不出来，要么显示的是别人的世代。
///
/// 恢复策略（全程在内存里规划，落盘前失败都不会动链）：
///
/// 1. 目标世代在被「目标之后的第一个立绘 revision（reason 以 `portrait` 开头）」
///    取代时被整体归档，目录由其 manifest 标记 `card_version`。找这个 revision、
///    取对应归档目录——无歧义，因为中间没有任何立绘变更。
/// 2. 当前世代（读图源：磁盘 extensions，兜底链上 head）先归档到回滚版本
///    `v{head+1}/`——与立绘保存同一机制、同一编号，审计一致。
/// 3. 目标世代的文件 **copy** 成 flat（refs 的名字），归档目录保留原样。
/// 4. 版本链落地；然后磁盘 extensions 换成目标值——读图路径从磁盘读。
///    回滚只写全局链：角色卡是全局作者资产，会话实例由用户显式 rebase 决定
///    是否跟随，回滚不替任何会话做这个决定。
///
/// 字段回滚（目标与 head 的立绘一致）直接走纯链回滚，不碰文件。
///
/// 返回新 revision + 给人看的说明（恢复了什么、什么没能恢复）。
pub fn rollback_preserving_portraits<S>(
    store: &S,
    cards_dir: &str,
    character: &CharacterId,
    target: u64,
    reason: &str,
    recorded_at: i64,
) -> Result<(dio_core::card_revision::CardRevision, Vec<String>), CharError>
where
    S: dio_core::card_revision::CardRevisionStore + ?Sized,
{
    let mut notes: Vec<String> = Vec::new();
    let dir = Path::new(cards_dir);
    let card_path = dir.join(format!("{character}.{CARD_EXTENSION}"));

    // 链上读历史：目标卡（要恢复的 refs）与 head（当前值）。
    let history = crate::card_apply::history(store, character)
        .map_err(|e| CharError::History(e.to_string()))?;
    let Some(head) = history.last().cloned() else {
        return Err(CharError::History("角色没有版本链".to_string()));
    };
    if target == head.version {
        // 与 plan_rollback 的无操作拒绝保持同一句式，调用方（Tauri）依赖它识别。
        return Err(CharError::History(
            "already reads the proposed value".to_string(),
        ));
    }
    let Some(target_card) = history
        .iter()
        .find(|r| r.version == target)
        .map(|r| r.card.clone())
    else {
        return Err(CharError::History(format!(
            "角色没有版本 {target}（现有版本到 v{}）",
            head.version
        )));
    };

    // 读图源 = 磁盘 extensions（历史误差时兜底链上 head）。
    let disk = cards::load_card(&card_path).ok();
    let current_ext = disk
        .as_ref()
        .map(|c| &c.extensions)
        .unwrap_or(&head.card.extensions)
        .clone();
    let target_ext = target_card.extensions.clone();

    let same_portrait = current_ext.raw_ref == target_ext.raw_ref
        && current_ext.profile_image_ref == target_ext.profile_image_ref
        && current_ext.avatar_ref == target_ext.avatar_ref
        && current_ext.portrait_crop == target_ext.portrait_crop
        && current_ext.avatar_crop == target_ext.avatar_crop;

    if same_portrait {
        // 立绘没变 → 纯链回滚。
        let revision = land_rollback(store, character, target, reason, recorded_at)?;
        notes.push("立绘与目标版本一致，未动资产文件".to_string());
        return Ok((revision, notes));
    }

    // ── 阶段一：文件交换规划（先做完所有文件操作，再落链）────────────────
    let rollback_version = head.version.saturating_add(1);

    // 归档当前世代到 v{rollback_version}/。
    if let Some(disk_card) = disk.as_ref() {
        if let Some(n) = archive_current_generation(
            dir,
            character,
            disk_card,
            rollback_version,
            reason,
            recorded_at,
        ) {
            notes.push(format!("当前立绘已归档为 v{n}"));
        }
    } else {
        // 磁盘不可读时按链上 head 的 refs 归档（平铺文件按 head 的名字找）。
        let head_view = dio_core::character_card::CharacterCard {
            extensions: current_ext.clone(),
            ..head.card.clone()
        };
        match archive_current_generation(
            dir,
            character,
            &head_view,
            rollback_version,
            reason,
            recorded_at,
        ) {
            Some(n) => notes.push(format!("当前立绘已归档为 v{n}（按链上 head 的 refs）")),
            None => notes.push("磁盘卡不可读，且链上 head 无立绘 refs，无需归档".to_string()),
        }
    }

    // 目标世代：找目标之后的第一个立绘 revision，它取代的就是目标世代。
    let retiring = history
        .iter()
        .find(|r| r.version > target && r.reason.starts_with("portrait"));
    match retiring {
        None => {
            // 目标之后没有立绘变更，平铺文件就是目标世代本身，无需恢复。
            notes.push("目标之后未发生立绘变更，平铺文件已是目标世代".to_string());
        }
        Some(p) => {
            let archives = list_portrait_versions(cards_dir, character)?;
            let found = archives
                .into_iter()
                .find(|a| a.card_version == Some(p.version));
            match found {
                None => {
                    notes.push(format!(
                        "v{target} 的立绘资产被删除或从未归档，无法恢复（卡片仍会回滚）"
                    ));
                }
                Some(archive) => {
                    let slots: [(PortraitSlot, &Option<String>, &Option<String>); 3] = [
                        (PortraitSlot::Raw, &target_ext.raw_ref, &archive.raw),
                        (
                            PortraitSlot::Portrait,
                            &target_ext.profile_image_ref,
                            &archive.portrait,
                        ),
                        (
                            PortraitSlot::Avatar,
                            &target_ext.avatar_ref,
                            &archive.avatar,
                        ),
                    ];
                    for (_slot, target_ref, archive_file) in slots {
                        let Some(ref_name) = target_ref else { continue };
                        if !entry_is_safe(ref_name) {
                            notes.push(format!("跳过不安全的 ref：{ref_name}"));
                            continue;
                        }
                        let Some(archive_file) = archive_file else {
                            notes.push(format!("v{target} 的该槽归档里没有文件：{ref_name}"));
                            continue;
                        };
                        let from = dir.join(archive_file);
                        let to = dir.join(ref_name);
                        match std::fs::copy(&from, &to) {
                            Ok(_) => notes.push(format!("已恢复 {ref_name}")),
                            Err(e) => notes.push(format!(
                                "恢复 {ref_name} 失败（归档在 {archive_file}）：{e}"
                            )),
                        }
                    }
                }
            }
        }
    }

    // ── 阶段二：版本链落地 ───────────────────────────────────────────────
    let revision = land_rollback(store, character, target, reason, recorded_at)?;

    // 磁盘 extensions 换成目标值（读图路径从磁盘读），其余字段保持作者文件原样。
    replace_extensions_on_disk(&card_path, &revision.card.extensions)?;
    sweep_stale_flat_assets(
        dir,
        character,
        &revision.card.extensions.raw_ref,
        &revision.card.extensions.profile_image_ref,
        &revision.card.extensions.avatar_ref,
    );

    Ok((revision, notes))
}

/// 回滚落链：追加一条恢复目标内容的新 revision。
///
/// 只写全局链。会话实例不在这里被带动——实例是否跟随一次全局回滚是用户的
/// 显式决定（`instance_edit::rebase`），而不是回滚的副作用。
fn land_rollback<S>(
    store: &S,
    character: &CharacterId,
    target: u64,
    reason: &str,
    recorded_at: i64,
) -> Result<dio_core::card_revision::CardRevision, CharError>
where
    S: dio_core::card_revision::CardRevisionStore + ?Sized,
{
    crate::card_apply::rollback(store, character, target, reason, recorded_at)
        .map_err(|e| CharError::History(format!("{e}")))
}

fn next_free_archive(base: &Path, version: u64) -> u64 {
    let mut candidate = version;
    while base.join(format!("v{candidate}")).exists() {
        candidate += 1;
    }
    candidate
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

// ---------------------------------------------------------------------------
// The archive — a character's earlier image generations
// ---------------------------------------------------------------------------

/// One archived image generation: what a save retired out of the flat slot,
/// kept under `{id}_old/v{n}/` so it can be looked at, restored or deleted on
/// its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PortraitVersion {
    /// Archive directory number (the `v{n}` in `{id}_old/v{n}/`), oldest first.
    /// Equal to the retiring revision's version for generations saved after the
    /// chain-aligned writer landed; legacy archives keep their old numbering.
    pub version: u64,
    /// The card revision whose save retired this generation, when the archive
    /// carries a manifest; `None` for a legacy archive written before the
    /// manifest existed.
    pub card_version: Option<u64>,
    /// The reason recorded on the retiring revision (e.g. `portrait: 保存立绘`).
    pub reason: Option<String>,
    /// When that revision was recorded (milliseconds since the Unix epoch).
    pub recorded_at: Option<i64>,
    /// The archived files, by cast-relative path — `{id}_old/v{n}/{slot}.{ext}`
    /// — or `None` for a slot that generation had no file for.
    pub raw: Option<String>,
    /// The archived portrait, if any.
    pub portrait: Option<String>,
    /// The archived avatar, if any.
    pub avatar: Option<String>,
}

/// Every archived image generation of a character, oldest first, or empty when
/// nothing has been retired yet.
///
/// Reads the manifest first: a manifest tells *which revision* retired the
/// generation and *why*. A legacy directory with no manifest still lists —
/// with `card_version`/`reason`/`recorded_at` unknown — rather than being
/// hidden, because hiding the user's artwork to make the UI tidier is not a
/// trade that exists.
pub fn list_portrait_versions(
    cards_dir: &str,
    character: &CharacterId,
) -> Result<Vec<PortraitVersion>, CharError> {
    let dir = Path::new(cards_dir);
    let base_rel = archive_dir_name(character);
    let base_abs = dir.join(&base_rel);
    let Ok(entries) = std::fs::read_dir(&base_abs) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(version) = name.strip_prefix("v").and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let rel_dir = format!("{base_rel}/v{version}");
        let manifest = read_archive_manifest(dir, &rel_dir);
        out.push(PortraitVersion {
            version,
            card_version: manifest.as_ref().and_then(|m| m.card_version),
            reason: manifest.as_ref().and_then(|m| m.reason.clone()),
            recorded_at: manifest.as_ref().and_then(|m| m.recorded_at),
            raw: slot_file_in(dir, &rel_dir, RAW_LABEL),
            portrait: slot_file_in(dir, &rel_dir, PORTRAIT_LABEL),
            avatar: slot_file_in(dir, &rel_dir, AVATAR_LABEL),
        });
    }
    out.sort_by_key(|v| v.version);
    Ok(out)
}

/// The `manifest.json` an archive directory carries, when it carries one.
struct ArchiveManifest {
    card_version: Option<u64>,
    reason: Option<String>,
    recorded_at: Option<i64>,
}

fn read_archive_manifest(cards_dir: &Path, rel_dir: &str) -> Option<ArchiveManifest> {
    let raw = std::fs::read_to_string(cards_dir.join(rel_dir).join("manifest.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(ArchiveManifest {
        card_version: value
            .get("card_version")
            .and_then(serde_json::Value::as_u64),
        reason: value
            .get("reason")
            .and_then(|v| v.as_str().map(str::to_owned)),
        recorded_at: value.get("recorded_at").and_then(serde_json::Value::as_i64),
    })
}

/// Delete one archived generation by number. Deleting something that was never
/// there is a no-op, not an error: the archive is a convenience, and a stale
/// delete should not fail a menu item.
pub fn delete_portrait_version(
    cards_dir: &str,
    character: &CharacterId,
    version: u64,
) -> Result<(), CharError> {
    let target = Path::new(cards_dir)
        .join(archive_dir_name(character))
        .join(format!("v{version}"));
    match std::fs::remove_dir_all(&target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CharError::Unwritable {
            path: target.display().to_string(),
            cause: e.to_string(),
        }),
    }
}

/// The `{label}.{ext}` file inside one archived generation, cast-relative, or
/// `None` when that slot had no file in it.
fn slot_file_in(cards_dir: &Path, rel_dir: &str, label: &str) -> Option<String> {
    let abs = cards_dir.join(rel_dir);
    let Ok(entries) = std::fs::read_dir(&abs) else {
        return None;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.split('.').next() == Some(label) {
            return Some(format!("{rel_dir}/{file_name}"));
        }
    }
    None
}
