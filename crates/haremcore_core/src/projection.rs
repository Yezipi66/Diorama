//! Character Card -> CharacterScope projection + cold-start decision — B4.
//!
//! This module connects the authoring-time [`CharacterCard`] (B2) to the runtime
//! [`CharacterScope`] projection view (B1), and decides whether cold start is
//! rendered this turn. It consumes an **explicit** [`ColdStartContext`] runtime
//! signal (it does NOT compute one — no Runtime/Broadcast/Memory engine lives
//! here, JI-8) and produces a [`ProjectionOutput`] carrying the projected scope
//! plus typed diagnostics.
//!
//! Approved design (five DPs + engineering-contract addendum):
//! - **DP2** `core_summary` is a deterministic, field-labelled canonical encoding
//!   (fixed order, empty `Vec`s skipped, no behavior/prompt prose).
//! - **DP3** cold start, when included, is placed by the Composer at slot 65 /
//!   `HeadP2` / `Low` (see [`crate::composer`]); this module only fills the slot.
//! - **DP4** default auto-exit is `AfterTurns(1)` with the counting semantics in
//!   [`ColdStartContext::turns_elapsed`]; [`ManualOverride`] is a separate,
//!   highest-priority runtime axis, NOT a card `ExpiryPolicy` variant.
//! - **DP5** the decision is the three-state [`ColdStartDecision`]; `Omit` is a
//!   normal business skip, `Unresolved` is a safe degrade that MUST surface a
//!   typed diagnostic without blocking the rest of the projection.
//!
//! Out of scope (JI-8, do not fake): Provider / Runtime / Memory engines, real
//! compression, UI/Runtime presentation of diagnostics, Adaptive Interface and
//! Extensions projection.

use serde::{Deserialize, Serialize};

use crate::axes::{Annotated, Compressibility, Priority};
use crate::character_card::{CharacterCard, CharacterCore, ColdStart, ExpiryPolicy};
use crate::scope::{CharacterCoreMinimal, CharacterScope, ColdStartProjection};

/// Minimal relationship stage — an explicit runtime signal, not an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelationshipStage {
    /// The initial / unknown relationship state.
    Initial,
    /// The relationship has become continuous.
    Continuous,
}

/// Highest-priority runtime override for cold start (DP4).
///
/// Modelled **separately** from the card's [`ExpiryPolicy`]: the card declares an
/// authoring-time expiry strategy; this is the live runtime override. When
/// `Active`, all automatic exit policies are bypassed and cold start keeps being
/// included until the user manually retires it (`Retired`). Three states express
/// "not active / forcing active / manually retired" without conflicting booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ManualOverride {
    /// No manual override: automatic exit policy decides.
    #[default]
    Inactive,
    /// Forced active: automatic exit policies are all bypassed; keep including.
    Active,
    /// The user manually retired cold start: stay retired.
    Retired,
}

/// Explicit runtime signals consumed by [`evaluate_cold_start`].
///
/// This is a *consumed input*, analogous to how the Composer consumes Director
/// decisions — B4 does NOT compute it. All fields are supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColdStartContext {
    /// Number of **completed** (user -> assistant) round-trips *before* the turn
    /// currently being assembled (DP4). `AfterTurns(n)` expires iff
    /// `turns_elapsed >= n`. Thus `AfterTurns(1)` shows cold start only on the
    /// first call (`turns_elapsed == 0`) and drops it from the second call on.
    pub turns_elapsed: u32,
    /// Whether any relationship memory has formed.
    pub has_relationship_memory: bool,
    /// Whether recent conversation context exists.
    pub has_recent_context: bool,
    /// The current relationship stage.
    pub relationship_stage: RelationshipStage,
    /// The runtime manual override (DP4). Highest priority.
    pub manual_override: ManualOverride,
}

/// The three-state cold-start decision (DP5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColdStartDecision {
    /// Include cold start this turn.
    Include,
    /// Normal business omission — no diagnostic/warning.
    Omit(OmitReason),
    /// Could not resolve; safe degrade — MUST surface a diagnostic (DP4/DP5).
    Unresolved(UnresolvedReason),
}

/// Why cold start was normally omitted (DP5). Not an error; no warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OmitReason {
    /// Cold start is not enabled on the card.
    Disabled,
    /// The automatic expiry policy has expired.
    Expired,
    /// The user manually retired cold start.
    ManuallyRetired,
    /// Cold start has no renderable content.
    EmptyContent,
    /// The character is not currently in cold start.
    NotInColdStart,
}

/// Why cold start could not be resolved (DP5). Abnormal; MUST warn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnresolvedReason {
    /// The expiry policy is not evaluable in this build (e.g. `Custom`).
    UnsupportedPolicy,
    /// A required runtime fact was missing.
    MissingRuntimeFact,
    /// A custom evaluator was declared but is unavailable.
    CustomEvaluatorUnavailable,
    /// A custom evaluator ran but failed.
    CustomEvaluationFailed,
    /// The cold-start configuration is invalid.
    InvalidConfiguration,
}

/// What a diagnostic is about (addendum §8.3). MVP: cold start only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiagnosticSubject {
    /// The diagnostic concerns cold start.
    ColdStart,
}

/// A typed, user-presentable diagnostic (addendum §8.3).
///
/// B4 only **produces** these; it does NOT present them (no UI/Runtime layer).
/// `#[non_exhaustive]` reserves room for future fields without a breaking change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProjectionDiagnostic {
    /// What the diagnostic is about.
    pub subject: DiagnosticSubject,
    /// The unresolved reason that produced this diagnostic.
    pub reason: UnresolvedReason,
    /// A stable, human-readable message for eventual presentation.
    pub message: String,
}

/// The projection output contract (addendum §8.3): the projected scope plus any
/// typed diagnostics. Diagnostics are empty on `Include` and normal `Omit`;
/// populated only when a decision is `Unresolved`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionOutput {
    /// The projected runtime character scope.
    pub scope: CharacterScope,
    /// Typed diagnostics to surface to the user (never blocks the projection).
    pub diagnostics: Vec<ProjectionDiagnostic>,
}

/// Deterministic, field-labelled canonical encoding of the immutable core (DP2).
///
/// Fixed field order; empty `Vec` fields are skipped; multi-value fields are
/// joined with `, `. Labels carry field *semantics* only — no behavior guidance
/// or prompt prose is added. This content is destined for the Provider LLM
/// context, so each segment must be self-identifying.
#[must_use]
#[allow(clippy::vec_init_then_push)] // fixed label list; readability over vec! macro
pub fn core_summary(core: &CharacterCore) -> String {
    let mut lines = Vec::new();
    lines.push(format!("Name: {}", core.name));
    lines.push(format!("Species: {}", core.species));
    lines.push(format!("Identity: {}", core.core_identity));
    if !core.core_personality.is_empty() {
        lines.push(format!("Personality: {}", core.core_personality.join(", ")));
    }
    if !core.core_principles.is_empty() {
        lines.push(format!("Principles: {}", core.core_principles.join(", ")));
    }
    if !core.role_anchors.is_empty() {
        lines.push(format!("Role anchors: {}", core.role_anchors.join(", ")));
    }
    lines.join("\n")
}

/// Deterministically render the present cold-start fields into opening material.
///
/// Fixed order; only fields that are present contribute. This concatenates the
/// author's own cold-start text verbatim (it does not invent prose). Returns an
/// empty string when no cold-start text field is present.
#[must_use]
pub fn render_cold_start_text(cold: &ColdStart) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(v) = &cold.relationship_premise {
        parts.push(v.as_str());
    }
    if let Some(v) = &cold.first_meeting_context {
        parts.push(v.as_str());
    }
    if let Some(v) = &cold.initial_scene_hint {
        parts.push(v.as_str());
    }
    if let Some(v) = &cold.initial_user_assumption {
        parts.push(v.as_str());
    }
    if let Some(v) = &cold.opening_behavior_guidance {
        parts.push(v.as_str());
    }
    parts.join("\n")
}

/// Evaluate the three-state cold-start decision (DP4 + DP5).
///
/// Layered evaluator (never a flat pile of `if`/conflicting bools):
/// 1. [`ManualOverride`] first — `Retired` -> `Omit(ManuallyRetired)`, `Active` ->
///    `Include` (short-circuits every automatic policy), `Inactive` -> continue;
/// 2. `enabled` gate -> `Omit(Disabled)`;
/// 3. automatic [`ExpiryPolicy`] -> `Omit(Expired)` or, for the unevaluable
///    `Custom` policy, `Unresolved(UnsupportedPolicy)` (never faked);
/// 4. cold-start trigger condition -> `Omit(NotInColdStart)`;
/// 5. content presence -> `Omit(EmptyContent)`;
/// 6. otherwise `Include`.
#[must_use]
pub fn evaluate_cold_start(cold: &ColdStart, ctx: &ColdStartContext) -> ColdStartDecision {
    // Layer 1: manual override (highest priority, independent of ExpiryPolicy).
    match ctx.manual_override {
        ManualOverride::Retired => return ColdStartDecision::Omit(OmitReason::ManuallyRetired),
        ManualOverride::Active => {
            // Forced active still cannot render empty content.
            if render_cold_start_text(cold).is_empty() {
                return ColdStartDecision::Omit(OmitReason::EmptyContent);
            }
            return ColdStartDecision::Include;
        }
        ManualOverride::Inactive => {}
    }

    // Layer 2: enabled gate.
    if !cold.enabled {
        return ColdStartDecision::Omit(OmitReason::Disabled);
    }

    // Layer 3: automatic expiry policy. `ExpiryPolicy` is defined in this crate,
    // so this match is exhaustive without a wildcard.
    match &cold.expiry_policy {
        ExpiryPolicy::AfterTurns(n) => {
            if ctx.turns_elapsed >= *n {
                return ColdStartDecision::Omit(OmitReason::Expired);
            }
        }
        ExpiryPolicy::OnFirstRelationshipMemory => {
            if ctx.has_relationship_memory {
                return ColdStartDecision::Omit(OmitReason::Expired);
            }
        }
        ExpiryPolicy::OnLeaveInitialState => {
            if ctx.relationship_stage != RelationshipStage::Initial {
                return ColdStartDecision::Omit(OmitReason::Expired);
            }
        }
        // Manual expiry never auto-expires; the runtime ManualOverride (layer 1)
        // is the sole retirement path.
        ExpiryPolicy::Manual => {}
        // No real evaluator for Custom in B4 — surface it, never fake support.
        ExpiryPolicy::Custom { .. } => {
            return ColdStartDecision::Unresolved(UnresolvedReason::UnsupportedPolicy)
        }
    }

    // Layer 4: cold-start trigger condition ("is in cold start").
    let in_cold_start = !ctx.has_relationship_memory
        && !ctx.has_recent_context
        && ctx.relationship_stage == RelationshipStage::Initial;
    if !in_cold_start {
        return ColdStartDecision::Omit(OmitReason::NotInColdStart);
    }

    // Layer 5: content presence.
    if render_cold_start_text(cold).is_empty() {
        return ColdStartDecision::Omit(OmitReason::EmptyContent);
    }

    ColdStartDecision::Include
}

/// Stable diagnostic message for an unresolved cold-start decision (addendum §8.3).
fn unresolved_message(reason: UnresolvedReason) -> String {
    format!("cold start unresolved ({reason:?}); skipped, rest of projection continues")
}

/// Project a [`CharacterCard`] into a runtime [`CharacterScope`] (B4).
///
/// - `character_core` <- deterministic [`core_summary`], annotated `HeadP2` / `Low`;
/// - `cold_start_projection` <- `Some(..)` only on `Include` (and only when the
///   rendered text is non-empty — an empty cold-start node never enters the
///   pipeline); `None` on `Omit`/`Unresolved`;
/// - `Unresolved` additionally appends a typed [`ProjectionDiagnostic`] while the
///   rest of the scope projects normally (safe degrade, never blocks);
/// - `character_state` / `perception` stay `None` and `character_memory_candidates`
///   stays empty (their truth lives off-card; not B4, JI-8).
#[must_use]
pub fn project_character(card: &CharacterCard, ctx: &ColdStartContext) -> ProjectionOutput {
    let character_core = Annotated::new(
        CharacterCoreMinimal {
            summary: core_summary(&card.core),
        },
        Priority::HeadP2,
        Compressibility::Low,
    );

    let mut diagnostics = Vec::new();
    let cold_start_projection = match &card.cold_start {
        Some(cold) => match evaluate_cold_start(cold, ctx) {
            ColdStartDecision::Include => {
                let text = render_cold_start_text(cold);
                // Include already implies non-empty (layer 5), but stay defensive:
                // never emit an empty projection.
                if text.is_empty() {
                    None
                } else {
                    Some(ColdStartProjection::card_text(text))
                }
            }
            ColdStartDecision::Omit(_) => None,
            ColdStartDecision::Unresolved(reason) => {
                diagnostics.push(ProjectionDiagnostic {
                    subject: DiagnosticSubject::ColdStart,
                    reason,
                    message: unresolved_message(reason),
                });
                None
            }
        },
        None => None,
    };

    let scope = CharacterScope {
        character_id: card.character_id.clone(),
        name: card.core.name.clone(),
        character_core,
        character_state: None,
        perception: None,
        character_memory_candidates: Vec::new(),
        cold_start_projection,
    };

    ProjectionOutput { scope, diagnostics }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> CharacterCore {
        CharacterCore {
            name: "Aya".to_string(),
            species: "human".to_string(),
            core_identity: "A calm tea-house keeper.".to_string(),
            core_personality: vec!["warm".to_string(), "observant".to_string()],
            core_principles: vec!["never lies to a guest".to_string()],
            role_anchors: vec!["tea-house keeper".to_string()],
        }
    }

    fn core_minimal() -> CharacterCore {
        CharacterCore {
            name: "Kette".to_string(),
            species: "construct".to_string(),
            core_identity: "A caretaker automaton.".to_string(),
            core_personality: Vec::new(),
            core_principles: Vec::new(),
            role_anchors: Vec::new(),
        }
    }

    fn cold(enabled: bool, expiry: ExpiryPolicy) -> ColdStart {
        ColdStart {
            enabled,
            relationship_premise: Some("You are a returning regular.".to_string()),
            first_meeting_context: Some("A rainy evening.".to_string()),
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: expiry,
        }
    }

    fn cold_empty(enabled: bool, expiry: ExpiryPolicy) -> ColdStart {
        ColdStart {
            enabled,
            relationship_premise: None,
            first_meeting_context: None,
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: expiry,
        }
    }

    fn active() -> ColdStartContext {
        ColdStartContext {
            turns_elapsed: 0,
            has_relationship_memory: false,
            has_recent_context: false,
            relationship_stage: RelationshipStage::Initial,
            manual_override: ManualOverride::Inactive,
        }
    }

    #[test]
    fn core_summary_is_labelled_and_ordered() {
        let s = core_summary(&core());
        assert_eq!(
            s,
            "Name: Aya\n\
             Species: human\n\
             Identity: A calm tea-house keeper.\n\
             Personality: warm, observant\n\
             Principles: never lies to a guest\n\
             Role anchors: tea-house keeper"
        );
    }

    #[test]
    fn core_summary_skips_empty_vec_fields() {
        let s = core_summary(&core_minimal());
        assert_eq!(
            s,
            "Name: Kette\nSpecies: construct\nIdentity: A caretaker automaton."
        );
        assert!(!s.contains("Personality"));
        assert!(!s.contains("Principles"));
        assert!(!s.contains("Role anchors"));
    }

    #[test]
    fn core_summary_is_deterministic() {
        assert_eq!(core_summary(&core()), core_summary(&core()));
    }

    #[test]
    fn cold_start_text_is_present_only_and_ordered() {
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        assert_eq!(
            render_cold_start_text(&c),
            "You are a returning regular.\nA rainy evening."
        );
        assert!(render_cold_start_text(&cold_empty(true, ExpiryPolicy::Manual)).is_empty());
    }

    #[test]
    fn include_when_active() {
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        assert_eq!(
            evaluate_cold_start(&c, &active()),
            ColdStartDecision::Include
        );
    }

    #[test]
    fn disabled_is_omitted() {
        let c = cold(false, ExpiryPolicy::AfterTurns(1));
        assert_eq!(
            evaluate_cold_start(&c, &active()),
            ColdStartDecision::Omit(OmitReason::Disabled)
        );
    }

    #[test]
    fn after_turns_one_boundary() {
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        // turn 0: included.
        let at_zero = evaluate_cold_start(&c, &active());
        assert_eq!(at_zero, ColdStartDecision::Include);
        // turn 1: expired.
        let ctx = ColdStartContext {
            turns_elapsed: 1,
            ..active()
        };
        let at_one = evaluate_cold_start(&c, &ctx);
        assert_eq!(at_one, ColdStartDecision::Omit(OmitReason::Expired));
    }

    #[test]
    fn after_turns_zero_is_immediately_expired() {
        // Addendum §8.4: AfterTurns(0) is valid and expired from the first call.
        let c = cold(true, ExpiryPolicy::AfterTurns(0));
        assert_eq!(
            evaluate_cold_start(&c, &active()),
            ColdStartDecision::Omit(OmitReason::Expired)
        );
    }

    #[test]
    fn on_first_relationship_memory_policy() {
        let c = cold(true, ExpiryPolicy::OnFirstRelationshipMemory);
        let included = evaluate_cold_start(&c, &active());
        assert_eq!(included, ColdStartDecision::Include);
        let ctx = ColdStartContext {
            has_relationship_memory: true,
            ..active()
        };
        let expired = evaluate_cold_start(&c, &ctx);
        assert_eq!(expired, ColdStartDecision::Omit(OmitReason::Expired));
    }

    #[test]
    fn on_leave_initial_state_policy() {
        let c = cold(true, ExpiryPolicy::OnLeaveInitialState);
        let included = evaluate_cold_start(&c, &active());
        assert_eq!(included, ColdStartDecision::Include);
        let ctx = ColdStartContext {
            relationship_stage: RelationshipStage::Continuous,
            ..active()
        };
        let expired = evaluate_cold_start(&c, &ctx);
        assert_eq!(expired, ColdStartDecision::Omit(OmitReason::Expired));
    }

    #[test]
    fn manual_policy_with_inactive_override_falls_through_to_trigger() {
        let c = cold(true, ExpiryPolicy::Manual);
        assert_eq!(
            evaluate_cold_start(&c, &active()),
            ColdStartDecision::Include
        );
    }

    #[test]
    fn custom_policy_is_unresolved() {
        let c = cold(
            true,
            ExpiryPolicy::Custom {
                kind: "after_scene".to_string(),
                params: None,
            },
        );
        let got = evaluate_cold_start(&c, &active());
        assert_eq!(
            got,
            ColdStartDecision::Unresolved(UnresolvedReason::UnsupportedPolicy)
        );
    }

    #[test]
    fn manual_override_active_overrides_expired_policy() {
        // AfterTurns(1) already expired at turn 10, but Active forces include.
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        let ctx = ColdStartContext {
            turns_elapsed: 10,
            has_relationship_memory: true,
            has_recent_context: true,
            relationship_stage: RelationshipStage::Continuous,
            manual_override: ManualOverride::Active,
        };
        let got = evaluate_cold_start(&c, &ctx);
        assert_eq!(got, ColdStartDecision::Include);
    }

    #[test]
    fn manual_override_retired_omits() {
        let c = cold(true, ExpiryPolicy::AfterTurns(5));
        let ctx = ColdStartContext {
            manual_override: ManualOverride::Retired,
            ..active()
        };
        let got = evaluate_cold_start(&c, &ctx);
        assert_eq!(got, ColdStartDecision::Omit(OmitReason::ManuallyRetired));
    }

    #[test]
    fn not_in_cold_start_when_recent_context_present() {
        let c = cold(true, ExpiryPolicy::AfterTurns(5));
        let ctx = ColdStartContext {
            has_recent_context: true,
            ..active()
        };
        let got = evaluate_cold_start(&c, &ctx);
        assert_eq!(got, ColdStartDecision::Omit(OmitReason::NotInColdStart));
    }

    #[test]
    fn empty_content_is_omitted() {
        let c = cold_empty(true, ExpiryPolicy::AfterTurns(5));
        assert_eq!(
            evaluate_cold_start(&c, &active()),
            ColdStartDecision::Omit(OmitReason::EmptyContent)
        );
    }

    #[test]
    fn manual_override_active_with_empty_content_is_omitted() {
        let c = cold_empty(true, ExpiryPolicy::Manual);
        let ctx = ColdStartContext {
            manual_override: ManualOverride::Active,
            ..active()
        };
        let got = evaluate_cold_start(&c, &ctx);
        assert_eq!(got, ColdStartDecision::Omit(OmitReason::EmptyContent));
    }

    fn card(cold_start: Option<ColdStart>) -> CharacterCard {
        CharacterCard {
            schema_version: "v0".to_string(),
            character_id: "char_test".to_string(),
            core: core(),
            cold_start,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        }
    }

    #[test]
    fn project_includes_cold_start_when_active() {
        let c = card(Some(cold(true, ExpiryPolicy::AfterTurns(5))));
        let out = project_character(&c, &active());
        assert!(out.diagnostics.is_empty());
        assert_eq!(out.scope.character_id, "char_test");
        assert_eq!(out.scope.name, "Aya");
        assert_eq!(out.scope.character_core.priority, Priority::HeadP2);
        assert_eq!(
            out.scope.character_core.compressibility,
            Compressibility::Low
        );
        assert_eq!(out.scope.character_core.node.summary, core_summary(&core()));
        let projected = out.scope.cold_start_projection;
        let cs = projected.expect("cold start included");
        assert_eq!(cs.source, crate::scope::ColdStartSource::CharacterCard);
        let expected = "You are a returning regular.\nA rainy evening.".to_string();
        assert_eq!(
            cs.materials,
            vec![crate::scope::ColdStartMaterial::Text(expected)]
        );
    }

    #[test]
    fn project_omits_cold_start_without_diagnostic() {
        // Continuous stage -> OnLeaveInitialState expired -> Omit, no diagnostic.
        let c = card(Some(cold(true, ExpiryPolicy::OnLeaveInitialState)));
        let ctx = ColdStartContext {
            relationship_stage: RelationshipStage::Continuous,
            ..active()
        };
        let out = project_character(&c, &ctx);
        assert!(out.scope.cold_start_projection.is_none());
        assert!(out.diagnostics.is_empty());
    }

    #[test]
    fn project_unresolved_emits_diagnostic_but_keeps_scope() {
        let policy = ExpiryPolicy::Custom {
            kind: "after_scene".to_string(),
            params: None,
        };
        let c = card(Some(cold(true, policy)));
        let out = project_character(&c, &active());
        assert!(out.scope.cold_start_projection.is_none());
        // Rest of the scope still projected.
        assert_eq!(out.scope.character_core.node.summary, core_summary(&core()));
        assert_eq!(out.diagnostics.len(), 1);
        let d = &out.diagnostics[0];
        assert_eq!(d.subject, DiagnosticSubject::ColdStart);
        assert_eq!(d.reason, UnresolvedReason::UnsupportedPolicy);
        assert!(!d.message.is_empty());
    }

    #[test]
    fn project_card_without_cold_start_section() {
        let out = project_character(&card(None), &active());
        assert!(out.scope.cold_start_projection.is_none());
        assert!(out.diagnostics.is_empty());
    }
}
