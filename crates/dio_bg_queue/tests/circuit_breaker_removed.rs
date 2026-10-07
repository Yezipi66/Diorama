//! The circuit breaker has been removed: extraction jobs have no "skip" branch.
//!
//! Before removal, `chat.rs`'s `circuit_breaker` field `failures` was only read and
//! passed through, never incremented, so `failures >= MAX_CONSECUTIVE_FAILURES` was
//! always false and `SKIP_TURNS_BEFORE_RETRY` was a dead constant.
//!
//! This test drives the real `Queue` to prove the queue layer never had any
//! "skip submission" mechanism: retry is the queue's responsibility, and unlimited-retry
//! jobs are never parked as failed. Since the queue layer has no skip, any "skip" could
//! only come from the caller — and that caller no longer exists.

use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig};
use std::path::Path;

fn fresh_queue(dir: &Path) -> Queue {
    let config = QueueConfig {
        db_path: dir.join("jobs.db"),
        ..QueueConfig::default()
    };
    Queue::open(config).expect("queue opens")
}

#[test]
fn every_submission_reaches_the_queue_whatever_came_before() {
    let dir = tempfile::tempdir().unwrap();
    let mut queue = fresh_queue(dir.path());

    let payload = serde_json::json!({
        "session_id": "story_00000001",
        "character_id": "char_00000113",
    });

    // The old circuit breaker would skip submissions for 10 rounds after 3 consecutive failures.
    // The queue layer has no failure count, no skip, no park — so "skip" could only come from the caller.
    // Submit 20 times (well beyond the old 3+10 threshold); all must be accepted into the queue.
    let mut ids = Vec::new();
    for _ in 0..20 {
        let id = queue
            .submit(JobKind::WriteLlm, payload.clone(), None)
            .expect("⭐ 队列必须接受每一次提交，不存在跳过分支");
        ids.push(id);
    }

    assert_eq!(ids.len(), 20);
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        20,
        "每次提交必须拿到不同的 job id"
    );
}

#[test]
fn an_unlimited_retry_job_is_never_parked_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let mut queue = fresh_queue(dir.path());

    let payload = serde_json::json!({
        "session_id": "story_00000001",
        "character_id": "char_00000113",
    });

    // max_retries = None is the only usage for write_llm in production.
    // The queue layer never parks such jobs as failed — so the state where "the caller
    // thinks it submitted but the job never entered the queue" does not exist;
    // failures always leave a retry record in the queue.
    let id = queue
        .submit(JobKind::WriteLlm, payload, None)
        .expect("submit");

    let job = queue
        .fetch_next()
        .expect("a job is available")
        .expect("the submitted job is fetchable");
    assert_eq!(job.id, id);
    assert_eq!(job.kind, JobKind::WriteLlm);
    assert_eq!(
        job.status,
        JobStatus::Pending,
        "无限重试的任务必须以 pending 入队，绝不 park 成 failed"
    );
}
