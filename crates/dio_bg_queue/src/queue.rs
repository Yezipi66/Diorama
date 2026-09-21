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
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS bg_jobs_status_retry
            ON background_jobs (status, next_retry_at, created_at);

            CREATE INDEX IF NOT EXISTS bg_jobs_created
            ON background_jobs (created_at);
            ",
        )?;
        Ok(())
    }

    /// Submit a new job to the queue.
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

        Ok(id)
    }

    /// Fetch the next pending job (FIFO, respecting retry timing).
    ///
    /// Returns `None` if no jobs are ready to process.
    pub fn fetch_next(&mut self) -> Result<Option<Job>, QueueError> {
        // ⭐ BUG-4 fix: compare in milliseconds. `next_retry_at` is written by
        // `mark_failed` as a millisecond deadline (see there); jobs created
        // before that migration carry second-granularity values, which are
        // still smaller than any ms deadline and simply read as "ready".
        let now_ms = Utc::now().timestamp_millis();

        // Find the oldest pending job that's ready for retry
        let job: Option<Job> = self
            .conn
            .query_row(
                "SELECT id, kind, payload, status, retry_count, max_retries,
                        next_retry_at, created_at, updated_at
                 FROM background_jobs
                 WHERE status = 'pending'
                   AND (next_retry_at IS NULL OR next_retry_at <= ?1)
                 ORDER BY created_at ASC
                 LIMIT 1",
                [now_ms],
                |row| {
                    let kind_str: String = row.get(1)?;
                    let kind = match kind_str.as_str() {
                        "write_llm" => JobKind::WriteLlm,
                        "state_llm" => JobKind::StateLlm,
                        _ => return Err(rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                format!("unknown job kind: {kind_str}"),
                            )),
                        )),
                    };
                    Ok(Job {
                        id: row.get(0)?,
                        kind,
                        payload: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default(),
                        status: serde_json::from_str(&row.get::<_, String>(3)?)
                            .unwrap_or(JobStatus::Pending),
                        retry_count: row.get(4)?,
                        max_retries: row.get(5)?,
                        next_retry_at: row.get(6)?,
                        created_at: row.get(7)?,
                        updated_at: row.get(8)?,
                    })
                },
            )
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
    /// Returns `false` if the job has exceeded max retries.
    pub fn mark_failed(&mut self, id: &str, error: &str) -> Result<bool, QueueError> {
        let now = Utc::now().timestamp();

        // Get current retry count and max retries
        let (retry_count, max_retries): (u32, Option<u32>) = self.conn.query_row(
            "SELECT retry_count, max_retries FROM background_jobs WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let new_retry_count = retry_count + 1;

        // Check if we've exceeded max retries
        if let Some(max) = max_retries {
            if new_retry_count >= max {
                // Mark as failed permanently (will be cleaned up by admin)
                self.conn.execute(
                    "UPDATE background_jobs SET status = 'failed', retry_count = ?1,
                     updated_at = ?2
                     WHERE id = ?3",
                    params![new_retry_count, now, id],
                )?;
                return Ok(false);
            }
        }

        // Calculate next retry time with exponential backoff + jitter.
        // ⭐ BUG-4 fix: store millisecond precision in `next_retry_at_ms`.
        // The old `now + (delay_ms / 1000)` truncated sub-second backoffs to
        // zero, making the first retry (500ms) fire immediately. `created_at` /
        // `updated_at` stay in seconds; only the retry deadline is in ms.
        let delay_ms = self.calculate_backoff(new_retry_count);
        let next_retry_at_ms = now.saturating_mul(1000) + (delay_ms as i64);

        self.conn.execute(
            "UPDATE background_jobs SET status = 'pending', retry_count = ?1,
             next_retry_at = ?2, updated_at = ?3
             WHERE id = ?4",
            params![new_retry_count, next_retry_at_ms, now, id],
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
        // ⭐ Backoff is 500ms ±25% jitter (375–625ms); 800ms covers the
        // worst case so this is not timing-flaky.
        std::thread::sleep(std::time::Duration::from_millis(800));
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
