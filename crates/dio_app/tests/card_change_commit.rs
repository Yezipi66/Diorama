//! The global chain and the session's runtime are separate writes.
//!
//! # The invariant this file pins
//!
//! A card revision on the global chain says "this character now believes X".
//! The session's state — its interior copy of the field, and the divergence
//! streak counting how long the character had disagreed with the baseline — is
//! **not** rebased by that write. A global edit is an author's act on the
//! character's shared history; whether any given session adopts it, and whether
//! its counters are re-based, is that session's own decision.
//!
//! The three entries that do move a session's card portion — a rebase, a hand
//! edit and the State LLM's evaluation — clear the counters of the fields they
//! changed. A global write is none of the three, so it clears nothing. The
//! failure this file exists to prevent is the old auto-rebase: a manual edit
//! anywhere silently zeroing a live streak in every session, which would let an
//! operator's edit to one conversation's character re-arm every other
//! conversation's evaluator.

use std::path::Path;

use dio_app::card_apply;
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::divergence::{DivergenceConfig, DivergenceCounter, DivergenceStore};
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
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        // A model may only write a field the card itself declares mutable.
        // Without this the State LLM's claim is refused by the chain for a
        // reason that has nothing to do with the invariant under test.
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
/// baseline — so a later change to it is observable.
fn baseline(repo: &SqliteCharacterMemoryRepository, character: &CharacterId) {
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
// A global manual edit
// ---------------------------------------------------------------------------

/// A hand edit on the global chain moves the chain and nothing else. The
/// session's interior keeps its own value, and the streak that was counting a
/// disagreement against the old baseline keeps counting — the global edit is
/// not this session's baseline change, and treating it as one would zero a
/// live streak for a change this conversation never adopted.
#[test]
fn a_global_manual_edit_leaves_the_interior_and_counters_alone() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    drifting().persist(&repo, &session()).unwrap();

    card_apply::apply_manual_edit(&repo, &painter(), "core.core_personality", "健谈", 2_000)
        .unwrap();

    let interior = repo
        .load_evolved_interior(&session(), &painter())
        .unwrap()
        .unwrap();
    assert_eq!(
        interior.personality,
        vec!["寡言"],
        "the global chain must not reach into the session's state"
    );
    assert_eq!(
        interior.principles,
        vec!["不欠人情"],
        "an untouched field keeps its own value"
    );

    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        after.get(&painter(), EvolvedField::Personality.as_key()),
        10,
        "a streak measured against the old baseline is not ended by a global write"
    );
    assert_eq!(
        after.get(&painter(), EvolvedField::Principles.as_key()),
        10,
        "a field nobody edited keeps counting"
    );
    assert_eq!(
        card_apply::head_revision(&repo, &painter())
            .unwrap()
            .version,
        1,
        "the chain itself did move"
    );
}

/// A card-only field has no state copy, and a global edit to it still leaves
/// its stored streak running. The clear that ends a streak belongs to the
/// session entries, keyed on the fields *they* changed.
///
/// `core.core_identity` is no longer an observed field, so the watcher drops
/// its row on restore; the row is still the thing a session entry's clear would
/// delete, and that is what this pins — a global write is not the thing that
/// deletes it.
#[test]
fn a_global_edit_to_a_field_with_no_state_copy_leaves_its_streak_running() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    let mut counter = DivergenceCounter::new(DivergenceConfig::new(50).unwrap());
    for _ in 0..7 {
        counter.observe(&painter(), "core_identity", true);
    }
    counter.persist(&repo, &session()).unwrap();

    card_apply::apply_manual_edit(
        &repo,
        &painter(),
        "core.core_identity",
        "不再沉默的画师",
        2_000,
    )
    .unwrap();

    let rows = repo.load_divergence_counts(&session()).unwrap();
    let count = rows
        .iter()
        .find(|(id, field, _)| id == &painter() && field == "core_identity")
        .map(|(_, _, count)| *count)
        .expect("the row is kept");
    assert_eq!(
        count, 7,
        "a global write is not a session's baseline change, so the streak stands"
    );
}

// ---------------------------------------------------------------------------
// A global rollback
// ---------------------------------------------------------------------------

/// A rollback is a global card write like any other: it appends a version and
/// leaves the session's interior and counters exactly where they were. The
/// session follows only when the person rebases onto the new version.
#[test]
fn a_global_rollback_leaves_the_interior_and_counters_alone() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    // v1 changes the personality, so there is something to roll back to.
    card_apply::apply_manual_edit(&repo, &painter(), "core.core_personality", "健谈", 2_000)
        .unwrap();
    drifting().persist(&repo, &session()).unwrap();

    card_apply::rollback(&repo, &painter(), 0, "改得太快", 3_000).unwrap();

    let interior = repo
        .load_evolved_interior(&session(), &painter())
        .unwrap()
        .unwrap();
    assert_eq!(
        interior.personality,
        vec!["寡言"],
        "a rollback re-bases nothing in the session"
    );
    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        after.get(&painter(), EvolvedField::Personality.as_key()),
        10,
        "and clears no streak"
    );
    assert_eq!(
        after.get(&painter(), EvolvedField::Principles.as_key()),
        10,
        "a field nobody rolled back keeps counting"
    );
    assert_eq!(
        card_apply::head_revision(&repo, &painter())
            .unwrap()
            .version,
        2,
        "the rollback is a new chain version, not a deletion"
    );
}

// ---------------------------------------------------------------------------
// A refusal changes nothing
// ---------------------------------------------------------------------------

/// A refused global edit produces no version, so it changes no interior and
/// clears no counter. The same rule the session entries follow: sync on the
/// *result*, never on the *attempt*.
#[test]
fn a_refused_global_edit_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    baseline(&repo, &painter());
    drifting().persist(&repo, &session()).unwrap();

    let err = card_apply::apply_manual_edit(
        &repo,
        &painter(),
        "adaptive.default_relationship_state",
        "与所有人称兄道弟",
        2_000,
    );
    assert!(err.is_err(), "a relationship field must be refused");

    let after = DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        after.get(&painter(), EvolvedField::Personality.as_key()),
        10,
        "a refused edit must not zero a live streak"
    );
    assert_eq!(
        card_apply::head_revision(&repo, &painter())
            .unwrap()
            .version,
        0,
        "a refused edit writes no version"
    );
}
