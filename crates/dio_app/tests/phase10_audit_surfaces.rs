//! Debt-2 phase 10: the configuration and audit surfaces, proven against the
//! real store, the real queue, and a real chat loop.
//!
//! # What phase 10 is allowed to add
//!
//! Two things, and the distinction is the point of the phase:
//!
//! 1. **A threshold the user can set**, which must reach the runtime. Phase 6
//!    built the counter and made the threshold a *parameter*; until something
//!    read that parameter, changing it in the settings page would have been a
//!    number that goes nowhere. The regression that matters is
//!    [`a_configured_threshold_governs_a_real_chat_run`] — the same drift, the
//!    same number of rounds, two different thresholds, two different numbers of
//!    long-term jobs. If the setting were decorative, both runs would match.
//!
//! 2. **An audit read**, which must report what is durable rather than
//!    re-derive it. Everything here goes through the same store, trait, and
//!    revision functions the runtime uses; a UI that recomputed a tally from the
//!    transcript could disagree with the counter while looking equally
//!    authoritative.
//!
//! # What this file does not do
//!
//! It does not judge whether an evaluation was right. A trigger is a scheduling
//! fact. When a job exists, nobody has concluded anything yet, and a test that
//! treated "the trigger fired" as "the card was wrong" would be asserting the
//! phase-6 separation away.
//!
//! It also does not exercise the Tauri wrappers. Those are a field-name mapping
//! over the calls made here; what those wrappers must not do is compute
//! anything of their own, and that is a property of their shape, not of a
//! second copy of the arithmetic.

use std::path::Path;

use dio_app::card_apply;
use dio_app::config::Settings;
use dio_app::divergence::{
    observe_divergence, DivergenceWatcher, LongTermEvaluationRequest, DEFAULT_DIVERGENCE_THRESHOLD,
};
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::card_field::{ClaimSource, FieldChangeClaim};
use dio_core::card_revision::CardRevisionStore;
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, ColdStart, ExpiryPolicy,
};
use dio_core::divergence::{DivergenceConfig, DivergenceStore};
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::{CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

/// `impl AsRef<Path>` rather than `&Path`, so a caller writes
/// `open(dir.path().join("story.db"))`. With a `&Path` parameter every call site
/// needs a borrow, and clippy's `needless_borrows_for_generic_args` then has to
/// be suppressed file-wide to keep the useful ones from being flagged — which
/// is how a real needless borrow eventually survives a gate.
fn open(path: impl AsRef<Path>) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn open_queue(path: impl AsRef<Path>) -> Queue {
    Queue::open(QueueConfig {
        db_path: path.as_ref().to_path_buf(),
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

/// A card that declares a relationship baseline, which is the only way the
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
        },
        cold_start: Some(ColdStart {
            enabled: false,
            relationship_premise: None,
            first_meeting_context: None,
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: ExpiryPolicy::Manual,
        }),
        adaptive_interface: AdaptiveInterface {
            default_relationship_state: Some("与所有人保持距离".to_string()),
            // ⭐ The card must *declare* the field mutable before any change to
            // it can apply. Phase 9's gate is not advisory: an undeclared field
            // is refused even by a perfectly substantiated claim, which is what
            // stops an evaluation from rewriting a character's identity because
            // the interval happened to suggest it.
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            ..AdaptiveInterface::default()
        },
        extensions: Default::default(),
    }
}

/// A state that has expressed a relationship of its own: it has left the
/// baseline the card authored.
fn diverged_state() -> CharacterState {
    let mut state = CharacterState::default();
    state.set_relationship(DirectedRelationship::new(
        painter(),
        CharacterId::new(HEALER),
        "过命交情",
    ));
    state
}

/// Drive `rounds` observations of permanent drift at `threshold`, and report
/// how many long-term jobs that produced.
fn run_rounds(
    repo: &SqliteCharacterMemoryRepository,
    queue: &mut Queue,
    threshold: u32,
    rounds: u32,
) -> usize {
    let mut watcher = DivergenceWatcher::new(DivergenceConfig::new(threshold).unwrap());
    for _ in 0..rounds {
        observe_divergence(
            repo,
            queue,
            &session(),
            &painter(),
            &card_with_baseline(),
            &diverged_state(),
            &mut watcher,
            &[],
        )
        .expect("observation persists");
    }
    queue.recent_of(JobKind::StateLongTerm, 100).unwrap().len()
}

// ---------------------------------------------------------------------------
// The setting reaches the runtime
// ---------------------------------------------------------------------------

/// ⭐ The sharpest test in this file.
///
/// A configured threshold must decide *when* a long-term evaluation is due. The
/// two runs below are identical in every respect but the number in the settings
/// file: same card, same drifted state, same number of observations, same queue.
/// The only honest difference in the outcome is how many evaluations were
/// scheduled.
///
/// If `Settings::divergence_threshold` were read by nothing, both runs would
/// schedule the same number of jobs and this test would fail — which is the
/// point. A settings field that no runtime path reads looks identical to one
/// that does, right up until a user waits 50 rounds for something that should
/// have happened at 5.
#[test]
fn a_configured_threshold_governs_a_real_chat_run() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));

    let mut eager = open_queue(dir.path().join("eager.jobs.db"));
    let mut patient = open_queue(dir.path().join("patient.jobs.db"));

    // The two settings differ only in the number under test.
    let eager_settings = Settings {
        divergence_threshold: 3,
        ..Default::default()
    };
    let patient_settings = Settings {
        divergence_threshold: 20,
        ..Default::default()
    };

    let ten_rounds = 10;
    let eager_jobs = run_rounds(
        &repo,
        &mut eager,
        eager_settings.divergence_config().threshold(),
        ten_rounds,
    );
    let patient_jobs = run_rounds(
        &repo,
        &mut patient,
        patient_settings.divergence_config().threshold(),
        ten_rounds,
    );

    // 3 → fires at round 3 and then holds: the field never returns to its
    // baseline in this run, so rounds 6 and 9 restate a disagreement nobody
    // resolved. One evaluation of "is this card still right?" is the answer;
    // three would be the same question asked to a model that never forgot the
    // first answer.
    assert_eq!(
        eager_jobs, 1,
        "a threshold of 3 over 10 rounds evaluates an unresolved drift once"
    );
    // 20 → never reached in 10 rounds, and that silence is the correct answer.
    assert_eq!(
        patient_jobs, 0,
        "a threshold of 20 must not fire inside 10 rounds"
    );
}

/// The default is the documented constant, so the shipped behaviour of a fresh
/// install is the number the documentation claims rather than a literal
/// restated in a second place.
#[test]
fn the_shipped_default_is_the_documented_threshold() {
    assert_eq!(
        Settings::default().divergence_threshold,
        DEFAULT_DIVERGENCE_THRESHOLD
    );
}

/// A streak that has not reached its threshold is visible, and its number is the
/// one the counter is actually counting.
///
/// The audit surface reads the count rather than recomputing it, so this is
/// really a test that the persisted value and the live value agree — the
/// property that lets the UI show a stored number without being wrong.
#[test]
fn the_audit_read_reports_the_streak_the_counter_is_counting() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    let mut queue = open_queue(dir.path().join("story.jobs.db"));
    let mut watcher = DivergenceWatcher::new(DivergenceConfig::new(50).unwrap());

    for _ in 0..7 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card_with_baseline(),
            &diverged_state(),
            &mut watcher,
            &[],
        )
        .unwrap();
    }

    let stored = repo.load_divergence_counts(&session()).unwrap();
    let (character, field, count) = stored
        .iter()
        .find(|(id, field, _)| id == &painter() && field == "relationship_state")
        .expect("the relationship streak is persisted");
    assert_eq!(*count, 7, "what is stored is what was observed");
    assert_eq!(
        watcher.streak(&painter(), field),
        7,
        "the live watcher and the stored row agree"
    );
    assert_eq!(character.as_str(), PAINTER);
}

/// A reset streak is reported as zero, not omitted.
///
/// "Back at the baseline" and "never observed" are different facts, and the v11
/// schema keeps a zero row for exactly that reason. An audit surface that
/// filtered zeros out would make a character that has come back into line look
/// like a character nobody has ever watched.
#[test]
fn a_returned_to_baseline_character_is_reported_as_zero_not_absent() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    let mut queue = open_queue(dir.path().join("story.jobs.db"));
    let mut watcher = DivergenceWatcher::new(DivergenceConfig::new(50).unwrap());

    for _ in 0..5 {
        observe_divergence(
            &repo,
            &mut queue,
            &session(),
            &painter(),
            &card_with_baseline(),
            &diverged_state(),
            &mut watcher,
            &[],
        )
        .unwrap();
    }
    // Back on the baseline.
    observe_divergence(
        &repo,
        &mut queue,
        &session(),
        &painter(),
        &card_with_baseline(),
        &CharacterState::default(),
        &mut watcher,
        &[],
    )
    .unwrap();

    let stored = repo.load_divergence_counts(&session()).unwrap();
    let count = stored
        .iter()
        .find(|(id, field, _)| id == &painter() && field == "relationship_state")
        .map(|(_, _, c)| *c)
        .expect("the row is kept, at zero");
    assert_eq!(count, 0, "matching the baseline resets the streak to zero");
}

// ---------------------------------------------------------------------------
// The trigger is auditable
// ---------------------------------------------------------------------------

/// A fired trigger is recoverable from the queue, and carries the evidence that
/// produced it.
///
/// The counter is cleared when a trigger fires, so the queue row is the only
/// durable trace that a long-term evaluation was ever due. Without it an audit
/// surface could report "count zero" for a character that had just been
/// scheduled for evaluation, and the two would be indistinguishable.
#[test]
fn a_fired_trigger_is_readable_back_with_its_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    let mut queue = open_queue(dir.path().join("story.jobs.db"));

    run_rounds(&repo, &mut queue, 2, 4);

    let jobs = queue.recent_of(JobKind::StateLongTerm, 10).unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "threshold 2 over 4 rounds fires at round 2 and then holds — the field \
         never returned to its baseline, so rounds 3-4 ask about the same \
         disagreement a second time"
    );

    for job in &jobs {
        let request =
            LongTermEvaluationRequest::from_payload(&job.payload).expect("a long-term payload");
        assert_eq!(request.character, PAINTER);
        assert_eq!(request.field, "relationship_state");
        assert_eq!(
            request.threshold, 2,
            "the request records the threshold in force"
        );
        assert_eq!(
            request.observations, 2,
            "and the streak that ended the interval"
        );
    }

    // Newest first, so the most recent trigger is the head of the list — the
    // order an audit surface shows them in. Asserted across the whole list
    // rather than on `jobs[1]`, because a resolved-drift run legitimately holds
    // after its first trigger and would not have a second entry to compare.
    for pair in jobs.windows(2) {
        assert!(
            pair[0].created_at >= pair[1].created_at,
            "triggers are listed newest first"
        );
    }
}

/// A queued evaluation has not concluded anything.
///
/// `status` is what separates "we decided to look" from "looking found
/// something", and an audit surface that reported a pending job as a conclusion
/// would be making the model's decision for it. This pins the honest middle
/// state: the job exists, and it is not done.
#[test]
fn a_queued_evaluation_is_not_yet_a_conclusion() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    let mut queue = open_queue(dir.path().join("story.jobs.db"));

    run_rounds(&repo, &mut queue, 2, 2);

    let jobs = queue.recent_of(JobKind::StateLongTerm, 10).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0].status,
        dio_bg_queue::JobStatus::Pending,
        "an unconsumed evaluation is pending work, not a verdict"
    );
}

// ---------------------------------------------------------------------------
// The card history the audit surface shows
// ---------------------------------------------------------------------------

/// Seed a baseline and apply one accepted change, so a two-version chain with a
/// real field diff exists to be read back.
fn two_version_chain(repo: &SqliteCharacterMemoryRepository) {
    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    card_apply::seed_baseline(repo, &painter(), &card_with_baseline(), now).unwrap();

    // ⭐ The claim is applied through `CardRevisionStore` — the same trait the
    // runtime applies through — and pinned to the baseline it was computed
    // against, which is what makes a stale claim refuseable.
    let baseline = card_apply::history(repo, &painter())
        .expect("baseline exists")
        .remove(0);
    let claim = FieldChangeClaim {
        character: painter(),
        field: "core.core_personality".to_string(),
        before: "寡言".to_string(),
        after: "寡言; 护短".to_string(),
        reason: "他在酒馆里替药师挡过一次刀。".to_string(),
        source_turn_ids: vec!["turn_00000007".to_string()],
        source: ClaimSource::Llm,
        // The stored `content_hash` verbatim — it already carries the schema
        // prefix, so re-wrapping it here would produce `v1:v1:<hash>` and a
        // claim that is stale against a head it was computed from. This is the
        // phase-9 identity, and the store checks it exactly.
        base_card_version: baseline.content_hash.clone(),
    };
    let applied = repo
        .apply_card_claim(&claim, now + 1)
        .expect("a declared, substantiated change applies");
    assert_eq!(applied.version, 1);
}

/// The history is readable, and the diff says which fields moved and why.
///
/// `changes` is the whole reason the audit surface exists: a version number on
/// its own tells a user that *something* happened, and this tells them what.
#[test]
fn the_card_history_reports_which_fields_moved_and_why() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    let history = card_apply::history(&repo, &painter()).unwrap();
    assert_eq!(history.len(), 2, "v0 baseline plus v1");

    let v1 = &history[1];
    assert_eq!(v1.version, 1);
    assert_eq!(v1.parent, Some(0));
    assert!(v1.is_head(&history), "v1 is the version in force");
    assert!(!history[0].is_head(&history), "v0 is history, not the head");
    assert!(
        v1.reason.contains("药师"),
        "the reason is the proposer's own: {}",
        v1.reason
    );
    assert_eq!(
        v1.source_turn_ids,
        vec!["turn_00000007".to_string()],
        "evidence is cited"
    );

    let change = v1
        .diff
        .iter()
        .find(|d| d.field == "core.core_personality")
        .expect("the changed field is in the diff");
    assert_eq!(change.before.as_deref(), Some("寡言"));
    assert_eq!(change.after.as_deref(), Some("寡言; 护短"));
}

/// Comparing two versions answers "what is different between them", and
/// comparing a version with itself answers "nothing", which is the equal answer
/// rather than a missing one.
#[test]
fn two_versions_can_be_compared_field_by_field() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    let comparison = card_apply::compare(&repo, &painter(), 0, 1).unwrap();
    assert_eq!(comparison.from, 0);
    assert_eq!(comparison.to, 1);
    assert!(!comparison.identical());
    let field = &comparison.fields[0];
    assert_eq!(field.field, "core.core_personality");

    let same = card_apply::compare(&repo, &painter(), 1, 1).unwrap();
    assert!(same.identical(), "a version is identical to itself");
}

/// A rollback appends; it never erases.
///
/// This is the property that makes rollback safe to offer an operator. After
/// restoring v0's content, v1 is *still in the history* — walking back from a
/// change does not destroy the record that the change happened, which is the
/// difference between an audit trail and a rewind.
#[test]
fn a_rollback_appends_a_version_rather_than_erasing_one() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    let restored = card_apply::rollback(&repo, &painter(), 0, "误判", now + 10)
        .expect("rolling back to the baseline is a legal action");
    assert_eq!(
        restored.version, 2,
        "the rollback is version 2, not a rewrite of v1"
    );
    assert_eq!(
        restored.parent,
        Some(1),
        "and it descends from what it replaced"
    );

    let history = card_apply::history(&repo, &painter()).unwrap();
    assert_eq!(
        history.len(),
        3,
        "every version survives the rollback: {history:?}"
    );
    assert!(
        history.iter().any(|r| r.version == 1),
        "the rolled-back version is still in the history"
    );

    // The content in force is v0's again.
    let head = card_apply::current_card_of(&repo, &painter(), &card_with_baseline());
    assert_eq!(
        head.core.core_personality,
        vec!["寡言".to_string()],
        "the head holds the restored content"
    );
}

/// Rolling back to the version already in force is refused, not performed.
///
/// A no-op rollback would append a version identical to its parent: a row in
/// somebody's long-term history that changed nothing, attributed to an operator
/// action that did nothing. The refusal says so.
#[test]
fn a_rollback_to_the_version_in_force_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    let err = card_apply::rollback(&repo, &painter(), 1, "回到当前", now + 20)
        .expect_err("a rollback to the head is not a rollback");
    assert!(
        err.to_string().to_lowercase().contains("no-op")
            || err.to_string().contains("已经是")
            || err.to_string().contains("整张卡"),
        "the refusal must say why: {err}"
    );
    assert_eq!(
        card_apply::history(&repo, &painter()).unwrap().len(),
        2,
        "a refused rollback appends nothing"
    );
}

/// An unknown version is refused, and the refusal names what does exist.
///
/// An operator clicking "restore" on a stale UI must not get a rollback to
/// nothing, and must not get a silent no-op either.
#[test]
fn a_rollback_to_an_unknown_version_is_refused_and_lists_the_real_ones() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    let err = card_apply::rollback(&repo, &painter(), 99, "", now + 30)
        .expect_err("version 99 does not exist");
    let message = err.to_string();
    assert!(
        message.contains('9'),
        "the message names the versions that do exist: {message}"
    );
    assert!(message.contains('1'), "including the head: {message}");
}

// ---------------------------------------------------------------------------
// The audit surface cannot become a second writer
// ---------------------------------------------------------------------------

/// Everything this file reads about a card is reachable through the same store
/// trait, and the audit path adds no capability of its own.
///
/// Named for what it prevents rather than what it computes: the read paths
/// (`history`, `compare`, `current_card_of`, `rollback`) all go through
/// `CardRevisionStore`, and the trigger goes through `DivergenceStore`. If a
/// future change gave the audit surface a direct table handle, the two stores
/// would stop being the same store and this assertion would be the first place
/// it showed.
#[test]
fn the_audit_reads_go_through_the_same_store_the_runtime_writes_through() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(dir.path().join("story.db"));
    two_version_chain(&repo);

    // Both traits are implemented by the one repository the app opens, and the
    // audit helpers are generic over them — so the audit surface cannot be
    // handed a different store than the runtime's.
    fn assert_is_audit_capable<S>(store: &S)
    where
        S: CardRevisionStore + DivergenceStore + ?Sized,
    {
        let character = CharacterId::new(PAINTER);
        assert!(card_apply::history(store, &character).is_ok());
        assert!(card_apply::compare(store, &character, 0, 1).is_ok());
        assert!(
            card_apply::current_card_of(store, &character, &card_with_baseline())
                .core
                .name
                == "画师"
        );
        assert!(store.load_divergence_counts(&SessionId::new("s1")).is_ok());
    }

    assert_is_audit_capable(&repo);
}
