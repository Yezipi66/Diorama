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
use crate::session::position::{CharacterPosition, HealthStatus};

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

/// One directed, subjective relationship record: **owner → target**.
///
/// # Why direction is in the type
///
/// A's feeling toward B and B's feeling toward A are two different facts, not
/// one value read twice. Modelling them as a single row keyed by the pair would
/// make "A dislikes B" and "B dislikes A" the same statement, and no amount of
/// care at the call site would recover the difference. So the owner is part of
/// the record and lives in the *owner's own* [`CharacterState`]; the reverse
/// direction is a separate record in a separate state.
///
/// `target` is a [`CharacterId`], not a "user" flag: the first version may only
/// ever populate character-to-character rows, but the structure does not
/// hard-code that, so a character-to-user relationship needs no migration.
///
/// `summary` is the owner's own account, in its own words. It is deliberately
/// free text: an enum here would smuggle in a fixed emotional vocabulary that
/// the State LLM is not allowed to write (§4.5) and that no card schema
/// declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectedRelationship {
    /// Who holds this feeling. Always the character whose state owns the row.
    pub owner_id: CharacterId,
    /// Who the feeling is about.
    pub target_id: CharacterId,
    /// The owner's own description of the relationship right now.
    pub summary: String,
}

impl DirectedRelationship {
    /// A record owned by `owner`, pointing at `target`.
    #[must_use]
    pub fn new(owner: CharacterId, target: CharacterId, summary: impl Into<String>) -> Self {
        Self {
            owner_id: owner,
            target_id: target,
            summary: summary.into(),
        }
    }
}

/// A character's **current** state in the story being told.
///
/// # Card and state are two different things
///
/// A [`crate::character_card::CharacterCard`] is the character's own long-term
/// model: authored, slow-moving, and never derived from what just happened. This
/// struct is that model's projection onto the current moment — fast-moving, and
/// never written back into the card. Only one direction of travel exists, and
/// this type has no method that produces a card.
///
/// # Only fields with a real source
///
/// `health` and `position` come from the session kernel and the
/// `character_states` table. `relationships` comes from the character's own
/// Chat LLM. Nothing else is here: an emotion or goal field with no writer
/// behind it would be a value the system invents, which is the one thing a
/// state structure must never do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterState {
    /// Current body state. D0: observable by anyone, and never card content.
    #[serde(default)]
    pub health: HealthStatus,
    /// Where the character is right now, if known.
    #[serde(default)]
    pub position: Option<CharacterPosition>,
    /// This character's own directed relationships, one row per target.
    #[serde(default)]
    pub relationships: Vec<DirectedRelationship>,
}

impl Default for CharacterState {
    /// A healthy character at an unknown place, feeling nothing yet.
    ///
    /// This is what `{}` deserializes to, so the legacy fixture form of a
    /// present-but-empty state node keeps parsing — and keeps rendering as
    /// nothing, exactly as the old placeholder did.
    fn default() -> Self {
        Self {
            health: HealthStatus::Normal,
            position: None,
            relationships: Vec::new(),
        }
    }
}

impl CharacterState {
    /// A state with a health and, optionally, a position.
    #[must_use]
    pub fn new(health: HealthStatus, position: Option<CharacterPosition>) -> Self {
        Self {
            health,
            position,
            relationships: Vec::new(),
        }
    }

    /// The owner's own record about `target`, if there is one.
    ///
    /// Lookup is by [`DirectedRelationship::target_id`]: it can only ever return
    /// a row this character owns, so there is no path from here to another
    /// character's opinion of the caller.
    #[must_use]
    pub fn relationship_toward(&self, target: &CharacterId) -> Option<&DirectedRelationship> {
        self.relationships.iter().find(|r| &r.target_id == target)
    }

    /// Record (or replace) the owner's own relationship toward `target`.
    ///
    /// Replacing rather than appending is what keeps the direction single: there
    /// is at most one row per (owner, target) pair, so re-reading a feeling can
    /// never accumulate duplicates.
    pub fn set_relationship(&mut self, relationship: DirectedRelationship) {
        match self
            .relationships
            .iter_mut()
            .find(|r| r.target_id == relationship.target_id)
        {
            Some(existing) => *existing = relationship,
            None => self.relationships.push(relationship),
        }
    }
}

impl Compressible for CharacterState {}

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
    /// The character's long-term model — its own author-written card, projected.
    ///
    /// `None` means *this prompt does not carry the card at all*, which is the
    /// normal case for a dialogue: the card belongs to the character, so the
    /// character reads it when it asks (`get_own_card`) rather than being handed
    /// it every turn. A `Some` whose `summary` is empty is skipped at flatten
    /// time exactly as any other empty node is.
    #[serde(default)]
    pub character_core: Option<Annotated<CharacterCoreMinimal>>,
    /// This character's current state. Distinct from `character_core`, which is
    /// the long-term model: the two are composed side by side and never merged.
    /// Defaults to `None`; a `Some` of an all-default [`CharacterState`] carries
    /// no content and is skipped at flatten time exactly as the old
    /// present-but-empty placeholder was.
    #[serde(default)]
    pub character_state: Option<Annotated<CharacterState>>,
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
