//! Data types for the background job queue.

use std::path::PathBuf;
use std::time::Duration;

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
