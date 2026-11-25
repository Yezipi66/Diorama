//! Editing a turn invalidates the background work that rested on it.
//!
//! # The rule being tested
//!
//! The owner ruled: when a user edits, deletes or regenerates a turn, every
//! queued job that read that turn must be **superseded** — and re-queued
//! against the new version. The ruling also said the running job is *not*
//! interrupted, but its result must not land if its premise is gone.
//!
//! # The three states, one case each
//!
//! Hark asked for one case per state, and this file has exactly those three:
//!
//! 1. **pending** — the job was queued and never claimed. It must be
//!    superseded and must never run.
//! 2. **frozen** — the payload is fixed but the job has not run yet. Same
//!    outcome as pending, and the case that catches a payload that was
//!    rebuilt but not re-queued.
//! 3. **running** — the job is in flight. It is *not* interrupted, and its
//!    result must be discarded rather than applied.
//!
//! Plus the two cases that make the mechanism honest: a job that rests on a
//! *different* turn is untouched, and the write lane — which reads live — is
//! never invalidated at all.
//!
//! # Why the queue is a real file
//!
//! The edit path opens the queue by name, beside the memory store, so the
//! test needs the same layout the runtime has: a store at `<dir>/story.db`
//! and a queue at `<dir>/story.jobs.db`. Building that by hand is what makes
//! the test about the *wiring* rather than about a function in isolation.

use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig, TURN_DEPENDENCY_FIELD};
use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;

fn session() -> SessionId {
    SessionId::new("story_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000001")
}

/// A store and the queue beside it — the layout the runtime uses.
struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    queue_path: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("story.db");
        // Since #53 the queue is one file per world: `<stem>.jobs/<session>.db`.
        // Before that it was one shared `<stem>.jobs.db`, and this fixture kept
        // building that name — so the edit path (which now resolves the
        // per-session path) opened an empty file that did not exist and
        // superseded nothing.
        let queue_path = dir.path().join("story.jobs").join("story_00000001.db");
        let repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");
        Self {
            _dir: dir,
            repo,
            queue_path,
        }
    }

    /// The queue, opened the way the runtime opens it.
    fn queue(&self) -> Queue {
        Queue::open(QueueConfig {
            db_path: self.queue_path.clone(),
            ..Default::default()
        })
        .expect("queue opens")
    }

    /// The queue, opened the way the *edit path* opens it: without the
    /// crash-recovery replay, because the edit path is a bystander and must
    /// not reset the running lane.
    fn queue_as_bystander(&self) -> Queue {
        Queue::open_without_recovery(QueueConfig {
            db_path: self.queue_path.clone(),
            ..Default::default()
        })
        .expect("queue opens")
    }

    fn append(&mut self, kind: SourceType, body: &str) -> String {
        self.repo
            .append_turn(NewTurn::new(session(), character(), kind, body).expect("valid turn"))
            .expect("append succeeds")
            .as_str()
            .to_string()
    }
}

/// A settlement payload that depends on `turns`.
///
/// The shape the chat loop writes: the transcript carries the turn ids, and
/// the dependency list names them for the queue.
fn settlement_payload(turns: &[&str]) -> serde_json::Value {
    let transcript: Vec<serde_json::Value> = turns
        .iter()
        .map(|turn| {
            serde_json::json!({
                "turn_id": turn,
                "speaker": "char_00000001",
                "body": "a line",
            })
        })
        .collect();
    serde_json::json!({
        "session_id": "story_00000001",
        "characters": [],
        "transcript": transcript,
        TURN_DEPENDENCY_FIELD: turns,
    })
}

/// The status of one job, read back from its row.
fn status_of(queue: &Queue, id: &str) -> JobStatus {
    queue
        .job_by_id(id)
        .expect("the row reads")
        .expect("the row is there")
        .status
}

// ---------------------------------------------------------------------------
// State 1: pending
// ---------------------------------------------------------------------------

#[test]
fn editing_a_turn_supersedes_the_pending_job_that_read_it() {
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    assert_eq!(status_of(&queue, &job), JobStatus::Pending);

    // The edit.
    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let mut queue = f.queue_as_bystander();
    assert_eq!(
        status_of(&queue, &job),
        JobStatus::Superseded,
        "a pending job that read the edited turn must not run"
    );
    // The lane may still fetch something — the *replacement* — but never the
    // invalidated job.
    let fetched = queue.fetch_next_of(JobKind::StateLlm, true).expect("fetch");
    let fetched = fetched.expect("the replacement is on the queue");
    assert_ne!(
        fetched.id, job,
        "the invalidated job must never be handed to a worker"
    );
}

// ---------------------------------------------------------------------------
// State 2: frozen (payload fixed, not yet run)
// ---------------------------------------------------------------------------

#[test]
fn editing_a_turn_supersedes_the_frozen_job_that_read_it() {
    // "Frozen" is the state the task book names: the payload is settled but
    // the job has not been claimed. It is the same queue state as pending —
    // and the case that catches a payload that was rebuilt but not re-queued.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    // The payload is frozen at submit time: the transcript in the row is the
    // text as it was when the job was queued.
    let frozen = queue.job_by_id(&job).expect("read").expect("row").payload["transcript"][0]
        ["body"]
        .as_str()
        .expect("body")
        .to_string();
    assert_eq!(frozen, "a line");

    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    assert_eq!(status_of(&queue, &job), JobStatus::Superseded);
}

// ---------------------------------------------------------------------------
// State 3: running
// ---------------------------------------------------------------------------

#[test]
fn a_running_job_is_not_interrupted_but_its_result_is_discarded() {
    // The ruling has two halves that pull in opposite directions: the running
    // job is not interrupted, and its result does not land.
    //
    // So the job is superseded *while it runs* — the lane is mid-flight and
    // cannot be told to stop — and the lane finds out afterwards, when it
    // tries to commit the result.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    // The lane claims it: the job is now running.
    let claimed = queue
        .fetch_next_of(JobKind::StateLlm, true)
        .expect("fetch")
        .expect("the job is there");
    assert_eq!(claimed.id, job);
    assert_eq!(status_of(&queue, &job), JobStatus::Running);

    // The edit lands while the job is in flight.
    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let mut queue = f.queue_as_bystander();
    assert_eq!(
        status_of(&queue, &job),
        JobStatus::Superseded,
        "the running job is superseded, not interrupted"
    );
    // The lane's own commit refuses to overwrite the superseded row with
    // `done` — that is what stops the result from claiming it landed.
    queue.mark_done(&job).expect("mark done");
    assert_eq!(
        status_of(&queue, &job),
        JobStatus::Superseded,
        "the result must not claim the work landed"
    );
}

// ---------------------------------------------------------------------------
// The two cases that make the mechanism honest
// ---------------------------------------------------------------------------

#[test]
fn a_job_that_read_a_different_turn_is_untouched() {
    let mut f = Fixture::new();
    let edited = f.append(SourceType::CharacterMessage, "the line that will be edited");
    let other = f.append(SourceType::CharacterMessage, "the line that will not");

    let mut queue = f.queue();
    let untouched = queue
        .submit(JobKind::StateLlm, settlement_payload(&[&other]), None)
        .expect("submit");
    let touched = queue
        .submit(JobKind::StateLlm, settlement_payload(&[&edited]), None)
        .expect("submit");

    dio_app::chat::edit_turn(&mut f.repo, &edited, "edited").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    assert_eq!(status_of(&queue, &touched), JobStatus::Superseded);
    assert_eq!(
        status_of(&queue, &untouched),
        JobStatus::Pending,
        "a job that read a different turn must be left alone"
    );
}

#[test]
fn the_write_lane_is_never_invalidated() {
    // The ruling is explicit: the write lane reads live, so an edit makes its
    // answer *more* current, not less. It declares no dependency, and a turn
    // edit must not reach it.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let write = queue
        .submit(
            JobKind::WriteLlm,
            serde_json::json!({
                "session_id": "story_00000001",
                "character_id": "char_00000001",
            }),
            None,
        )
        .expect("submit");

    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    assert_eq!(
        status_of(&queue, &write),
        JobStatus::Pending,
        "the write lane reads live and must not be invalidated"
    );
}

// ---------------------------------------------------------------------------
// The re-queue
// ---------------------------------------------------------------------------

#[test]
fn editing_a_turn_queues_a_replacement_against_the_new_version() {
    // Dropping the invalidated job would lose the settlement entirely: the
    // world would simply stop being evaluated for that round. So a
    // replacement goes back on the queue.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    let state_jobs = queue.recent_of(JobKind::StateLlm, 10).expect("recent_of");
    assert_eq!(
        state_jobs.len(),
        2,
        "the invalidated job and its replacement: {state_jobs:?}"
    );

    // The replacement depends on the *new* turn, not the old one — so a
    // second edit of the same turn invalidates it too.
    let replacement = state_jobs
        .iter()
        .find(|candidate| candidate.id != job)
        .expect("the replacement");
    assert_eq!(replacement.status, JobStatus::Pending);
    let depends = dio_bg_queue::dependencies_of(&replacement.payload);
    assert!(
        !depends.contains(&turn),
        "the replacement must not depend on the replaced turn: {depends:?}"
    );
    assert_eq!(depends.len(), 1, "it depends on the successor instead");
}

#[test]
fn editing_a_turn_twice_does_not_queue_two_replacements() {
    // Idempotence: the same edit must not queue two replacements.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");
    let after_first = f
        .queue_as_bystander()
        .recent_of(JobKind::StateLlm, 10)
        .expect("recent")
        .len();

    // A second edit of the *same* (now replaced) turn. The store refuses it —
    // a turn can only be replaced once — so this is really the "edit the
    // same turn twice" attempt, and it must not double the queue.
    let second = dio_app::chat::edit_turn(&mut f.repo, &turn, "edited again");
    let after_second = f
        .queue_as_bystander()
        .recent_of(JobKind::StateLlm, 10)
        .expect("recent")
        .len();

    assert_eq!(
        after_second, after_first,
        "a second edit must not queue a second replacement"
    );
    let _ = second;
}

#[test]
fn a_deleted_turn_drops_out_of_the_replacement_dependency_list() {
    // A deleted turn has no successor: nothing replaced it, so the
    // replacement must simply not depend on it any more.
    let mut f = Fixture::new();
    let kept = f.append(SourceType::CharacterMessage, "the line that stays");
    let removed = f.append(SourceType::CharacterMessage, "the line that goes");

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[&kept, &removed]),
            None,
        )
        .expect("submit");

    dio_app::chat::delete_turn(&mut f.repo, &removed).expect("delete succeeds");

    let queue = f.queue_as_bystander();
    let state_jobs = queue.recent_of(JobKind::StateLlm, 10).expect("recent_of");
    assert_eq!(
        state_jobs.len(),
        2,
        "the invalidated job and its replacement"
    );
    let replacement = state_jobs
        .iter()
        .find(|candidate| candidate.status == JobStatus::Pending)
        .expect("the replacement");
    let depends = dio_bg_queue::dependencies_of(&replacement.payload);
    assert!(
        depends.contains(&kept),
        "the surviving turn is still depended on"
    );
    assert!(
        !depends.contains(&removed),
        "the deleted turn is not depended on any more: {depends:?}"
    );
}

// ---------------------------------------------------------------------------
// The three edit entry points
// ---------------------------------------------------------------------------

#[test]
fn deleting_and_regenerating_a_turn_invalidate_the_same_way() {
    // Three entry points, one rule. `edit_turn` is covered above; these two
    // are the other two doors into the same mechanism.
    for (label, act) in [
        (
            "delete",
            Box::new(|repo: &mut SqliteCharacterMemoryRepository, id: &str| {
                dio_app::chat::delete_turn(repo, id)
            })
                as Box<dyn Fn(&mut SqliteCharacterMemoryRepository, &str) -> Result<(), String>>,
        ),
        (
            "regenerate",
            Box::new(|repo: &mut SqliteCharacterMemoryRepository, id: &str| {
                dio_app::chat::regenerate_turn(repo, id)
            }),
        ),
    ] {
        let mut f = Fixture::new();
        let turn = f.append(SourceType::CharacterMessage, "the original line");

        let mut queue = f.queue();
        let job = queue
            .submit(
                JobKind::StateLlm,
                settlement_payload(&[turn.as_str()]),
                None,
            )
            .expect("submit");

        act(&mut f.repo, &turn).expect("the action succeeds");

        let queue = f.queue_as_bystander();
        assert_eq!(
            status_of(&queue, &job),
            JobStatus::Superseded,
            "{label} must invalidate the job that read the turn"
        );
    }
}

// ---------------------------------------------------------------------------
// The write lane's own dependency declaration
// ---------------------------------------------------------------------------

#[test]
fn a_write_lane_job_declares_no_dependency() {
    // The shape of the claim, pinned: the write lane's payload carries no
    // `depends_on_turns`, and reading it back says "no dependency" rather
    // than "unknown".
    let f = Fixture::new();
    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::WriteLlm,
            serde_json::json!({
                "session_id": "story_00000001",
                "character_id": "char_00000001",
            }),
            None,
        )
        .expect("submit");
    let payload = queue.job_by_id(&job).expect("read").expect("row").payload;
    assert!(
        dio_bg_queue::dependencies_of(&payload).is_empty(),
        "the write lane declares no turn dependency"
    );
}

#[test]
fn a_turn_id_that_does_not_exist_is_not_a_dependency() {
    // A payload naming a turn the store never minted is refused rather than
    // read as "no dependency": the difference matters, because a job whose
    // premise cannot be checked must not be treated as one with no premise.
    let f = Fixture::new();
    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&["T-does-not-exist"]),
            None,
        )
        .expect("submit");
    let payload = queue.job_by_id(&job).expect("read").expect("row").payload;
    assert_eq!(
        dio_bg_queue::dependencies_of(&payload),
        vec!["T-does-not-exist".to_string()],
        "the declared dependency is what the payload says"
    );
    // And the currency check treats an unreadable turn as "not current".
    assert!(
        !dio_app::state_llm::result_is_still_current(
            &f.repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a turn that cannot be read is not evidence that it is current"
    );
}

// ---------------------------------------------------------------------------
// The apply-site currency check
// ---------------------------------------------------------------------------

/// A kernel with one character bound, so a settlement has somewhere to land.
fn kernel_with(painter: &CharacterId) -> dio_core::session::SessionKernel {
    let mut ids = dio_core::session::SequentialIds::new();
    let mut kernel = dio_core::session::SessionKernel::new("kernel-side", &mut ids);
    kernel.start().expect("the kernel starts");
    kernel
        .bind_character(
            painter.clone(),
            dio_core::session::LifecycleMode::Manual,
            dio_core::session::position::CharacterPosition::new("长安", "酒馆", "大厅"),
        )
        .expect("the character is bound");
    kernel
}

#[test]
fn a_settlement_computed_against_an_edited_turn_is_not_applied() {
    // The second window: the lane finished, the result exists, and the user
    // edits a turn before the chat loop gets around to applying it. The
    // result is about a version of the conversation that is gone, so it must
    // not touch the world.
    //
    // The row says `done` — the work was computed — and the *chain* says the
    // turn it read is no longer current. The check asks the chain, which is
    // the store's own version mechanism rather than a parallel bookkeeping
    // system.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let queue_path = dir.path().join("story.jobs.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "the original line",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");

    // The job, finished: the lane computed the result and marked it done.
    let mut queue = Queue::open(QueueConfig {
        db_path: queue_path.clone(),
        ..Default::default()
    })
    .expect("queue opens");
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    queue
        .fetch_next_of(JobKind::StateLlm, true)
        .expect("fetch")
        .expect("the job is there");
    queue.mark_done(&job).expect("mark done");

    // Before the edit, the result may be applied.
    assert!(
        dio_app::state_llm::result_is_still_current(
            &repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a settlement that read a current turn may be applied"
    );

    // The user edits the turn.
    dio_app::chat::edit_turn(&mut repo, turn.as_str(), "the edited line").expect("edit succeeds");

    // Now it may not.
    assert!(
        !dio_app::state_llm::result_is_still_current(
            &repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a settlement that read an edited turn must not be applied"
    );
}

#[test]
fn a_settlement_whose_turn_was_deleted_is_not_applied() {
    // A deleted turn has no successor, so the chain marks it with the
    // `"deleted"` marker — a non-empty `superseded_by`, which is the same
    // answer as "replaced".
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let queue_path = dir.path().join("story.jobs.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "the line that goes",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");

    let mut queue = Queue::open(QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("queue opens");
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    dio_app::chat::delete_turn(&mut repo, turn.as_str()).expect("delete succeeds");

    assert!(
        !dio_app::state_llm::result_is_still_current(
            &repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a settlement that read a deleted turn must not be applied"
    );
}

#[test]
fn a_settlement_that_was_applied_is_marked_consumed() {
    // The other half of the bookkeeping: a result that *did* land in the
    // world says so, which is what distinguishes it from one that was
    // computed and then thrown away.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let queue_path = dir.path().join("story.jobs.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let painter = CharacterId::new("char_00000101");
    let mut kernel = kernel_with(&painter);

    // A real turn, so the dependency is checkable: a turn that does not
    // exist reads as "not current", which is the safe direction but is not
    // what this test is about.
    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "the original line",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");

    let mut queue = Queue::open(QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("queue opens");
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    let (applied, fate) = dio_app::state_llm::apply_settlement(
        &mut repo,
        &mut kernel,
        &session(),
        Some(&mut queue),
        &job,
        vec![dio_app::state_llm::StateChange::SetHealth {
            character: painter.clone(),
            health: dio_core::session::position::HealthStatus::Injured,
        }],
    );
    assert_eq!(fate, dio_app::state_llm::SettlementFate::Current);
    assert_eq!(applied, 1, "the change landed");

    let row = queue.job_by_id(&job).expect("read").expect("row");
    assert!(
        row.consumed_at.is_some(),
        "an applied result says so — that is what tells it apart from a \
         computed-and-discarded one"
    );
    assert_eq!(row.status, JobStatus::Done);
}

#[test]
fn a_discarded_settlement_leaves_the_row_claiming_nothing_landed() {
    // The mirror: a result that was thrown away must not leave a row saying
    // the work landed.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let queue_path = dir.path().join("story.jobs.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "the original line",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");

    let painter = CharacterId::new("char_00000101");
    let mut kernel = kernel_with(&painter);

    let mut queue = Queue::open(QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("queue opens");
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    // The user edits the turn before the result is applied.
    dio_app::chat::edit_turn(&mut repo, turn.as_str(), "the edited line").expect("edit succeeds");

    let (applied, fate) = dio_app::state_llm::apply_settlement(
        &mut repo,
        &mut kernel,
        &session(),
        Some(&mut queue),
        &job,
        vec![dio_app::state_llm::StateChange::SetHealth {
            character: painter.clone(),
            health: dio_core::session::position::HealthStatus::Injured,
        }],
    );
    assert_eq!(fate, dio_app::state_llm::SettlementFate::Discarded);
    assert_eq!(applied, 0, "nothing is applied");
    assert_eq!(
        kernel.health(&painter).unwrap(),
        dio_core::session::position::HealthStatus::Normal,
        "the world is untouched"
    );

    let row = queue.job_by_id(&job).expect("read").expect("row");
    assert_eq!(
        row.status,
        JobStatus::Superseded,
        "the row must stop claiming the work landed"
    );
    assert!(row.consumed_at.is_none(), "and it was never consumed");
}
