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
    /// Its own kind on purpose. The `StateLlm` lane runs `strict_order`, so
    /// an older pending state job blocks every later one; a long-term job that
    /// no handler consumes yet would wedge the entire settlement lane. A
    /// separate kind makes an unconsumed long-term job inert — durable and
    /// visible, but costing the conversation nothing.
    StateLongTerm,
    /// A role-world generation: the write-llm pass that forms one character's
    /// own understanding of the world's rules (feat/worldview slice 4).
    ///
    /// Its own kind, for the same reason as `StateLongTerm` and not only that
    /// one: the payloads are unrelated shapes. A long-term evaluation carries
    /// `observations`/`field`/`detail`, a role-world job carries a frozen
    /// `prompt`, and a reader for either would reject the other. Sharing a kind
    /// would move that mismatch to consumption time, where it is a silent
    /// skipped job rather than a refusal at submit time.
    RoleWorld,
    /// A character-card generation request raised by the chat LLM through
    /// `request_card_generation`.
    ///
    /// Its own kind, and not a write-lane job, because the payload is a
    /// different shape again (`intent`/`importance`/`cards_dir`) and because
    /// it runs on its own lane: a card generation is a bounded model loop that
    /// stages a proposal for the user to approve, so it must not sit behind
    /// memory extraction on the one model lease the write lane holds.
    CardGen,
}

/// What [`crate::Queue::cancel_unstarted_depending_on`] did.
///
/// Two lists rather than a count, because the two halves mean different things to
/// the user: the cancelled ones will not run and will not be charged for, and the
/// kept ones **have already started** — their results may already be part of the
/// world, so they are left alone on purpose.
#[derive(Debug, Clone, Default)]
pub struct CancelOutcome {
    /// Jobs that were still queued when the turn was replaced. They will not run.
    pub cancelled: Vec<Job>,
    /// Jobs that had already started. Left untouched — see the doc above.
    pub kept: Vec<Job>,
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
    /// 作废：这条任务所依据的对话已经被取代。
    ///
    /// # 与 `Failed` 的区别
    ///
    /// `failed` 是"还没做完"：搁置的任务会在下次启动时重放，重试逻辑仍然认它。
    /// `superseded` 是"不用再做了"：用户改了它依据的那条对话，这条任务算出来的
    /// 结果描述的是一个**已经不存在的版本**，重试一万次也还是错的。
    ///
    /// 所以它是一个**终态**，但不是失败：任务本身没出错，是它的前提没了。
    /// 它和 `done` 的区别也一样要看得见 —— `done` 说"这件事发生了"，`superseded`
    /// 说"这件事没有发生，因为依据没了"。
    ///
    /// # 保留在库里
    ///
    /// 这一行不被删掉。一个被作废的任务是"用户改了什么、因此哪些后台工作被丢弃了"
    /// 这件事的唯一记录；删掉它，审计面就只剩下一段沉默。
    #[allow(clippy::doc_markdown)]
    Superseded,
}

impl JobStatus {
    /// The stored string for this status. One place, so [`std::str::FromStr`]
    /// and `Display` cannot drift apart into a status that writes itself out
    /// and cannot read itself back.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Pending => "pending",
            JobStatus::Running => "running",
            JobStatus::Failed => "failed",
            JobStatus::Done => "done",
            JobStatus::Superseded => "superseded",
        }
    }
}

impl std::fmt::Display for JobStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The inverse of [`JobStatus::as_str`].
///
/// A real parser rather than another hand-written match inside the row reader:
/// adding a status and forgetting to teach the reader about it would make a
/// *persisted* job unreadable — the job is on disk, correct, and unfetchable.
/// So there is exactly one place a status is named.
impl std::str::FromStr for JobStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(JobStatus::Pending),
            "running" => Ok(JobStatus::Running),
            "failed" => Ok(JobStatus::Failed),
            "done" => Ok(JobStatus::Done),
            "superseded" => Ok(JobStatus::Superseded),
            other => Err(format!("unknown job status: {other}")),
        }
    }
}

/// The payload field that records which turns a job's result rests on.
///
/// One name for every kind that carries the dependency, because the queue has
/// to answer "which jobs depend on this turn?" without knowing what any
/// particular payload means. A job that reads live (the write lane) carries no
/// such field at all, and that absence is the truthful statement: it does not
/// depend on any frozen version of a turn.
pub const TURN_DEPENDENCY_FIELD: &str = "depends_on_turns";

/// The payload field that names the world a job belongs to.
///
/// Every handler already reads it to find the session whose data it is about
/// (`bg_jobs.rs` handlers, `from_payload`). Naming it here means the queue's
/// own session column and the handler's lookup cannot drift apart into two
/// spellings of the same idea.
pub const SESSION_FIELD: &str = "session_id";

/// The world this payload belongs to, or `""` if it does not say.
///
/// Empty is not "no world": it is "unrecorded". A job written before the
/// session column existed, or a payload that never carried a session, reads
/// back as empty — and an unrecorded job is never paused, because there is
/// nothing to say it belongs to.
#[must_use]
pub fn session_of(payload: &Value) -> String {
    payload
        .get(SESSION_FIELD)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// The turn ids a job's payload depends on.
///
/// Empty for a payload that records no dependency — a job written before the
/// field existed, or one that reads live. Empty is not "unknown": it means
/// "this job does not rest on any frozen turn", which is exactly what the
/// write lane is.
#[must_use]
pub fn dependencies_of(payload: &Value) -> Vec<String> {
    payload
        .get(TURN_DEPENDENCY_FIELD)
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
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
            "card_gen" => Ok(JobKind::CardGen),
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
            JobKind::CardGen => "card_gen",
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
        for kind in [
            JobKind::WriteLlm,
            JobKind::StateLlm,
            JobKind::StateLongTerm,
            JobKind::RoleWorld,
            JobKind::CardGen,
        ] {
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
    /// When this job's result was **applied to the world**, if it was.
    ///
    /// `None` for a job whose result has not been applied — which is not the
    /// same as "failed". A settlement's result is computed by the lane and
    /// applied by the chat loop, and this column is what tells the two apart.
    ///
    /// The lane that writes inside its handler marks the job consumed the
    /// moment the write lands. The settlement lane cannot: only the chat
    /// loop knows whether the state changes were applied.
    #[serde(default)]
    pub consumed_at: Option<i64>,
}

/// Configuration for the job queue.
#[derive(Debug, Clone)]
pub struct QueueConfig {
    /// Path to the SQLite database file.
    ///
    /// **Never guessed by this crate.** The queue belongs beside the world it
    /// serves — in the interactive app that is
    /// `<store-dir>/<stem>.jobs/<session>.db`, built by
    /// `dio_app::store::resolve_bg_queue_path_for`, one file per session so that
    /// a process opening its own world's queue cannot touch another's. Where the
    /// file goes is therefore the caller's decision, and this layer's answer to
    /// "where" used to be the string `"~/.diorama/background_jobs.db"` — an
    /// unexpanded tilde, which any caller that trusted it would have created as a
    /// directory named `~` inside the working directory it happened to have.
    /// `Default` hands back an empty path instead: opening it fails loudly at the
    /// call site that forgot to set it, rather than quietly making a database in
    /// the wrong place.
    pub db_path: PathBuf,
    /// Maximum backoff delay (default: 5 minutes).
    pub max_backoff: Duration,
    /// Base delay for exponential backoff (default: 500ms).
    pub base_delay: Duration,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            db_path: PathBuf::new(),
            max_backoff: Duration::from_secs(300), // 5 minutes
            base_delay: Duration::from_millis(500),
        }
    }
}

/// Queue statistics.
///
/// # Why `superseded` is counted on its own
///
/// The other four counters answer "what is the queue doing *now*": work
/// waiting, work in flight, work owed, work finished. A superseded job is
/// none of those — it is **history**, and folding it into `done` would make
/// the count say "12 done" when three of those never ran at all. The whole
/// point of the new state is to keep that difference visible, so it gets its
/// own column rather than being hidden inside a bucket that means something
/// else.
#[derive(Debug, Clone)]
pub struct QueueStats {
    pub pending: usize,
    pub running: usize,
    pub failed: usize,
    pub done: usize,
    /// Jobs dropped because the conversation they rested on was replaced.
    pub superseded: usize,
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
