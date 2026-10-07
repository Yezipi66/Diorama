//! A worker must only consume kinds it has a handler registered for.
//!
//! Defect chain: the worker used the lane-agnostic `fetch_next()` (global FIFO),
//! which would grab unregistered jobs, fall into the "No handler registered" branch,
//! call `mark_failed`, and because `max_retries = None` retry forever while occupying
//! the queue head — starving the jobs that should actually run.
//!
//! After the fix: the worker holds a list of registered kinds, and `poll_once` only
//! calls `fetch_next_of` for each registered kind, so unregistered jobs are never fetched.

use dio_bg_queue::{JobKind, Queue, QueueConfig, Worker, WorkerConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn fresh_worker() -> (Worker, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = QueueConfig {
        db_path: dir.path().join("jobs.db"),
        ..QueueConfig::default()
    };
    let queue = Queue::open(config).unwrap();
    let worker = Worker::new(queue, WorkerConfig::default());
    (worker, dir)
}

#[test]
fn unregistered_kind_is_not_fetched() {
    let (worker, _dir) = fresh_worker();

    // A worker with only WriteLlm registered
    let mut worker = worker;
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = counter.clone();
    worker.register_handler(
        JobKind::WriteLlm,
        Arc::new(move |_| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );

    // Submit an unregistered RoleWorld job
    worker
        .queue_mut()
        .submit(JobKind::RoleWorld, serde_json::json!({}), None)
        .unwrap();

    // poll_once should not fetch any job
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 0, "未注册的 kind 不该被取走");
    assert_eq!(counter.load(Ordering::SeqCst), 0, "handler 不应被调用");

    // RoleWorld job is still pending
    let stats = worker.queue().stats().unwrap();
    assert_eq!(stats.pending, 1, "未注册的 job 应保持 pending");
}

#[test]
fn registered_kind_is_fetched() {
    let (worker, _dir) = fresh_worker();

    let mut worker = worker;
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = counter.clone();
    worker.register_handler(
        JobKind::WriteLlm,
        Arc::new(move |_| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );

    // Submit a registered WriteLlm job
    worker
        .queue_mut()
        .submit(JobKind::WriteLlm, serde_json::json!({}), None)
        .unwrap();

    // poll_once should fetch and process it
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 1, "已注册的 kind 应被取走");
    assert_eq!(counter.load(Ordering::SeqCst), 1, "handler 应被调用一次");

    // Job should be marked done
    let stats = worker.queue().stats().unwrap();
    assert_eq!(stats.done, 1, "job 应被标记为 done");
    assert_eq!(stats.pending, 0, "不应有 pending job");
}

#[test]
fn worker_does_not_starve_registered_jobs() {
    let (worker, _dir) = fresh_worker();

    let mut worker = worker;
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = counter.clone();
    worker.register_handler(
        JobKind::WriteLlm,
        Arc::new(move |_| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );

    // First submit an unregistered RoleWorld job (simulating queue head)
    worker
        .queue_mut()
        .submit(JobKind::RoleWorld, serde_json::json!({}), None)
        .unwrap();

    // Then submit a registered WriteLlm job
    worker
        .queue_mut()
        .submit(JobKind::WriteLlm, serde_json::json!({}), None)
        .unwrap();

    // poll_once should skip RoleWorld and fetch WriteLlm
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 1, "应取到已注册的 WriteLlm job");
    assert_eq!(counter.load(Ordering::SeqCst), 1, "handler 应被调用一次");

    // WriteLlm is processed, RoleWorld still pending
    let stats = worker.queue().stats().unwrap();
    assert_eq!(stats.done, 1, "WriteLlm 应被标记为 done");
    assert_eq!(stats.pending, 1, "RoleWorld 应保持 pending");
}
