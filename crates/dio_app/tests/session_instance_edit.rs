//! Stage 3 of the per-session card instance: the three entries that move a
//! session's card portion, and the counters each one clears.
//!
//! # What this file is for
//!
//! Stage 2 bound the instance and proved a global write does not move it. These
//! tests drive the three entries that *do* move it — a rebase onto a chain
//! version, a person's manual edit, and the State LLM's long-term evaluation —
//! and pin the half of the contract that makes them safe:
//!
//! * each entry clears the divergence counters of the fields it changed and
//!   leaves every other counter alone;
//! * none of them appends to the global chain.
//!
//! The chain is moved directly with [`card_apply::apply_manual_edit`], never
//! through a session entry, so the only writer under test is the one named.

use std::path::PathBuf;

use dio_app::card_apply;
use dio_app::instance_edit;
use dio_app::long_term::{AcceptedCandidate, CardChangeCandidate, LongTermEvaluation};
use dio_core::card_field::card_content_hash;
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::divergence::{DivergenceCounter, DivergenceStore};
use dio_core::session::{CardInstance, CharacterId, InstanceTag, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";
const SESSION: &str = "inst_edit";

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
    card: CharacterCard,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        Self {
            db: dir.path().join("story.db"),
            card: card(),
            _dir: dir,
        }
    }

    /// A repo with the baseline recorded and the session's instance taken from
    /// it — the state every entry starts from.
    fn seed(&self) -> (SqliteCharacterMemoryRepository, CharacterId) {
        let repo = SqliteCharacterMemoryRepository::open(&self.db).expect("store opens");
        let painter = painter();
        card_apply::seed_baseline(&repo, &painter, &self.card, 1_000).expect("baseline recorded");
        repo.save_card_instance(
            &session(),
            &painter,
            &CardInstance::new(0, self.card.clone()),
        )
        .expect("the instance is taken");
        (repo, painter)
    }
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            // A model may only write a field the card declares mutable, so the
            // evaluation under test names the one field this card declares.
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            ..AdaptiveInterface::default()
        },
        extensions: Default::default(),
    }
}

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn session() -> SessionId {
    SessionId::new(SESSION)
}

/// Seed a stored streak for one field, the way a drifting session would have.
fn seed_counter(repo: &SqliteCharacterMemoryRepository, field: &str, count: u32) {
    repo.store_divergence_count(&session(), &painter(), field, count)
        .expect("the counter is seeded");
}

/// Read one field's stored streak back, the way the next run would.
fn stored_counter(repo: &SqliteCharacterMemoryRepository, field: &str) -> u32 {
    DivergenceCounter::restore(repo, &session(), Default::default()).get(&painter(), field)
}

/// Move the chain to v1 by changing the personality, so a rebase has a target
/// that differs from the instance's v0.
fn move_chain(repo: &SqliteCharacterMemoryRepository) {
    card_apply::apply_manual_edit(
        repo,
        &painter(),
        "core.core_personality",
        "寡言; 记仇",
        2_000,
    )
    .expect("the chain moves");
}

// ---------------------------------------------------------------------------
// Rebase
// ---------------------------------------------------------------------------

/// A rebase re-seats the instance on the target version and clears the counters
/// of exactly the fields that version changed. An unchanged field's streak is
/// not this entry's to end: it is still counting a disagreement the target did
/// not settle.
#[test]
fn rebase_clears_only_the_counters_of_the_fields_that_changed() {
    let f = Fixture::new();
    let (repo, painter) = f.seed();
    move_chain(&repo);
    seed_counter(&repo, "core_personality", 7);
    seed_counter(&repo, "core_principles", 5);

    let (rebased, changed) =
        instance_edit::rebase(&repo, &session(), &painter, 1).expect("the rebase applies");

    assert_eq!(
        changed,
        vec!["core.core_personality".to_string()],
        "the rebase reports the fields the target changed"
    );
    assert_eq!(rebased.base_version, 1, "the instance is re-seated on v1");
    assert_eq!(
        instance_edit::instance_tag(&repo, &rebased),
        InstanceTag::Version(1),
        "the tag reads the target again, not the base it came from"
    );
    assert_eq!(
        stored_counter(&repo, "core_personality"),
        0,
        "the changed field's streak is over"
    );
    assert_eq!(
        stored_counter(&repo, "core_principles"),
        5,
        "an unchanged field keeps its streak"
    );
}

/// A rebase onto a version this character does not have is refused, and the
/// message lists what the chain does have — a reader with a stale version number
/// needs to be told the available ones rather than handed a bare "not found".
#[test]
fn a_rebase_to_a_version_the_chain_does_not_have_names_the_available_ones() {
    let f = Fixture::new();
    let (repo, painter) = f.seed();
    move_chain(&repo);

    let err = instance_edit::rebase(&repo, &session(), &painter, 9).expect_err("v9 does not exist");
    let message = err.to_string();
    assert!(
        message.contains("v9"),
        "the message names the target: {message}"
    );
    assert!(
        message.contains("v0") && message.contains("v1"),
        "and lists the versions the chain does have: {message}"
    );
}

// ---------------------------------------------------------------------------
// A person's manual edit
// ---------------------------------------------------------------------------

/// A hand edit moves the instance's content and leaves its `base_version` where
/// it was: an edit is not a rebase, and the gap between the two is what the tag
/// reports as detached. The changed field's counter is cleared; an unchanged
/// field's is not.
#[test]
fn manual_edit_moves_the_instance_and_keeps_its_base() {
    let f = Fixture::new();
    let (repo, painter) = f.seed();
    seed_counter(&repo, "core_identity", 7);
    seed_counter(&repo, "core_personality", 5);

    let edit = instance_edit::manual_edit(
        &repo,
        &session(),
        &painter,
        "core.core_identity",
        "不再沉默的画师",
        "测试",
    )
    .expect("a person may edit the instance");

    assert_eq!(edit.before, "沉默的画师");
    assert_eq!(edit.after, "不再沉默的画师");
    assert_eq!(edit.instance.base_version, 0, "a hand edit is not a rebase");
    assert_eq!(edit.instance.card.core.core_identity, "不再沉默的画师");
    assert_eq!(
        instance_edit::instance_tag(&repo, &edit.instance),
        InstanceTag::Detached,
        "the content moved off the version it still claims"
    );
    assert_eq!(
        edit.warnings.len(),
        1,
        "an identity edit is warned, not refused"
    );
    assert_eq!(
        stored_counter(&repo, "core_identity"),
        0,
        "the changed field's streak is over"
    );
    assert_eq!(
        stored_counter(&repo, "core_personality"),
        5,
        "an unchanged field keeps its streak"
    );
    assert_eq!(
        card_apply::head_revision(&repo, &painter)
            .expect("the head reads")
            .version,
        0,
        "the global chain is not the instance's writer"
    );
}

// ---------------------------------------------------------------------------
// The model's evaluation
// ---------------------------------------------------------------------------

/// The State LLM's evaluation moves the session's instance and leaves the global
/// chain alone. One conversation's conclusion about the card it is talking to is
/// not a version everybody else is talking to.
#[test]
fn a_model_evaluation_moves_the_instance_and_leaves_the_chain_alone() {
    let f = Fixture::new();
    let (repo, painter) = f.seed();
    seed_counter(&repo, "core_personality", 7);
    seed_counter(&repo, "core_principles", 5);

    let evaluation = LongTermEvaluation {
        session: session(),
        character: painter.clone(),
        divergent_field: "core_personality".to_string(),
        observations: 10,
        threshold: 10,
        summary: "他开始记住每一次被辜负的事".to_string(),
        accepted: vec![AcceptedCandidate {
            candidate: CardChangeCandidate {
                character: PAINTER.to_string(),
                field: "core.core_personality".to_string(),
                before: "寡言".to_string(),
                after: "寡言; 记仇".to_string(),
                reason: "他开始记住每一次被辜负的事".to_string(),
                source_turn_ids: vec!["turn_00000001".to_string()],
            },
            base_card_version: card_content_hash(&f.card),
        }],
        rejected: Vec::new(),
    };

    let outcome =
        card_apply::apply_evaluation_to_instance(&repo, &session(), &painter, &evaluation, 2_000)
            .expect("the evaluation applies");

    let applied = outcome.applied.expect("the instance moved");
    assert_eq!(applied.changes.len(), 1, "one field moved");
    assert!(
        applied.changes[0].contains("core.core_personality"),
        "the summary names the field: {:?}",
        applied.changes
    );
    assert!(outcome.refused.is_empty(), "nothing was refused");

    let instance = repo
        .load_card_instance(&session(), &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card.core.core_personality,
        vec!["寡言".to_string(), "记仇".to_string()],
        "the instance holds the model's value"
    );
    assert_eq!(instance.base_version, 0, "a model's edit is not a rebase");
    assert_eq!(
        instance_edit::instance_tag(&repo, &instance),
        InstanceTag::Detached,
        "the instance reads detached from the base it claims"
    );
    assert_eq!(
        stored_counter(&repo, "core_personality"),
        0,
        "the changed field's streak is over"
    );
    assert_eq!(
        stored_counter(&repo, "core_principles"),
        5,
        "an unchanged field keeps its streak"
    );
    assert_eq!(
        card_apply::history(&repo, &painter)
            .expect("the history reads")
            .len(),
        1,
        "the global chain keeps only its baseline"
    );
}
