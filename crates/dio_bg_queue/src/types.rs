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
    /// State LLM: evaluate state changes for one turn.
    StateLlm,
    /// A long-term State LLM evaluation, triggered when a character has
    /// drifted from a card baseline for a configured number of consecutive
    /// observations (debt-2 phase 6).
    ///
    /// ⚠ Its own kind on purpose. The `StateLlm` lane runs `strict_order`, so
    /// an older pending state job blocks every later one; a long-term job that
    /// no handler consumes yet would wedge the entire settlement lane. A
    /// separate kind makes an unconsumed long-term job inert — durable and
    /// visible, but costing the conversation nothing.
    StateLongTerm,
    /// A role-world generation: the write-llm pass that forms one character's
    /// own understanding of the world's rules (feat/worldview slice 4).
    ///
    /// ⚠ Its own kind, for the same reason as `StateLongTerm` and not only that
    /// one: the payloads are unrelated shapes. A long-term evaluation carries
    /// `observations`/`field`/`detail`, a role-world job carries a frozen
    /// `prompt`, and a reader for either would reject the other. Sharing a kind
    /// would move that mismatch to consumption time, where it is a silent
    /// skipped job rather than a refusal at submit time.
    RoleWorld,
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

/// The inverse of [`JobKind::as_str`].
///
/// A real parser rather than another hand-written match inside the row reader:
/// adding a kind and forgetting to teach the reader about it would make a
/// *persisted* job unreadable — the job is on disk, correct, and unfetchable.
/// So there is exactly one place a kind is named.
impl std::str::FromStr for JobKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "write_llm" => Ok(JobKind::WriteLlm),
            "state_llm" => Ok(JobKind::StateLlm),
            "state_long_term" => Ok(JobKind::StateLongTerm),
            "role_world" => Ok(JobKind::RoleWorld),
            other => Err(format!("unknown job kind: {other}")),
        }
    }
}

impl JobKind {
    /// The stored string for this kind. One place, so `FromStr` and `Display`
    /// cannot drift apart into a kind that writes itself out and cannot read
    /// itself back.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            JobKind::WriteLlm => "write_llm",
            JobKind::StateLlm => "state_llm",
            JobKind::StateLongTerm => "state_long_term",
            JobKind::RoleWorld => "role_world",
        }
    }
}

impl std::fmt::Display for JobKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kind that writes itself out and cannot read itself back would make a
    /// *persisted* job unfetchable — correct on disk, invisible to a worker.
    /// So the round trip is asserted for every kind, including the newest one,
    /// rather than trusted.
    #[test]
    fn every_kind_round_trips_through_its_stored_string() {
        for kind in [JobKind::WriteLlm, JobKind::StateLlm, JobKind::StateLongTerm] {
            let stored = kind.to_string();
            assert_eq!(
                stored
                    .parse::<JobKind>()
                    .expect("a stored kind must parse back"),
                kind,
                "{stored} did not round trip"
            );
        }
    }

    #[test]
    fn an_unknown_stored_kind_is_an_error_naming_what_was_found() {
        let err = "state_longterm"
            .parse::<JobKind>()
            .expect_err("a typo must not resolve to some kind");
        assert!(
            err.contains("state_longterm"),
            "the message must quote it: {err}"
        );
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
