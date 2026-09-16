//! Scope node types — B1 skeleton (extended in B2).
//!
//! These model the *content* nodes of the RuntimeInput Scope tree. B1 implements
//! only the MVP-minimal nodes and leaves reserved scopes as explicit
//! placeholders (JI-8: reserved, never faked). B2 added the cold-start projection
//! slot on [`CharacterScope`]; B4 gives it content via [`ColdStartProjection`].
//! No behavior lives here — the Composer ([`crate::composer`]) consumes these.

use serde::{Deserialize, Serialize};

use crate::axes::{Annotated, Compressibility, Compressible, Priority};
use crate::session::ids::CharacterId;

// ---------------------------------------------------------------------------
// System Scope (Meta, non-fiction) — P0 stable head anchor. All four subnodes
// are required in MVP. See docs/active/SYSTEM_SCOPE_SPEC.md (A1).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemScope {
    pub handshake_protocol: Annotated<String>,
    pub rp_system_contract: Annotated<String>,
    pub response_policy: Annotated<String>,
    pub output_format_contract: Annotated<String>,
}

// ---------------------------------------------------------------------------
// World Scope (fiction, world scale) — MVP minimal.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldScope {
    pub world_canon: Annotated<String>,
    #[serde(default)]
    pub world_rules: Option<Annotated<String>>,
}

// ---------------------------------------------------------------------------
// Character Scope (fiction, character scale) — B1 minimal skeleton only.
// Full Character Card schema (Core / Cold Start / Adaptive Interface /
// Extensions) is B2. B1 only reserves slots.
// ---------------------------------------------------------------------------

/// Minimal character core for B1. B2 will replace with the full immutable core
/// from CHARACTER_CARD_SPEC. Here it is only a summary string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterCoreMinimal {
    pub summary: String,
}

impl Compressible for CharacterCoreMinimal {}

/// Placeholder for mutable character state (emotion / relationship values /
/// current goals). NOT implemented in B1 (JI-8). Present-but-empty, never faked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterStatePlaceholder {}

impl Compressible for CharacterStatePlaceholder {}

/// Placeholder for this character's filtered perception view, projected from the
/// Runtime/Broadcast machinery. NOT implemented in B1 (JI-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerceptionPlaceholder {}

/// Where a cold-start projection originated (DP1).
///
/// A first-class axis so cold start is never silently locked to a single source:
/// MVP only ever produces [`ColdStartSource::CharacterCard`], but the enum
/// reserves room for future User- or Session-authored cold start. `#[non_exhaustive]`
/// keeps that growth non-breaking; [`ColdStartSource::CharacterCard`] is the
/// default so the legacy `{}` form (see [`ColdStartProjection`]) still deserializes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartSource {
    /// Projected from `CharacterCard.cold_start`. MVP's only source.
    #[default]
    CharacterCard,
    // Future: User, Session, ...
}

/// A single piece of cold-start material (DP1).
///
/// B4 only produces and renders [`ColdStartMaterial::Text`]. The enum is
/// `#[non_exhaustive]` and deliberately multi-material-shaped (a `Vec` of these
/// lives on [`ColdStartProjection`]) so future multimodal material (image refs,
/// etc.) can be added without changing call sites or locking cold start to plain
/// text. Consumers that cannot render a variant MUST skip it, never fake support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartMaterial {
    /// Rendered as verbatim text.
    Text(String),
    // Future: ImageRef(String), ...
}

/// Projection slot for cold-start material (B4).
///
/// This is a *projection slot* on the runtime `CharacterScope`, NOT authoring
/// content — its source is [`crate::character_card::ColdStart`], projected by the
/// Runtime/Composer ([`crate::projection`]), never by the card schema. Field
/// contract:
/// - **source**: recorded via [`ColdStartSource`]; MVP is always `CharacterCard`;
/// - **materials**: ordered [`ColdStartMaterial`]; MVP holds a single `Text`;
/// - **lifecycle**: filled only while the runtime judges the character is in cold
///   start; retires once the relationship becomes continuous;
/// - **producer**: [`crate::projection::project_character`] — the card schema
///   never fills it;
/// - **consumer**: the Composer (include / omit / place decision).
///
/// `#[non_exhaustive]` forces construction through the [`ColdStartProjection::from_text`]
/// / [`ColdStartProjection::card_text`] constructors from outside this crate.
///
/// **Backward compatibility (DP addendum §8.1):** both fields are `#[serde(default)]`,
/// so the legacy fixture form `"cold_start_projection": {}` still deserializes —
/// to `{ source: CharacterCard, materials: [] }`. Because the materials are empty,
/// the Composer skips it exactly as it skipped the old empty placeholder (JI-8):
/// no golden churn, an empty cold-start node never enters ordering/rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ColdStartProjection {
    /// Where this projection came from. Defaults to `CharacterCard`.
    #[serde(default)]
    pub source: ColdStartSource,
    /// Ordered cold-start materials. Defaults to empty (legacy `{}` compat).
    #[serde(default)]
    pub materials: Vec<ColdStartMaterial>,
}

impl ColdStartProjection {
    /// Build a projection from a single text body and an explicit source.
    ///
    /// The Composer still gates emptiness at flatten time: passing empty text
    /// yields materials that lower to an empty string, which the Composer skips —
    /// an empty cold-start `RenderNode` can never enter ordering/rendering.
    #[must_use]
    pub fn from_text(source: ColdStartSource, text: impl Into<String>) -> Self {
        Self {
            source,
            materials: vec![ColdStartMaterial::Text(text.into())],
        }
    }

    /// Convenience for the MVP source (`CharacterCard`) plus a single text body.
    #[must_use]
    pub fn card_text(text: impl Into<String>) -> Self {
        Self::from_text(ColdStartSource::CharacterCard, text)
    }
}

impl Compressible for ColdStartProjection {}

/// A single memory candidate projected from the Memory subsystem (Character
/// scale). The Memory machinery itself is NOT in B1; this is only the projection
/// slot. Candidate content is summarizable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub text: String,
}

impl Compressible for MemoryCandidate {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterScope {
    /// Typed for the same reason as the card's: a runtime input arrives as
    /// JSON, so the field's type is the only thing standing between a foreign
    /// spelling and a scope that silently fails to match anything.
    pub character_id: CharacterId,
    pub name: String,
    pub character_core: Annotated<CharacterCoreMinimal>,
    #[serde(default)]
    pub character_state: Option<Annotated<CharacterStatePlaceholder>>,
    #[serde(default)]
    pub perception: Option<PerceptionPlaceholder>,
    #[serde(default)]
    pub character_memory_candidates: Vec<Annotated<MemoryCandidate>>,
    /// Cold-start projection slot, filled by [`crate::projection`] (B4). Defaults
    /// to `None`. See [`ColdStartProjection`].
    #[serde(default)]
    pub cold_start_projection: Option<ColdStartProjection>,
}

// ---------------------------------------------------------------------------
// Conversation Scope — MVP minimal.
// ---------------------------------------------------------------------------

/// Who spoke in one recorded conversation turn.
///
/// `Character` carries the speaker's id rather than collapsing to a single
/// "assistant" identity, because a Diorama scene can have several characters on
/// stage at once: a flat transcript would make "who said this" unrecoverable
/// for both the provider adapter and (later) the Director.
///
/// The id is a plain `String` — the same shape `CharacterScope::character_id`
/// already uses — so this B1 skeleton type stays free of any session-layer
/// dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnSpeaker {
    /// The human.
    User,
    /// A character, identified so multi-character history stays attributable.
    Character {
        /// The speaking character's id.
        id: CharacterId,
    },
}

/// One recorded conversation turn.
///
/// Deliberately minimal: a speaker and the text they produced. No timestamp and
/// no id — B5a session output already records **no** message text, timestamp or
/// byte count, and duplicating those here would create a second, competing
/// history of the same turns.
///
/// `text` is verbatim. Nothing in B3a/B3b prefixes a speaker name onto it:
/// attribution travels beside the text in [`TurnSpeaker`], so a provider adapter
/// can express it as a message role, a `name` field, or an inline prefix
/// according to what that provider actually supports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationTurn {
    /// Who spoke.
    pub speaker: TurnSpeaker,
    /// What they said, verbatim.
    pub text: String,
}

/// Conversation Scope — MVP minimal.
///
/// `recent_context` is a **list of turns**, not one flattened blob. The blob
/// form made three things impossible: a provider adapter could not emit real
/// message boundaries (so provider-side prefix caching never hit), recorded
/// user text sat inside the same message as the system contract (an injection
/// surface), and compression had nothing to select on even though the
/// `Compressibility` axis was already attached to this node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationScope {
    /// Recent turns, oldest first.
    #[serde(default)]
    pub recent_context: Option<Annotated<Vec<ConversationTurn>>>,
    #[serde(default)]
    pub conversation_cue: Option<Annotated<String>>,
}

// ---------------------------------------------------------------------------
// User Scope — the only human anchor.
// ---------------------------------------------------------------------------

/// Current user input — verbatim, non-compressible, independent slot (JI-2).
///
/// Deliberately a distinct newtype: it is NOT wrapped in
/// [`crate::axes::Annotated`], and it deliberately does **not** implement
/// [`Compressible`]. Its axes are fixed at the type level:
/// `Priority::Tail` and `Compressibility::Forbidden`. This makes "current user
/// input can never be compressed" a structural, compile-time guarantee rather
/// than a runtime convention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentUserInput {
    /// Verbatim user text. Never summarized/rewritten before the Composer.
    pub text: String,
}

impl CurrentUserInput {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// Fixed at the type level: always `Forbidden` (JI-2).
    #[must_use]
    pub const fn compressibility(&self) -> Compressibility {
        Compressibility::Forbidden
    }

    /// Second-tier priority, rendered at the tail (JI-2).
    #[must_use]
    pub const fn priority(&self) -> Priority {
        Priority::Tail
    }
}

// NOTE: `CurrentUserInput` intentionally does NOT `impl Compressible`.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserScope {
    pub current_user_input: CurrentUserInput,
    #[serde(default)]
    pub user_persona: Option<Annotated<String>>,
}
