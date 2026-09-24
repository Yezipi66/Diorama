//! Recovery and exponential backoff logic.

use crate::types::{QueueConfig, QueueError};
use rand::Rng;
use rusqlite::Connection;

/// ⭐ Crash recovery + parked-job replay (BUG-6 + failed contract).
///
/// On every open:
/// - `running` → `pending`: a job caught mid-flight by a crash/kill is
///   re-queued. Safe because every handler is idempotent (write has the
///   watermark gate; state is set-semantics).
/// - `failed` → `pending`: parked permanent-failure jobs replay after a
///   restart (the usual fix for a parked job is a code fix, which
///   requires a restart anyway). `next_retry_at` is cleared so replay is
///   immediate.
pub fn recover_on_open(conn: &Connection, now: i64) -> Result<usize, QueueError> {
    let recovered: usize = conn.execute(
        "UPDATE background_jobs
         SET status = 'pending', next_retry_at = NULL, updated_at = ?1
         WHERE status IN ('running', 'failed')",
        [now],
    )?;
    if recovered > 0 {
        eprintln!(
            "⚠ 队列启动恢复：{recovered} 个中断/搁置任务已重新入队 / \
             queue recovery: {recovered} interrupted/parked jobs re-queued"
        );
    }
    Ok(recovered)
}

/// Calculate backoff delay in milliseconds for the given retry count.
///
/// Exponential: base_delay * 2^retry, capped at max_backoff.
/// With ±25% jitter.
pub fn calculate_backoff(config: &QueueConfig, retry_count: u32) -> u64 {
    let base_ms = config.base_delay.as_millis() as u64;
    let multiplier = 2u64.saturating_pow(retry_count);
    let delay_ms = base_ms
        .saturating_mul(multiplier)
        .min(config.max_backoff.as_millis() as u64);

    // Add ±25% jitter
    let jitter_range = (delay_ms / 4) as f64;
    let jitter = rand::rng().random_range(-jitter_range..=jitter_range);
    ((delay_ms as f64 + jitter) as u64).max(base_ms)
}
