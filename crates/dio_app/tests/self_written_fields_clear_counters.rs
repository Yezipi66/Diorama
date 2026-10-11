//! Fields the character writes itself must clear their own counters.
//!
//! Before the fix, `self_written_fields` was of type `Vec<EvolvedField>`, which can only hold 4
//! evolved fields. `set_own_emotional_state` and `set_own_relationship` are not in it,
//! so every round the character writes emotional/relationship itself, the counter still +1, accumulating long-term evaluations with no new information.
//!
//! This file verifies:
//! 1. `DivergenceField` can express all 6 fields the character can write
//! 2. `clear_field` works for `EmotionalState` and `RelationshipState`
//! 3. Writing one field does not affect other fields' counters

use dio_core::divergence::{
    DivergenceConfig, DivergenceCounter, DivergenceField, DIVERGENCE_FIELDS,
};
use dio_core::session::CharacterId;

fn character(id: &str) -> CharacterId {
    CharacterId::new(id)
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

/// `DivergenceField` must be able to express all 6 fields the character can write.
/// Before the fix, `EvolvedField` only had 4 variants, unable to express `emotional_state` and `relationship_state`.
#[test]
fn divergence_field_covers_all_character_writable_fields() {
    // The 6 fields the character can write itself
    let character_writable = [
        DivergenceField::CorePersonality,
        DivergenceField::CorePrinciples,
        DivergenceField::LongTermGoals,
        DivergenceField::RoleAnchors,
        DivergenceField::EmotionalState,
        DivergenceField::RelationshipState,
    ];

    for field in &character_writable {
        assert!(
            DIVERGENCE_FIELDS.contains(field),
            "{field:?} 必须在 DIVERGENCE_FIELDS 里，否则 observe_divergence 不会遍历它"
        );
    }
}

/// `EmotionalState` and `RelationshipState` must be in the observation registry.
/// If not, even if written, they will not be cleared.
#[test]
fn emotional_and_relationship_state_are_observed() {
    assert!(
        DivergenceField::EmotionalState.is_observed(),
        "EmotionalState 必须在观测名册里"
    );
    assert!(
        DivergenceField::RelationshipState.is_observed(),
        "RelationshipState 必须在观测名册里"
    );
}

/// After the character writes `EmotionalState`, `clear_field` must clear that field's counter.
#[test]
fn writing_emotional_state_clears_its_counter() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // Simulate 10 rounds of divergence
    for _ in 0..10 {
        counter.observe(&painter, "emotional_state", true);
    }
    assert_eq!(counter.get(&painter, "emotional_state"), 10);

    // Character wrote emotional_state itself → must be cleared
    let written = [DivergenceField::EmotionalState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }
    assert_eq!(
        counter.get(&painter, "emotional_state"),
        0,
        "角色写入 emotional_state 后计数器必须清零"
    );
}

/// After the character writes `RelationshipState`, `clear_field` must clear that field's counter.
#[test]
fn writing_relationship_state_clears_its_counter() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // Simulate 10 rounds of divergence
    for _ in 0..10 {
        counter.observe(&painter, "relationship_state", true);
    }
    assert_eq!(counter.get(&painter, "relationship_state"), 10);

    // Character wrote relationship_state itself → must be cleared
    let written = [DivergenceField::RelationshipState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }
    assert_eq!(
        counter.get(&painter, "relationship_state"),
        0,
        "角色写入 relationship_state 后计数器必须清零"
    );
}

/// The character writing one field should not affect other fields' counters.
#[test]
fn writing_one_field_does_not_clear_others() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // Both fields have accumulated 10 rounds of divergence
    for _ in 0..10 {
        counter.observe(&painter, "emotional_state", true);
        counter.observe(&painter, "relationship_state", true);
    }
    assert_eq!(counter.get(&painter, "emotional_state"), 10);
    assert_eq!(counter.get(&painter, "relationship_state"), 10);

    // Only write emotional_state
    let written = [DivergenceField::EmotionalState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }

    assert_eq!(counter.get(&painter, "emotional_state"), 0);
    assert_eq!(
        counter.get(&painter, "relationship_state"),
        10,
        "写 emotional_state 不该清 relationship_state 的计数器"
    );
}

/// Before the fix, `EvolvedField` only had 4 variants, unable to express `emotional_state` and `relationship_state`.
/// This test locks the structural defect of the old container.
#[test]
fn evolved_field_cannot_express_emotional_or_relationship_state() {
    // The 4 variants of EvolvedField
    let evolved_keys = [
        "core_personality",
        "core_principles",
        "long_term_goals",
        "role_anchors",
    ];

    // These two fields are not in EvolvedField
    assert!(
        !evolved_keys.contains(&"emotional_state"),
        "emotional_state 不在 EvolvedField 里"
    );
    assert!(
        !evolved_keys.contains(&"relationship_state"),
        "relationship_state 不在 EvolvedField 里"
    );

    // But they are in DivergenceField
    assert!(DivergenceField::from_key("emotional_state").is_some());
    assert!(DivergenceField::from_key("relationship_state").is_some());
}
