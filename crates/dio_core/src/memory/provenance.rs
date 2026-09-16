//! The seven v4 **audit** fields, carried on the version layer.
//!
//! # The layer split this type encodes
//!
//! The v4 field set is split by *who reads it*, not by what it describes:
//!
//! - **Memory layer** ([`super::content::MemoryContent`]) — kept deliberately
//!   lean because it is what recall carries. It holds the body, the category
//!   anchors, and [`super::subject::SubjectRef`], and nothing else.
//! - **Version layer** (this type, on [`super::revision::Revision`]) — audit
//!   data. The retrieval path never sees a `Revision`, so nothing here can
//!   widen, slow, or perturb recall. It answers "where did this come from, who
//!   decided to write it, and under which vocabulary/prompt was it produced" —
//!   questions asked while inspecting history, never while ranking.
//!
//! Every field is optional and every default is "unknown". This migration
//! backfills nothing: pre-v4 revisions become "provenance unknown", which is the
//! truth about them.
//!
//! # ⛔ `created_at` is in-world time, and it is never guessed
//!
//! [`GameTime`] is the **in-fiction calendar instant** the remembered event
//! happened — not the wall clock, not ingestion time. There is deliberately no
//! constructor that reads a system clock, and that absence is the enforcement:
//! a field that cannot be auto-filled cannot be auto-filled *wrongly*.
//!
//! Fuzzy or relative stamps ("last Tuesday", "a while back") are rejected
//! outright. In a roleplay setting, and especially one with time travel, a
//! relative anchor drifts the moment the story's present moves, and a drifting
//! memory is worse than an absent one. **Leaving it empty is the correct answer
//! whenever an absolute in-world instant is not available**, and today that is
//! every write: extractors have no calendar to resolve against yet, so this
//! field ships empty by policy and only becomes populated once an explicit
//! in-world calendar exists.
//!
//! The rejection is a **speed bump, not a proof**. It catches the common
//! Chinese/English relative phrasings and stamps carrying no numeral at all; it
//! cannot validate that a well-formed stamp is *true*. Ordering across different
//! in-world calendars remains explicitly out of scope — retrieval must not sort
//! by this column.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::transcript::TurnId;

/// Why an in-world timestamp was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GameTimeError {
    /// The value was empty or whitespace-only. Use `None` for "unknown".
    Blank,
    /// The value used a relative/fuzzy anchor that drifts as the story advances.
    Relative(String),
    /// The value carried no numeral at all, so it cannot name an instant.
    NoNumeral,
}

impl fmt::Display for GameTimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GameTimeError::Blank => {
                write!(f, "in-world timestamp must not be blank (use None instead)")
            }
            GameTimeError::Relative(m) => write!(
                f,
                "in-world timestamp must be absolute, not relative: found {m:?}"
            ),
            GameTimeError::NoNumeral => write!(
                f,
                "in-world timestamp must contain a numeral naming an instant"
            ),
        }
    }
}

impl std::error::Error for GameTimeError {}

/// Relative-time markers that are rejected outright.
///
/// Not exhaustive and not meant to be — it is a guard against the phrasings an
/// extractor actually produces, not a natural-language date parser.
const RELATIVE_MARKERS: &[&str] = &[
    "上周",
    "上个月",
    "上月",
    "上礼拜",
    "前天",
    "昨天",
    "昨晚",
    "今天",
    "今早",
    "明天",
    "后天",
    "最近",
    "不久前",
    "前几天",
    "前阵子",
    "去年",
    "今年",
    "明年",
    "刚才",
    "方才",
    "半天前",
    "几天前",
    "几年前",
    "多年前",
    "当年",
    "那时",
    "yesterday",
    "today",
    "tomorrow",
    "last week",
    "last month",
    "last year",
    "recently",
    "a while ago",
    "the other day",
];

/// An **absolute in-world calendar instant**.
///
/// Free text, because the calendar itself is a per-world authoring concern this
/// crate refuses to invent. What is enforced is that the value is not relative
/// and not contentless. See module docs for why there is no `now()`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GameTime(String);

impl GameTime {
    /// Build an in-world timestamp, rejecting blank, relative, and numeral-free
    /// values.
    ///
    /// ⛔ There is intentionally no clock-reading constructor.
    pub fn new(value: impl Into<String>) -> Result<Self, GameTimeError> {
        let raw: String = value.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(GameTimeError::Blank);
        }
        let lowered = trimmed.to_lowercase();
        for marker in RELATIVE_MARKERS {
            if lowered.contains(marker) {
                return Err(GameTimeError::Relative((*marker).to_string()));
            }
        }
        if !trimmed.chars().any(is_numeral) {
            return Err(GameTimeError::NoNumeral);
        }
        Ok(GameTime(trimmed.to_string()))
    }

    /// The underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Decode the storage column: `""` means "unknown", not a broken value.
    pub fn from_storage(raw: &str) -> Result<Option<Self>, GameTimeError> {
        if raw.is_empty() {
            return Ok(None);
        }
        GameTime::new(raw).map(Some)
    }

    /// Encode an optional timestamp for the storage column.
    pub fn to_storage(this: Option<&GameTime>) -> String {
        this.map(|t| t.0.clone()).unwrap_or_default()
    }
}

impl fmt::Display for GameTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// ASCII digits plus the CJK numerals, so `"元祐三年秋"` counts as naming an
/// instant while `"很久以前"` does not.
fn is_numeral(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(
            c,
            '零' | '〇'
                | '一'
                | '二'
                | '三'
                | '四'
                | '五'
                | '六'
                | '七'
                | '八'
                | '九'
                | '十'
                | '百'
                | '千'
                | '两'
        )
}

/// What kind of material the memory was extracted from.
///
/// Audit-only: nothing in the write or retrieval path branches on this. It
/// exists so that "why does this memory exist" is answerable later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SourceType {
    /// Not recorded (every pre-v4 row, and any writer that does not supply it).
    #[default]
    Unspecified,
    /// The player's own message.
    UserMessage,
    /// A character's spoken/emitted output.
    CharacterMessage,
    /// Narration or scene description rather than dialogue.
    Narration,
    /// An explicit slash command (`/remember`, `/mem`).
    SlashCommand,
}

impl SourceType {
    /// The storage token; `Unspecified` is the empty string so the column
    /// default `''` decodes back to it.
    pub fn as_token(self) -> &'static str {
        match self {
            SourceType::Unspecified => "",
            SourceType::UserMessage => "UserMessage",
            SourceType::CharacterMessage => "CharacterMessage",
            SourceType::Narration => "Narration",
            SourceType::SlashCommand => "SlashCommand",
            // Deliberately no `_` arm: `#[non_exhaustive]` only constrains
            // *other* crates, so a variant added here later must fail to
            // compile rather than silently persist as some catch-all token.
        }
    }

    /// Decode a storage token.
    pub fn from_token(raw: &str) -> Option<Self> {
        match raw {
            "" => Some(SourceType::Unspecified),
            "UserMessage" => Some(SourceType::UserMessage),
            "CharacterMessage" => Some(SourceType::CharacterMessage),
            "Narration" => Some(SourceType::Narration),
            "SlashCommand" => Some(SourceType::SlashCommand),
            _ => None,
        }
    }
}

/// What the write *did* to the memory library.
///
/// Distinct from [`super::authority::WriteAuthority`], which records who was
/// allowed to write. This records the shape of the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum WriteMode {
    /// Not recorded.
    #[default]
    Unspecified,
    /// A new memory that had no prior counterpart.
    Create,
    /// A revision that supersedes an existing memory's content.
    Update,
    /// Content folded together from more than one prior memory.
    Merge,
}

impl WriteMode {
    /// The storage token; `Unspecified` is the empty string.
    pub fn as_token(self) -> &'static str {
        match self {
            WriteMode::Unspecified => "",
            WriteMode::Create => "Create",
            WriteMode::Update => "Update",
            WriteMode::Merge => "Merge",
            // No `_` arm, for the same reason as `SourceType::as_token`.
        }
    }

    /// Decode a storage token.
    pub fn from_token(raw: &str) -> Option<Self> {
        match raw {
            "" => Some(WriteMode::Unspecified),
            "Create" => Some(WriteMode::Create),
            "Update" => Some(WriteMode::Update),
            "Merge" => Some(WriteMode::Merge),
            _ => None,
        }
    }
}

/// The seven audit fields of one revision (version layer).
///
/// [`RevisionProvenance::unknown`] is the default and is a **first-class
/// value**: it is what every pre-v4 revision truthfully is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RevisionProvenance {
    /// The **verbatim source text** the memory was extracted from.
    ///
    /// Stored as the excerpt itself rather than as a pointer back to a turn:
    /// a reference can rot (turns get branched away, sessions get pruned), the
    /// captured bytes cannot. This is audit material and is never shown to the
    /// roleplay model.
    #[serde(default)]
    pub source_excerpt: Option<String>,
    /// What kind of material the excerpt came from.
    #[serde(default)]
    pub source_type: SourceType,
    /// What the write did (create / update / merge).
    #[serde(default)]
    pub write_mode: WriteMode,
    /// Free-text rationale for the write.
    ///
    /// Deliberately unconstrained: an enum here would force the writer to pick
    /// a nearest-wrong bucket, and the value of this field is precisely the part
    /// no bucket anticipated.
    #[serde(default)]
    pub write_reason: Option<String>,
    /// The **in-world** instant of the remembered event. Empty by policy today.
    #[serde(default)]
    pub created_at: Option<GameTime>,
    /// Which closed category vocabulary was in force when the anchors were
    /// assigned.
    #[serde(default)]
    pub vocab_version: Option<u32>,
    /// Which extraction prompt produced this content.
    #[serde(default)]
    pub prompt_version: Option<u32>,
    /// The recorded turn this memory was extracted from, when the transcript
    /// had already stored one.
    ///
    /// ⚠ This does **not** demote [`Self::source_excerpt`]. The excerpt stays
    /// authoritative for exactly the reason its own documentation gives — a
    /// reference can rot, captured bytes cannot — and the two are kept side by
    /// side rather than one replacing the other: the excerpt answers *what was
    /// said*, this answers *where in the conversation it sat*, and only the
    /// second can be followed to the turns around it.
    ///
    /// ⭐ It points at a [`TurnId`] rather than at an `OutputAttemptId`
    /// because an attempt is a **generation**, and a `/remember` command is a
    /// user turn, which generates nothing and therefore has no attempt at all.
    /// Sourcing by attempt would have left precisely the deliberate writes —
    /// the ones a player asked for out loud — unattributable.
    ///
    /// A dangling value is a detectable broken link
    /// (`TranscriptError::UnknownTurn`), never a silently blank utterance.
    #[serde(default)]
    pub source_turn: Option<TurnId>,
}

impl RevisionProvenance {
    /// The "nothing recorded" value — the default, and the truth about every
    /// revision written before v4.
    pub fn unknown() -> Self {
        Self::default()
    }

    /// Whether no field is populated.
    pub fn is_unknown(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_stamps_are_rejected() {
        for bad in ["上周二", "昨天傍晚", "最近", "last week", "Yesterday"] {
            assert!(
                matches!(GameTime::new(bad), Err(GameTimeError::Relative(_))),
                "{bad} must be rejected as relative"
            );
        }
    }

    #[test]
    fn contentless_stamps_are_rejected() {
        assert_eq!(GameTime::new(""), Err(GameTimeError::Blank));
        assert_eq!(GameTime::new("   "), Err(GameTimeError::Blank));
        assert_eq!(GameTime::new("很久以前"), Err(GameTimeError::NoNumeral));
    }

    #[test]
    fn absolute_in_world_stamps_are_accepted() {
        for good in [
            "元祐三年秋",
            "第七日 卯时",
            "1247-03-02",
            "开元十九年正月初五",
        ] {
            assert!(GameTime::new(good).is_ok(), "{good} must be accepted");
        }
    }

    #[test]
    fn tokens_round_trip_and_empty_means_unspecified() {
        for st in [
            SourceType::Unspecified,
            SourceType::UserMessage,
            SourceType::CharacterMessage,
            SourceType::Narration,
            SourceType::SlashCommand,
        ] {
            assert_eq!(SourceType::from_token(st.as_token()), Some(st));
        }
        for wm in [
            WriteMode::Unspecified,
            WriteMode::Create,
            WriteMode::Update,
            WriteMode::Merge,
        ] {
            assert_eq!(WriteMode::from_token(wm.as_token()), Some(wm));
        }
        assert_eq!(SourceType::from_token(""), Some(SourceType::Unspecified));
        assert_eq!(WriteMode::from_token(""), Some(WriteMode::Unspecified));
        assert_eq!(SourceType::from_token("nope"), None);
        assert_eq!(WriteMode::from_token("nope"), None);
    }

    #[test]
    fn unknown_is_the_default_and_is_detectable() {
        let p = RevisionProvenance::unknown();
        assert!(p.is_unknown());
        assert_eq!(p, RevisionProvenance::default());
        let mut q = p.clone();
        q.write_reason = Some("玩家明确要求记住".to_string());
        assert!(!q.is_unknown());
    }

    #[test]
    fn there_is_no_clock_constructor() {
        // Structural intent, asserted in prose because it is an absence:
        // `GameTime` exposes exactly one constructor and it requires a caller
        // -supplied value. If a `now()` is ever added, this test's doc comment
        // is the reason to delete it instead.
        let t = GameTime::new("元祐三年秋").expect("valid");
        assert_eq!(t.as_str(), "元祐三年秋");
    }
}
