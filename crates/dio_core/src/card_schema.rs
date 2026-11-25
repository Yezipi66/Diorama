//! Debt-2 phase 9: the character-card schema migration.
//!
//! # What this is
//!
//! A character card is a file a person wrote by hand, and this code will keep
//! changing underneath them. `schema_version` is the field that lets the file
//! say which shape it is in; this module is what makes that promise worth
//! something. A card written in an older version is brought forward to the
//! current one, with every field the newer version added arriving at its
//! default. A card written in a *newer* version than this build understands is
//! refused, with a message naming both what was found and what can be read —
//! never guessed at, and never partially applied.
//!
//! # Why the version is read before the card is parsed
//!
//! [`migrate_card_json`] looks at the version *first*, on the raw JSON, and only
//! then hands the document to serde. The alternative — parse, then check — makes
//! every old card a parse error, because a document written before a field
//! existed does not have that field, and reports the problem as "malformed at
//! line 1 column 200" to somebody whose file is perfectly valid. Reading the
//! version first is also what lets a document with *no* `schema_version` at all
//! be classified as the oldest supported version rather than refused: the field
//! is not `#[serde(default)]` on the struct, so it has to be decided before the
//! struct is asked.
//!
//! # Migration is a shape operation and nothing else
//!
//! There is no model handle in this module, no prompt, and no opinion about
//! what a character is. A step fills in a default or renames a slot; it does not
//! decide what the author would have written. That is the same boundary
//! [`crate::card_revision`] keeps: this module can say "this file is a shape
//! this build cannot read", and it can say "this field is empty because the
//! version that introduced it postdates the file". It cannot say "this
//! character wants revenge".
//!
//! # Why `migrate_history` recomputes hashes and diffs
//!
//! A stored [`CardRevision`] carries a `content_hash` and a `diff`, both
//! computed from the card as it was *written*. Migrate that card and both
//! describe content that no longer exists. A reader handed the migrated card
//! next to the pre-migration hash would be holding a version whose identity
//! disagrees with its content — and every staleness check in the chain leans on
//! that agreement. So a migrated history is re-derived from the migrated cards:
//! each version hashes to itself, each diff is the difference between a migrated
//! version and its migrated parent, and version numbers, parents, reasons,
//! evidence and timestamps are carried through untouched. A migration is not a
//! change anybody decided on, so it must not invent one: it never appends a
//! version, never records a reason, and never cites a turn.

use serde_json::Value;

use crate::card_field::{card_content_hash, diff_cards};
use crate::card_revision::CardRevision;

/// The number behind [`crate::character_card::CARD_SCHEMA_VERSION`].
///
/// Named here as a number because every comparison in this module is numeric —
/// "is this card from the future" is a question about ordering, and comparing
/// `"v10"` against `"v9"` as strings answers it wrongly. The tests assert that
/// the two agree, because a card stamped by one constant and migrated by the
/// other is a card whose file and content disagree about their own version.
pub const CURRENT_SCHEMA_NUMBER: u32 = 2;

/// The oldest card version this build can still read.
///
/// A card older than this is refused rather than migrated, because there is no
/// step that would bring it forward honestly: skipping versions would drop
/// whatever those versions did on the floor.
pub const OLDEST_SUPPORTED_SCHEMA_NUMBER: u32 = 0;

/// What a card without a `schema_version` is taken to be.
///
/// Not a guess about the file: it is the version at which the field was
/// introduced, so a document predating the field is by definition the oldest
/// shape there was. Reported as `"unversioned"` rather than `"v0"` in
/// [`CardMigration::from`] so a log distinguishes "written before versioning"
/// from "written as v0", which are different provenance even when they are the
/// same shape.
pub const UNVERSIONED_LABEL: &str = "unversioned";

/// The version an unversioned document is stamped with before it is parsed.
///
/// Spelled as a literal rather than built from
/// [`OLDEST_SUPPORTED_SCHEMA_NUMBER`] because this is the *label* a document
/// acquires, and the oldest supported version is a range's lower bound that
/// moves when support widens. The two are the same number today; the day they
/// are not, a document that predates versioning is still a v0 document and not
/// whatever the oldest thing this build still migrates happens to be.
const UNVERSIONED_AS_V0: &str = "v0";

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why a card could not be brought to the current version.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardSchemaError {
    /// The document is not a card this build can read at all.
    Malformed {
        /// What the parser said, including the position.
        cause: String,
    },
    /// The `schema_version` is not a `vN` string.
    ///
    /// A separate variant from [`Self::Unsupported`] because the two need
    /// different fixes: an unreadable version is a typo in a file somebody
    /// edited by hand, while an unsupported one is a file from a build that is
    /// newer than this one. Reporting both as "unsupported" would send the first
    /// reader off to install a different version of the software.
    UnreadableVersion {
        /// What the field said.
        found: String,
    },
    /// The card's version is outside the range this build migrates.
    Unsupported {
        /// The version on the card.
        found: String,
        /// The oldest version that can be migrated.
        oldest: u32,
        /// The version this build writes and migrates to.
        current: u32,
    },
}

impl std::fmt::Display for CardSchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed { cause } => write!(f, "not a readable character card: {cause}"),
            Self::UnreadableVersion { found } => write!(
                f,
                "schema_version {found:?} is not a version this build can read; \
                 a card declares it as \"vN\", for example \"v{CURRENT_SCHEMA_NUMBER}\""
            ),
            Self::Unsupported {
                found,
                oldest,
                current,
            } => write!(
                f,
                "this card is {found}, and this build reads v{oldest} through v{current}: \
                 a newer card is not downgraded, because a downgrade would have to \
                 invent what the newer version added"
            ),
        }
    }
}

impl std::error::Error for CardSchemaError {}

// ---------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------

/// One step of the ladder, named so a log can say what happened to a card.
///
/// A step is a *shape* change. It never carries a value anybody chose: the
/// versions that add a field get their default from `serde`, and a step that
/// renames a slot moves content from one name to another. An enum rather than a
/// list of strings so that adding v2 is a variant plus a step, and a caller
/// matching on the reason has to be updated by the compiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardMigrationStep {
    /// A document with no `schema_version` was stamped as v0.
    UnversionedToV0,
    /// v0 → v1: `core.long_term_goals` exists from v1 on, and arrives empty.
    ///
    /// Empty is the honest default. The card is the character's *own* long-term
    /// model, and a goal nobody wrote down is not a goal the character has —
    /// filling it in would be the system deciding who they are, which is the one
    /// thing a schema migration must never do.
    V0ToV1,
    /// v1 → v2: `cold_start` 收窄成三问。
    ///
    /// `initial_scene_hint` 是 `first_meeting_context` 的子集（场景只是相遇
    /// 情境的一部分），`opening_behavior_guidance` 与 cold_start 本身同义
    /// （「开场该怎么演」），且它与 `system.response_policy` 抢职责。
    ///
    /// **不丢字**：两个键的文本按固定顺序并进 `first_meeting_context`
    /// （运行时本来就是无标签拼成一段，见 `render_cold_start_text`），
    /// 再删键。这一步在 JSON 上做，因为结构体已经不认识那两个键了。
    V1ToV2,
}

impl std::fmt::Display for CardMigrationStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnversionedToV0 => write!(f, "unversioned -> v0"),
            Self::V0ToV1 => write!(f, "v0 -> v1 (core.long_term_goals added, empty)"),
            Self::V1ToV2 => write!(
                f,
                "v1 -> v2 (cold_start 收窄成三问：initial_scene_hint 与 \
                 opening_behavior_guidance 并进 first_meeting_context)"
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Version arithmetic
// ---------------------------------------------------------------------------

/// The numeric form of a card's own `schema_version`.
///
/// `None` only for a field that is not there, which the caller reads as
/// [`UNVERSIONED_LABEL`]. Everything else must be exactly `vN`: no trimming, no
/// empty string, no `V0`. A version is compared as a string elsewhere — it is
/// the prefix of a card's content hash — so two spellings of one version would
/// be two identities for one shape, and a hand-edited `" v0"` is a typo to be
/// reported rather than tidied away. Guessing here is how a card ends up
/// claiming a version nobody wrote.
fn version_number(raw: Option<&str>) -> Result<Option<u32>, CardSchemaError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let digits = raw
        .strip_prefix('v')
        .ok_or_else(|| CardSchemaError::UnreadableVersion {
            found: raw.to_string(),
        })?;
    // `u32::from_str` accepts a leading `+`, and nothing else should. Spelled
    // out rather than filtered after the fact so the reason is at the point of
    // refusal.
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CardSchemaError::UnreadableVersion {
            found: raw.to_string(),
        });
    }
    digits
        .parse::<u32>()
        .map(Some)
        .map_err(|_| CardSchemaError::UnreadableVersion {
            found: raw.to_string(),
        })
}

/// The version a card is currently at, as a number, checking that this build
/// can migrate from it.
fn supported_from(found: Option<u32>) -> Result<u32, CardSchemaError> {
    match found {
        // An unversioned document is the oldest shape there was.
        None => Ok(OLDEST_SUPPORTED_SCHEMA_NUMBER),
        Some(n) if (OLDEST_SUPPORTED_SCHEMA_NUMBER..=CURRENT_SCHEMA_NUMBER).contains(&n) => Ok(n),
        Some(n) => Err(CardSchemaError::Unsupported {
            found: format!("v{n}"),
            oldest: OLDEST_SUPPORTED_SCHEMA_NUMBER,
            current: CURRENT_SCHEMA_NUMBER,
        }),
    }
}

// ---------------------------------------------------------------------------
// The migration itself
// ---------------------------------------------------------------------------

/// What one migration produced.
#[derive(Debug, Clone, PartialEq)]
pub struct CardMigration {
    /// The card as it reads at the current version.
    pub card: crate::character_card::CharacterCard,
    /// Where it came from: `"v0"`, or [`UNVERSIONED_LABEL`].
    pub from: String,
    /// Where it went: always the current version.
    pub to: String,
    /// The steps taken, in order. Empty when nothing had to change.
    pub steps: Vec<CardMigrationStep>,
}

impl CardMigration {
    /// Whether the card's content or its version label actually moved.
    ///
    /// The shape a caller wants when deciding whether to record anything: a
    /// card already at the current version produces a migration with no steps
    /// and has not been touched.
    #[must_use]
    pub fn changed(&self) -> bool {
        !self.steps.is_empty()
    }

    /// One line, for a log.
    #[must_use]
    pub fn summary(&self) -> String {
        if self.steps.is_empty() {
            return format!(
                "{} (已经是 {})\n    (already {CARD_SCHEMA_VERSION_LABEL})",
                self.from, self.to
            );
        }
        format!(
            "{} -> {}: {}\n    ({})",
            self.from,
            self.to,
            self.steps
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
            self.from
        )
    }
}

/// Spelled out in `summary` so the label is not read from a value.
const CARD_SCHEMA_VERSION_LABEL: &str = "the current version";

/// Bring one parsed card to the current version.
///
/// Takes the card by reference and returns a new one: a refusal must leave the
/// caller's card exactly as it was, and a function that mutates in place cannot
/// promise that once it has started.
///
/// # Errors
///
/// [`CardSchemaError::Unsupported`] when the card's own `schema_version` is
/// outside the range this build migrates, and
/// [`CardSchemaError::UnreadableVersion`] when it is not a `vN` string. Note
/// that a card whose version label disagrees with the shape it was built in is
/// refused on the label alone: the label is the only thing that says which
/// ladder to climb, and a wrong one has no correct answer.
pub fn migrate_card(
    card: &crate::character_card::CharacterCard,
) -> Result<CardMigration, CardSchemaError> {
    migrate_declared_card(card, version_number(Some(card.schema_version.as_str())))
}

/// The migration, with the version taken from where the caller found it.
///
/// Split from [`migrate_card`] for one reason: a card read off disk knows
/// whether it *declared* a version, and [`migrate_card_json`] has to hand that
/// on. An unversioned document and one written as v0 are the same shape but not
/// the same provenance, and the provenance is exactly what a reader of a log
/// needs to tell "this predates versioning" from "this was written as v0".
/// Recovering it from the parsed card is impossible, because by then the
/// document and the struct agree and the difference is gone.
fn migrate_declared_card(
    card: &crate::character_card::CharacterCard,
    declared: Result<Option<u32>, CardSchemaError>,
) -> Result<CardMigration, CardSchemaError> {
    let declared = declared?;
    let from_number = supported_from(declared)?;
    let from = declared.map_or_else(|| UNVERSIONED_LABEL.to_string(), |n| format!("v{n}"));

    let mut out = card.clone();
    let mut steps = Vec::new();

    // Climb one version at a time rather than jumping: a v0 card reaching v2
    // must pass through the v0→v1 step, and a jump would be a place to forget
    // it. The ladder is written as a `loop` over the number so adding v2 is a
    // new arm here and nowhere else.
    let mut at = from_number;
    while at < CURRENT_SCHEMA_NUMBER {
        match at {
            0 if declared.is_none() => {
                // A document that never declared a version is stamped, not
                // upgraded: there is no v0 shape to migrate *from*, only a
                // label to add.
                steps.push(CardMigrationStep::UnversionedToV0);
            }
            0 => steps.push(CardMigrationStep::V0ToV1),
            1 => steps.push(CardMigrationStep::V1ToV2),
            other => {
                // Unreachable while `CURRENT_SCHEMA_NUMBER` is 1: the loop exits
                // above `at == 1`. Written as a refusal rather than a panic so
                // that raising the constant without adding the step produces a
                // clear error on the first card somebody loads.
                return Err(CardSchemaError::Unsupported {
                    found: format!("v{other}"),
                    oldest: OLDEST_SUPPORTED_SCHEMA_NUMBER,
                    current: CURRENT_SCHEMA_NUMBER,
                });
            }
        }
        at += 1;
    }

    // The label is stamped last, so a card that arrives already current is left
    // byte-identical rather than re-serialised into an equal-but-new value.
    out.schema_version = format!("v{CURRENT_SCHEMA_NUMBER}");

    let to = out.schema_version.clone();
    Ok(CardMigration {
        card: out,
        from,
        to,
        steps,
    })
}

/// v1 → v2 的 JSON 折叠：把 `initial_scene_hint` 与
/// `opening_behavior_guidance` 的文本并进 `first_meeting_context`，再删掉两个键。
///
/// # 为什么在 JSON 上做，而不是在结构体上做
///
/// 因为结构体已经不认识那两个键了。`serde` 默认忽略未知字段，所以一张 v1
/// 卡片在 `from_value` 的那一刻，作者写在那两个槽里的文本就静默蒸发了 ——
/// 迁移函数再想「折叠」也没有东西可折。文本必须在下一次解析之前被搬到还活着
/// 的槽里。
///
/// 顺序固定（existing → scene → guidance），因为运行时本来就无标签拼接
/// （`crate::projection::render_cold_start_text`），作者写下的句子顺序必须保住。
///
/// 幂等：键不存在时什么都不做，所以老卡重复读不会叠加文本。
pub fn fold_cold_start_into_first_meeting(raw: &mut Value) {
    let Some(cold) = raw.get_mut("cold_start").and_then(Value::as_object_mut) else {
        return;
    };
    fn take(map: &mut serde_json::Map<String, Value>, key: &str) -> Option<String> {
        map.remove(key)
            .and_then(|v| v.as_str().map(str::to_string))
            .filter(|s| !s.trim().is_empty())
    }
    let scene = take(cold, "initial_scene_hint");
    let guidance = take(cold, "opening_behavior_guidance");
    if scene.is_none() && guidance.is_none() {
        return;
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(existing) = cold.get("first_meeting_context").and_then(Value::as_str) {
        if !existing.trim().is_empty() {
            parts.push(existing.to_string());
        }
    }
    if let Some(v) = scene {
        parts.push(v);
    }
    if let Some(v) = guidance {
        parts.push(v);
    }
    cold.insert(
        "first_meeting_context".to_string(),
        Value::String(parts.join("\n")),
    );
}

/// Read a card from JSON text and bring it to the current version.
///
/// The version is read from the raw document *before* it is parsed, so an old
/// card is classified rather than reported as malformed, and a card with no
/// version field is classified as the oldest supported shape.
///
/// # Errors
///
/// [`CardSchemaError::Malformed`] when the document is not JSON or not a card,
/// and the version errors from [`migrate_card`].
pub fn migrate_card_json(json: &str) -> Result<CardMigration, CardSchemaError> {
    let raw: Value = serde_json::from_str(json).map_err(|e| CardSchemaError::Malformed {
        cause: e.to_string(),
    })?;

    // The version is read here, off the document, and the check happens before
    // the parse: a card from the future must be refused as a card from the
    // future, not as a document missing three fields this build expects.
    //
    // Cloned rather than borrowed so the borrow of `raw` ends before the parse
    // consumes it. The value is a two-byte string and this is not a hot path;
    // keeping the borrow alive across the parse would mean holding the whole
    // document alive for a label already extracted from it.
    let declared: Option<String> = match raw.get("schema_version") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => {
            // A number or an object is not a version, and saying so is more
            // useful than serde's "invalid type: integer, expected a string".
            return Err(CardSchemaError::UnreadableVersion {
                found: other.to_string(),
            });
        }
    };
    // Refused here rather than in `migrate_card` because `migrate_card` reads
    // the label off the parsed card, and a card that declares a version this
    // build cannot read must not reach the parser first: it would be reported
    // as a document missing the fields this version added, which is a true
    // statement about a document nobody should be parsing.
    supported_from(version_number(declared.as_deref())?)?;

    // A document that never declared a version is stamped before the parse.
    // `schema_version` is required on the struct, so without this an old card
    // is reported as "missing field `schema_version`" — a true statement about
    // a file that is perfectly valid, and useless to whoever has to fix it.
    let mut raw = match declared {
        Some(_) => raw,
        None => {
            let mut stamped = raw;
            if let Value::Object(ref mut map) = stamped {
                map.insert(
                    "schema_version".to_string(),
                    Value::String(UNVERSIONED_AS_V0.to_string()),
                );
            }
            stamped
        }
    };

    //  v1 → v2 的折叠必须在 parse **之前**：结构体已经不认识
    //  `initial_scene_hint` / `opening_behavior_guidance`，serde 会把作者
    //  写在那两个槽里的文本静默丢掉。见 `fold_cold_start_into_first_meeting`。
    if version_number(declared.as_deref())?.unwrap_or(OLDEST_SUPPORTED_SCHEMA_NUMBER) < 2 {
        fold_cold_start_into_first_meeting(&mut raw);
    }

    // The document is parsed with the version it actually carries. A card
    // written at v0 has no `long_term_goals`, and `serde`'s `#[serde(default)]`
    // is what puts the empty list there — the ladder in `migrate_card` only
    // records that the field exists now.
    let card: crate::character_card::CharacterCard =
        serde_json::from_value(raw).map_err(|e| CardSchemaError::Malformed {
            cause: e.to_string(),
        })?;

    // The *document's* version, not the stamped one: a card that never declared
    // a version is reported as unversioned even though a label was added to it
    // so the parser would accept it.
    migrate_declared_card(&card, version_number(declared.as_deref()))
}

// ---------------------------------------------------------------------------
// A stored chain
// ---------------------------------------------------------------------------

/// Bring every version of a stored history to the current version.
///
/// Re-derives each version's `content_hash` from its migrated card, and each
/// `diff` from the migrated version and its migrated parent. Version numbers,
/// parents, reasons, evidence and timestamps pass through untouched, and no
/// version is added or removed: a schema migration is not an edit to a
/// character's history, and a reader who found a new version in the chain would
/// have no way to tell it from one a model proposed.
///
/// # Errors
///
/// The version errors from [`migrate_card`], for the first version that carries
/// one. Failing rather than skipping: a history with an unreadable version
/// presented as a shorter history is a chain with a hole in it, and a rollback
/// into that hole restores the wrong content.
pub fn migrate_history(history: Vec<CardRevision>) -> Result<Vec<CardRevision>, CardSchemaError> {
    let mut out = Vec::with_capacity(history.len());
    for revision in history {
        let migration = migrate_card(&revision.card)?;
        let mut next = revision;
        next.card = migration.card;
        // The identity of a version is the hash of the card a reader is handed.
        // Recomputing it is what keeps a migrated version from claiming a hash
        // that describes content which no longer exists.
        next.content_hash = card_content_hash(&next.card);
        out.push(next);
    }

    // Diffs last, once every card in the chain is current: a diff is a
    // statement about two cards, and computing it while one of them was still
    // v0 would describe a comparison nobody can make.
    for i in 0..out.len() {
        let parent = out[i].parent.and_then(|p| version_index(&out, i, p));
        out[i].diff = match parent {
            // Version 0 has no parent to differ from, and keeps an empty diff
            // however it was stored.
            None => Vec::new(),
            Some(parent) => diff_cards(&out[parent].card, &out[i].card),
        };
    }
    Ok(out)
}

/// The position of `version` within one character's chain.
///
/// A lookup rather than index arithmetic because a history is a list of
/// versions, not a range: a gap in it is exactly the situation this function
/// exists to survive without panicking on. The character is taken from the
/// version being diffed, so a history holding two characters — which
/// [`crate::card_revision`] allows a caller to pass — cannot have one
/// character's diff computed against another's card.
fn version_index(history: &[CardRevision], at: usize, version: u64) -> Option<usize> {
    let character = &history.get(at)?.character;
    history
        .iter()
        .position(|r| r.version == version && &r.character == character)
}
