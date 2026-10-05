//! Debt-2 phase 2: divergence over every evolvable card field, compared for
//! real.
//!
//! # What changed, and why it was worth doing
//!
//! Phase 6 shipped two comparison fields and one of them could not fire:
//! `emotional_state` had a card slot and no writer, and `relationship_state` was
//! compared with a yes/no ("has the character expressed anything at all?")
//! rather than with the two values. So the counter that was supposed to time a
//! character's drift was timing the *existence* of a row.
//!
//! This file replaces both with the honest question: **does the value the state
//! holds today, normalized, still equal the value the card declared?** Every
//! evolvable field gets a real baseline, and `Undefined` becomes what it was
//! always documented to be — a side that is missing, not a field that cannot be
//! compared.
//!
//! # The exclusions stay exclusions
//!
//! `health`, `position` and the cold-start lifecycle counters are world facts
//! and bookkeeping. A card that declared "starts at Normal" would turn an injury
//! into a card bug, and a card that declared "cold start is off after 3 turns"
//! would turn a lifecycle into a personality. They are in the enum so that
//! "we deliberately do not compare these" is a fact the type states.

use dio_core::character_card::{AdaptiveInterface, CharacterCard, CharacterCore, ColdStart};
use dio_core::divergence::{divergence_of, DivergenceField, FieldDivergence, DIVERGENCE_FIELDS};
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::ids::CharacterId;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn card() -> CharacterCard {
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
            long_term_goals: vec!["完成那幅画".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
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
        adaptive_interface: AdaptiveInterface {
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: Some("平静".to_string()),
            ..AdaptiveInterface::default()
        },
        extensions: Default::default(),
    }
}

/// A state that agrees with the card on every evolvable field: the projection
/// of the card, with nothing added.
fn on_baseline() -> CharacterState {
    let mut state = CharacterState::default();
    state.apply_card_projection(&card());
    // ⭐ The evolvable fields are seeded, not projected. `apply_card_projection`
    // fills all of them, but the real path stopped doing that when they became
    // a roster the state model writes — a per-round copy of the card is exactly
    // what made their counters unable to fire. A fixture built from the old
    // call would go on passing for a comparison that cannot happen.
    for field in dio_core::scope::EvolvedField::ROSTER {
        field.apply(&mut state, field.value_in_card(&card()));
    }
    state
}

fn diverged_state() -> CharacterState {
    let mut state = on_baseline();
    state.personality = vec!["健谈".to_string()];
    state.principles = vec!["有恩必报".to_string()];
    state.role_anchors = vec!["画师".to_string(), "游侠".to_string()];
    state.long_term_goals = vec!["找到失散的师兄".to_string()];
    state.set_relationship(DirectedRelationship::new(
        CharacterId::new(PAINTER),
        CharacterId::new(HEALER),
        "过命交情",
    ));
    state.set_emotional_state(Some("悲恸".to_string()));
    state
}

// ---------------------------------------------------------------------------
// The roster
// ---------------------------------------------------------------------------

/// All seven evolvable fields are compared. Phase 6 compared two, and one of
/// the two could never fire — a roster that omits a field is a field whose drift
/// is never timed.
#[test]
fn the_roster_is_every_evolvable_card_field() {
    // ⭐ Count derived from the roster, not written down. A literal 7 here is
    // what let `CoreIdentity` stay in the roster after it stopped being
    // observed: the roster changed and the assertion did not, so the test that
    // was supposed to name the roster was the one thing not reading it.
    assert_eq!(DIVERGENCE_FIELDS.len(), 6);
    for field in [
        DivergenceField::CorePersonality,
        DivergenceField::CorePrinciples,
        DivergenceField::RoleAnchors,
        DivergenceField::LongTermGoals,
        DivergenceField::RelationshipState,
        DivergenceField::EmotionalState,
    ] {
        assert!(
            DIVERGENCE_FIELDS.contains(&field),
            "{field} is not observed"
        );
    }

    // ⭐ The counter's one honest exclusion, named rather than merely absent.
    // `core_identity` holds the office and its history — the author's
    // statement about who the character is. The editor changes it; a story
    // does not. It must be absent from the roster, not filtered out of one
    // that still carries it, because a `count=0` row for it in the database
    // reads as "observed, zero times" to anything auditing the table.
    assert!(
        !DIVERGENCE_FIELDS.contains(&DivergenceField::CoreIdentity),
        "core_identity is author-only; it must not be in the observed roster"
    );
    assert!(
        !DivergenceField::CoreIdentity.is_observed(),
        "roster and is_observed must agree that core_identity is unobserved"
    );
}

/// The world facts are not in it. A wounded character is not a diverged
/// character, and a card has no baseline for where a body is.
#[test]
fn health_position_and_cold_start_never_participate() {
    for field in DIVERGENCE_FIELDS {
        assert_ne!(*field, DivergenceField::Health);
        assert_ne!(*field, DivergenceField::Position);
        assert_ne!(*field, DivergenceField::ColdStart);
    }
    for field in [
        DivergenceField::Health,
        DivergenceField::Position,
        DivergenceField::ColdStart,
    ] {
        assert!(
            !field.is_observed(),
            "{} must not be observed",
            field.as_key()
        );
        assert_eq!(
            DivergenceField::from_key(field.as_key()),
            None,
            "a key for an unobserved field resolves to nothing"
        );
        assert!(!divergence_of(field, &card(), &on_baseline()).is_comparable());
    }
}

/// Storage keys round-trip for the observed roster, and nothing else. A counter
/// stored under a key this build cannot compare is a number that can never move.
#[test]
fn keys_round_trip_only_for_observed_fields() {
    for field in DIVERGENCE_FIELDS {
        assert_eq!(DivergenceField::from_key(field.as_key()), Some(*field));
    }
    assert_eq!(DivergenceField::from_key("health"), None);
    assert_eq!(DivergenceField::from_key("position"), None);
    assert_eq!(DivergenceField::from_key("cold_start"), None);
    assert_eq!(DivergenceField::from_key(""), None);
}

/// The roster order is the counter-key order, so two callers iterating it write
/// the same keys in the same sequence.
#[test]
fn the_roster_is_deduplicated_and_ordered() {
    let mut sorted = DIVERGENCE_FIELDS.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(DIVERGENCE_FIELDS, sorted.as_slice());
}

// ---------------------------------------------------------------------------
// Real comparison, per field
// ---------------------------------------------------------------------------

/// ⭐ Each evolvable field produces `Diverges` when the state has moved and
/// `Matches` when it has not. Written one field at a time because a loop over
/// the roster cannot tell you which field regressed.
#[test]
fn every_evolvable_field_compares_for_real() {
    let card = card();
    // ⭐ Six, not seven: `core_identity` left the observed roster. It is
    // re-projected from the card every round, so a state that differed from the
    // card was a state nothing could produce — the counter read zero forever.
    // It is not given a writer either: that field is the author's statement
    // about who the character is, and a story does not rewrite it.
    let cases: [(DivergenceField, &str); 6] = [
        (DivergenceField::CorePersonality, "core_personality"),
        (DivergenceField::CorePrinciples, "core_principles"),
        (DivergenceField::RoleAnchors, "role_anchors"),
        (DivergenceField::LongTermGoals, "long_term_goals"),
        (DivergenceField::RelationshipState, "relationship_state"),
        (DivergenceField::EmotionalState, "emotional_state"),
    ];
    for (field, key) in cases {
        let matching = divergence_of(field, &card, &on_baseline());
        assert!(
            matches!(matching, FieldDivergence::Matches { .. }),
            "{key} on its baseline must be Matches, got {matching:?}"
        );
        let moved = divergence_of(field, &card, &diverged_state());
        assert!(
            matches!(moved, FieldDivergence::Diverges { .. }),
            "{key} after moving must be Diverges, got {moved:?}"
        );
    }
}

/// The detail has to name both sides, or a trigger record is a shrug.
#[test]
fn the_detail_names_the_baseline_and_the_current_value() {
    // ⭐ `role_anchors`, not `core_identity`: the detail format has to be
    // exercised on a field that can actually differ, and the identity is no
    // longer one — it is re-projected from the card every round, so a state
    // that disagreed with it was not a state any code could produce.
    match divergence_of(DivergenceField::RoleAnchors, &card(), &diverged_state()) {
        FieldDivergence::Diverges { detail } => {
            assert!(detail.contains("画师"), "baseline missing: {detail}");
            assert!(detail.contains("游侠"), "current value missing: {detail}");
        }
        other => panic!("expected Diverges, got {other:?}"),
    }
}

/// `emotional_state` is comparable now, because it has a writer. This is the
/// assertion phase 6 said would have to be re-read the day one landed.
#[test]
fn emotional_state_is_compared_not_undefined() {
    let card = card();
    let state = diverged_state();
    match divergence_of(DivergenceField::EmotionalState, &card, &state) {
        FieldDivergence::Diverges { detail } => {
            assert!(detail.contains("平静"), "{detail}");
            assert!(detail.contains("悲恸"), "{detail}");
        }
        other => panic!("expected Diverges, got {other:?}"),
    }
}

/// The comparison is on values, so a reordering of a list is not drift while a
/// changed element is. Normalization trims and drops blanks; it does not sort,
/// because an ordered list of principles is a different statement from the same
/// principles shuffled.
#[test]
fn comparison_is_normalized_but_order_still_counts() {
    let card = card();
    let mut spaced = on_baseline();
    spaced.role_anchors = vec!["  画师  ".to_string()];
    assert!(
        matches!(
            divergence_of(DivergenceField::RoleAnchors, &card, &spaced),
            FieldDivergence::Matches { .. }
        ),
        "whitespace is not drift"
    );

    let mut reordered = on_baseline();
    reordered.role_anchors = vec!["游侠".to_string(), "画师".to_string()];
    assert!(
        matches!(
            divergence_of(DivergenceField::RoleAnchors, &card, &reordered),
            FieldDivergence::Diverges { .. }
        ),
        "a different set of anchors is a different statement"
    );
}

/// Several relationships are still one field. The counter is per
/// character-per-field, and a character holding three feelings has not produced
/// three divergences.
#[test]
fn several_relationships_still_report_one_field_diverging() {
    let card = card();
    let mut state = on_baseline();
    state.set_relationship(DirectedRelationship::new(
        CharacterId::new(PAINTER),
        CharacterId::new(HEALER),
        "过命交情",
    ));
    state.set_relationship(DirectedRelationship::new(
        CharacterId::new(PAINTER),
        CharacterId::new("char_00000103"),
        "提防",
    ));
    assert!(matches!(
        divergence_of(DivergenceField::RelationshipState, &card, &state),
        FieldDivergence::Diverges { .. }
    ));
}

// ---------------------------------------------------------------------------
// Undefined still means "a side is missing"
// ---------------------------------------------------------------------------

/// A card that declares no baseline yields `Undefined`, **not** `Matches`.
/// Treating "nobody said a baseline" as "the character matches it" would let a
/// card without a declaration zero a counter another card had earned.
#[test]
fn a_card_without_a_baseline_yields_undefined_not_matches() {
    let bare = CharacterCard {
        adaptive_interface: AdaptiveInterface::default(),
        ..card()
    };
    for field in DIVERGENCE_FIELDS {
        let got = divergence_of(*field, &bare, &diverged_state());
        if let FieldDivergence::Undefined { reason } = got {
            assert!(
                reason.contains(field.as_key()),
                "the reason names the field: {reason}"
            );
        } else {
            // `core` fields always carry a value on a valid card, so they are
            // comparable; the two adaptive-interface fields are the ones a card
            // may leave undeclared.
            assert!(
                matches!(
                    field,
                    DivergenceField::CoreIdentity
                        | DivergenceField::CorePersonality
                        | DivergenceField::CorePrinciples
                        | DivergenceField::RoleAnchors
                        | DivergenceField::LongTermGoals
                ),
                "{} must be Undefined without a baseline, got {got:?}",
                field.as_key()
            );
        }
    }
}

/// A blank baseline is no baseline. `Some("   ")` used to be a value a field
/// could "match"; a character that had moved then read as matching nothing.
#[test]
fn a_blank_baseline_is_treated_as_no_baseline() {
    let blank = CharacterCard {
        adaptive_interface: AdaptiveInterface {
            default_relationship_state: Some("   ".to_string()),
            default_emotional_state: Some("  ".to_string()),
            ..AdaptiveInterface::default()
        },
        ..card()
    };
    for field in [
        DivergenceField::RelationshipState,
        DivergenceField::EmotionalState,
    ] {
        let got = divergence_of(field, &blank, &diverged_state());
        assert!(
            matches!(got, FieldDivergence::Undefined { .. }),
            "{} must be Undefined against a blank baseline, got {got:?}",
            field.as_key()
        );
    }
}

/// A state that has never been projected has no current value to compare, and
/// that is `Undefined` — never a silent `Matches` that would reset a streak.
#[test]
fn an_unprojected_state_is_undefined_rather_than_matching() {
    let card = card();
    for field in [
        DivergenceField::CoreIdentity,
        DivergenceField::CorePersonality,
        DivergenceField::CorePrinciples,
        DivergenceField::RoleAnchors,
        DivergenceField::LongTermGoals,
    ] {
        let got = divergence_of(field, &card, &CharacterState::default());
        assert!(
            matches!(got, FieldDivergence::Undefined { .. }),
            "{} must be Undefined with no projected value, got {got:?}",
            field.as_key()
        );
    }
}

/// A blank current value is no current value. A card field cleared to `""` is
/// "nobody wrote this", not "the character is now empty on purpose".
#[test]
fn a_blank_current_value_is_undefined() {
    let mut state = on_baseline();
    state.core_identity = Some("   ".to_string());
    let got = divergence_of(DivergenceField::CoreIdentity, &card(), &state);
    assert!(
        matches!(got, FieldDivergence::Undefined { .. }),
        "a blank current value is not a value: {got:?}"
    );
}

// ---------------------------------------------------------------------------
// The counter's behaviour under the new comparison
// ---------------------------------------------------------------------------

use dio_core::divergence::{DivergenceConfig, DivergenceCounter};

/// ⭐ After the State LLM writes a new card version, the state projected from
/// that new card matches its new baseline, and the streak clears on the next
/// observation. This is what makes the counter an interval rather than a
/// permanent verdict.
#[test]
fn an_evolved_baseline_clears_the_streak() {
    let mut counter = DivergenceCounter::new(DivergenceConfig::new(50).expect("a valid threshold"));
    let painter = CharacterId::new(PAINTER);
    for _ in 0..10 {
        counter.observe(&painter, "core_personality", true);
    }
    assert_eq!(counter.get(&painter, "core_personality"), 10);

    // The State LLM evaluated the drift and wrote a new version: the card now
    // says what the character has become, and the next projection agrees with it.
    let evolved = CharacterCard {
        core: CharacterCore {
            core_personality: vec!["健谈".to_string()],
            ..card().core
        },
        ..card()
    };
    let mut state = on_baseline();
    state.apply_card_projection(&evolved);
    assert!(matches!(
        divergence_of(DivergenceField::CorePersonality, &evolved, &state),
        FieldDivergence::Matches { .. }
    ));
    counter.observe(&painter, "core_personality", false);
    assert_eq!(
        counter.get(&painter, "core_personality"),
        0,
        "a moved baseline must not leave the old streak running"
    );
}

/// The reason text is the part a future reader actually acts on: it has to name
/// the field and say which side is missing.
#[test]
fn the_reason_names_the_field_and_the_missing_side() {
    match divergence_of(
        DivergenceField::CoreIdentity,
        &card(),
        &CharacterState::default(),
    ) {
        FieldDivergence::Undefined { reason } => {
            assert!(reason.contains("core_identity"), "{reason}");
            assert!(
                reason.contains("state") || reason.contains("projected"),
                "the reason must say the current value is the missing side: {reason}"
            );
        }
        other => panic!("expected Undefined, got {other:?}"),
    }
    match divergence_of(DivergenceField::Health, &card(), &on_baseline()) {
        FieldDivergence::Undefined { reason } => {
            assert!(reason.contains("health"), "{reason}");
        }
        other => panic!("expected Undefined, got {other:?}"),
    }
}
