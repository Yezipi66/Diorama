//! Character Card -> CharacterScope projection + cold-start decision — B4.
//!
//! This module connects the authoring-time [`CharacterCard`] (B2) to the runtime
//! [`CharacterScope`] projection view (B1), and decides whether cold start is
//! rendered this turn. It consumes an **explicit** [`ColdStartRuntime`] runtime
//! signal (it does NOT compute one — no Runtime/Broadcast/Memory engine lives
//! here, JI-8) and produces a [`ProjectionOutput`] carrying the projected scope
//! plus typed diagnostics.
//!
//! Approved design (five DPs + engineering-contract addendum):
//! - **DP2** `core_summary` is a deterministic, field-labelled canonical encoding
//!   (fixed order, empty `Vec`s skipped, no behavior/prompt prose).
//! - **DP3** cold start, when included, is placed by the Composer at slot 65 /
//!   `HeadP2` / `Low` (see [`crate::composer`]); this module only fills the slot.
//! - **DP4 (corrected)** cold start uses **exactly one** mutually-exclusive
//!   lifecycle mode, selected by the card [`ExpiryPolicy`] and fixed for the
//!   session: `AfterTurns` (default `AfterTurns(1)`), `Manual`,
//!   `OnFirstRelationshipMemory`, `OnLeaveInitialState`, or `Custom`. There is NO
//!   layered override and NO universal turn-count fallback; each mode reads ONLY
//!   the facts it owns, supplied via the mode-tagged [`ColdStartRuntime`]. Modes
//!   cannot hot-switch mid-session, and impossible cross-mode combinations are
//!   not representable (a runtime whose mode differs from the card's selected
//!   policy is an `Unresolved(InvalidConfiguration)`, never a silent switch).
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
use crate::scope::{CharacterCoreMinimal, CharacterScope, CharacterState, ColdStartProjection};

/// Live manual-lifecycle state — meaningful **only** under the `Manual` mode
/// ([`ColdStartRuntime::Manual`]).
///
/// This is not a cross-cutting override layered on top of another policy: it is
/// the mode-specific runtime state of the `Manual` lifecycle mode itself. While
/// `Active`, cold start keeps being included; nothing automatic retires it. It
/// ends only when the user explicitly retires it (`Retired`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ManualState {
    /// Manual cold start is active: keep including until explicitly retired.
    Active,
    /// The user explicitly retired cold start: stay retired.
    Retired,
}

/// Mode-tagged runtime signal for cold start (DP4, corrected).
///
/// Exactly ONE variant is supplied per turn and it MUST match the session's
/// selected lifecycle mode (the card [`ExpiryPolicy`]). Each variant carries
/// **only** the facts owned by its mode, so a cross-mode fact (e.g. relationship
/// memory under `AfterTurns`, or a turn count under `Manual`) is not even
/// representable and therefore cannot alter that mode's decision. This is a
/// *consumed input* — B4 does NOT compute it (no Runtime/Memory engine, JI-8).
///
/// A runtime whose variant does not match the card's selected policy is an
/// invalid configuration, not a supported mode hot-switch: see
/// [`evaluate_cold_start`], which returns `Unresolved(InvalidConfiguration)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartRuntime {
    /// `AfterTurns(n)` mode — the ONLY fact is the completed round-trip count.
    ///
    /// The payload is the number of **completed** (user -> assistant) round-trips
    /// *before* the turn currently being assembled (DP4). `AfterTurns(n)` expires
    /// iff that count `>= n`; `AfterTurns(1)` shows cold start only on the first
    /// call (count `== 0`). Relationship memory, recent context, and relationship
    /// stage are absent by design and cannot retire it early.
    AfterTurns(u32),
    /// `Manual` mode — the ONLY fact is the live [`ManualState`]. Turn count,
    /// memory, recent context, and stage are absent by design.
    Manual(ManualState),
    /// `OnFirstRelationshipMemory` mode — the ONLY fact is the relationship-memory
    /// signal. `None` means the required signal is unavailable this build/turn
    /// (-> `Unresolved`); `Some(true)` means memory has formed (-> expire);
    /// `Some(false)` means no memory yet (-> include). No turn count or stage.
    OnFirstRelationshipMemory(Option<bool>),
    /// `OnLeaveInitialState` mode — the ONLY fact is the relationship-state signal
    /// (`has_left_initial`). `None` means the required signal is unavailable
    /// (-> `Unresolved`); `Some(true)` means the initial state has been left
    /// (-> expire); `Some(false)` means still initial (-> include). No turn count
    /// or memory.
    OnLeaveInitialState(Option<bool>),
    /// `Custom` mode — unsupported in B4 (no evaluator). Always resolves to
    /// `Unresolved(UnsupportedPolicy)`; never faked into Include/Omit.
    Custom,
    /// ⭐ debt-2 phase 1: the persisted lifecycle says this binding's cold start
    /// is **not in force**. It carries no mode's facts at all.
    ///
    /// A retired cold start is a stored decision, not a comparison to be redone:
    /// the round counter and the frozen mode are written to the store and read
    /// back across restarts, so "recompute `count >= n` here" is a second
    /// implementation of the lifecycle that a restart can disagree with. This
    /// variant hands the evaluator nothing to recompute — the decision has
    /// already been made, and it is honoured whatever the card's policy says.
    ///
    /// It is orthogonal to the mode rather than a sixth mode: any policy paired
    /// with `Retired` omits.
    Retired,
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
    /// Reserved. No longer produced after the DP4 regression fix: cold start is
    /// no longer gated by a shared "is in cold start" trigger; each lifecycle
    /// mode owns its own inclusion window. Kept for API stability.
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
///
/// # Card content only — never a current fact
///
/// Every line here comes from the character card, which is the character's own
/// long-term model. A current fact (`health`, `position`, a relationship) is a
/// different kind of truth with a different lifetime and a different owner, so
/// it is projected into [`CharacterState`] and rendered in its own Composer
/// region. Splicing it in here would make the long-term model change every turn
/// and would let a state change masquerade as a change of who the character is.
#[must_use]
#[allow(clippy::vec_init_then_push)] // fixed label list; readability over vec! macro
pub fn core_summary(core: &CharacterCore, visibility_depth: u32) -> String {
    let mut lines = Vec::new();
    lines.push(format!("Name: {}", core.name));
    lines.push(format!("Species: {}", core.species));
    lines.push(format!("Identity: {}", core.core_identity));
    if visibility_depth >= 1 && !core.core_personality.is_empty() {
        lines.push(format!("Personality: {}", core.core_personality.join(", ")));
    }
    if visibility_depth >= 2 && !core.core_principles.is_empty() {
        lines.push(format!("Principles: {}", core.core_principles.join(", ")));
    }
    if visibility_depth >= 2 && !core.role_anchors.is_empty() {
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

/// `AfterTurns(n)` mode evaluator. Reads ONLY the completed round-trip count.
///
/// Expires iff `turns_elapsed >= n` (DP4; `AfterTurns(0)` is valid and expired
/// from the first call, addendum §8.4). Relationship memory, recent context, and
/// relationship stage are not arguments and cannot retire it early.
fn eval_after_turns(n: u32, turns_elapsed: u32) -> ColdStartDecision {
    if turns_elapsed >= n {
        ColdStartDecision::Omit(OmitReason::Expired)
    } else {
        ColdStartDecision::Include
    }
}

/// `Manual` mode evaluator. Reads ONLY the live [`ManualState`].
///
/// `Active` -> include; `Retired` -> omit. No automatic signal (turn count,
/// memory, recent context, stage) can retire an active manual cold start.
fn eval_manual(state: ManualState) -> ColdStartDecision {
    match state {
        ManualState::Active => ColdStartDecision::Include,
        ManualState::Retired => ColdStartDecision::Omit(OmitReason::ManuallyRetired),
    }
}

/// `OnFirstRelationshipMemory` mode evaluator. Reads ONLY the memory signal.
///
/// Include until the first relationship memory forms. A missing signal degrades
/// to Include (Manual-compatible) — without a producer, we cannot detect the
/// signal, so cold start stays active until the user manually disables it.
fn eval_on_first_memory(has_relationship_memory: Option<bool>) -> ColdStartDecision {
    match has_relationship_memory {
        None => ColdStartDecision::Include, // No producer → behave like Manual
        Some(true) => ColdStartDecision::Omit(OmitReason::Expired),
        Some(false) => ColdStartDecision::Include,
    }
}

/// `OnLeaveInitialState` mode evaluator. Reads ONLY the relationship-state signal.
///
/// Include while still in the initial state. A missing signal degrades to
/// Include (Manual-compatible) — without a producer, we cannot detect the signal.
fn eval_on_leave_initial(has_left_initial: Option<bool>) -> ColdStartDecision {
    match has_left_initial {
        None => ColdStartDecision::Include, // No producer → behave like Manual
        Some(true) => ColdStartDecision::Omit(OmitReason::Expired),
        Some(false) => ColdStartDecision::Include,
    }
}

/// Evaluate the three-state cold-start decision (DP4 corrected + DP5).
///
/// Mode dispatch — never a flat pile of `if`/conflicting bools and never a
/// layered override:
/// 1. top-level `enabled` gate -> `Omit(Disabled)` (no mode force-enables it);
/// 2. dispatch to **exactly one** lifecycle-mode evaluator by pairing the card's
///    selected [`ExpiryPolicy`] with the matching [`ColdStartRuntime`] variant;
///    a mismatch is `Unresolved(InvalidConfiguration)` (not a hot-switch);
/// 3. validate renderable content only when the mode chose to include
///    (`Include` with empty text -> `Omit(EmptyContent)`);
/// 4. return the three-state [`ColdStartDecision`].
///
/// Each mode evaluator consumes ONLY the facts its mode owns (see the
/// `eval_*` helpers); no shared trigger gate and no universal `AfterTurns`
/// fallback exist.
#[must_use]
pub fn evaluate_cold_start(cold: &ColdStart, runtime: &ColdStartRuntime) -> ColdStartDecision {
    // Step 1: top-level feature gate. Highest authority — Manual does not override
    // a disabled configuration.
    if !cold.enabled {
        return ColdStartDecision::Omit(OmitReason::Disabled);
    }

    // ⭐ debt-2 phase 1: a persisted retirement, honoured before the mode is even
    // looked at. It is a gate rather than a mode because the decision is already
    // made and stored: dispatching by policy here would recompute it from a turn
    // count the reader does not own, which is how a cold start that expired
    // before the last restart comes back on the next one. `Expired` is the
    // honest reason — the lifecycle ended — and it is a normal business omit, so
    // no diagnostic is raised.
    if matches!(runtime, ColdStartRuntime::Retired) {
        return ColdStartDecision::Omit(OmitReason::Expired);
    }

    // Step 2: dispatch to the single selected lifecycle mode. The card's
    // ExpiryPolicy selects the mode; the runtime must carry that same mode's
    // facts. `ExpiryPolicy` is defined in this crate, so the match is exhaustive;
    // the final arm rejects cross-mode runtime/policy pairs.
    let decision = match (&cold.expiry_policy, runtime) {
        (ExpiryPolicy::AfterTurns(n), ColdStartRuntime::AfterTurns(elapsed)) => {
            eval_after_turns(*n, *elapsed)
        }
        (ExpiryPolicy::Manual, ColdStartRuntime::Manual(state)) => eval_manual(*state),
        (
            ExpiryPolicy::OnFirstRelationshipMemory,
            ColdStartRuntime::OnFirstRelationshipMemory(mem),
        ) => eval_on_first_memory(*mem),
        (ExpiryPolicy::OnLeaveInitialState, ColdStartRuntime::OnLeaveInitialState(left)) => {
            eval_on_leave_initial(*left)
        }
        // Custom has no evaluator in B4 — surface it, never fake support.
        (ExpiryPolicy::Custom { .. }, ColdStartRuntime::Custom) => {
            ColdStartDecision::Unresolved(UnresolvedReason::UnsupportedPolicy)
        }
        // The runtime facts do not match the session's selected lifecycle mode.
        // This is an invalid configuration, not a supported mid-session switch.
        _ => ColdStartDecision::Unresolved(UnresolvedReason::InvalidConfiguration),
    };

    // Step 3: content validation, only when the mode chose to include. An empty
    // cold-start node must never enter the pipeline.
    match decision {
        ColdStartDecision::Include if render_cold_start_text(cold).is_empty() => {
            ColdStartDecision::Omit(OmitReason::EmptyContent)
        }
        other => other,
    }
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
/// - `character_state` stays `None` and `perception` stays `None`;
///   `character_memory_candidates` stays empty.
///
/// This is the **card-in** projection: it fills the long-term model. It is not
/// what a dialogue prompt should use — see [`project_character_state_only`].
#[must_use]
pub fn project_character_with_depth(
    card: &CharacterCard,
    runtime: &ColdStartRuntime,
    visibility_depth: u32,
) -> ProjectionOutput {
    project_character_full(card, runtime, Some(visibility_depth), None)
}

/// Project a [`CharacterCard`] for a **dialogue** prompt: the card is *not*
/// written into `character_core`.
///
/// # Why the card is withheld here
///
/// The card is the character's own long-term model, and a card sitting in the
/// base prompt is a card handed to the model on every single turn, whether or
/// not the character asked for it. That made the tool boundary cosmetic: the
/// model never needed `get_own_card`, because everything was already in front of
/// it. Withholding it here is what makes the tool mean something — the character
/// reads its own card when it asks.
///
/// Cold start is a separate slot with its own lifecycle and is unaffected: it is
/// the opening material, not the standing self-description.
///
/// The caller supplies the current [`CharacterState`], which has a real source
/// (the session kernel) and a real writer — exactly what the card does not have.
#[must_use]
pub fn project_character_state_only(
    card: &CharacterCard,
    runtime: &ColdStartRuntime,
    state: Option<&CharacterState>,
) -> ProjectionOutput {
    project_character_full(card, runtime, None, state)
}

fn project_character_full(
    card: &CharacterCard,
    runtime: &ColdStartRuntime,
    visibility_depth: Option<u32>,
    state: Option<&CharacterState>,
) -> ProjectionOutput {
    let character_core = visibility_depth.map(|depth| {
        Annotated::new(
            CharacterCoreMinimal {
                summary: core_summary(&card.core, depth),
            },
            Priority::HeadP2,
            Compressibility::Low,
        )
    });

    let mut diagnostics = Vec::new();
    let cold_start_projection = match &card.cold_start {
        Some(cold) => match evaluate_cold_start(cold, runtime) {
            ColdStartDecision::Include => {
                let text = render_cold_start_text(cold);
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
        // The state is annotated here, not by the caller: Priority /
        // Compressibility are the Composer's to resolve, and carrying them from
        // outside is exactly what `push_annotated` refuses to trust.
        character_state: state
            .map(|s| Annotated::new(s.clone(), Priority::HeadP2, Compressibility::Low)),
        perception: None,
        character_memory_candidates: Vec::new(),
        cold_start_projection,
        // ⭐ `None`, and deliberately: this projects a **card**, and a card
        // carries no reading of the world. The reading is a runtime fact stored
        // per (session, character) and set by whoever assembles the prompt — see
        // `role_world_inject`. Defaulting it to something derived from the card
        // would be the system inventing an opinion the character never formed.
        role_world: None,
    };

    ProjectionOutput { scope, diagnostics }
}

#[must_use]
pub fn project_character(card: &CharacterCard, runtime: &ColdStartRuntime) -> ProjectionOutput {
    project_character_with_depth(card, runtime, 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ids::CharacterId;

    // Short-form aliases keep assertions readable and within rustfmt's width rules.
    use ColdStartDecision::{Include, Omit, Unresolved};
    use ManualState::{Active, Retired};
    use OmitReason::{Disabled, EmptyContent, Expired, ManuallyRetired};
    use UnresolvedReason::{InvalidConfiguration, UnsupportedPolicy};

    fn core() -> CharacterCore {
        CharacterCore {
            name: "Aya".to_string(),
            species: "human".to_string(),
            core_identity: "A calm tea-house keeper.".to_string(),
            core_personality: vec!["warm".to_string(), "observant".to_string()],
            core_principles: vec!["never lies to a guest".to_string()],
            role_anchors: vec!["tea-house keeper".to_string()],
            long_term_goals: Vec::new(),
            gender: crate::character_card::Gender::Unspecified,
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
            long_term_goals: Vec::new(),
            gender: crate::character_card::Gender::Unspecified,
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

    fn after_turns(elapsed: u32) -> ColdStartRuntime {
        ColdStartRuntime::AfterTurns(elapsed)
    }

    fn manual(state: ManualState) -> ColdStartRuntime {
        ColdStartRuntime::Manual(state)
    }

    fn first_memory(has: Option<bool>) -> ColdStartRuntime {
        ColdStartRuntime::OnFirstRelationshipMemory(has)
    }

    fn left_initial(has: Option<bool>) -> ColdStartRuntime {
        ColdStartRuntime::OnLeaveInitialState(has)
    }

    #[test]
    fn core_summary_is_labelled_and_ordered() {
        let s = core_summary(&core(), 2);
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
        let s = core_summary(&core_minimal(), 0);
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
        assert_eq!(core_summary(&core(), 2), core_summary(&core(), 2));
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
        let got = evaluate_cold_start(&c, &after_turns(0));
        assert_eq!(got, Include);
    }

    #[test]
    fn disabled_is_omitted() {
        // The enabled flag is the top-level gate; no mode can force-enable it.
        let c = cold(false, ExpiryPolicy::AfterTurns(1));
        let got = evaluate_cold_start(&c, &after_turns(0));
        assert_eq!(got, Omit(Disabled));
    }

    // --- AfterTurns mode: turn-count only, independent of every other fact ---

    #[test]
    fn after_turns_one_boundary() {
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        assert_eq!(evaluate_cold_start(&c, &after_turns(0)), Include);
        assert_eq!(evaluate_cold_start(&c, &after_turns(1)), Omit(Expired));
    }

    #[test]
    fn after_turns_zero_is_immediately_expired() {
        // Addendum §8.4: AfterTurns(0) is valid and expired from the first call.
        let c = cold(true, ExpiryPolicy::AfterTurns(0));
        let got = evaluate_cold_start(&c, &after_turns(0));
        assert_eq!(got, Omit(Expired));
    }

    #[test]
    fn after_turns_three_includes_before_and_omits_at_n() {
        let c = cold(true, ExpiryPolicy::AfterTurns(3));
        assert_eq!(evaluate_cold_start(&c, &after_turns(0)), Include);
        assert_eq!(evaluate_cold_start(&c, &after_turns(1)), Include);
        assert_eq!(evaluate_cold_start(&c, &after_turns(2)), Include);
        assert_eq!(evaluate_cold_start(&c, &after_turns(3)), Omit(Expired));
    }

    #[test]
    fn after_turns_is_not_retired_by_cross_mode_facts() {
        // Relationship memory, recent context, and relationship stage are NOT
        // fields of the AfterTurns runtime variant, so they cannot be supplied and
        // cannot retire it early. At turns_elapsed = 2 (< 3) it stays Included —
        // exactly the fact the old shared trigger gate used to violate.
        let c = cold(true, ExpiryPolicy::AfterTurns(3));
        assert_eq!(evaluate_cold_start(&c, &after_turns(2)), Include);
    }

    // --- Manual mode: manual state only; nothing automatic retires it ---

    #[test]
    fn manual_active_includes() {
        let c = cold(true, ExpiryPolicy::Manual);
        assert_eq!(evaluate_cold_start(&c, &manual(Active)), Include);
    }

    #[test]
    fn manual_active_is_not_retired_by_cross_mode_facts() {
        // Turn count, relationship memory, recent context, and stage are NOT fields
        // of the Manual runtime variant. An active manual cold start therefore
        // cannot be auto-retired by any of them; only explicit Retired ends it.
        let c = cold(true, ExpiryPolicy::Manual);
        assert_eq!(evaluate_cold_start(&c, &manual(Active)), Include);
    }

    #[test]
    fn manual_retired_omits() {
        let c = cold(true, ExpiryPolicy::Manual);
        let got = evaluate_cold_start(&c, &manual(Retired));
        assert_eq!(got, Omit(ManuallyRetired));
    }

    #[test]
    fn disabled_cold_start_omitted_even_if_manual_active() {
        // Manual has the highest authority within lifecycle exit behavior, but it
        // does not override the top-level disabled configuration (§5).
        let c = cold(false, ExpiryPolicy::Manual);
        let got = evaluate_cold_start(&c, &manual(Active));
        assert_eq!(got, Omit(Disabled));
    }

    #[test]
    fn manual_active_with_empty_content_is_omitted() {
        let c = cold_empty(true, ExpiryPolicy::Manual);
        let got = evaluate_cold_start(&c, &manual(Active));
        assert_eq!(got, Omit(EmptyContent));
    }

    // --- OnFirstRelationshipMemory mode: memory signal only ---

    #[test]
    fn on_first_relationship_memory_isolated() {
        let c = cold(true, ExpiryPolicy::OnFirstRelationshipMemory);
        // No relationship memory yet -> include.
        let included = evaluate_cold_start(&c, &first_memory(Some(false)));
        assert_eq!(included, Include);
        // Relationship memory formed -> normal expiry.
        let expired = evaluate_cold_start(&c, &first_memory(Some(true)));
        assert_eq!(expired, Omit(Expired));
    }

    #[test]
    fn on_first_relationship_memory_producer_sets_formed() {
        use crate::session::binding::{CharacterBinding, ColdStartFacts};
        use crate::session::lifecycle::LifecycleMode;

        let mut binding = CharacterBinding::new(
            crate::session::CharacterId::new("char_00000001"),
            LifecycleMode::OnFirstRelationshipMemory,
            crate::session::position::CharacterPosition::new("realm", "zone", "scene"),
        );
        // Initially: no relationship memory formed.
        assert_eq!(
            binding.cold_start_facts(),
            ColdStartFacts::OnFirstRelationshipMemory { formed: false }
        );
        // Producer fires: set formed = true.
        binding.relationship_memory_formed = Some(true);
        assert_eq!(
            binding.cold_start_facts(),
            ColdStartFacts::OnFirstRelationshipMemory { formed: true }
        );
    }

    // --- OnLeaveInitialState mode: relationship-state signal only ---

    #[test]
    fn on_leave_initial_state_isolated() {
        let c = cold(true, ExpiryPolicy::OnLeaveInitialState);
        // Still initial -> include.
        let included = evaluate_cold_start(&c, &left_initial(Some(false)));
        assert_eq!(included, Include);
        // Left the initial state -> normal expiry.
        let expired = evaluate_cold_start(&c, &left_initial(Some(true)));
        assert_eq!(expired, Omit(Expired));
        // Required signal unavailable -> degrade to Include (Manual-compatible).
        let missing = evaluate_cold_start(&c, &left_initial(None));
        assert_eq!(missing, Include);
    }

    // --- Custom mode: unsupported in B4 ---

    #[test]
    fn custom_policy_is_unresolved() {
        let c = cold(
            true,
            ExpiryPolicy::Custom {
                kind: "after_scene".to_string(),
                params: None,
            },
        );
        let got = evaluate_cold_start(&c, &ColdStartRuntime::Custom);
        assert_eq!(got, Unresolved(UnsupportedPolicy));
    }

    // --- Invalid combinations / no hot-switch ---

    #[test]
    fn mode_mismatch_is_unresolved_invalid_configuration() {
        // The old model let `AfterTurns(n) + ManualOverride::Active` force an
        // include (a cross-mode hot-switch). That state is no longer supported:
        // an AfterTurns card paired with a Manual runtime is an invalid config.
        let c = cold(true, ExpiryPolicy::AfterTurns(1));
        let got = evaluate_cold_start(&c, &manual(Active));
        assert_eq!(got, Unresolved(InvalidConfiguration));
    }

    #[test]
    fn non_after_turns_mode_has_no_hidden_after_turns_fallback() {
        // A selected Manual mode is never terminated by a turn count: there is no
        // turn field to supply and no fallback path. Active stays Included.
        let c = cold(true, ExpiryPolicy::Manual);
        assert_eq!(evaluate_cold_start(&c, &manual(Active)), Include);
    }

    #[test]
    fn empty_content_is_omitted() {
        let c = cold_empty(true, ExpiryPolicy::AfterTurns(5));
        let got = evaluate_cold_start(&c, &after_turns(0));
        assert_eq!(got, Omit(EmptyContent));
    }

    fn card(cold_start: Option<ColdStart>) -> CharacterCard {
        CharacterCard {
            schema_version: "v0".to_string(),
            character_id: CharacterId::new("char_0000010D"),
            core: core(),
            cold_start,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        }
    }

    /// The card-in projection always fills `character_core`; the state-only
    /// projection never does. Reads through one helper so a test asserting on
    /// the card says so once instead of unwrapping at every site.
    fn core_of(out: &ProjectionOutput) -> &Annotated<CharacterCoreMinimal> {
        out.scope
            .character_core
            .as_ref()
            .expect("card-in projection fills character_core")
    }

    #[test]
    fn project_includes_cold_start_when_active() {
        let c = card(Some(cold(true, ExpiryPolicy::AfterTurns(5))));
        let out = project_character(&c, &after_turns(0));
        assert!(out.diagnostics.is_empty());
        assert_eq!(out.scope.character_id.as_str(), "char_0000010D");
        assert_eq!(out.scope.name, "Aya");
        let core_node = core_of(&out);
        assert_eq!(core_node.priority, Priority::HeadP2);
        assert_eq!(core_node.compressibility, Compressibility::Low);
        assert_eq!(core_node.node.summary, core_summary(&core(), 2));
        let projected = out.scope.cold_start_projection;
        let cs = projected.expect("cold start included");
        assert_eq!(cs.source, crate::scope::ColdStartSource::CharacterCard);
        let expected = "You are a returning regular.\nA rainy evening.".to_string();
        assert_eq!(
            cs.materials,
            vec![crate::scope::ColdStartMaterial::Text(expected)]
        );
    }

    /// The sharpest boundary in this slice: a dialogue prompt carries the
    /// current state, never the long-term model.
    #[test]
    fn state_only_projection_withholds_the_card_and_carries_the_state() {
        let c = card(Some(cold(true, ExpiryPolicy::AfterTurns(5))));
        let state = crate::scope::CharacterState::new(
            crate::session::position::HealthStatus::Injured,
            Some(crate::session::position::CharacterPosition::new(
                "r", "z", "s",
            )),
        );
        let out = project_character_state_only(&c, &after_turns(0), Some(&state));
        assert!(
            out.scope.character_core.is_none(),
            "the card must not be in a dialogue prompt"
        );
        let carried = out
            .scope
            .character_state
            .as_ref()
            .expect("state is projected");
        assert_eq!(carried.node, state);
        assert_eq!(carried.priority, Priority::HeadP2);
        assert_eq!(carried.compressibility, Compressibility::Low);
        // Cold start is opening material, not the standing self-description:
        // it keeps its own slot and its own lifecycle.
        assert!(out.scope.cold_start_projection.is_some());
    }

    /// No state supplied means no state node — never a zeroed-out state invented
    /// so the region would have something in it.
    #[test]
    fn state_only_projection_without_a_state_has_no_state_node() {
        let c = card(None);
        let out = project_character_state_only(&c, &after_turns(0), None);
        assert!(out.scope.character_core.is_none());
        assert!(out.scope.character_state.is_none());
    }

    /// A state change is not a card change. Projecting a state must not alter
    /// what the card says, in this render or in the next one.
    #[test]
    fn a_state_never_writes_back_into_the_card() {
        let c = card(Some(cold(true, ExpiryPolicy::AfterTurns(5))));
        let before = core_summary(&c.core, 2);
        let injured = crate::scope::CharacterState::new(
            crate::session::position::HealthStatus::Unconscious,
            None,
        );
        let _ = project_character_state_only(&c, &after_turns(0), Some(&injured));
        assert_eq!(core_summary(&c.core, 2), before);
        // And the card-in projection is byte-identical to what it always was.
        let after = project_character(&c, &after_turns(0));
        assert_eq!(core_of(&after).node.summary, before);
    }

    #[test]
    fn project_omits_cold_start_without_diagnostic() {
        // OnLeaveInitialState, initial state left -> normal Omit, no diagnostic.
        let c = card(Some(cold(true, ExpiryPolicy::OnLeaveInitialState)));
        let out = project_character(&c, &left_initial(Some(true)));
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
        let out = project_character(&c, &ColdStartRuntime::Custom);
        assert!(out.scope.cold_start_projection.is_none());
        // Rest of the scope still projected.
        assert_eq!(core_of(&out).node.summary, core_summary(&core(), 2));
        assert_eq!(out.diagnostics.len(), 1);
        let d = &out.diagnostics[0];
        assert_eq!(d.subject, DiagnosticSubject::ColdStart);
        assert_eq!(d.reason, UnsupportedPolicy);
        assert!(!d.message.is_empty());
    }

    #[test]
    fn project_card_without_cold_start_section() {
        let out = project_character(&card(None), &after_turns(0));
        assert!(out.scope.cold_start_projection.is_none());
        assert!(out.diagnostics.is_empty());
    }

    // ---------------------------------------------------------------------------
    // \u2b50 debt-2 phase 1 \u2014 the persisted lifecycle, not a recomputed one
    // ---------------------------------------------------------------------------

    #[test]
    fn a_persisted_retirement_omits_without_touching_the_threshold() {
        // The whole point. `AfterTurns(10)` with a count of 1 would include cold
        // start if the reader recomputed the decision from the count \u2014 which is
        // what a reader does after a restart, when the mode is read from the card
        // and the count from the store. The stored retirement wins, and the
        // mismatch between the two is exactly the case worth pinning.
        let c = cold(true, ExpiryPolicy::AfterTurns(10));
        assert_eq!(
            evaluate_cold_start(&c, &ColdStartRuntime::Retired),
            Omit(Expired),
            "a stored retirement is the decision; nothing is recomputed from it"
        );
        assert_eq!(
            evaluate_cold_start(&c, &after_turns(1)),
            Include,
            "and the pre-retirement behaviour is untouched, so this test is \
             about the retirement and not about the threshold having moved"
        );
    }

    #[test]
    fn a_persisted_retirement_honours_every_policy() {
        // It is a gate, not a sixth mode: whatever the card selected, a retired
        // lifecycle is retired. A `Manual` card in particular must not be able to
        // re-arm itself from its own policy after a restart.
        for policy in [
            ExpiryPolicy::AfterTurns(3),
            ExpiryPolicy::Manual,
            ExpiryPolicy::OnFirstRelationshipMemory,
            ExpiryPolicy::OnLeaveInitialState,
            ExpiryPolicy::Custom {
                kind: "story".to_string(),
                params: None,
            },
        ] {
            assert_eq!(
                evaluate_cold_start(&cold(true, policy.clone()), &ColdStartRuntime::Retired),
                Omit(Expired),
                "{policy:?} must not be able to re-arm a retired cold start"
            );
        }
    }

    #[test]
    fn a_persisted_retirement_is_a_normal_omit_and_raises_no_diagnostic() {
        // A retirement is the system working as designed, not a configuration
        // problem. Surfacing it as `Unresolved` would make a healthy session
        // look broken to whoever reads the diagnostics.
        let c = cold(true, ExpiryPolicy::AfterTurns(2));
        let out = project_character(&card(Some(c.clone())), &ColdStartRuntime::Retired);
        assert!(out.scope.cold_start_projection.is_none());
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    }

    #[test]
    fn a_disabled_card_still_answers_disabled_rather_than_expired() {
        // The retirement gate sits *below* the feature gate, so a card that was
        // never enabled keeps saying so. Reporting the wrong reason would make an
        // authoring mistake look like a lifecycle event.
        assert_eq!(
            evaluate_cold_start(
                &cold(false, ExpiryPolicy::AfterTurns(3)),
                &ColdStartRuntime::Retired
            ),
            Omit(Disabled)
        );
    }
}
