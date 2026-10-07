//! One exit for writing a card, and every exit re-bases the state.
//!
//! # The failure this file exists to prevent
//!
//! A card revision says "this character now believes X". The state's copy of
//! that field, and the divergence counter that was counting how long the
//! character had disagreed with the *old* baseline, both still say otherwise.
//! Left alone, the very event that resolves a divergence is the one that would
//! make the counter keep counting: the State LLM agrees with the character, the
//! card moves to meet it, and the streak runs on regardless.
//!
//! # Why one function and not three
//!
//! `apply_evaluation`, `apply_manual_edit` and `rollback` are three ways to write
//! a card, and each of them was a place where the re-base could be forgotten. A
//! fourth entry point — restoring a snapshot, say — would be a fourth chance, and
//! nobody re-reads the three old ones when adding it. So the re-base is not
//! attached to any of them: [`card_apply::commit_card_change`] is the only place
//! it happens, and each caller hands it the version-producing step.
//!
//! The tests below check all three entries, not just the two that are obvious,
//! because the third is the one nobody thinks about.

use std::path::Path;

use dio_app::card_apply;
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::divergence::{DivergenceConfig, DivergenceCounter};
use dio_core::scope::EvolvedField;
use dio_core::session::{CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn session() -> SessionId {
    SessionId::new("s1")
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
        },
        cold_start: None,
        // ⭐ A model may only write a field the card itself declares mutable.
        // Without this the State LLM's claim is refused by the chain for a
        // reason that has nothing to do with the re-base under test, and the
        // test would pass for the wrong one.
        adaptive_interface: dio_core::character_card::AdaptiveInterface {
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            ..Default::default()
        },
        extensions: Default::default(),
    }
}

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

/// Give the character a stored interior equal to the card's — the bind-time
/// baseline — so a change to it later is observable.
fn baseline(repo: &SqliteCharacterMemoryRepository, character: &CharacterId) {
    // ⭐ A card write needs a chain to revise: "restore an earlier version" and
    // "edit the current one" are both operations on a head, and a character with
    // no versions has none.
    card_apply::seed_baseline(repo, character, &card(), 1_000).unwrap();
    repo.save_evolved_interior(
        &session(),
        character,
        &dio_core::session::EvolvedInterior {
            personality: card().core.core_personality.clone(),
            principles: card().core.core_principles.clone(),
            long_term_goals: card().core.long_term_goals.clone(),
            role_anchors: card().core.role_anchors.clone(),
        },
    )
    .unwrap();
}

/// A counter with a running streak on every observed field, as a character that
/// had been drifting for many rounds would have.
fn drifting() -> DivergenceCounter {
    let mut counter = DivergenceCounter::new(DivergenceConfig::new(50).unwrap());
    for field in [
        EvolvedField::Personality,
        EvolvedField::Principles,
        EvolvedField::LongTermGoals,
    ] {
        for _ in 0..10 {
            counter.observe(&painter(), field.as_key(), true);
        }
    }
    counter
}

// ---------------------------------------------------------------------------
// The single exit itself
// ---------------------------------------------------------------------------

/// ⭐ Editing a field by hand moves the state's copy of that field to the new
/// card value, and zeroes that field's streak.
///
/// Both halves, in one test, because they are one decision: a new card value is
/// a new baseline, and the state and the counter both have to agree that the
/// disagreements measured against the old one are over.
#[test]
fn a_manual_edit_rebases_the_state_and_clears_that_field_only() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let counter = drifting();
    counter.persist(&repo, &session()).unwrap();

    card_apply::commit_card_change(&repo, &session(), &painter(), || {
        Ok((
            (),
            card_apply::apply_manual_edit(
                &repo,
                &painter(),
                "core.core_personality",
                "健谈",
                2_000,
            )?
            .revision,
        ))
    })
    .unwrap();

    let interior = repo
        .load_evolved_interior(&session(), &painter())
        .unwrap()
        .unwrap();
    assert_eq!(
        interior.personality,
        vec!["健谈"],
        "the state must hold the field's new card value"
    );
    assert_eq!(
        interior.principles,
        vec!["不欠人情"],
        "an untouched field keeps its own value"
    );

    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        after.get(&painter(), EvolvedField::Personality.as_key()),
        0,
        "the edited field's streak starts again from the new baseline"
    );
    assert_eq!(
        after.get(&painter(), EvolvedField::Principles.as_key()),
        10,
        "a field nobody edited keeps counting"
    );
}

/// A card-only field has no state copy to re-base, but it still has a streak,
/// and the streak was measured against a baseline that no longer exists. So the
/// clear is keyed on the **card field that changed**, not on "is there a state
/// field for this" — otherwise a hand edit to an identity field would leave a
/// counter running against a value nothing will ever produce again.
#[test]
fn an_edit_to_a_field_with_no_state_copy_still_clears_its_streak() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let mut counter = DivergenceCounter::new(DivergenceConfig::new(50).unwrap());
    for _ in 0..7 {
        counter.observe(&painter(), "core_identity", true);
    }
    counter.persist(&repo, &session()).unwrap();

    card_apply::commit_card_change(&repo, &session(), &painter(), || {
        Ok((
            (),
            card_apply::apply_manual_edit(
                &repo,
                &painter(),
                "core.core_identity",
                "不再沉默的画师",
                2_000,
            )?
            .revision,
        ))
    })
    .unwrap();

    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        after.get(&painter(), "core_identity"),
        0,
        "a new baseline ends the disagreement it measured"
    );
}

// ---------------------------------------------------------------------------
// Every entry goes through it
// ---------------------------------------------------------------------------

/// ⭐ The State LLM's long-term evaluation is the second entry, and the one the
/// divergence mechanism was built to feed. When it decides the card is out of
/// date, the counter that asked the question must stop counting — otherwise the
/// trigger re-fires on every subsequent round for a field that has just been
/// agreed with.
#[test]
fn a_long_term_evaluation_rebases_and_clears_through_the_same_exit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let counter = drifting();
    counter.persist(&repo, &session()).unwrap();

    // A chain with a baseline to revise, and an evaluation that revises the
    // character's personality.
    let head = card();
    card_apply::seed_baseline(&repo, &painter(), &head, 1_000).unwrap();
    let evaluation = dio_app::long_term::LongTermEvaluation {
        session: session(),
        character: painter(),
        divergent_field: "core_personality".to_string(),
        observations: 10,
        threshold: 50,
        summary: "他确实变健谈了".to_string(),
        accepted: vec![dio_app::long_term::AcceptedCandidate {
            candidate: dio_app::long_term::CardChangeCandidate {
                character: PAINTER.to_string(),
                field: "core.core_personality".to_string(),
                before: "寡言".to_string(),
                after: "健谈".to_string(),
                reason: "他这一路话越来越多".to_string(),
                source_turn_ids: vec!["turn-1".to_string()],
            },
            base_card_version: String::new(),
        }],
        rejected: Vec::new(),
    };

    card_apply::commit_card_change(&repo, &session(), &painter(), || {
        Ok((
            (),
            card_apply::apply_evaluation(&repo, &evaluation, 2_000)?
                .revision
                .expect("the claim is accepted"),
        ))
    })
    .unwrap();

    let interior = repo
        .load_evolved_interior(&session(), &painter())
        .unwrap()
        .unwrap();
    assert_eq!(interior.personality, vec!["健谈"]);
    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(after.get(&painter(), EvolvedField::Personality.as_key()), 0);
}

/// ⭐ Rollback is the third entry, and the one this file exists for. A rollback
/// is a card write like any other — it changes what the character believes, and
/// the state has to follow it or the character is left holding a personality the
/// card no longer declares. Its streak has to be cleared for the same reason.
///
/// This is asserted separately because a rollback reaching the re-base is not
/// obvious from reading `rollback`: the version is produced inside the store's
/// own transaction, so it is not obvious there is anywhere to hang the re-base.
#[test]
fn a_rollback_rebases_and_clears_through_the_same_exit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let counter = drifting();
    counter.persist(&repo, &session()).unwrap();

    card_apply::seed_baseline(&repo, &painter(), &card(), 1_000).unwrap();
    // v1 changes the personality, so there is something to roll back to.
    card_apply::apply_manual_edit(&repo, &painter(), "core.core_personality", "健谈", 2_000)
        .unwrap();
    let counter = drifting();
    counter.persist(&repo, &session()).unwrap();

    card_apply::commit_card_change(&repo, &session(), &painter(), || {
        Ok((
            (),
            card_apply::rollback(&repo, &painter(), 0, "改得太快", 3_000)?,
        ))
    })
    .unwrap();

    let interior = repo
        .load_evolved_interior(&session(), &painter())
        .unwrap()
        .unwrap();
    assert_eq!(
        interior.personality,
        vec!["寡言"],
        "a rollback re-bases exactly as an edit does"
    );
    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(after.get(&painter(), EvolvedField::Personality.as_key()), 0);
}

// ---------------------------------------------------------------------------
// A refusal changes nothing
// ---------------------------------------------------------------------------

/// A refused claim produces no version, so it re-bases nothing. Syncing on the
/// *attempt* rather than on the *result* would let a rejected edit reset a live
/// streak, which is precisely the "silently zeroed for no reason" failure the
/// counter's whole design is against.
#[test]
fn a_refused_claim_rebases_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let counter = drifting();
    counter.persist(&repo, &session()).unwrap();

    card_apply::seed_baseline(&repo, &painter(), &card(), 1_000).unwrap();
    // ⭐ A hand edit to a field the card does not declare mutable is refused,
    // which is the ordinary way a write fails to become a version. (A model
    // claim with a stale `before` is refused by the chain itself, and reaches
    // the same branch through `apply_evaluation`.)
    let err = card_apply::commit_card_change(&repo, &session(), &painter(), || {
        Ok((
            (),
            card_apply::apply_manual_edit(
                &repo,
                &painter(),
                "adaptive.default_relationship_state",
                "与所有人称兄道弟",
                2_000,
            )?
            .revision,
        ))
    });
    assert!(err.is_err(), "an undeclared field must be refused");
    assert_eq!(
        DivergenceCounter::restore(&repo, &session(), Default::default())
            .get(&painter(), EvolvedField::Personality.as_key()),
        10,
        "a refused claim must not zero a live streak"
    );
}
