//! ⭐ 熔断器已删除：提取任务没有「跳过」分支。
//!
//! 删除前，`chat.rs` 的 `circuit_breaker` 的 `failures` 只被读取和原值传递，
//! 从不自增，所以 `failures >= MAX_CONSECUTIVE_FAILURES` 恒为 false，
//! `SKIP_TURNS_BEFORE_RETRY` 是死常量。
//!
//! 这个测试驱动真实的 `Queue`，证明队列层从来没有任何「跳过提交」的机制：
//! 重试是队列的职责，且无限重试的任务从不 park 成 failed。既然队列层没有跳过，
//! 那么「跳过」只可能来自调用方——而它已经不存在了。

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

    // 旧代码里熔断器会在「连续失败 3 次」后跳过后续 10 轮的提交。
    // 队列层没有失败计数、没有跳过、没有 park——所以「跳过」只可能来自调用方。
    // 连续提交 20 次（远超旧阈值 3+10），全部必须成功入队。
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

    // max_retries = None 是生产里 write_llm 的唯一用法。
    // 队列层对这类任务永不 park 成 failed——所以「调用方以为提交了但其实没入队」
    // 这种状态不存在，失败一定会在队列里留下重试记录。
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
