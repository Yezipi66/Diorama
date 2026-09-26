//! Debt-2 phase 8: the vocabulary of a character-card field.
//!
//! # Why this module exists
//!
//! Phase 7's evaluator can *name* a card field and quote its current value, and
//! phase 8's version chain has to *write* one and diff two cards. Both need the
//! same three things — how a field path is spelled, how its value is rendered,
//! and which paths are locked — and both must agree exactly. A `before` that
//! quotes a value one module renders as `a; b` and the other renders as `a, b`
//! is a candidate that can never be applied, and the reason it never applies is
//! invisible.
//!
//! So the vocabulary lives here, in `dio_core`, once. [`crate::long_term`] (in
//! `dio_app`) and the revision chain both read it. Neither gets to invent a
//! spelling.
//!
//! # Rendering is one function, not two
//!
//! [`card_field_value`] is the *only* place a field becomes a string, and
//! [`set_card_field_value`] is the only place a string becomes a field. They
//! are inverses for every path in [`CARD_FIELD_PATHS`]: rendering a value and
//! writing it straight back leaves the card unchanged. That is what makes
//! `before` a meaningful claim rather than a formatting coincidence.
//!
//! Lists round-trip through `"; "`. A value containing a semicolon therefore
//! cannot be written back losslessly, which is a limitation of the string form
//! and not something this module hides: a candidate is always checked against
//! the value the card actually holds, so a lossy round trip is refused as a
//! stale `before` rather than silently corrupting a list.

use serde::{Deserialize, Serialize};

use crate::character_card::{CharacterCard, CARD_SCHEMA_VERSION};
use crate::session::CharacterId;

/// Every field path a candidate may be written against, in a fixed order.
///
/// The order is the diff's order, so two diffs of the same pair of cards render
/// identically on every machine. A `BTreeSet` would have been tidier and would
/// have made a card's diff read in alphabetical order, which is not a reading
/// order anybody has.
pub const CARD_FIELD_PATHS: &[&str] = &[
    "core.name",
    "core.species",
    "core.core_identity",
    "core.core_personality",
    "core.core_principles",
    "core.role_anchors",
    "core.long_term_goals",
    "adaptive.default_relationship_state",
    "adaptive.default_emotional_state",
];

/// The separator a list-valued field renders with.
///
/// A single named constant, because a round trip through two literals is a
/// round trip that will one day stop holding.
const LIST_SEPARATOR: &str = "; ";

/// Why a field path could not be written.
///
/// Distinct from *whether* a write is allowed: this is the shape of the
/// request, decided with no card in hand. Authority — is this field the
/// character's own to change — is decided by [`crate::card_revision`], which is
/// where a policy can live without this module growing one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldWriteError {
    /// No such field path in the card schema.
    UnknownField {
        /// The path that was named.
        field: String,
    },
    /// A field that holds an optional string, written as an empty value.
    ///
    /// Refused rather than treated as "absent": clearing a field and asserting
    /// the empty string are different claims, and a candidate that means the
    /// first should not be able to make the second by omitting a character.
    EmptyOptional {
        /// The path that was named.
        field: String,
    },
    /// A list field written with a value that has no elements at all — as
    /// opposed to a list of empty strings, which is a real (if odd) value.
    EmptyList {
        /// The path that was named.
        field: String,
    },
}

impl std::fmt::Display for FieldWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownField { field } => write!(f, "{field} is not a field of a card"),
            Self::EmptyOptional { field } => {
                write!(f, "{field} cannot be written as an empty value")
            }
            Self::EmptyList { field } => write!(f, "{field} cannot be written with no elements"),
        }
    }
}

impl std::error::Error for FieldWriteError {}

/// The card's current value for a field, rendered the way a candidate must
/// quote it.
///
/// `None` for a field the card schema has no slot for. That is deliberately not
/// a synthesized empty string: a candidate compared against an invented
/// baseline is a candidate about nothing.
#[must_use]
pub fn card_field_value(card: &CharacterCard, field: &str) -> Option<String> {
    match field {
        "core.name" => Some(card.core.name.clone()),
        "core.species" => Some(card.core.species.clone()),
        "core.core_identity" => Some(card.core.core_identity.clone()),
        "core.core_personality" => Some(card.core.core_personality.join(LIST_SEPARATOR)),
        "core.core_principles" => Some(card.core.core_principles.join(LIST_SEPARATOR)),
        "core.role_anchors" => Some(card.core.role_anchors.join(LIST_SEPARATOR)),
        "core.long_term_goals" => Some(card.core.long_term_goals.join(LIST_SEPARATOR)),
        "adaptive.default_relationship_state" => {
            card.adaptive_interface.default_relationship_state.clone()
        }
        "adaptive.default_emotional_state" => {
            card.adaptive_interface.default_emotional_state.clone()
        }
        _ => None,
    }
}

/// Write `value` into `card`'s field, in place.
///
/// The inverse of [`card_field_value`] for every path in [`CARD_FIELD_PATHS`]:
/// rendering a card's value and writing it back is a no-op, which is the
/// property a staleness check leans on.
///
/// # Errors
///
/// [`FieldWriteError::UnknownField`] for a path the schema has no slot for, and
/// [`FieldWriteError::EmptyOptional`] / [`FieldWriteError::EmptyList`] for the
/// two ways a value can be too empty to mean anything.
pub fn set_card_field_value(
    card: &mut CharacterCard,
    field: &str,
    value: &str,
) -> Result<(), FieldWriteError> {
    let list = |field: &str| -> Result<Vec<String>, FieldWriteError> {
        let parts: Vec<String> = value
            .split(LIST_SEPARATOR)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if parts.is_empty() {
            return Err(FieldWriteError::EmptyList {
                field: field.to_string(),
            });
        }
        Ok(parts)
    };
    let optional = |field: &str| -> Result<Option<String>, FieldWriteError> {
        if value.trim().is_empty() {
            return Err(FieldWriteError::EmptyOptional {
                field: field.to_string(),
            });
        }
        Ok(Some(value.to_string()))
    };

    match field {
        "core.name" => card.core.name = value.to_string(),
        "core.species" => card.core.species = value.to_string(),
        "core.core_identity" => card.core.core_identity = value.to_string(),
        "core.core_personality" => card.core.core_personality = list(field)?,
        "core.core_principles" => card.core.core_principles = list(field)?,
        "core.role_anchors" => card.core.role_anchors = list(field)?,
        "core.long_term_goals" => card.core.long_term_goals = list(field)?,
        "adaptive.default_relationship_state" => {
            card.adaptive_interface.default_relationship_state = optional(field)?;
        }
        "adaptive.default_emotional_state" => {
            card.adaptive_interface.default_emotional_state = optional(field)?;
        }
        other => {
            return Err(FieldWriteError::UnknownField {
                field: other.to_string(),
            })
        }
    }
    Ok(())
}

/// Fields a relationship lives in, however they are spelled.
///
/// A prefix test rather than an exact list, because the point is that a
/// misspelling or a new spelling of a relationship field is still refused. A
/// field the card did not declare would be refused anyway; this makes the
/// refusal say *why*.
#[must_use]
pub fn is_relationship_field(field: &str) -> bool {
    let lower = field.to_ascii_lowercase();
    lower.contains("relationship") || lower.contains("relation")
}

/// Identity fields: locked because a character who stops being themselves is a
/// different character, not an evolved one.
#[must_use]
pub fn is_identity_field(field: &str) -> bool {
    matches!(
        field,
        "core.name" | "core.species" | "core.core_identity" | "schema_version" | "character_id"
    ) || field.starts_with("cold_start")
        || field.starts_with("extensions")
}

/// Whether the card itself declared `field` mutable.
#[must_use]
pub fn declares_mutable(card: &CharacterCard, field: &str) -> bool {
    card.adaptive_interface
        .dynamic_field_declarations
        .iter()
        .any(|declared| declared == field)
}

/// A stable version identity for a card: its schema plus a content hash.
///
/// # Not a revision chain
///
/// This is the *identity* of a card's content, and nothing more. It says two
/// cards with identical bytes are the same version and that any edit to any
/// field is a different version; it does not say which came first, what
/// changed, or why. That is [`crate::card_revision`]'s job, and the two are
/// kept apart on purpose: this function is a pure function of the card, so it
/// can be used to detect that a baseline moved, without any store in hand.
///
/// FNV-1a rather than a cryptographic digest because the job here is "did
/// anything change", and the workspace deliberately carries no hashing
/// dependency.
#[must_use]
pub fn card_content_hash(card: &CharacterCard) -> String {
    let serialized = serde_json::to_string(card).unwrap_or_default();
    format!(
        "{CARD_SCHEMA_VERSION}:{:016x}",
        fnv1a64(serialized.as_bytes())
    )
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---------------------------------------------------------------------------
// The field diff
// ---------------------------------------------------------------------------

/// One field's change between two cards.
///
/// Field-level, not content-level: a diff of a card that says "the personality
/// list changed" is a thing a person can read, and a diff that pastes two
/// whole JSON documents side by side is a thing they have to decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFieldDiff {
    /// The field path, spelled as [`CARD_FIELD_PATHS`] spells it.
    pub field: String,
    /// What the field read before. `None` when the field was absent.
    pub before: Option<String>,
    /// What the field reads after. `None` when the field is absent.
    pub after: Option<String>,
}

impl std::fmt::Display for CardFieldDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {:?} -> {:?}", self.field, self.before, self.after)
    }
}

/// Every field that differs between two cards, in [`CARD_FIELD_PATHS`] order.
///
/// Empty when the two cards render identically across every known field — which
/// is not the same as being byte-identical, and is the honest comparison here:
/// two cards can serialize differently (field order in a map, say) and still be
/// the same card as far as anything can read.
#[must_use]
pub fn diff_cards(before: &CharacterCard, after: &CharacterCard) -> Vec<CardFieldDiff> {
    CARD_FIELD_PATHS
        .iter()
        .filter_map(|field| {
            let from = card_field_value(before, field);
            let to = card_field_value(after, field);
            if from == to {
                return None;
            }
            Some(CardFieldDiff {
                field: (*field).to_string(),
                before: from,
                after: to,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// A baseline claim
// ---------------------------------------------------------------------------

/// A claim that one field of one character should read differently.
///
/// Deliberately *not* the phase-7 candidate type. That one is what a model
/// emits and what validation rules on; this one is what the application layer
/// accepts, and it names the character as a typed [`CharacterId`] and pins the
/// baseline it was computed against. Converting between them is one function
/// with one refusal, rather than a shared struct that would let an unvalidated
/// proposal arrive at the application wearing an application's clothes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChangeClaim {
    /// Whose long-term model this changes.
    pub character: CharacterId,
    /// The field path.
    pub field: String,
    /// The value the card is asserted to hold now.
    pub before: String,
    /// The value it should hold instead.
    pub after: String,
    /// Why, in the proposer's own words.
    pub reason: String,
    /// Turn ids from the interval the claim rests on.
    pub source_turn_ids: Vec<String>,
    /// The card version the claim was checked against.
    pub base_card_version: String,
}

impl FieldChangeClaim {
    /// Whether the claim carries the evidence it is supposed to.
    ///
    /// Both halves, not the first one that fails: a claim with no reason *and*
    /// no turns is one defect to fix, and reporting only the first would make
    /// somebody fix the reason, re-run, and be refused again for the turns.
    #[must_use]
    pub fn missing_evidence(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.reason.trim().is_empty() {
            missing.push("reason");
        }
        if self.source_turn_ids.is_empty() {
            missing.push("source turn id");
        }
        missing
    }
}
