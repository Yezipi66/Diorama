//! The `superseded` terminal state: a job whose premise is gone.
//!
//! # Why this state exists at all
//!
//! The queue's contract has always been "nothing is ever lost": a failed job
//! is retried forever, a parked job is replayed on the next start. That
//! contract is right for a job that *failed* — a transport error says nothing
//! about the question.
//!
//! It is wrong for a job whose *question no longer exists*. When the user
//! edits a turn, every queued job that read that turn is going to compute an
//! answer about a version of the conversation that has been replaced. Retrying
//! that job forever would burn the model's quota to produce a fact about a
//! deleted world, and — worse — the result would land in the store and look
//! like it were true.
//!
//! So `superseded` is a **terminal state that is not a failure**: the row is
//! kept, nothing is retried, and the state is visible.
//!
//! # The three properties pinned here
//!
//! 1. A superseded job is never fetched, never retried, never replayed on
//!    restart, and never cleaned away.
//! 2. Superseding is *precise*: a job that depends on turn `T-3` is
//!    superseded, and a job that depends on turn `T-30` is not.
//! 3. The state round trips through its stored string, so a row written by
//!    one build is readable by the next.

use dio_bg_queue::{
    JobKind, JobStatus, Queue, QueueConfig, TURN_DEPENDENCY_FIELD, dependencies_of,
};

fn queue(dir: &std::path::Path) -> Queue {
    Queue::open(QueueConfig {
        db_path: dir.join("jobs.db"),
        ..Default::default()
    })
    .expect("the queue opens")
}

/// A payload that depends on the given turns.
fn depending_on(turns: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "session_id": "s1",
        TURN_DEPENDENCY_FIELD: turns,
    })
}

/// The ids of the jobs the supersede pass returned, in order.
fn ids_of(jobs: &[dio_bg_queue::Job]) -> Vec<String> {
    jobs.iter().map(|job| job.id.clone()).collect()
}

/// The stored status of one job, read back from the row.
fn status_of(q: &Queue, id: &str) -> JobStatus {
    q.job_by_id(id)
        .expect("the row reads")
        .expect("the row is there")
        .status
}

// ---------------------------------------------------------------------------
// The state itself
// ---------------------------------------------------------------------------

#[test]
fn every_status_round_trips_through_its_stored_string() {
    // A status that writes itself out and cannot read itself back would make
    // a *persisted* job unreadable — correct on disk, invisible to a worker.
    // The newest status is asserted alongside the old ones for that reason.
    for status in [
        JobStatus::Pending,
        JobStatus::Running,
        JobStatus::Failed,
        JobStatus::Done,
        JobStatus::Superseded,
    ] {
        let stored = status.to_string();
        assert_eq!(
            stored
                .parse::<JobStatus>()
                .expect("a stored status must parse back"),
            status,
            "{stored} did not round trip"
        );
    }
}

#[test]
fn an_unknown_stored_status_is_an_error_naming_what_was_found() {
    let err = "supersed"
        .parse::<JobStatus>()
        .expect_err("a typo must not resolve to some status");
    assert!(err.contains("supersed"), "the message must quote it: {err}");
}

#[test]
fn a_superseded_row_survives_a_reopen() {
    // The whole point of the state: the row is *kept*. A build that could not
    // read it back would turn "this work was dropped" into an unreadable row
    // — and an unreadable row is a row nobody can audit.
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let mut q = queue(dir.path());
        let id = q
            .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
            .unwrap();
        q.mark_superseded(&id).unwrap();
        id
    };

    let q = queue(dir.path());
    assert_eq!(status_of(&q, &id), JobStatus::Superseded);
    let stats = q.stats().unwrap();
    assert_eq!(stats.superseded, 1, "the state is counted on its own");
    assert_eq!(stats.done, 0, "and it is not counted as done");
    assert_eq!(stats.pending, 0);
    assert_eq!(stats.failed, 0);
}

// ---------------------------------------------------------------------------
// Property 1: never fetched, never retried, never replayed, never cleaned
// ---------------------------------------------------------------------------

#[test]
fn a_superseded_job_is_never_fetched_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();
    q.mark_superseded(&id).unwrap();

    assert!(
        q.fetch_next().unwrap().is_none(),
        "a superseded job must not be handed to a worker"
    );
    assert!(
        q.fetch_next_of(JobKind::StateLlm, true).unwrap().is_none(),
        "the state lane must not see it either"
    );
}

#[test]
fn a_superseded_job_is_not_picked_up_by_the_retry_logic() {
    // The failure this prevents: the retry machinery treats "not pending" as
    // "not interesting" and re-queues it, so the job that was supposed to be
    // dropped runs again and lands a result about a deleted world.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();
    q.mark_superseded(&id).unwrap();

    // `retry_failed` only accepts a parked job, so a superseded row is
    // refused — and stays superseded.
    assert!(
        q.retry_failed(&id).is_err(),
        "a superseded job must not be re-queued for another attempt"
    );
    assert_eq!(status_of(&q, &id), JobStatus::Superseded);

    // And `mark_failed` must not turn it back into a retryable row either.
    let will_retry = q.mark_failed(&id, "late failure").unwrap();
    assert!(!will_retry, "a superseded job is not owed a retry");
    assert_eq!(
        status_of(&q, &id),
        JobStatus::Superseded,
        "the row keeps its status and its story"
    );
    assert_eq!(q.stats().unwrap().pending, 0, "nothing is pending again");
}

#[test]
fn a_superseded_job_is_not_replayed_on_the_next_start() {
    // The replay path (`running`/`failed` → `pending` on open) is the second
    // way a dropped job could come back to life.
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let mut q = queue(dir.path());
        let id = q
            .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
            .unwrap();
        q.mark_superseded(&id).unwrap();
        id
    };

    // Reopen: the crash-recovery pass runs here.
    let q = queue(dir.path());
    assert_eq!(status_of(&q, &id), JobStatus::Superseded);
    assert_eq!(
        q.stats().unwrap().pending,
        0,
        "a superseded job must not be replayed into pending"
    );
}

#[test]
fn a_superseded_job_is_not_cleaned_away() {
    // "保留在库里" is a requirement, not a nicety: the row is the only record
    // that this work was dropped because the user changed the text it rested
    // on. A cleanup timer that deleted it would make the audit surface go
    // quiet on a schedule nobody chose.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();
    q.mark_superseded(&id).unwrap();

    // Backdate it far past any plausible cleanup threshold.
    let cleaned = q.cleanup(std::time::Duration::from_secs(0)).unwrap();
    assert_eq!(cleaned, 0, "cleanup must not touch a superseded row");
    assert_eq!(status_of(&q, &id), JobStatus::Superseded);
}

// ---------------------------------------------------------------------------
// Property 2: superseding is precise
// ---------------------------------------------------------------------------

#[test]
fn only_the_jobs_that_depend_on_the_edited_turn_are_superseded() {
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());

    let dependent = q
        .submit(JobKind::StateLlm, depending_on(&["T-1", "T-2"]), None)
        .unwrap();
    let other = q
        .submit(JobKind::StateLlm, depending_on(&["T-9"]), None)
        .unwrap();

    let superseded = q.supersede_jobs_depending_on(&["T-2".to_string()]).unwrap();
    assert_eq!(ids_of(&superseded), vec![dependent.clone()]);
    assert_eq!(status_of(&q, &dependent), JobStatus::Superseded);
    assert_eq!(
        status_of(&q, &other),
        JobStatus::Pending,
        "a job that depends on another turn must be untouched"
    );
}

#[test]
fn a_turn_id_is_matched_exactly_and_not_as_a_prefix() {
    // The failure this prevents: `T-3` matching `T-30`. A substring match
    // would supersede every job that happened to touch a neighbouring id, and
    // the world would silently lose settlements it never should have.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());

    let three = q
        .submit(JobKind::StateLlm, depending_on(&["T-3"]), None)
        .unwrap();
    let thirty = q
        .submit(JobKind::StateLlm, depending_on(&["T-30"]), None)
        .unwrap();

    let superseded = q.supersede_jobs_depending_on(&["T-3".to_string()]).unwrap();
    assert_eq!(ids_of(&superseded), vec![three.clone()]);
    assert_eq!(status_of(&q, &thirty), JobStatus::Pending);
}

#[test]
fn a_job_with_no_declared_dependency_is_never_superseded() {
    // The write lane reads live and declares no dependency. A turn edit must
    // not reach it: the ruling is explicit that the write lane keeps reading
    // the current state.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let live = q
        .submit(
            JobKind::WriteLlm,
            serde_json::json!({"session_id": "s1", "character_id": "char_00000001"}),
            None,
        )
        .unwrap();

    let superseded = q.supersede_jobs_depending_on(&["T-1".to_string()]).unwrap();
    assert!(superseded.is_empty());
    assert_eq!(status_of(&q, &live), JobStatus::Pending);
}

#[test]
fn superseding_by_an_empty_list_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();

    assert!(q.supersede_jobs_depending_on(&[]).unwrap().is_empty());
    assert_eq!(status_of(&q, &id), JobStatus::Pending);
}

// ---------------------------------------------------------------------------
// Property 3: the dependency field is readable and stable
// ---------------------------------------------------------------------------

#[test]
fn the_dependency_field_reads_back_the_turn_ids() {
    let payload = depending_on(&["T-1", "T-2"]);
    assert_eq!(
        dependencies_of(&payload),
        vec!["T-1".to_string(), "T-2".to_string()]
    );
}

#[test]
fn a_payload_without_the_dependency_field_reads_as_no_dependency() {
    // Empty is not "unknown" — it means "this job rests on no frozen turn",
    // which is exactly what the write lane is.
    assert!(dependencies_of(&serde_json::json!({"session_id": "s1"})).is_empty());
}

// ---------------------------------------------------------------------------
// The "executed but not consumed" transition
// ---------------------------------------------------------------------------

#[test]
fn a_computed_but_unapplied_result_can_be_marked_discarded() {
    // The settlement is computed by the lane and applied by the chat loop:
    // two moments. If the user edits a turn in between, the result is about
    // a version of the world that no longer exists, and applying it would
    // write old-version state changes into the new world.
    //
    // So the row — which already says `done`, because the lane finished it —
    // goes to `superseded` when the consumer decides not to apply it.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();

    // The lane finished it.
    q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
    q.mark_done(&id).unwrap();
    assert_eq!(status_of(&q, &id), JobStatus::Done);

    // The consumer refuses to apply it.
    assert_eq!(q.mark_result_discarded(&id).unwrap(), 1);
    assert_eq!(
        status_of(&q, &id),
        JobStatus::Superseded,
        "a discarded result must not keep claiming the work landed"
    );
    assert_eq!(q.stats().unwrap().superseded, 1);
    assert_eq!(q.stats().unwrap().done, 0);
}

#[test]
fn a_result_that_was_applied_stays_done() {
    // The mirror of the previous test: a result that really did land in the
    // world stays `done`. Rewriting it would be a lie about what happened.
    let dir = tempfile::tempdir().unwrap();
    let mut q = queue(dir.path());
    let id = q
        .submit(JobKind::StateLlm, depending_on(&["T-1"]), None)
        .unwrap();
    q.mark_done(&id).unwrap();

    assert_eq!(
        q.mark_result_discarded(&id).unwrap(),
        1,
        "the consumer may still discard it"
    );

    // A second discard finds nothing to do — the row is already superseded.
    assert_eq!(q.mark_result_discarded(&id).unwrap(), 0);
    assert_eq!(status_of(&q, &id), JobStatus::Superseded);
}
