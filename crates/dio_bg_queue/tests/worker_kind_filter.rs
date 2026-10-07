//! ⭐ worker 只应消费它注册了 handler 的 kind。
//!
//! 缺陷链：worker 用 lane-agnostic 的 `fetch_next()`（全局 FIFO），
//! 会抓走未注册的 job → 落到 "No handler registered" 分支 →
//! `mark_failed` → 因 `max_retries = None` 无限重试并占据队头 →
//! 真正该跑的 job 被饿死。
//!
//! 修复后：worker 持有已注册 kind 列表，`poll_once` 只对每种已注册
//! kind 调用 `fetch_next_of`，未注册的 job 永远不会被取走。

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

    // 一个 worker 只注册了 WriteLlm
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

    // 提交一个未注册的 RoleWorld job
    worker
        .queue_mut()
        .submit(JobKind::RoleWorld, serde_json::json!({}), None)
        .unwrap();

    // poll_once 不应该取到任何 job
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 0, "未注册的 kind 不该被取走");
    assert_eq!(counter.load(Ordering::SeqCst), 0, "handler 不应被调用");

    // RoleWorld job 仍然是 pending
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

    // 提交一个已注册的 WriteLlm job
    worker
        .queue_mut()
        .submit(JobKind::WriteLlm, serde_json::json!({}), None)
        .unwrap();

    // poll_once 应该取到并处理它
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 1, "已注册的 kind 应被取走");
    assert_eq!(counter.load(Ordering::SeqCst), 1, "handler 应被调用一次");

    // Job 应该被标记为 done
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

    // 先提交一个未注册的 RoleWorld job（模拟队头）
    worker
        .queue_mut()
        .submit(JobKind::RoleWorld, serde_json::json!({}), None)
        .unwrap();

    // 再提交一个已注册的 WriteLlm job
    worker
        .queue_mut()
        .submit(JobKind::WriteLlm, serde_json::json!({}), None)
        .unwrap();

    // poll_once 应该跳过 RoleWorld，取到 WriteLlm
    let result = worker.poll_once().unwrap();
    assert_eq!(result, 1, "应取到已注册的 WriteLlm job");
    assert_eq!(counter.load(Ordering::SeqCst), 1, "handler 应被调用一次");

    // WriteLlm 被处理，RoleWorld 仍然 pending
    let stats = worker.queue().stats().unwrap();
    assert_eq!(stats.done, 1, "WriteLlm 应被标记为 done");
    assert_eq!(stats.pending, 1, "RoleWorld 应保持 pending");
}
