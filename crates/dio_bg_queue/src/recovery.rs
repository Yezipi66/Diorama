//! Recovery and exponential backoff logic.

use crate::types::{QueueConfig, QueueError};
use chrono::Utc;
use rand::Rng;
use rusqlite::{Connection, OptionalExtension};

/// Crash recovery + parked-job replay (BUG-6 + failed contract).
///
/// On every open:
/// - `running` → `pending`: a job caught mid-flight by a crash/kill is
///   re-queued. Safe because every handler is idempotent (write has the
///   watermark gate; state is set-semantics).
/// - `failed` → `pending`: parked permanent-failure jobs replay after a
///   restart (the usual fix for a parked job is a code fix, which
///   requires a restart anyway). `next_retry_at` is cleared so replay is
///   immediate.
///
/// # `superseded` is NOT replayed
///
/// A superseded job's premise is gone: the turn it was going to read has been
/// replaced, so the answer it would produce describes a conversation that no
/// longer exists. Replaying it on the next start would compute a fact about a
/// deleted world — the exact failure the `superseded` state was introduced to
/// prevent. The predicate below names only `running` and `failed`, so a
/// superseded row is left alone and stays visible in the audit surfaces.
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

/// Is the oldest *pending* job of `kind` still inside its backoff window?
///
/// The strict lane's head-of-line rule means that while the answer is true, no
/// later job of that kind will be fetched — the lane is parked on the oldest
/// job, not idle. A caller that wants to *wait* for its own job has to know
/// this first, otherwise it waits out a backoff it could have reported.
///
/// Shared by [`crate::Queue::lane_head_in_backoff`] (the worker side) and
/// [`probe_lane_head_in_backoff`] (the read-only observer side) so the two can
/// never answer the question differently.
///
/// # One world's file, so no scope
///
/// This used to take an `ActiveWorld` and skip switched-away worlds in both
/// halves of the question — the candidate job and the "is anything older"
/// probe. The second half mattered: a paused world's job would otherwise look
/// like an older pending job and make this one's look like the head, which
/// would then be reported as not-in-backoff and fetched straight through the
/// filter the caller thought it had applied.
///
/// Since #53 each world has its own queue file, so the rows this query sees
/// are one world's rows and neither half needs a scope. The filter is gone
/// rather than left in place "for safety": a condition that is always true
/// still has to be read, understood and maintained by everyone who touches
/// this query, and it is now impossible to violate.
pub fn head_in_backoff(conn: &Connection, kind: crate::JobKind) -> Result<bool, QueueError> {
    let now_ms = Utc::now().timestamp_millis();
    let blocked: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM background_jobs
             WHERE status = 'pending' AND kind = ?1
               AND next_retry_at IS NOT NULL AND next_retry_at > ?2
               AND NOT EXISTS (
                   SELECT 1 FROM background_jobs older
                   WHERE older.status = 'pending' AND older.kind = ?1
                     AND older.created_at < background_jobs.created_at
               )
             LIMIT 1",
            rusqlite::params![kind.to_string(), now_ms],
            |row| row.get(0),
        )
        .optional()?;
    Ok(blocked.is_some())
}

/// The same question as [`head_in_backoff`], asked without taking ownership of
/// the queue.
///
/// A separate connection, opened read-only and closed immediately: opening a
/// [`crate::Queue`] would run the crash-recovery replay (running → pending), and
/// a question must not have that side effect. Whoever asks is a bystander
/// watching the lane, not a participant resetting it.
pub fn probe_lane_head_in_backoff(
    db_path: &std::path::Path,
    kind: crate::JobKind,
) -> Result<bool, QueueError> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    head_in_backoff(&conn, kind)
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
