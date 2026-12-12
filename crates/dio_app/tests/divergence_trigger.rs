//! Debt-2 phase 6: the divergence trigger, end to end over a real store and a
//! real job queue.
//!
//! # What phase 6 delivers, and what it deliberately does not
//!
//! Delivered: a persistent, configurable, per-character-per-field divergence
//! counter, and — when a counter reaches its threshold — **one persisted State
//! LLM long-term evaluation job**, after which that counter is cleared.
//!
//! Not delivered: the evaluation itself. Nothing in this file changes a card,
//! and nothing here claims the State LLM will conclude anything. The trigger
//! decides *when* to look; the later phase decides *what* looking finds. A
//! counter that reached its threshold is a scheduling fact, not a diagnosis,
//! and this file is where that separation is pinned down.
//!
//! # Why the job is its own kind
//!
//! The state lane runs with `strict_order = true`: an older pending state job
//! blocks every later one. A long-term evaluation that no handler consumes yet
//! would therefore wedge the whole settlement lane — the conversation would
//! stop getting state changes the moment a character accumulated a streak. So
//! the trigger submits a distinct [`JobKind::StateLongTerm`], which the state
//! lane never fetches. An unconsumed long-term job is inert: it is durable, it
//! is visible, and it costs the conversation nothing.
//!
//! # The path under test
//!
//! Real `SqliteCharacterMemoryRepository`, real `Queue` on a real file, real
//! `CharacterCard` + `CharacterState`. The only fake in this file is the
//! threshold, and the threshold is *meant* to be configuration.

use std::path::Path;

use dio_app::divergence::{
    observe_divergence, DivergenceWatcher, LongTermEvaluationRequest, DEFAULT_DIVERGENCE_THRESHOLD,
};
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, ColdStart, ExpiryPolicy,
};
use dio_core::divergence::{DivergenceConfig, DivergenceField, DIVERGENCE_FIELDS};
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::{CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn open_queue(path: &Path) -> Queue {
    Queue::open(QueueConfig {
        db_path: path.to_path_buf(),
        ..Default::default()
    })
    .unwrap()
}

fn session() -> SessionId {
    SessionId::new("s1")
}

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

/// A card that *declares* a relationship baseline, which is the only way a
/// relationship field is comparable at all.
fn card_with_baseline() -> CharacterCard {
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
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: Some(ColdStart {
            enabled: false,
            relationship_premise: None,
            first_meeting_context: None,
            initial_user_assumption: None,
            expiry_policy: ExpiryPolicy::Manual,
        }),
        adaptive_interface: AdaptiveInterface {
            default_relationship_state: Some("与所有人保持距离".to_string()),
            ..AdaptiveInterface::default()
        },
        extensions: Default::default(),
    }
}

fn card_without_baseline() -> CharacterCard {
    let mut card = card_with_baseline();
    card.adaptive_interface.default_relationship_state = None;
    card
}

/// A state that has expressed one relationship of its own — i.e. it has left
/// the card's authored baseline.
fn diverged_state() -> CharacterState {
    let mut state = CharacterState::default();
    state.set_relationship(DirectedRelationship::new(
        painter(),
        CharacterId::new(HEALER),
        "过命交情",
    ));
    state
}

fn on_baseline_state() -> CharacterState {
    CharacterState::default()
}

fn watcher(threshold: u32) -> DivergenceWatcher {
    DivergenceWatcher::new(DivergenceConfig::new(threshold).unwrap())
}

// ---------------------------------------------------------------------------
// Nothing fires below the threshold
// ---------------------------------------------------------------------------

/// The counter is a clock, not an alarm. Below its threshold a character
/// diverging every round produces **no job at all** — the queue stays empty
/// and nothing is submitted. A trigger that fires on early divergence would
/// re-introduce exactly the "ten replies means intimacy" rule phase 5 deleted.
#[test]
fn a_diverging_character_below_the_threshold_submits_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(5);
    let card = card_with_baseline();

    for _ in 0..4 {
        let fired = observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
        assert!(fired.is_empty(), "no trigger may fire below the threshold");
    }

    assert_eq!(queue.stats().unwrap().pending, 0, "the queue stays empty");
    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(counter.get(&painter(), "relationship_state"), 4);
}

// ---------------------------------------------------------------------------
// The trigger
// ---------------------------------------------------------------------------

/// At the threshold, exactly one persisted long-term evaluation job appears,
/// carrying the character, the field, and how many consecutive divergent
/// observations it took. The payload is the whole hand-off: an evaluator that
/// runs later has to be able to tell *which* field drifted and *for how long*.
#[test]
fn reaching_the_threshold_submits_one_persisted_long_term_evaluation() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(3);
    let card = card_with_baseline();

    let mut fired = Vec::new();
    for _ in 0..3 {
        fired.extend(
            observe_divergence(
                &repo,
                &mut queue,
                &session(),
                &painter(),
                &card,
                &diverged_state(),
                &mut w,
                &[],
            )
            .unwrap(),
        );
    }

    assert_eq!(fired.len(), 1, "one threshold crossing, one job");
    let request = &fired[0];
    assert_eq!(request.character, painter().as_str());
    assert_eq!(request.field, "relationship_state");
    assert_eq!(
        request.observations, 3,
        "the request must say how long the drift lasted"
    );
    assert_eq!(request.threshold, 3, "and against which threshold");

    // And the job is really on disk, of the long-term kind.
    assert_eq!(queue.stats().unwrap().pending, 1);
    let job = queue
        .fetch_next_of(JobKind::StateLongTerm, true)
        .unwrap()
        .expect("a long-term job is fetchable");
    assert_eq!(job.kind, JobKind::StateLongTerm);
    let payload = LongTermEvaluationRequest::from_payload(&job.payload)
        .expect("the payload is a long-term request");
    assert_eq!(payload.character.as_str(), PAINTER);
    assert_eq!(payload.field, "relationship_state");
}

/// The counter is cleared **after** the trigger. A counter left at its
/// threshold would fire again on the very next round, so a single long streak
/// would produce one job per round forever instead of one job per interval.
///
/// # What this asserts now, and what changed
///
/// The first half is unchanged and still the point of the test: the counter
/// resets, so a cleared counter cannot re-fire on the very next round, and the
/// queue still holds exactly one job.
///
/// The second half is the part that moved. It used to assert that the *next*
/// completed interval fires again — four rounds, two intervals, two jobs. That
/// is precisely the rule that produced forty evaluations of one character in one
/// session, because the field never went back to its baseline, so every
/// subsequent interval was another copy of the same question. An unresolved
/// disagreement now fires once and is held until the field is *observed* back on
/// its baseline; see `emotional_state_granularity.rs` for the re-arming case.
///
/// So the tail of this test is now the *absence* of a second job, which is the
/// only way this suite can fail if the hold is ever removed by accident.
#[test]
fn the_counter_is_cleared_after_the_trigger() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(2);
    let card = card_with_baseline();

    for _ in 0..2 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
    }

    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        counter.get(&painter(), "relationship_state"),
        0,
        "the covered interval is over"
    );

    // One more divergent round is one short of a second interval; the second
    // completes it. What must not happen is a second job from the *same*
    // interval — and, now, none from the next one either, because the field has
    // not been seen back on its baseline.
    for _ in 0..1 {
        let fired = observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
        assert!(fired.is_empty(), "a cleared counter must not re-fire");
    }
    assert_eq!(queue.stats().unwrap().pending, 1, "still exactly one job");

    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_state(),
        &mut w,
        &[],
    )
    .unwrap();
    assert!(
        fired.is_empty(),
        "a disagreement that has not been seen back on its baseline is one thing \
         to look at, however many intervals it has now spanned"
    );
    assert_eq!(
        queue.stats().unwrap().pending,
        1,
        "still one job: the evaluation it asked for has not been answered"
    );
}

/// The clear at the threshold is durable **before** the job is submitted.
///
/// `observe_divergence` persists the counters first and submits second, so a
/// queue that refuses the job cannot leave the streak running: the interval is
/// over the moment the threshold is reached, and the worst case is one lost
/// evaluation rather than a streak that re-fires every round until a submit
/// finally lands. This drives that ordering over a real store and a real queue
/// whose write lock is held by another connection.
#[test]
fn a_threshold_crossing_clears_the_streak_even_when_the_submit_fails() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let queue_path = dir.path().join("story.jobs.db");
    let mut queue = open_queue(&queue_path);
    let mut w = watcher(2);
    let card = card_with_baseline();

    // Hold the queue's write lock from a second connection, so the trigger's
    // submit fails the way a broken queue would.
    let lock = rusqlite::Connection::open(&queue_path).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();

    let mut failure = None;
    for _ in 0..2 {
        if let Err(e) = observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        ) {
            failure = Some(e);
        }
    }
    drop(lock);

    assert!(
        failure.is_some(),
        "the submit must fail against a queue whose write lock is held"
    );
    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(
        counter.get(&painter(), "relationship_state"),
        0,
        "the streak was cleared before the submit was attempted"
    );
}

/// The clear is scoped to the field that triggered. A character accumulating
/// streaks in two fields must not lose the untouched one to the other's
/// trigger.
#[test]
fn clearing_one_field_leaves_the_others_alone() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(2);
    let card = card_with_baseline();

    // Count an unrelated field up by hand — emotional_state has no runtime
    // writer, so the watcher can never produce it, which is exactly why the
    // clear must be field-scoped rather than character-scoped.
    let mut counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    for _ in 0..5 {
        counter.observe(&painter(), "emotional_state", true);
    }
    counter.persist(&repo, &session()).unwrap();

    for _ in 0..2 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
    }

    let after =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(after.get(&painter(), "relationship_state"), 0);
    assert_eq!(
        after.get(&painter(), "emotional_state"),
        5,
        "a trigger in one field must not reset another field's streak"
    );
}

// ---------------------------------------------------------------------------
// Match resets, undefined is inert
// ---------------------------------------------------------------------------

/// Returning to the baseline resets the streak, so a character that drifts and
/// comes back never accumulates an evaluation it does not need.
#[test]
fn returning_to_the_baseline_resets_the_streak_before_the_threshold() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(3);
    let card = card_with_baseline();

    for _ in 0..2 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
    }
    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &on_baseline_state(),
        &mut w,
        &[],
    )
    .unwrap();
    assert!(fired.is_empty());

    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);

    // Two fresh divergent rounds start from one, not from three.
    observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_state(),
        &mut w,
        &[],
    )
    .unwrap();
    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(counter.get(&painter(), "relationship_state"), 1);
}

/// A card that declares no baseline has nothing to diverge *from*, so it is
/// never counted at all. This is the difference between "matched" and "not
/// comparable", and it is the rule that stops the counter from inventing a
/// standard the card never stated.
#[test]
fn a_card_without_a_baseline_is_never_counted() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(2);
    let card = card_without_baseline();

    for _ in 0..5 {
        let fired = observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_state(),
            &mut w,
            &[],
        )
        .unwrap();
        assert!(fired.is_empty(), "no baseline means no divergence to count");
    }
    assert_eq!(queue.stats().unwrap().pending, 0);
    let counter =
        dio_core::divergence::DivergenceCounter::restore(&repo, &session(), Default::default());
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);
}

// ---------------------------------------------------------------------------
// The trigger does not evaluate
// ---------------------------------------------------------------------------

/// A trigger is a scheduling fact. Fetching the job it produced must not
/// change a single row of character state or of a card, because the evaluation
/// that would act on it is a later phase. If this test ever needs an
/// explanation rather than a fix, the trigger has started deciding.
#[test]
fn a_triggered_evaluation_job_changes_nothing_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("story.db");
    let repo = open(&store);
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(1);
    let card = card_with_baseline();

    repo.save_relationship(
        &session(),
        &painter(),
        &CharacterId::new(HEALER),
        "过命交情",
    )
    .unwrap();
    repo.save_character_state(&session(), &painter(), None, None)
        .unwrap();

    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_state(),
        &mut w,
        &[],
    )
    .unwrap();
    assert_eq!(fired.len(), 1);

    // Consume the job the way a worker would.
    let job = queue
        .fetch_next_of(JobKind::StateLongTerm, true)
        .unwrap()
        .expect("job present");
    queue.mark_done(&job.id).unwrap();

    // Nothing moved: the relationship is the one the character expressed, and
    // the card's own baseline is untouched (the card is not even writable here
    // — it came from a file and went back to a local).
    let rows = repo.load_relationships(&session(), &painter()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].summary, "过命交情");
    assert_eq!(
        card.adaptive_interface
            .default_relationship_state
            .as_deref(),
        Some("与所有人保持距离"),
        "the trigger must not rewrite the baseline it measured against"
    );
}

/// The trigger is a scheduling fact on the state lane's own terms, so it must
/// not be reachable by the settlement lane. If it were, a long-term job that no
/// handler consumes would sit at the head of a `strict_order` lane and wedge
/// every later state settlement.
#[test]
fn a_long_term_job_is_invisible_to_the_state_settlement_lane() {
    let dir = tempfile::tempdir().unwrap();
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));

    queue
        .submit(
            JobKind::StateLongTerm,
            serde_json::json!({"session_id": "s1"}),
            None,
        )
        .unwrap();

    assert!(
        queue
            .fetch_next_of(JobKind::StateLlm, true)
            .unwrap()
            .is_none(),
        "the settlement lane must not pick up a long-term job"
    );
    assert!(
        queue
            .fetch_next_of(JobKind::StateLongTerm, true)
            .unwrap()
            .is_some(),
        "and the long-term lane must see exactly its own job"
    );
}

// ---------------------------------------------------------------------------
// Configuration, not a constant
// ---------------------------------------------------------------------------

/// The threshold is configuration end to end. Two watchers on the same state
/// with different configured thresholds disagree about when to fire, which is
/// the only way to know the value is genuinely threaded through rather than
/// read from a constant somewhere inside.
#[test]
fn the_threshold_is_threaded_through_from_configuration() {
    let dir = tempfile::tempdir().unwrap();

    let run = |threshold: u32, store: &str, jobs: &str| {
        let repo = open(&dir.path().join(store));
        let mut queue = open_queue(&dir.path().join(jobs));
        let mut w = watcher(threshold);
        let card = card_with_baseline();
        let mut fired = 0;
        for _ in 0..4 {
            fired += observe_divergence(
                &repo,
                &mut queue,
                &session(),
                &painter(),
                &card,
                &diverged_state(),
                &mut w,
                &[],
            )
            .unwrap()
            .len();
        }
        fired
    };

    // Four rounds at threshold 2 reach the threshold on the second round and
    // fire once. Rounds three and four complete a second interval that is held,
    // because the field was never seen back on its baseline — so the count is 1
    // where it used to be 2, and that is the whole of the difference between
    // "the threshold is configurable" and "the threshold is read from a constant
    // somewhere inside". Both watchers still disagree, which is what this test
    // is for.
    assert_eq!(
        run(2, "a.db", "a.jobs.db"),
        1,
        "threshold 2 reaches its interval in two rounds"
    );
    assert_eq!(
        run(DEFAULT_DIVERGENCE_THRESHOLD, "b.db", "b.jobs.db"),
        0,
        "the shipped default is far above four rounds"
    );
}

/// The shipped default is a named constant rather than a literal at the call
/// site, so "configurable for a future frontend setting" has something concrete
/// to configure.
///
/// S1: it is ten. Not a cosmetic number — fifty user turns outlasts most
/// sessions, so the drift was counted and the session ended before the
/// evaluation the counter exists to schedule ever ran.
#[test]
fn the_default_threshold_is_a_named_value() {
    assert_eq!(DEFAULT_DIVERGENCE_THRESHOLD, 10);
    // And it is a real threshold: not zero, so it cannot degenerate into
    // "fire on the first observation".
    assert!(DivergenceConfig::new(DEFAULT_DIVERGENCE_THRESHOLD).is_ok());
}

/// S1: ten user turns of unresolved drift fire the long-term evaluation, and
/// nine do not.
///
/// This is the acceptance criterion stated as a test, end to end over a real
/// store and a real queue: the tenth observation submits exactly one persisted
/// job. Nine submitting nothing is the half that matters — a threshold that
/// fires early is how a mechanism that exists to catch drift ends up reacting
/// to it constantly.
#[test]
fn the_shipped_threshold_fires_on_the_tenth_user_turn_and_not_before() {
    let dir = tempfile::tempdir().unwrap();

    let run = |turns: u32, store: &str, jobs: &str| {
        let repo = open(&dir.path().join(store));
        let mut queue = open_queue(&dir.path().join(jobs));
        let mut w = watcher(DEFAULT_DIVERGENCE_THRESHOLD);
        let card = card_with_baseline();
        let mut fired = 0;
        for _ in 0..turns {
            fired += observe_divergence(
                &repo,
                &mut queue,
                &session(),
                &painter(),
                &card,
                &diverged_state(),
                &mut w,
                &[],
            )
            .unwrap()
            .len();
        }
        fired
    };

    assert_eq!(
        run(9, "a.db", "a.jobs.db"),
        0,
        "nine user turns of drift must stay silent"
    );
    assert_eq!(
        run(10, "b.db", "b.jobs.db"),
        1,
        "the tenth user turn is the one that schedules the evaluation"
    );
}

/// Every comparable field is observed, not just the one this file happens to
/// exercise. If a field were silently skipped by the watcher, a character could
/// drift in it forever with nothing ever counting it.
///
/// debt-2 phase 2 widened this from 2 to the 7 evolvable card fields: the
/// state now carries the card's interior, so those fields finally have a
/// runtime value to compare against the card baseline. `health`, `position` and
/// the cold-start counters are deliberately absent — a world fact or a lifecycle
/// counter is not the character drifting away from its own card.
#[test]
fn the_watcher_considers_every_comparable_field() {
    use dio_core::divergence::DivergenceField as F;
    // Derived, not written down — see the note in dio_core's own copy of
    // this assertion.
    assert_eq!(DIVERGENCE_FIELDS.len(), 6);
    for field in [
        F::CorePersonality,
        F::CorePrinciples,
        F::RoleAnchors,
        F::LongTermGoals,
        F::RelationshipState,
        F::EmotionalState,
    ] {
        assert!(
            DIVERGENCE_FIELDS.contains(&field),
            "{field:?} is evolvable on the card but never counted"
        );
    }
}

// 2026-10-05 user ruling: any state change clears that field's counter.
//
// The counter counts "how many rounds no one managed, state drifted on its own". Whoever wrote this field has managed it
// — Chat LLM writes via tools, State LLM evaluates and persists, user manually edits card, all three are the same.
// The value after writing may still differ from baseline, but that is a **recorded** difference, not something
// unknown that needs asking again. Letting it +1 there would misread "character repeatedly rewrites itself" as "character is changing".
//
// The three tests below lock both sides of this: what should be cleared is cleared, what should not be touched stays.

/// A state that has drifted from the card in personality *and* principles, so
/// a test can tell "cleared the one it wrote" from "cleared everything".
fn diverged_evolved_state() -> CharacterState {
    CharacterState {
        personality: vec!["妩媚".to_string(), "狡黠".to_string()],
        principles: vec!["有恩必还".to_string()],
        ..Default::default()
    }
}

#[test]
fn a_chat_llm_write_clears_the_field_it_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(10);
    let card = card_with_baseline();

    // Accumulate two rounds: state deviates from card, no one intervenes.
    for _ in 0..2 {
        let fired = observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_evolved_state(),
            &mut w,
            &[],
        )
        .unwrap();
        assert!(fired.is_empty(), "below threshold");
    }
    assert_eq!(
        w.streak(&painter(), "core_personality"),
        2,
        "two unattended rounds"
    );

    // Third round: Chat LLM actively rewrote personality. Writing means managed, should not keep adding.
    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_evolved_state(),
        &mut w,
        &[DivergenceField::CorePersonality],
    )
    .unwrap();
    assert!(
        fired.is_empty(),
        "a write must not push it over the threshold"
    );

    assert_eq!(
        w.streak(&painter(), "core_personality"),
        0,
        "Chat LLM 写了性格 → 计数清零，而不是从 2 涨到 3"
    );
}

/// Clearing is per-field: writing personality should not clear principles's counter.
#[test]
fn a_chat_llm_write_only_clears_its_own_field() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(10);
    let card = card_with_baseline();

    for _ in 0..2 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_evolved_state(),
            &mut w,
            &[],
        )
        .unwrap();
    }
    assert_eq!(w.streak(&painter(), "core_principles"), 2);

    observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_evolved_state(),
        &mut w,
        &[DivergenceField::CorePersonality],
    )
    .unwrap();

    assert_eq!(
        w.streak(&painter(), "core_personality"),
        0,
        "written field cleared"
    );
    // No one wrote principles, so it accumulates as usual: the third round is still an unattended drift.
    // It was not "incidentally" cleared — that is what per-field means.
    assert_eq!(
        w.streak(&painter(), "core_principles"),
        3,
        "a field nobody wrote keeps accumulating, it is not cleared in passing"
    );
}

/// Regression guard: when no one writes, behavior is unchanged, still accumulates and triggers as usual. Otherwise this "clearing" would turn the whole
/// mechanism into dead code that never triggers.
#[test]
fn with_no_write_the_streak_still_accumulates_and_fires() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("story.db"));
    let mut queue = open_queue(&dir.path().join("story.jobs.db"));
    let mut w = watcher(3);
    let card = card_with_baseline();

    let mut fired = 0;
    for _ in 0..2 {
        fired += observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card,
            &diverged_evolved_state(),
            &mut w,
            &[],
        )
        .unwrap()
        .len();
    }
    assert_eq!(fired, 0);

    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card,
        &diverged_evolved_state(),
        &mut w,
        &[],
    )
    .unwrap();
    assert_eq!(
        fired.len(),
        2,
        "both drifted fields reach three unattended rounds together"
    );
}
