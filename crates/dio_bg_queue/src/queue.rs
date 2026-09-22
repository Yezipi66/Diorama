//! Background job queue backed by SQLite.
//!
//! Design:
//! - FIFO (First-In-First-Out) ordering — jobs processed by `created_at`
//! - SQLite persistence — survives crashes/restarts
//! - Exponential backoff with jitter — failed jobs retry after increasing delays
//! - No Dead state — failed jobs keep retrying until success or manual intervention
//! - Independent database file — does not mix with memory.db

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use rand::Rng;
use rusqlite::{params, OptionalExtension, ToSql, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Kinds of background jobs we support.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// Write LLM: extract memories from conversation.
    WriteLlm,
    /// State LLM: evaluate state changes.
    StateLlm,
}

/// Job lifecycle status.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting to be processed.
    Pending,
    /// Currently being processed by a worker.
    Running,
    /// Failed, will be retried after backoff.
    Failed,
    /// Successfully completed.
    Done,
}

impl std::fmt::Display for JobStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobStatus::Pending => write!(f, "pending"),
            JobStatus::Running => write!(f, "running"),
            JobStatus::Failed => write!(f, "failed"),
            JobStatus::Done => write!(f, "done"),
        }
    }
}

impl std::fmt::Display for JobKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobKind::WriteLlm => write!(f, "write_llm"),
            JobKind::StateLlm => write!(f, "state_llm"),
        }
    }
}

/// A background job record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    /// Unique job ID (UUID v4).
    pub id: String,
    /// What kind of job this is.
    pub kind: JobKind,
    /// JSON payload with job-specific data.
    pub payload: Value,
    /// Current status.
    pub status: JobStatus,
    /// How many times this job has been retried.
    pub retry_count: u32,
    /// Maximum retry attempts (None = unlimited).
    pub max_retries: Option<u32>,
    /// Earliest time this job can be retried (Unix timestamp, seconds).
    pub next_retry_at: Option<i64>,
    /// When this job was created.
    pub created_at: i64,
    /// When this job was last updated.
    pub updated_at: i64,
}

/// Configuration for the job queue.
#[derive(Debug, Clone)]
pub struct QueueConfig {
    /// Path to the SQLite database file.
    pub db_path: PathBuf,
    /// Maximum backoff delay (default: 5 minutes).
    pub max_backoff: Duration,
    /// Base delay for exponential backoff (default: 500ms).
    pub base_delay: Duration,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            db_path: PathBuf::from("~/.diorama/background_jobs.db"),
            max_backoff: Duration::from_secs(300), // 5 minutes
            base_delay: Duration::from_millis(500),
        }
    }
}

/// The background job queue.
pub struct Queue {
    conn: rusqlite::Connection,
    config: QueueConfig,
}

impl Queue {
    /// Open or create the queue database at the given path.
    pub fn open(config: QueueConfig) -> Result<Self, QueueError> {
        let path = &config.db_path;

        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = rusqlite::Connection::open(path)?;
        let mut queue = Self { conn, config };
        queue.init_schema()?;
        queue.recover_on_open()?;
        Ok(queue)
    }

    /// Initialize the database schema.
    fn init_schema(&mut self) -> Result<(), QueueError> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS background_jobs (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                payload TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                retry_count INTEGER NOT NULL DEFAULT 0,
                max_retries INTEGER,
                next_retry_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_error TEXT
            );

            CREATE INDEX IF NOT EXISTS bg_jobs_status_retry
            ON background_jobs (status, next_retry_at, created_at);

            CREATE INDEX IF NOT EXISTS bg_jobs_created
            ON background_jobs (created_at);
            
            ALTER TABLE background_jobs ADD COLUMN last_error TEXT;
            ",
        )
        .or_else(|e| {
            // ALTER ADD COLUMN fails once the column exists (schema already
            // migrated) — that error is expected on every open after the
            // first, so swallow it specifically.
            if e.to_string().contains("duplicate column name") {
                Ok(())
            } else {
                Err(e)
            }
        })?;
        Ok(())
    }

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
    fn recover_on_open(&mut self) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        let recovered: usize = self.conn.execute(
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
        Ok(())
    }

    /// Submit a new job to the queue.
    ///
    /// ⭐ Dual-trigger retry (BUG-5 lane design): submitting a job also KICKS
    /// the head of the same lane — if the oldest pending job of this kind is
    /// sitting in backoff, its deadline is pulled to "ready now". This makes
    /// retry latency adaptive to activity: an active session retries a stuck
    /// head on every submit, an idle session falls back to the timer (backoff
    /// cap). The kick does NOT reset `retry_count`, so the timer path's
    /// escalating backoff (the anti-hammer protection) stays intact.
    pub fn submit(
        &mut self,
        kind: JobKind,
        payload: Value,
        max_retries: Option<u32>,
    ) -> Result<String, QueueError> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        let kind_str = kind.to_string();
        let status_str = JobStatus::Pending.to_string();

        self.conn.execute(
            "INSERT INTO background_jobs
             (id, kind, payload, status, retry_count, max_retries, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?6)",
            params![
                &id,
                &kind_str,
                payload.to_string(),
                &status_str,
                max_retries,
                now,
            ],
        )?;

        // ⭐ Kick: pull the oldest in-backoff pending job of this kind to
        // "ready now" (next_retry_at = NULL). Failed/parked jobs are NOT
        // kicked — they wait for the startup replay.
        self.conn.execute(
            "UPDATE background_jobs SET next_retry_at = NULL, updated_at = ?1
             WHERE id = (
                SELECT id FROM background_jobs
                WHERE status = 'pending' AND kind = ?2 AND next_retry_at IS NOT NULL
                ORDER BY created_at ASC LIMIT 1
             )",
            params![now, &kind_str],
        )?;

        Ok(id)
    }

    /// Fetch the next pending job (FIFO, respecting retry timing).
    ///
    /// Legacy all-kinds fetch. New code should prefer [`Queue::fetch_next_of`].
    pub fn fetch_next(&mut self) -> Result<Option<Job>, QueueError> {
        self.fetch_impl(None)
    }

    /// ⭐ Lane-aware fetch (BUG-5): fetch the next ready job of ONE kind.
    ///
    /// Lanes let state jobs (soft-real-time) and write jobs (batch) run on
    /// independent consumer threads without one blocking the other.
    ///
    /// ⭐ Head-of-line ordering (state lane): `strict_order = true` means the
    /// OLDEST job of this kind must complete (or park) before any later one
    /// is fetched. State changes are set-semantics with temporal meaning —
    /// executing "heal" before an older "injure" would resurrect state.
    /// Write jobs don't need this: the extraction watermark naturally
    /// serializes them (a later pass covers an earlier un-extracted segment,
    /// the earlier job then returns Stale).
    ///
    /// A parked (`failed`) head does NOT block the lane — it is out of the
    /// pending set entirely, waiting for the startup replay.
    pub fn fetch_next_of(&mut self, kind: JobKind, strict_order: bool) -> Result<Option<Job>, QueueError> {
        self.fetch_impl(Some((kind, strict_order)))
    }

    fn fetch_impl(&mut self, lane: Option<(JobKind, bool)>) -> Result<Option<Job>, QueueError> {
        let now_ms = Utc::now().timestamp_millis();

        // Head-of-line guard: if the oldest job of this lane is pending but
        // NOT ready (in backoff), the lane waits for it — return None.
        if let Some((kind, true)) = lane.as_ref().filter(|(_, strict)| *strict) {
            let head_blocked: Option<i64> = self
                .conn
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
                    params![kind.to_string(), now_ms],
                    |row| row.get(0),
                )
                .optional()?;
            if head_blocked.is_some() {
                return Ok(None); // lane head is in backoff — wait for it
            }
        }

        let (kind_filter, strict) = match lane {
            Some((kind, strict)) => (Some(kind.to_string()), strict),
            None => (None, false),
        };

        // Find the oldest pending job that's ready for retry
        let mut sql = String::from(
            "SELECT id, kind, payload, status, retry_count, max_retries,
                    next_retry_at, created_at, updated_at
             FROM background_jobs
             WHERE status = 'pending'
               AND (next_retry_at IS NULL OR next_retry_at <= ?1)",
        );
        if let Some(ref k) = kind_filter {
            sql.push_str(&format!(" AND kind = '{k}'"));
        }
        sql.push_str(" ORDER BY created_at ASC LIMIT 1");

        let job: Option<Job> = self
            .conn
            .query_row(sql.as_str(), [now_ms], |row| {
                let kind_str: String = row.get(1)?;
                let kind = match kind_str.as_str() {
                    "write_llm" => JobKind::WriteLlm,
                    "state_llm" => JobKind::StateLlm,
                    _ => {
                        return Err(rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                format!("unknown job kind: {kind_str}"),
                            )),
                        ))
                    }
                };
                Ok(Job {
                    id: row.get(0)?,
                    kind,
                    payload: serde_json::from_str(&row.get::<_, String>(2)?)
                        .unwrap_or_default(),
                    status: serde_json::from_str(&row.get::<_, String>(3)?)
                        .unwrap_or(JobStatus::Pending),
                    retry_count: row.get(4)?,
                    max_retries: row.get(5)?,
                    next_retry_at: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })
            .optional()?;

        if let Some(ref j) = job {
            // Mark as running
            self.conn.execute(
                "UPDATE background_jobs SET status = 'running', updated_at = ?1 WHERE id = ?2",
                params![Utc::now().timestamp(), &j.id],
            )?;
        }

        Ok(job)
    }

    /// Mark a job as done (success).
    pub fn mark_done(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        self.conn.execute(
            "UPDATE background_jobs SET status = 'done', updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(())
    }

    /// Mark a job as failed, schedule retry with exponential backoff.
    ///
    /// ⭐ Error classification (no-dead-letter contract):
    /// - **Transient** failures (transport, timeout, 5xx): retry forever with
    ///   exponential backoff capped at `max_backoff`. The cap IS the circuit
    ///   breaker — a dead endpoint gets hit at most once per cap interval.
    /// - **Permanent** failures (bad payload, unknown kind — bugs in our own
    ///   serialization): mark `failed` (parked, NOT dropped) + stderr alert.
    ///   `Queue::open` re-queues `failed` jobs on next start (replay), so a
    ///   fixed bug automatically drains its parked jobs.
    ///
    /// Returns `false` if the job was parked as permanently failed.
    pub fn mark_failed(&mut self, id: &str, error: &str) -> Result<bool, QueueError> {
        let now = Utc::now().timestamp();

        // Get current retry count and max retries
        let (retry_count, max_retries): (u32, Option<u32>) = self.conn.query_row(
            "SELECT retry_count, max_retries FROM background_jobs WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let new_retry_count = retry_count + 1;

        // ⭐ Permanent failure: only when the caller explicitly declared a
        // retry budget AND exhausted it. Jobs submitted with `max_retries =
        // None` (the default for LLM work) retry forever.
        if let Some(max) = max_retries {
            if new_retry_count >= max {
                self.conn.execute(
                    "UPDATE background_jobs SET status = 'failed', retry_count = ?1,
                     last_error = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![new_retry_count, error, now, id],
                )?;
                // ⭐ Bilingual-ready visibility: a parked job must be loud.
                // Silent parking violates "no silent failures".
                eprintln!(
                    "⚠ 后台任务 {id} 重试 {new_retry_count} 次后搁置（{error}），\
                     已保留待下次启动重放 / background job {id} parked after \
                     {new_retry_count} retries, kept for replay on next start"
                );
                return Ok(false);
            }
        }

        // Transient failure path: exponential backoff, retry forever.
        // ⭐ BUG-4 fix (complete): the deadline must be computed from the
        // millisecond clock, NOT `seconds * 1000` — multiplying a second
        // timestamp by 1000 discards the sub-second part, so a 500ms backoff
        // could shrink to ~0ms depending on where inside the second the
        // failure landed (this is what flaked the kick/worker tests).
        let delay_ms = self.calculate_backoff(new_retry_count);
        let next_retry_at_ms = Utc::now().timestamp_millis() + (delay_ms as i64);

        // ⭐ Circuit-breaker visibility (replaces the old chat-loop breaker):
        // announce once at 5 retries, then every 10 after that.
        if new_retry_count == 5 || (new_retry_count > 5 && new_retry_count % 10 == 0) {
            eprintln!(
                "⚠ 后台任务 {id} 已连续失败 {new_retry_count} 次，请检查端点配置 / \
                 background job {id} failed {new_retry_count} times in a row, \
                 check the endpoint config"
            );
        }

        self.conn.execute(
            "UPDATE background_jobs SET status = 'pending', retry_count = ?1,
             next_retry_at = ?2, last_error = ?3, updated_at = ?4
             WHERE id = ?5",
            params![new_retry_count, next_retry_at_ms, error, now, id],
        )?;

        Ok(true)
    }

    /// Calculate backoff delay in milliseconds for the given retry count.
    ///
    /// Exponential: base_delay * 2^retry, capped at max_backoff.
    /// With ±25% jitter.
    fn calculate_backoff(&self, retry_count: u32) -> u64 {
        let base_ms = self.config.base_delay.as_millis() as u64;
        let multiplier = 2u64.saturating_pow(retry_count);
        let delay_ms = base_ms.saturating_mul(multiplier).min(self.config.max_backoff.as_millis() as u64);

        // Add ±25% jitter
        let jitter_range = (delay_ms / 4) as f64;
        let jitter = rand::thread_rng().random_range(-jitter_range..=jitter_range);
        ((delay_ms as f64 + jitter) as u64).max(base_ms)
    }

    /// Get queue statistics.
    pub fn stats(&self) -> Result<QueueStats, QueueError> {
        let pending: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM background_jobs WHERE status = 'pending'",
                [],
                |row| row.get(0),
            )?;
        let running: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM background_jobs WHERE status = 'running'",
                [],
                |row| row.get(0),
            )?;
        let failed: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM background_jobs WHERE status = 'failed'",
                [],
                |row| row.get(0),
            )?;
        let done: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM background_jobs WHERE status = 'done'",
                [],
                |row| row.get(0),
            )?;

        Ok(QueueStats {
            pending: pending as usize,
            running: running as usize,
            failed: failed as usize,
            done: done as usize,
        })
    }

    /// Clear completed jobs older than the given duration.
    pub fn cleanup(&mut self, older_than: Duration) -> Result<usize, QueueError> {
        let cutoff = Utc::now().timestamp() - older_than.as_secs() as i64;
        let rows = self.conn.execute(
            "DELETE FROM background_jobs WHERE status = 'done' AND updated_at < ?1",
            [cutoff],
        )?;
        Ok(rows)
    }
}

/// Queue statistics.
#[derive(Debug, Clone)]
pub struct QueueStats {
    pub pending: usize,
    pub running: usize,
    pub failed: usize,
    pub done: usize,
}

/// Errors that can occur when interacting with the queue.
#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Job not found: {0}")]
    NotFound(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_queue() -> (Queue, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let config = QueueConfig {
            db_path: dir.path().join("test.db"),
            ..Default::default()
        };
        (Queue::open(config).unwrap(), dir)
    }

    #[test]
    fn submit_and_fetch() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({"test": 1}), Some(3))
            .unwrap();

        let job = q.fetch_next().unwrap().unwrap();
        assert_eq!(job.id, id);
        assert_eq!(job.kind, JobKind::WriteLlm);
    }

    #[test]
    fn submit_kicks_backoff_head_of_same_lane() {
        // ⭐ Dual-trigger: a new job in a lane pulls the lane's in-backoff
        // head to "ready now" — active sessions retry stuck heads without
        // waiting out the timer.
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap(); // → running
        assert!(q.mark_failed(&id, "timeout").unwrap()); // → pending + backoff

        // Head is in backoff: strict-order fetch must block the lane.
        assert!(q.fetch_next_of(JobKind::StateLlm, true).unwrap().is_none());

        // A new state job kicks the head back to ready.
        q.submit(JobKind::StateLlm, serde_json::json!({}), None).unwrap();
        let kicked = q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
        assert_eq!(kicked.id, id, "kicked head should be fetched first (FIFO)");
        assert_eq!(kicked.retry_count, 1, "kick must not reset retry_count");
    }

    #[test]
    fn kick_does_not_cross_lanes() {
        // A write job must not kick a state lane's head (and vice versa).
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap();
        q.mark_failed(&id, "timeout").unwrap(); // state head in backoff

        q.submit(JobKind::WriteLlm, serde_json::json!({}), None).unwrap();
        assert!(
            q.fetch_next_of(JobKind::StateLlm, true).unwrap().is_none(),
            "write submit must not kick the state lane head"
        );
    }

    #[test]
    fn strict_order_blocks_state_lane_behind_backoff_head() {
        // ⭐ Temporal ordering: when the oldest state job is in backoff, a
        // LATER ready state job must NOT be fetched (would apply "heal"
        // before an older "injure").
        let (mut q, _dir) = test_queue();
        let old = q
            .submit(JobKind::StateLlm, serde_json::json!({"n": 1}), None)
            .unwrap();
        let new = q
            .submit(JobKind::StateLlm, serde_json::json!({"n": 2}), None)
            .unwrap();
        q.fetch_next().unwrap(); // takes `old` → running
        q.mark_failed(&old, "timeout").unwrap(); // `old` back in backoff

        // `new` is ready, but the lane head (`old`) is in backoff → blocked.
        let got = q.fetch_next_of(JobKind::StateLlm, true).unwrap();
        assert!(got.is_none(), "state lane must wait for its head");

        // Without strict order (write-lane semantics) `new` WOULD be fetched.
        let got = q.fetch_next_of(JobKind::StateLlm, false).unwrap();
        assert_eq!(got.unwrap().id, new);
    }

    #[test]
    fn unlimited_retries_never_park() {
        // ⭐ No-dead-letter contract: max_retries = None retries forever.
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        for _ in 0..50 {
            q.fetch_next().unwrap();
            assert!(q.mark_failed(&id, "flaky endpoint").unwrap());
        }
        let stats = q.stats().unwrap();
        assert_eq!(stats.failed, 0, "no job may park with max_retries=None");
        assert_eq!(stats.pending, 1, "job stays re-queued");
    }

    #[test]
    fn startup_replays_running_and_failed() {
        // ⭐ BUG-6 + replay: a crash mid-flight (running) and a parked job
        // (failed) both come back as pending on the next open.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");

        let mut q = Queue::open(QueueConfig {
            db_path: path.clone(),
            ..Default::default()
        })
        .unwrap();
        let running_id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        let parked_id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), Some(2))
            .unwrap();
        q.fetch_next().unwrap(); // running_id → running
        q.fetch_next().unwrap().unwrap(); // parked_id → running
        q.mark_failed(&parked_id, "bad payload").unwrap(); // retry 1
        q.fetch_next().unwrap(); // parked_id → running again
        q.mark_failed(&parked_id, "bad payload").unwrap(); // retry 2 → parked (failed)
        drop(q);

        // Simulate the restart: a fresh open must recover both.
        let mut q2 = Queue::open(QueueConfig {
            db_path: path,
            ..Default::default()
        })
        .unwrap();
        let stats = q2.stats().unwrap();
        assert_eq!(stats.running, 0);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.pending, 2, "both jobs must be re-queued on open");

        // FIFO order preserved: running_id was created first.
        let first = q2.fetch_next().unwrap().unwrap();
        assert_eq!(first.id, running_id);
    }

    #[test]
    fn lane_fetch_filters_by_kind() {
        let (mut q, _dir) = test_queue();
        q.submit(JobKind::WriteLlm, serde_json::json!({}), None).unwrap();
        q.submit(JobKind::StateLlm, serde_json::json!({}), None).unwrap();

        let state = q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
        assert_eq!(state.kind, JobKind::StateLlm);
        let write = q.fetch_next_of(JobKind::WriteLlm, false).unwrap().unwrap();
        assert_eq!(write.kind, JobKind::WriteLlm);
    }

    #[test]
    fn mark_done() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        q.mark_done(&id).unwrap();

        let stats = q.stats().unwrap();
        assert_eq!(stats.done, 1);
        assert_eq!(stats.pending, 0);
    }

    #[test]
    fn mark_failed_retries() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        let will_retry = q.mark_failed(&id, "timeout").unwrap();
        assert!(will_retry);

        // ⭐ BUG-4: the 500ms backoff must NOT have expired yet (sub-second
        // precision). Before the fix, `delay_ms / 1000` truncated to 0 and
        // the job was immediately fetchable again.
        let job = q.fetch_next().unwrap();
        assert!(job.is_none(), "first retry should still be in backoff");

        // ...and after the deadline has passed it becomes fetchable again.
        // ⭐ Backoff after the FIRST failure is 500ms * 2^1 = 1000ms ±25%
        // jitter (750–1250ms); 1400ms covers the worst case so this is not
        // timing-flaky.
        std::thread::sleep(std::time::Duration::from_millis(1400));
        let job = q.fetch_next().unwrap().unwrap();
        assert_eq!(job.retry_count, 1);
    }

    #[test]
    fn mark_failed_exceeds_max_retries() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(2))
            .unwrap();

        // First attempt
        q.fetch_next().unwrap();
        let will_retry = q.mark_failed(&id, "error 1").unwrap();
        assert!(will_retry);

        // Second attempt
        q.fetch_next().unwrap();
        let will_retry = q.mark_failed(&id, "error 2").unwrap();
        assert!(!will_retry);

        // Should not be fetchable anymore (status = 'failed')
        let job = q.fetch_next().unwrap();
        assert!(job.is_none());
    }

    #[test]
    fn cleanup_old_done_jobs() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        q.mark_done(&id).unwrap();

        // Cleanup jobs older than 0 seconds (immediate — but job was just updated, so won't be cleaned)
        let cleaned = q.cleanup(Duration::from_secs(0)).unwrap();
        assert_eq!(cleaned, 0); // Job was just updated, not older than 0 seconds

        let stats = q.stats().unwrap();
        assert_eq!(stats.done, 1); // Still there
    }
}
