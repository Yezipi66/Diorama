//! B5b integration tests: the stateless, read-only `(Session, Character)` ->
//! `RenderedInput` glue (`render_binding`).
//!
//! Covered: Active-phase precondition (Prewarm rejection, no mutation), unbound
//! and card-identity preconditions, cold-start Include / normal Omit / soft
//! `Unresolved` (honest-unknown + policy drift), per-character isolation and
//! diagnostic attribution, determinism, and read-only behaviour toward B5a.
//!
//! NO Provider / record storage / Memory / Relationship / Custom evaluation and
//! NO B5a state mutation are exercised here (all out of B5b scope).

use dio_core::character_card::{CharacterCard, ExpiryPolicy};
use dio_core::projection::{DiagnosticSubject, UnresolvedReason};
use dio_core::turn_render::{render_binding, B5bError, TurnInputs, TurnRender};
use dio_core::{
    CharacterId, LifecycleMode, RuntimeInput, SequentialIds, SessionKernel, SessionPhase,
};

const CARD_ENABLED: &str = include_str!("fixtures/character_card_cold_start_enabled.json");
const CARD_DISABLED: &str = include_str!("fixtures/character_card_cold_start_disabled.json");
const RUNTIME_INPUT: &str = include_str!("fixtures/minimal_runtime_input.json");

const COLD_START: &str = "character.cold_start";
const CORE: &str = "character.character_core";
const STATE: &str = "character.character_state";

/// The two regions the Composer keeps apart: the character's long-term model
/// and its current state. Debt-2 phase 4 made the first one *absent* from a
/// dialogue prompt and the second one real, so the four tests below assert the
/// state region where they used to assert the core.
fn segment<'a>(render: &'a TurnRender, label: &str) -> Option<&'a str> {
    render
        .rendered
        .segments
        .iter()
        .find(|s| s.label == label)
        .map(|s| s.text.as_str())
}

fn parse_card(src: &str) -> CharacterCard {
    serde_json::from_str(src).expect("card fixture must parse")
}

fn cid(raw: &str) -> CharacterId {
    CharacterId::new(raw)
}

/// The caller-supplied surrounding scopes (system/user/... — never the character
/// slot), taken from the shared runtime-input fixture.
fn inputs() -> TurnInputs {
    let ri: RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("runtime input must parse");
    TurnInputs::from_runtime_input(ri)
}

/// Short-receiver wrapper so call sites stay a stable single-line chain.
fn prep(
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
) -> Result<TurnRender, B5bError> {
    render_binding(kernel, character, card, inputs())
}

fn bind(kernel: &mut SessionKernel, character: &CharacterId, mode: LifecycleMode) {
    let pos = dio_core::session::position::CharacterPosition::new("realm", "zone", "scene");
    let res = kernel.bind_character(character.clone(), mode, pos);
    res.expect("bind");
}

/// A started (`Active`) kernel with `character` bound under `mode`. Returns the
/// id source so a test may advance turns with it.
fn new_active(character: &CharacterId, mode: LifecycleMode) -> (SessionKernel, SequentialIds) {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    bind(&mut kernel, character, mode);
    kernel.start().expect("start");
    (kernel, ids)
}

fn advance_one_turn(kernel: &mut SessionKernel, character: &CharacterId, ids: &mut SequentialIds) {
    let id = kernel.begin_output(character.clone(), ids).expect("begin");
    kernel.complete_output(&id).expect("complete");
}

fn has_segment(render: &TurnRender, label: &str) -> bool {
    render.rendered.segments.iter().any(|s| s.label == label)
}

// ---------------------------------------------------------------------------
// Include / Omit / Unresolved
// ---------------------------------------------------------------------------

#[test]
fn active_include_places_the_cold_start_segment() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);

    let out = prep(&kernel, &ch, &card).expect("render ok");

    assert_eq!(out.character, ch);
    assert!(out.diagnostics.is_empty());
    assert!(has_segment(&out, COLD_START));
    // The card is not in the prompt; the current state is.
    assert!(
        !has_segment(&out, CORE),
        "the card must not auto-enter dialogue"
    );
    assert!(has_segment(&out, STATE));
}

#[test]
fn omit_expired_drops_cold_start_without_diagnostics() {
    let ch = cid("char_00000001");
    let (mut kernel, mut ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    for _ in 0..5 {
        advance_one_turn(&mut kernel, &ch, &mut ids);
    }
    let card = parse_card(CARD_ENABLED);

    let out = prep(&kernel, &ch, &card).expect("render ok");

    // Normal business omission: no cold-start node, no diagnostics, state stays.
    assert!(out.diagnostics.is_empty());
    assert!(!has_segment(&out, COLD_START));
    assert!(has_segment(&out, STATE));
}

#[test]
fn unresolved_missing_runtime_fact_degrades_softly() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::OnFirstRelationshipMemory);
    // The card selects the same honest-unknown mode; B5a has no memory producer.
    // Without a producer, we cannot detect the signal, so B4 returns Include
    // (Manual-compatible) instead of Unresolved.
    let mut card = parse_card(CARD_ENABLED);
    let cs = card.cold_start.as_mut().unwrap();
    cs.expiry_policy = ExpiryPolicy::OnFirstRelationshipMemory;

    let out = prep(&kernel, &ch, &card).expect("render ok");

    assert_eq!(out.diagnostics.len(), 0);
    // Include: cold start is present (Manual-compatible behavior).
    assert!(has_segment(&out, COLD_START));
    assert!(has_segment(&out, STATE));
}

#[test]
fn frozen_mode_versus_drifted_card_is_soft_invalid_configuration() {
    // §17: the binding is frozen to one lifecycle mode while the current card has
    // drifted to another ExpiryPolicy. This is NOT a hard precondition error and
    // must NOT mutate the frozen binding — it degrades softly.
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let mut card = parse_card(CARD_ENABLED);
    let cs = card.cold_start.as_mut().unwrap();
    cs.expiry_policy = ExpiryPolicy::Manual;

    let out = prep(&kernel, &ch, &card).expect("render ok");

    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    assert_eq!(d.subject, DiagnosticSubject::ColdStart);
    assert_eq!(d.reason, UnresolvedReason::InvalidConfiguration);
    assert!(!has_segment(&out, COLD_START));
    assert!(has_segment(&out, STATE));

    // The frozen binding is untouched.
    assert_eq!(kernel.completed_turns(&ch).unwrap(), 0);
    assert_eq!(kernel.phase(), SessionPhase::Active);
}

// ---------------------------------------------------------------------------
// Debt-2 phase 4: the card and the state are two regions, and only one of
// them is in the prompt.
// ---------------------------------------------------------------------------

/// The core regression of this slice: a character's long-term model is not
/// handed to the model on every turn. It is the character's to read, and it
/// reads it through `get_own_card` — a tool that is meaningless if the answer
/// was already in the prompt.
#[test]
fn the_character_card_never_auto_enters_the_dialogue_prompt() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);

    let out = prep(&kernel, &ch, &card).expect("render ok");

    assert!(
        !has_segment(&out, CORE),
        "the card must reach the model only through get_own_card"
    );
    for segment in &out.rendered.segments {
        assert!(
            !segment.text.contains("Marlowe"),
            "card text leaked into segment `{}`: {}",
            segment.label,
            segment.text
        );
    }
}

/// The state is the real projection, read from the kernel — so a health change
/// shows up in the next prompt without the card changing at all.
#[test]
fn the_rendered_state_follows_the_kernel() {
    let ch = cid("char_00000001");
    let (mut kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);

    let before = segment(&prep(&kernel, &ch, &card).expect("render"), STATE)
        .expect("state region")
        .to_owned();
    assert!(before.contains("正常"), "{before}");

    kernel
        .set_health(&ch, dio_core::session::position::HealthStatus::Injured)
        .expect("settle");
    let after = segment(&prep(&kernel, &ch, &card).expect("render"), STATE)
        .expect("state region")
        .to_owned();
    assert!(after.contains("受伤"), "{after}");
    assert_ne!(
        before, after,
        "a state change must be visible in the next prompt"
    );
    // The state region owns the health line. The card region does not exist
    // here at all, and `core_summary` — the only thing that would put health in
    // the card — no longer takes a health argument to splice in.
    assert!(after.contains("Health: 受伤"), "{after}");
    assert!(
        !after.contains("Identity:"),
        "the state region must not restate the long-term model: {after}"
    );
}

/// The card is unchanged by any of it: the state region and the card are
/// composed side by side, and neither is derived from the other.
#[test]
fn rendering_the_state_does_not_alter_the_card() {
    let ch = cid("char_00000001");
    let (mut kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);
    let core_before = dio_core::projection::core_summary(&card.core, 2);

    kernel
        .set_health(&ch, dio_core::session::position::HealthStatus::Unconscious)
        .expect("settle");
    let _ = prep(&kernel, &ch, &card).expect("render");

    assert_eq!(
        dio_core::projection::core_summary(&card.core, 2),
        core_before
    );
}

// ---------------------------------------------------------------------------
// Preconditions (checked before projection/render; never mutate the kernel)
// ---------------------------------------------------------------------------

#[test]
fn prewarm_is_rejected_without_projection_or_mutation() {
    let ch = cid("char_00000001");
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    bind(&mut kernel, &ch, LifecycleMode::AfterTurns(5));
    // Deliberately NOT started: still user-editable Prewarm.
    let card = parse_card(CARD_ENABLED);

    let err = prep(&kernel, &ch, &card).expect_err("must reject");

    match err {
        B5bError::InvalidSessionPhase { expected, actual } => {
            assert_eq!(expected, SessionPhase::Active);
            assert_eq!(actual, SessionPhase::Prewarm);
        }
        other => panic!("expected InvalidSessionPhase, got {other:?}"),
    }
    // Read-only: no phase flip, no turn advance.
    assert_eq!(kernel.phase(), SessionPhase::Prewarm);
    assert_eq!(kernel.completed_turns(&ch).unwrap(), 0);
}

#[test]
fn unbound_character_is_rejected() {
    let ch = cid("char_00000001");
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("start");
    let card = parse_card(CARD_ENABLED);

    let err = prep(&kernel, &ch, &card).expect_err("must reject");

    match err {
        B5bError::CharacterNotBound { character } => assert_eq!(character, ch),
        other => panic!("expected CharacterNotBound, got {other:?}"),
    }
}

#[test]
fn card_identity_mismatch_is_rejected() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    // Correct target, but a card for a different character.
    let card = parse_card(CARD_DISABLED);

    let err = prep(&kernel, &ch, &card).expect_err("must reject");

    match err {
        B5bError::CardBindingMismatch {
            target,
            card_character_id,
        } => {
            assert_eq!(target, ch);
            assert_eq!(card_character_id.as_str(), "char_00000006");
        }
        other => panic!("expected CardBindingMismatch, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Isolation, attribution, determinism, read-only
// ---------------------------------------------------------------------------

#[test]
fn per_character_isolation_and_diagnostic_attribution() {
    let a = cid("char_00000001");
    let b = cid("char_00000006");
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    bind(&mut kernel, &a, LifecycleMode::AfterTurns(5));
    bind(&mut kernel, &b, LifecycleMode::OnFirstRelationshipMemory);
    kernel.start().expect("start");

    let card_a = parse_card(CARD_ENABLED);
    let mut card_b = parse_card(CARD_DISABLED);
    {
        let cs = card_b.cold_start.as_mut().unwrap();
        cs.enabled = true;
        cs.expiry_policy = ExpiryPolicy::OnFirstRelationshipMemory;
    }

    let out_a = prep(&kernel, &a, &card_a).expect("render a");
    let out_b = prep(&kernel, &b, &card_b).expect("render b");

    // Attribution: each result names its own target.
    assert_eq!(out_a.character, a);
    assert_eq!(out_b.character, b);
    // Independent verdicts; b's missing signal degrades to Include.
    // But card_b's cold_start content is empty (from CARD_DISABLED), so it's
    // omitted due to EmptyContent after the Include decision.
    assert!(out_a.diagnostics.is_empty());
    assert!(has_segment(&out_a, COLD_START));
    assert!(out_b.diagnostics.is_empty());
    assert!(!has_segment(&out_b, COLD_START));

    // Re-rendering a after b is still clean (no cross-call state).
    let again = prep(&kernel, &a, &card_a).expect("render a again");
    assert!(again.diagnostics.is_empty());
}

#[test]
fn identical_inputs_render_identically() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);

    let first = prep(&kernel, &ch, &card).expect("first");
    let second = prep(&kernel, &ch, &card).expect("second");

    assert_eq!(first.rendered, second.rendered);
    assert_eq!(first.diagnostics, second.diagnostics);
}

#[test]
fn successful_render_advances_no_turn() {
    let ch = cid("char_00000001");
    let (kernel, _ids) = new_active(&ch, LifecycleMode::AfterTurns(5));
    let card = parse_card(CARD_ENABLED);

    assert_eq!(kernel.completed_turns(&ch).unwrap(), 0);
    let _ = prep(&kernel, &ch, &card).expect("render ok");
    assert_eq!(kernel.completed_turns(&ch).unwrap(), 0);
}
