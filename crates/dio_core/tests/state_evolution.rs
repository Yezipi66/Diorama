//! The three evolvable interior fields are state, not a copy of the card.
//!
//! # The bug this file exists for
//!
//! Phase 2 made the divergence counter ask "has this character moved away from
//! what its card authored?", and to have two sides to compare it built the
//! state's half of the comparison by *copying the card's values in, every
//! round*. A copy compared against its own source is identical by construction,
//! so those counters could not move: the honest all-zero streaks a live session
//! produced were not a stable character, they were an arithmetic identity.
//!
//! # What is fixed, and what the design now is
//!
//! Projection happens **once, at bind time**, and only as a baseline. After
//! that the state carries its own value, and the two things that can move it
//! are the character's own Chat LLM (`set_own_*`) and a card change, which
//! clears the divergence counter of the field it moved rather than copying a
//! new card value in — the state is the character's own account, not a
//! projection of whatever the card says now.
//!
//! `name`, `species`, `core_identity` and `role_anchors` are still read from
//! the card on every projection, and that is not the same mistake: no mechanism
//! can write them, so there is no second value for the card to disagree with.
//! Their counters read zero because the character genuinely has not moved, not
//! because the comparison cannot be false.

use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::scope::{CharacterState, EvolvedField};
use dio_core::session::position::CharacterPosition;
use dio_core::session::{CharacterId, LifecycleMode, SequentialIds, SessionKernel};

const PAINTER: &str = "char_00000101";

fn cid() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn pos() -> CharacterPosition {
    CharacterPosition::new("长安", "酒馆", "大厅")
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: cid(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string(), "克制".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

/// A bound kernel with the bind-time baseline already written, which is the
/// state every real session reaches before anything else happens.
fn bound() -> SessionKernel {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s1", &mut ids);
    k.bind_character(cid(), LifecycleMode::Manual, pos())
        .unwrap();
    k.initialize_evolved(&cid(), &card()).unwrap();
    k
}

#[test]
fn the_bind_time_baseline_is_the_cards_own_values() {
    let k = bound();
    let state = k.character_state(&cid()).unwrap();
    assert_eq!(state.personality, vec!["寡言", "克制"]);
    assert_eq!(state.principles, vec!["不欠人情"]);
    assert_eq!(state.long_term_goals, vec!["把画完成"]);
}

#[test]
fn a_second_projection_does_not_drag_an_evolved_value_back_to_the_card() {
    // The character moved. Reading the state — however many times, and through
    // whichever read path the round uses — must report what it now holds, not
    // what the card still says.
    let mut k = bound();
    k.set_evolved(&cid(), EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();

    for _ in 0..3 {
        let state = k.character_state(&cid()).unwrap();
        assert_eq!(
            state.personality,
            vec!["健谈"],
            "the state must report the character's own value"
        );
    }

    // And through the card-aware read path, which is what the divergence check
    // uses. The card is unchanged and says something else; the state's own
    // value is what is compared.
    let state = k.character_state_with_identity(&cid(), &card()).unwrap();
    assert_eq!(
        state.personality,
        vec!["健谈"],
        "a card-aware read must not overwrite the evolved field"
    );
    assert_eq!(
        state.core_identity.as_deref(),
        Some("沉默的画师"),
        "the card-only fields are still read from the card"
    );
}

#[test]
fn the_baseline_is_written_once_and_a_second_call_leaves_an_evolved_value_alone() {
    // Re-seeding is a bind-time convenience, not a repair. If a session
    // restarted the bind path after the character had already moved, silently
    // restoring the card's values would zero a divergence streak for a reason
    // that has nothing to do with the character.
    let mut k = bound();
    k.set_evolved(
        &cid(),
        EvolvedField::LongTermGoals,
        vec!["离开长安".to_string()],
    )
    .unwrap();
    assert!(!k.initialize_evolved(&cid(), &card()).unwrap());
    assert_eq!(
        k.character_state(&cid()).unwrap().long_term_goals,
        vec!["离开长安"]
    );
}

#[test]
fn every_evolved_field_has_its_own_writer_and_its_own_card_path() {
    // The roster is a roster, not a convention — but "len == 3" was checking
    // a number, not the property. A field added to the roster passes it whether
    // or not anything can write it, which is the bug this guard exists for.
    //
    // So the guard is: every roster field writes and reads back on its own,
    // through the same `apply` / `value_in_state` pair the runtime uses. A
    // field with no storage behind it fails here rather than at the first
    // comparison, and it fails whichever number the roster happens to be.
    for field in EvolvedField::ROSTER {
        let mut state = CharacterState::default();
        field.apply(&mut state, vec!["written-alone".to_string()]);
        assert_eq!(
            field.value_in_state(&state),
            ["written-alone".to_string()],
            "{} has no storage of its own: writing it left {} untouched",
            field.as_key(),
            field.card_path()
        );
        assert_eq!(
            EvolvedField::from_card_path(field.card_path()),
            Some(field),
            "{} must round-trip through its card path",
            field.as_key()
        );
    }
}

#[test]
fn a_field_is_only_writable_under_its_own_name() {
    let mut state = CharacterState::default();
    EvolvedField::Principles.apply(&mut state, vec!["先问再说".to_string()]);
    assert_eq!(state.principles, vec!["先问再说"]);
    assert!(
        state.personality.is_empty(),
        "writing one field must not touch another"
    );
    assert!(state.long_term_goals.is_empty());
}
