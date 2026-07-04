//! Scope node types — B1 skeleton (extended in B2).
//!
//! These model the *content* nodes of the RuntimeInput Scope tree. B1 implements
//! only the MVP-minimal nodes and leaves reserved scopes as explicit
//! placeholders (JI-8: reserved, never faked). B2 added the
//! [`ColdStartProjectionPlaceholder`] projection slot on [`CharacterScope`]. No
//! behavior lives here — the Composer ([`crate::composer`], B3a) consumes these.

use serde::{Deserialize, Serialize};

use crate::axes::{Annotated, Compressibility, Compressible, Priority};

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

/// Projection slot for cold-start material.
///
/// This is a *projection slot* on the runtime `CharacterScope`, NOT authoring
/// content — its source is [`crate::character_card::ColdStart`], projected by the
/// Runtime/Composer (B3+), never by B2. Field contract:
/// - **source**: `CharacterCard.cold_start`, projected at runtime;
/// - **lifecycle**: filled only while runtime judges the character is in cold
///   start; retires once the relationship becomes continuous;
/// - **producer**: B3 / Runtime / Composer — **B2 never fills it, never copies
///   from the card**;
/// - **consumer**: the B3 Composer (include / omit / place decision);
/// - **placeholder**: yes. Defaults to `None`. B2 implements no `is_cold_start`,
///   no include/omit, and does not test whether cold start enters `RuntimeInput`.
///
/// The name says `projection` so it can never be mistaken for resident scope
/// content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColdStartProjectionPlaceholder {}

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
    pub character_id: String,
    pub name: String,
    pub character_core: Annotated<CharacterCoreMinimal>,
    #[serde(default)]
    pub character_state: Option<Annotated<CharacterStatePlaceholder>>,
    #[serde(default)]
    pub perception: Option<PerceptionPlaceholder>,
    #[serde(default)]
    pub character_memory_candidates: Vec<Annotated<MemoryCandidate>>,
    /// Cold-start projection slot (B2 reserved, filled by B3+). Defaults to
    /// `None`; B2 never populates it. See [`ColdStartProjectionPlaceholder`].
    #[serde(default)]
    pub cold_start_projection: Option<ColdStartProjectionPlaceholder>,
}

// ---------------------------------------------------------------------------
// Conversation Scope — MVP minimal.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationScope {
    #[serde(default)]
    pub recent_context: Option<Annotated<String>>,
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
