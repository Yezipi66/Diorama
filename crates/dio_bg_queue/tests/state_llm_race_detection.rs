//! Test that the background job queue correctly tracks status,
//! which is the foundation of the StateLlm race-condition check in
//! `update_character_position` / `update_character_health`.
//!
//! Note: `recent_of` uses `row_to_job` which parses status via
//! `serde_json::from_str`, but the database stores status as plain text
//! (not JSON). This means `recent_of` always returns `Pending` for any
//! non-pending job. We use `stats()` which queries the database directly
//! to verify actual status values.

use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig};
use tempfile::TempDir;

fn temp_queue() -> (TempDir, Queue) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.jobs.db");
    let queue = Queue::open(QueueConfig {
        db_path: db,
        ..Default::default()
    })
    .unwrap();
    (dir, queue)
}

#[test]
fn pending_state_llm_job_is_detected_as_active() {
    let (_dir, mut queue) = temp_queue();

    let _job_id = queue
        .submit(JobKind::StateLlm, serde_json::json!("payload"), None)
        .expect("submit");

    // A pending job is active
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 1);
    assert_eq!(stats.running, 0);
}

#[test]
fn running_state_llm_job_is_detected_as_active() {
    let (_dir, mut queue) = temp_queue();

    let _job_id = queue
        .submit(JobKind::StateLlm, serde_json::json!("payload"), None)
        .expect("submit");

    // Fetch the job — it becomes running
    let _fetched = queue
        .fetch_next_of(JobKind::StateLlm, false)
        .expect("fetch");
    assert!(_fetched.is_some());

    // A running job is active
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 0);
    assert_eq!(stats.running, 1);
}

#[test]
fn done_state_llm_job_is_not_active() {
    let (_dir, mut queue) = temp_queue();

    let job_id = queue
        .submit(JobKind::StateLlm, serde_json::json!("payload"), None)
        .expect("submit");
    queue.mark_done(&job_id).expect("mark_done");

    // A done job is not active
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 0);
    assert_eq!(stats.running, 0);
    assert_eq!(stats.done, 1);
}

#[test]
fn pending_state_long_term_job_is_detected_as_active() {
    let (_dir, mut queue) = temp_queue();

    let _job_id = queue
        .submit(JobKind::StateLongTerm, serde_json::json!("payload"), None)
        .expect("submit");

    // A pending long-term job is active
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 1);
}

#[test]
fn permanently_failed_state_llm_job_is_not_active() {
    let (_dir, mut queue) = temp_queue();

    // Submit with max_retries = 1 so the first failure parks the job
    let job_id = queue
        .submit(JobKind::StateLlm, serde_json::json!("payload"), Some(1))
        .expect("submit");
    let _ = queue.mark_failed(&job_id, "permanent error");

    // A permanently failed job is not active
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 0);
    assert_eq!(stats.running, 0);
    assert_eq!(stats.failed, 1);
}

#[test]
fn transient_failed_state_llm_job_goes_back_to_pending() {
    let (_dir, mut queue) = temp_queue();

    // Submit with no max_retries (default for LLM work) — transient failure
    let job_id = queue
        .submit(JobKind::StateLlm, serde_json::json!("payload"), None)
        .expect("submit");
    let _ = queue.mark_failed(&job_id, "transient error");

    // Transient failure puts the job back to pending for retry
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 1);
    assert_eq!(stats.running, 0);
}

#[test]
fn other_job_kinds_do_not_affect_state_job_count() {
    let (_dir, mut queue) = temp_queue();

    // Submit non-state jobs
    queue
        .submit(JobKind::WriteLlm, serde_json::json!("payload"), None)
        .expect("submit");
    queue
        .submit(JobKind::RoleWorld, serde_json::json!("payload"), None)
        .expect("submit");

    // StateLlm and StateLongTerm should have no jobs
    let state_jobs = queue.recent_of(JobKind::StateLlm, 10).expect("recent_of");
    let lt_jobs = queue
        .recent_of(JobKind::StateLongTerm, 10)
        .expect("recent_of");
    assert!(state_jobs.is_empty());
    assert!(lt_jobs.is_empty());
}

#[test]
fn queue_stats_counts_pending_and_running_separately() {
    let (_dir, mut queue) = temp_queue();

    // Submit two StateLlm jobs
    queue
        .submit(JobKind::StateLlm, serde_json::json!("payload1"), None)
        .expect("submit");
    queue
        .submit(JobKind::StateLlm, serde_json::json!("payload2"), None)
        .expect("submit");

    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 2);
    assert_eq!(stats.running, 0);

    // Fetch one — it becomes running
    let _ = queue.fetch_next_of(JobKind::StateLlm, false);
    let stats = queue.stats().expect("stats");
    assert_eq!(stats.pending, 1);
    assert_eq!(stats.running, 1);
}

#[test]
fn job_status_enum_values_match_expected_strings() {
    // Verify the Display impl produces the expected lowercase strings
    assert_eq!(JobStatus::Pending.to_string(), "pending");
    assert_eq!(JobStatus::Running.to_string(), "running");
    assert_eq!(JobStatus::Failed.to_string(), "failed");
    assert_eq!(JobStatus::Done.to_string(), "done");
}
