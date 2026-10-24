//! Editing a line: what gets cancelled, and what already happened (#55).
//!
//! # The requirement, in the owner's words
//!
//! > 我们修改了 A 角色的台词，假如发现还没有完全被写入记忆，我们就需要把原有
//! > 请求紧急修改，如果已经请求发出去了（哪怕后来这个请求失败了），那就告诉
//! > 用户大概是这条请求以发送，但是涉及到的对话被修改，角色可能产生状态和记忆
//! > 上的偏移，让用户注意。
//!
//! The first half is `supersede_jobs_depending_on`, which already existed: it
//! cancels pending / running / failed / finished-but-unapplied work and the
//! caller re-queues replacements. The second half is what this file covers —
//! the jobs whose result **already went into the world**. They cannot be
//! cancelled, and the user has to be told.
//!
//! # The line between the two halves
//!
//! The queue records two separate facts: `status` says the lane finished the
//! work, `consumed_at` says the result was applied. `done` + `consumed_at IS
//! NOT NULL` is therefore "this really happened". Everything else is "this can
//! still be stopped":
//!
//! | status            | consumed_at | what it means                       |
//! |-------------------|-------------|-------------------------------------|
//! | pending           | —           | queued, not started → cancel        |
//! | running           | —           | in flight, result will be discarded |
//! | failed            | —           | parked, will never retry → cancel   |
//! | done              | NULL        | computed but not applied → cancel   |
//! | done              | set         | **applied → report, never rewrite** |
//!
//! Testing only the first column would have let the report half be a no-op.

use dio_bg_queue::{JobKind, Queue, QueueConfig, TURN_DEPENDENCY_FIELD};

fn queue() -> (Queue, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let q = Queue::open(QueueConfig {
        db_path: path,
        ..Default::default()
    })
    .expect("queue opens");
    (q, dir)
}

/// Submit one job that declares a dependency on `turn`.
fn submit_depending_on(queue: &mut Queue, kind: JobKind, turn: &str) -> String {
    queue
        .submit(
            kind,
            serde_json::json!({
                "session_id": "story_00000001",
                "character_id": "char_00000001",
                TURN_DEPENDENCY_FIELD: [turn],
            }),
            None,
        )
        .expect("submit")
}

/// Drive a job all the way to "really happened": applied and consumed.
fn settle_as_landed(queue: &mut Queue, job: &str) {
    queue.fetch_next().expect("fetch").expect("job");
    queue.mark_done(job).expect("done");
    queue.mark_consumed(job).expect("consumed");
}

#[test]
fn a_pending_job_is_cancelled_not_reported() {
    let (mut q, _dir) = queue();
    let job = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert_eq!(outcome.superseded.len(), 1, "the pending job was cancelled");
    assert_eq!(outcome.superseded[0].id, job);
    assert!(
        !outcome.has_landed_dependents(),
        "nothing has happened yet, so there is nothing to warn about"
    );
}

#[test]
fn a_landed_job_is_reported_not_cancelled() {
    let (mut q, _dir) = queue();
    let job = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");
    settle_as_landed(&mut q, &job);

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert!(
        outcome.superseded.is_empty(),
        "a result that already landed must not be rewritten"
    );
    assert_eq!(
        outcome.already_landed.len(),
        1,
        "but it must be reported: the user has to know the memory is now\
         built on text that changed"
    );
    assert_eq!(outcome.already_landed[0].id, job);
    assert!(outcome.has_landed_dependents());
}

/// `done` without `consumed_at` is **not** landed: the result exists but the
/// world never received it. Cancelling it is correct (and is exactly the race
/// `mark_result_discarded` exists for).
#[test]
fn done_but_not_consumed_is_cancelled_not_reported() {
    let (mut q, _dir) = queue();
    let job = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");
    q.fetch_next().expect("fetch").expect("job");
    q.mark_done(&job).expect("done");
    // deliberately NOT consumed

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert_eq!(
        outcome.superseded.len(),
        1,
        "computed-but-not-applied work is still stoppable"
    );
    assert!(
        !outcome.has_landed_dependents(),
        "it never reached the world, so there is nothing to warn about"
    );
}

/// A failed job is still "can be stopped" — the owner's words include
/// 「哪怕后来这个请求失败了」on the *cancelled* side, not the report side.
#[test]
fn a_failed_job_is_cancelled_not_reported() {
    let (mut q, _dir) = queue();
    let job = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");
    q.fetch_next().expect("fetch").expect("job");
    q.mark_failed(&job, "timeout").expect("failed");

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert_eq!(outcome.superseded.len(), 1, "parked work is cancelled");
    assert!(
        !outcome.has_landed_dependents(),
        "a failed request never landed anything"
    );
}

/// Both halves in one edit: one job cancelled, one reported.
#[test]
fn one_edit_can_cancel_some_work_and_report_other_work() {
    let (mut q, _dir) = queue();
    let landed = submit_depending_on(&mut q, JobKind::WriteLlm, "turn_1");
    // Settle the FIRST job, then queue a second one.
    settle_as_landed(&mut q, &landed);
    let pending = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert_eq!(outcome.superseded.len(), 1);
    assert_eq!(outcome.superseded[0].id, pending);
    assert_eq!(outcome.already_landed.len(), 1);
    assert_eq!(outcome.already_landed[0].id, landed);
}

/// A landed job that does **not** depend on the edited turn is untouched.
///
/// The join is on `depends_on_turns`; getting this wrong (e.g. reporting every
/// landed job in the file) would warn the user about work unrelated to their
/// edit, and a warning that fires when nothing is wrong trains people to
/// ignore it.
#[test]
fn a_landed_job_for_a_different_turn_is_not_reported() {
    let (mut q, _dir) = queue();
    let other = submit_depending_on(&mut q, JobKind::WriteLlm, "turn_other");
    settle_as_landed(&mut q, &other);

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert!(
        outcome.already_landed.is_empty(),
        "work that rested on a different turn must not be reported"
    );
}

/// A landed job with no recorded dependency is not reported either.
///
/// `depends_on_turns` absent means the writer recorded nothing, which is not
/// the same as "it depended on this turn". The join already handles that
/// (`json_each` over a missing key yields no rows), and this pins it so a
/// future rewrite that reads the payload differently cannot start reporting
/// every settled job in the queue.
#[test]
fn a_landed_job_with_no_dependency_is_not_reported() {
    let (mut q, _dir) = queue();
    let job = q
        .submit(
            JobKind::WriteLlm,
            serde_json::json!({"session_id": "story_00000001"}),
            None,
        )
        .expect("submit");
    settle_as_landed(&mut q, &job);

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    assert!(outcome.already_landed.is_empty());
    assert!(outcome.superseded.is_empty());
}

/// Two landed jobs on the same turn are both reported, once each.
#[test]
fn several_landed_jobs_are_all_reported() {
    let (mut q, _dir) = queue();
    let a = submit_depending_on(&mut q, JobKind::WriteLlm, "turn_1");
    settle_as_landed(&mut q, &a);
    let b = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");
    settle_as_landed(&mut q, &b);

    let outcome = q
        .supersede_jobs_depending_on(&["turn_1".to_string()])
        .expect("supersede");

    let mut ids: Vec<&str> = outcome
        .already_landed
        .iter()
        .map(|j| j.id.as_str())
        .collect();
    ids.sort_unstable();
    let mut expected = vec![a.as_str(), b.as_str()];
    expected.sort_unstable();
    assert_eq!(ids, expected, "both landed jobs, no duplicates");
}

/// An empty edit reports nothing and cancels nothing.
#[test]
fn an_empty_turn_list_does_nothing() {
    let (mut q, _dir) = queue();
    let job = submit_depending_on(&mut q, JobKind::StateLlm, "turn_1");
    settle_as_landed(&mut q, &job);

    let outcome = q.supersede_jobs_depending_on(&[]).expect("supersede");
    assert!(outcome.superseded.is_empty());
    assert!(outcome.already_landed.is_empty());
}
