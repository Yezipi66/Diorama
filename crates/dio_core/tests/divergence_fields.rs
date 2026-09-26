//! Debt-2 phase 6: which state fields can diverge from a card baseline.
//!
//! # Why this file exists
//!
//! The long-term-evaluation trigger counts how long a character's *state* has
//! sat away from what its *card* says. That only means something for a field
//! where both sides exist:
//!
//! - the card declares a baseline (a value the character is authored to start
//!   from), **and**
//! - the runtime state has a real writer behind a real current value.
//!
//! A field missing either side is [`FieldDivergence::Undefined`], and an
//! undefined field is *never counted and never reset*. That rule is the whole
//! point of this file: a counter with no baseline on one side is a counter
//! standing in for something nobody wrote, which is the debt-2 phase 5 mistake
//! in a new costume.
//!
//! # The load-bearing exclusions
//!
//! - `health` and `position` are **not** divergence fields. They are objective
//!   world facts, and the card deliberately never carries them (a card that
//!   declared "starts at Normal" would make an injury look like a card bug).
//!   Nothing in the card schema can supply their baseline, so nothing compares
//!   them.
//! - `emotional_state` is declared by the card schema
//!   (`AdaptiveInterface::default_emotional_state`) but has **no runtime
//!   writer**: `CharacterState` carries no emotional field. So it is undefined
//!   even when the card does declare a baseline. This is asserted rather than
//!   assumed, because the day somebody adds the writer, this test is the one
//!   that has to be re-read.

use dio_core::character_card::{AdaptiveInterface, CharacterCard, CharacterCore, ColdStart};
use dio_core::divergence::{divergence_of, DivergenceField, FieldDivergence, DIVERGENCE_FIELDS};
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::ids::CharacterId;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn card_with(adaptive: AdaptiveInterface) -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: CharacterId::new(PAINTER),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
        },
        cold_start: Some(ColdStart {
            enabled: false,
            relationship_premise: None,
            first_meeting_context: None,
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: dio_core::character_card::ExpiryPolicy::Manual,
        }),
        adaptive_interface: adaptive,
        extensions: Default::default(),
    }
}

fn relationship_baseline(value: &str) -> CharacterCard {
    card_with(AdaptiveInterface {
        default_relationship_state: Some(value.to_string()),
        ..AdaptiveInterface::default()
    })
}

fn state_with_relationships(n: usize) -> CharacterState {
    let mut state = CharacterState::default();
    for i in 0..n {
        state.set_relationship(DirectedRelationship::new(
            CharacterId::new(PAINTER),
            CharacterId::new(if i == 0 { HEALER } else { "char_00000103" }),
            format!("第 {i} 段关系"),
        ));
    }
    state
}

// ---------------------------------------------------------------------------
// A field with no baseline is undefined, not "matching"
// ---------------------------------------------------------------------------

/// The sharpest rule in the file: a card that declares no relationship
/// baseline yields `Undefined`, **not** `Matches`. Treating "nobody said a
/// baseline" as "the character matches it" would zero a counter that a
/// different card had legitimately accumulated, and would let a card without a
/// baseline quietly reset a divergent character back to zero.
#[test]
fn a_card_without_a_relationship_baseline_yields_undefined_not_matches() {
    let card = card_with(AdaptiveInterface::default());
    assert!(card.adaptive_interface.default_relationship_state.is_none());
    let got = divergence_of(
        DivergenceField::RelationshipState,
        &card,
        &state_with_relationships(1),
    );
    assert!(
        matches!(got, FieldDivergence::Undefined { .. }),
        "no baseline must be Undefined, got {got:?}"
    );
}

/// A blank baseline is no baseline. `Some("")` used to be a value the field
/// could "match"; a character with an expressed relationship then read as
/// *matching the blank*, which is a match against nothing.
#[test]
fn a_blank_baseline_is_treated_as_no_baseline() {
    let card = relationship_baseline("   ");
    let got = divergence_of(
        DivergenceField::RelationshipState,
        &card,
        &state_with_relationships(1),
    );
    assert!(
        matches!(got, FieldDivergence::Undefined { .. }),
        "a blank baseline must not be a value to match, got {got:?}"
    );
}

// ---------------------------------------------------------------------------
// Divergence and match, for the one field that has both sides
// ---------------------------------------------------------------------------

/// The card declares where the character starts; a character that has not
/// expressed anything is still sitting on that baseline.
#[test]
fn a_character_that_expressed_nothing_is_still_on_its_baseline() {
    let card = relationship_baseline("与所有人保持距离");
    let state = state_with_relationships(0);
    match divergence_of(DivergenceField::RelationshipState, &card, &state) {
        FieldDivergence::Matches { .. } => {}
        other => panic!("expected Matches, got {other:?}"),
    }
}

/// Expressing an opinion of its own is the divergence. The baseline is what
/// the character was *authored* to feel; an expressed relationship is what it
/// now feels, and the two are no longer the same statement.
#[test]
fn an_expressed_relationship_diverges_from_the_authored_baseline() {
    let card = relationship_baseline("与所有人保持距离");
    match divergence_of(
        DivergenceField::RelationshipState,
        &card,
        &state_with_relationships(1),
    ) {
        FieldDivergence::Diverges { detail } => {
            assert!(
                detail.contains("与所有人保持距离"),
                "the detail must name the baseline the character left: {detail}"
            );
        }
        other => panic!("expected Diverges, got {other:?}"),
    }
}

/// More than one target is still one field. The counter is per
/// character-per-**field**, not per relationship, so a character holding three
/// feelings has not produced three divergences.
#[test]
fn several_relationships_still_report_one_field_diverging() {
    let card = relationship_baseline("与所有人保持距离");
    let one = divergence_of(
        DivergenceField::RelationshipState,
        &card,
        &state_with_relationships(1),
    );
    let three = divergence_of(
        DivergenceField::RelationshipState,
        &card,
        &state_with_relationships(3),
    );
    match (one, three) {
        (FieldDivergence::Diverges { .. }, FieldDivergence::Diverges { .. }) => {}
        (a, b) => panic!("both must diverge; got {a:?} and {b:?}"),
    }
}

// ---------------------------------------------------------------------------
// Fields that must never be counted
// ---------------------------------------------------------------------------

/// `emotional_state` has a card baseline slot and **no runtime writer**. It is
/// undefined either way, so a character is never told to be evaluated over an
/// emotion nothing in this system can record.
#[test]
fn emotional_state_is_undefined_even_when_the_card_declares_a_baseline() {
    let card = card_with(AdaptiveInterface {
        default_emotional_state: Some("平静".to_string()),
        ..AdaptiveInterface::default()
    });
    let got = divergence_of(
        DivergenceField::EmotionalState,
        &card,
        &state_with_relationships(2),
    );
    match got {
        FieldDivergence::Undefined { reason } => {
            assert!(
                reason.contains("emotional_state"),
                "the reason must name the field, so the next reader knows which writer is missing: {reason}"
            );
        }
        other => panic!("expected Undefined, got {other:?}"),
    }
}

/// A wounded character is not a diverged character. `CharacterState::health`
/// changing must never be reachable from the divergence path, because the card
/// holds no health baseline to diverge *from*.
#[test]
fn health_and_position_never_participate_in_divergence() {
    let card = relationship_baseline("与所有人保持距离");
    let mut state = state_with_relationships(1);
    state.health = dio_core::session::position::HealthStatus::Unconscious;
    state.position = Some(dio_core::session::position::CharacterPosition::new(
        "r", "z", "s",
    ));

    // The roster of comparable fields contains neither, so there is no call
    // site that could compare them even by accident.
    for field in DIVERGENCE_FIELDS {
        assert_ne!(
            *field,
            DivergenceField::Health,
            "health must not be a divergence field"
        );
        assert_ne!(
            *field,
            DivergenceField::Position,
            "position must not be a divergence field"
        );
    }
    // And the one real field is unaffected by the injury: an unconscious
    // character that expressed a relationship still diverges on the
    // relationship field, for the relationship reason.
    assert!(matches!(
        divergence_of(DivergenceField::RelationshipState, &card, &state),
        FieldDivergence::Diverges { .. }
    ));
}

// ---------------------------------------------------------------------------
// The field roster itself
// ---------------------------------------------------------------------------

/// The roster is exactly the adaptive-interface fields the card schema
/// declares. Adding a health or position field here would be the scope creep
/// this phase is not allowed to do, and this test is where it would be caught.
#[test]
fn the_field_roster_is_the_adaptive_interface_and_nothing_else() {
    assert_eq!(DIVERGENCE_FIELDS.len(), 2);
    assert!(DIVERGENCE_FIELDS.contains(&DivergenceField::RelationshipState));
    assert!(DIVERGENCE_FIELDS.contains(&DivergenceField::EmotionalState));
}

/// A field's key is what the counter row is keyed by, so it must be a stable
/// string and must round-trip — a key that renames silently orphans every
/// counter already accumulated under the old name.
#[test]
fn field_keys_are_stable_and_round_trip() {
    for field in DIVERGENCE_FIELDS {
        let key = field.as_key();
        assert!(!key.is_empty());
        assert_eq!(DivergenceField::from_key(key), Some(*field));
    }
    assert_eq!(DivergenceField::from_key("health"), None);
    assert_eq!(DivergenceField::from_key(""), None);
}

/// The roster is deduplicated and ordered, so two callers iterating it produce
/// the same sequence of counter keys in the same order.
#[test]
fn the_roster_is_deduplicated_and_ordered() {
    let mut sorted = DIVERGENCE_FIELDS.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(DIVERGENCE_FIELDS, sorted.as_slice());
}
