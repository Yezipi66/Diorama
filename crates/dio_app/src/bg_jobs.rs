//! In-process consumer for the SQLite background job queue (BUG-3/5/7 fixes).
//!
//! The chat process is the queue's *only* consumer in the normal case. Jobs
//! submitted by the chat loop are processed by threads spawned right here,
//! so memories and state changes actually happen without any external worker
//! binary. The separate `dio_bg_worker` binary remains as an operator tool.
//!
//! BUG-5 lane design: two consumer threads share one SQLite file but each
//! fetches only its own kind, so a slow write job never delays a state job:
//!
//! ```text
//! background_jobs.db (one file, two lanes by `kind`)
//!   ├── state lane: strict temporal order, 50ms poll  ← soft-real-time
//!   └── write lane: watermark-serialized,   100ms poll ← batch
//! ```
//!
//! BUG-7 god's-eye view: the state LLM evaluates the FULL conversation
//! once per job — state is objective world fact (if the painter is injured,
//! he is injured whether or not the apothecary saw it), unlike memory which
//! is per-character witness. One LLM call replaces N per-character calls.
//!
//! Results flow back over an mpsc channel; the chat loop drains them at the
//! top of each user turn. State changes are applied to the kernel on the
//! main thread — the kernel never crosses a thread boundary.
//!
//! Failure contract (no dead letter, everything is processed):
//! - Store/model transport errors return `Err` → the queue schedules an
//!   exponential-backoff retry (capped at 5min; the cap IS the breaker).
//! - `max_retries = None` for LLM work: transient failures retry forever.
//! - A model refusal (`Extracted::Declined`) is a *successful* job.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Serialize;

use dio_bg_queue::queue::Job;
use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig};
use dio_core::session::position::HealthStatus;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_core::CharacterCard;
use dio_llm::WriteModel;
use dio_store::SqliteCharacterMemoryRepository;

use crate::dump::{Dump, DumpObserver};
use crate::extract::{extract_if_due, Extracted};
use crate::state_llm::{StateChange, StateLlm};

/// What a finished background job reports back to the chat loop.
#[derive(Debug)]
pub enum BgJobOutcome {
    /// A write_llm pass finished. `Declined`/`NotDue` are successes — see the
    /// module docs for why they must not be retried by the queue.
    WriteDone {
        /// Persistent queue identity for correlation and exact barriers.
        job_id: String,
        /// Whose memory the pass ran for.
        character: CharacterId,
        /// What the pass found.
        result: Extracted,
    },
    /// A write_llm pass hit a store error; the queue will retry it.
    WriteTrouble {
        /// Persistent queue identity for correlation and exact barriers.
        job_id: String,
        /// Whose memory the pass was for.
        character: CharacterId,
        /// User-safe description of the store trouble.
        error: String,
    },
    /// A state_llm pass proposed changes (possibly none).
    StateEvaluated {
        /// Persistent queue identity for correlation and exact barriers.
        job_id: String,
        /// Confirmed changes, ready to apply to the kernel.
        changes: Vec<StateChange>,
    },
    /// A state_llm pass failed; the queue will retry it.
    StateTrouble {
        /// Persistent queue identity for correlation and exact barriers.
        job_id: String,
        /// User-safe description of the failure.
        error: String,
    },
    /// debt-2 phase 7: a long-term evaluation finished. Carries the
    /// *validated* result — candidates that passed every mechanical check,
    /// each pinned to the card version it was checked against.
    ///
    /// Phase 8 applies them, and the outcome says what it became. The boundary
    /// is unchanged in kind: the evaluation is a value that crosses a function
    /// call, and `card_apply` decides mechanically whether the card may move.
    /// What this variant does *not* carry is a model, a prompt, or an opinion —
    /// the LLM's part is finished by the time an outcome exists.
    LongTermEvaluated {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// Whose long-term model was evaluated.
        character: CharacterId,
        /// The validated result.
        ///
        // Boxed: the evaluation carries the whole accepted and rejected lists,
        // and this enum crosses a thread boundary on every poll. Held inline it
        // grew past the size where returning an outcome is a copy — and every
        // handler returning `Handled` paid for the growth, not just this one.
        evaluation: Box<crate::long_term::LongTermEvaluation>,
        /// debt-2 phase 8: the card version the accepted candidates became,
        /// or `None` when none of them applied.
        ///
        /// A compact summary rather than the full outcome for the same reason
        /// the evaluation is boxed: this enum crosses a thread on every poll,
        /// and the full result holds a whole card. Boxed for the same reason —
        /// held inline it grew the `Err` half of every handler's `Handled` past
        /// the size clippy refuses, and every handler would have paid for a
        /// change only the long-term lane reports.
        applied: Option<Box<crate::card_apply::AppliedSummary>>,
    },
    /// A long-term evaluation failed; the queue will retry it.
    ///
    /// A failed evaluation is deliberately *not* a "nothing to change": the
    /// counter that scheduled it has already been cleared, so a lost evaluation
    /// would be invisible.
    LongTermTrouble {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// Whose long-term model was being evaluated.
        character: CharacterId,
        /// User-safe description of the failure.
        error: String,
    },
    /// A role-world was written, or the model declined to form one.
    ///
    /// Boxed for the reason given on `LongTermEvaluated`: this enum crosses a
    /// thread on every poll, and the reading is whole prose. A variant added
    /// inline would grow the `Err` half of every handler's `Handled` past the
    /// size clippy refuses, and every handler would pay for a change only this
    /// lane reports.
    RoleWorldSettled {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// Whose reading was formed.
        character: CharacterId,
        /// What happened, as a compact outcome rather than the text.
        outcome: Box<crate::role_world_prompt::RoleWorldOutcome>,
    },
    /// A role-world pass failed; the queue will retry it.
    ///
    /// A separate variant from `RoleWorldSettled`, and not cosmetic: the
    /// settled half also carries `Declined`, so reporting a failure through it
    /// would tell the user the character formed no view when in fact the pass is
    /// still queued. Mirrors the `LongTermEvaluated`/`LongTermTrouble` pair.
    RoleWorldTrouble {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// Whose reading was being formed.
        character: CharacterId,
        /// User-safe description of the failure.
        error: String,
    },
}

/// Redacted, frontend-safe representation of a [`BgJobOutcome`].
///
/// The chat loop forwards these over the Tauri event bridge. The DTO strips
/// every field the UI has no business seeing: prompts, endpoints, raw memory
/// contents, and revision identifiers. `error_redacted` carries only a coarse
/// enum label ("write_trouble", "state_trouble", …) — never the underlying
/// error string, which may embed a model endpoint or a prompt fragment.
#[derive(Debug, Serialize)]
pub struct BgJobOutcomeDto {
    /// Persistent queue identity for correlation.
    pub job_id: String,
    /// Discriminating label of the source variant ("write_done", "state_evaluated", …).
    pub kind: String,
    /// Coarse status: `"done"` or `"trouble"`.
    pub status: String,
    /// How many times the queue has retried this job.
    pub retry_count: u32,
    /// ISO-8601 timestamp when the next retry is due, if retrying.
    pub next_retry_at: Option<String>,
    /// Coarse label describing what went wrong, if `status == "trouble"`.
    pub error_redacted: Option<String>,
}

/// Queue statistics snapshot for the frontend.
#[derive(Serialize)]
pub struct QueueStats {
    pub pending: usize,
    pub running: usize,
    pub failed: usize,
    pub done: usize,
}

impl From<BgJobOutcome> for BgJobOutcomeDto {
    fn from(outcome: BgJobOutcome) -> Self {
        match outcome {
            BgJobOutcome::WriteDone { job_id, .. } => Self {
                job_id,
                kind: "write_done".into(),
                status: "done".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: None,
            },
            BgJobOutcome::WriteTrouble { job_id, .. } => Self {
                job_id,
                kind: "write_trouble".into(),
                status: "trouble".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: Some("write_trouble".into()),
            },
            BgJobOutcome::StateEvaluated { job_id, .. } => Self {
                job_id,
                kind: "state_evaluated".into(),
                status: "done".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: None,
            },
            BgJobOutcome::StateTrouble { job_id, .. } => Self {
                job_id,
                kind: "state_trouble".into(),
                status: "trouble".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: Some("state_trouble".into()),
            },
            BgJobOutcome::LongTermEvaluated { job_id, .. } => Self {
                job_id,
                kind: "long_term_evaluated".into(),
                status: "done".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: None,
            },
            BgJobOutcome::LongTermTrouble { job_id, .. } => Self {
                job_id,
                kind: "long_term_trouble".into(),
                status: "trouble".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: Some("long_term_trouble".into()),
            },
            BgJobOutcome::RoleWorldSettled { job_id, .. } => Self {
                job_id,
                kind: "role_world_settled".into(),
                status: "done".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: None,
            },
            BgJobOutcome::RoleWorldTrouble { job_id, .. } => Self {
                job_id,
                kind: "role_world_trouble".into(),
                status: "trouble".into(),
                retry_count: 0,
                next_retry_at: None,
                error_redacted: Some("role_world_trouble".into()),
            },
        }
    }
}

impl From<Job> for BgJobOutcomeDto {
    fn from(job: Job) -> Self {
        let done = job.status == JobStatus::Done;
        let next_retry_at = match (done, job.next_retry_at) {
            (false, Some(millis)) => chrono::DateTime::from_timestamp_millis(millis)
                .map(|dt| dt.to_rfc3339()),
            _ => None,
        };
        let error_redacted = if done {
            None
        } else {
            Some(job.status.to_string())
        };
        Self {
            job_id: job.id,
            kind: job.kind.to_string(),
            status: if done {
                "done".into()
            } else {
                "trouble".into()
            },
            retry_count: job.retry_count,
            next_retry_at,
            error_redacted,
        }
    }
}

/// The in-process queue consumer. Drop it to stop both lane threads
/// (in-flight jobs finish first; anything left `running` is recovered by the
/// next `Queue::open`).
pub struct BgJobRunner {
    result_rx: Receiver<BgJobOutcome>,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    handles: Vec<JoinHandle<()>>,
    /// Where the jobs live, so the chat loop can *ask* the state lane a question
    /// without joining it. `None` when the queue could not be opened at all.
    queue_path: Option<std::path::PathBuf>,
}

/// The backoff every lane uses, or the queue's own default when left unset.
///
/// A small struct rather than a `QueueConfig`, because the path is the runner's
/// own business and a caller that supplied one would be handing over a second
/// opinion about which database to use.
#[derive(Debug, Clone, Copy)]
pub struct QueueBackoff {
    /// First retry delay; doubled each attempt up to the ceiling.
    pub base_delay: Duration,
    /// The ceiling doubling stops at.
    pub max_backoff: Duration,
}

impl Default for QueueBackoff {
    fn default() -> Self {
        Self {
            base_delay: dio_bg_queue::QueueConfig::default().base_delay,
            max_backoff: dio_bg_queue::QueueConfig::default().max_backoff,
        }
    }
}

impl BgJobRunner {
    /// Spawn the lane consumers.
    ///
    /// `poll_interval` is the write lane's poll; the state lane polls at
    /// half that (soft-real-time). `repo` is cloned per lane (the r2d2 pool
    /// is shared). `state_llm` is moved into the state lane: after this
    /// point the main loop only *submits* state jobs.
    ///
    /// `cards` is the cast directory, and it gates the **long-term lane**
    /// (debt-2 phase 7). A long-term evaluation compares a character's state
    /// against the card that authored its baseline, so it needs the card as it
    /// reads *now* — not a copy frozen when the trigger fired. Without a
    /// library there is nothing to evaluate against, and a job left pending on
    /// disk is far better than one evaluated against an invented baseline.
    pub fn spawn<X>(
        queue_path: PathBuf,
        repo: SqliteCharacterMemoryRepository,
        writer: Option<X>,
        state_llm: Option<Box<dyn StateLlm>>,
        cards: Option<crate::cards::CardLibrary>,
        poll_interval: Duration,
        // The backoff for every lane below.
        //
        // Passed in rather than read from a `QueueConfig` default at each of the
        // three call sites, because that is the bug this replaces: the overrides
        // were wired into `chat.rs`'s own queue handle, which the lanes never
        // touch — each opens its own handle to the same file with the default
        // config. So a test could set a millisecond backoff and every lane kept
        // the five-minute one, and nothing failed. The override looked applied
        // and was not, in every lane that actually does the retrying.
        queue_backoff: QueueBackoff,
    ) -> Self
    where
        X: WriteModel + Send + Sync + Clone + 'static,
    {
        let (result_tx, result_rx) = channel::<BgJobOutcome>();
        // mpsc Receiver is not Clone — use a shared stop flag instead.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut handles = Vec::new();
        let mut any_lane = false;
        // Kept for the read-only lane probe below; the lanes take ownership of
        // their own handles to the same file.
        let probe_path = queue_path.clone();

        // State lane: strict temporal order — an "injure" must never be
        // applied after a later "heal". Faster poll (soft-real-time).
        if let Some(state) = state_llm {
            match Queue::open(QueueConfig {
                db_path: queue_path.clone(),
                base_delay: queue_backoff.base_delay,
                max_backoff: queue_backoff.max_backoff,
            }) {
                Ok(mut queue) => {
                    let state_arc: Arc<dyn StateLlm> = Arc::from(state);
                    // Cloned before either lane takes it: the state lane and
                    // the long-term lane share one model handle rather than
                    // each owning a second one over the same endpoint.
                    let long_term_arc = Arc::clone(&state_arc);
                    let state_repo = repo.clone();
                    let state_tx = result_tx.clone();
                    let state_stop = stop.clone();
                    let state_poll = poll_interval / 2;
                    handles.push(std::thread::spawn(move || {
                        while !state_stop.load(std::sync::atomic::Ordering::Relaxed) {
                            match queue.fetch_next_of(JobKind::StateLlm, true) {
                                Ok(Some(job)) => {
                                    let outcome = handle_state(&job, &state_repo, &state_arc);
                                    finish(&mut queue, &job, outcome, &state_tx);
                                }
                                Ok(None) => std::thread::sleep(state_poll),
                                Err(_) => std::thread::sleep(Duration::from_millis(200)),
                            }
                        }
                    }));
                    any_lane = true;

                    // debt-2 phase 7: the long-term lane. A *third* lane, not
                    // a second fetch inside the state lane: this one is
                    // low-frequency, unbounded by the settlement barrier, and
                    // gated on a card library existing. Sharing the state lane
                    // would put a multi-minute reading of fifty rounds of
                    // dialogue in front of every state settlement behind it.
                    if let Some(cards) = cards {
                        match Queue::open(QueueConfig {
                            db_path: queue_path.clone(),
                            base_delay: queue_backoff.base_delay,
                            max_backoff: queue_backoff.max_backoff,
                        }) {
                            Ok(mut queue) => {
                                let long_arc = long_term_arc;
                                let long_repo = repo.clone();
                                let long_tx = result_tx.clone();
                                let long_stop = stop.clone();
                                let long_poll = poll_interval * 5;
                                handles.push(std::thread::spawn(move || {
                                    while !long_stop.load(std::sync::atomic::Ordering::Relaxed) {
                                        // `strict_order = false`. Ordering
                                        // is a property of *applying* state
                                        // ("injure" before "heal"); this lane
                                        // applies nothing, and a long-term
                                        // evaluation whose model is down must
                                        // not hold up the ones behind it.
                                        match queue.fetch_next_of(JobKind::StateLongTerm, false) {
                                            Ok(Some(job)) => {
                                                let outcome = handle_long_term(
                                                    &job, &long_repo, &long_arc, &cards,
                                                );
                                                finish(&mut queue, &job, outcome, &long_tx);
                                            }
                                            Ok(None) => std::thread::sleep(long_poll),
                                            Err(_) => {
                                                std::thread::sleep(Duration::from_millis(200))
                                            }
                                        }
                                    }
                                }));
                            }
                            Err(e) => {
                                eprintln!(
                                    "⚠ 后台队列长期评估道启动失败（任务将保留在队列中）: {e}"
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    // Bilingual-ready: lane unavailable means its jobs stay
                    // pending on disk — nothing is lost, but nothing progresses
                    // until the next chat starts (or dio_bg_worker is run).
                    eprintln!("⚠ 后台队列 state 道启动失败（任务将保留在队列中）: {e}");
                }
            }
        }

        // Write lane: no strict order — the extraction watermark naturally
        // serializes passes (a later pass covers an earlier un-extracted
        // segment; the earlier job then returns Stale).
        if let Some(w) = writer {
            match Queue::open(QueueConfig {
                db_path: queue_path,
                base_delay: queue_backoff.base_delay,
                max_backoff: queue_backoff.max_backoff,
            }) {
                Ok(mut queue) => {
                    let write_repo = repo;
                    let write_tx = result_tx;
                    let write_stop = stop.clone();
                    handles.push(std::thread::spawn(move || {
                        while !write_stop.load(std::sync::atomic::Ordering::Relaxed) {
                            // RoleWorld is polled on this same lane and by
                            // the same write model, one job at a time. Two
                            // reasons it is not its own thread: the model is a
                            // single leased resource, so a second consumer would
                            // contend for the same quota; and a role-world pass is
                            // rare enough that giving it a lane would leave that
                            // lane idle almost always.
                            //
                            // Polled first, because a role-world is worth more to
                            // the next turn than a memory is: it is rendered into
                            // the prompt, whereas a memory is recalled on demand.
                            let mut idle = true;
                            match queue.fetch_next_of(JobKind::RoleWorld, false) {
                                Ok(Some(job)) => {
                                    let outcome = handle_role_world(&job, &write_repo, &w);
                                    finish(&mut queue, &job, outcome, &write_tx);
                                    idle = false;
                                }
                                Ok(None) => {}
                                Err(_) => {
                                    idle = false;
                                    std::thread::sleep(Duration::from_millis(200));
                                }
                            }
                            if idle {
                                match queue.fetch_next_of(JobKind::WriteLlm, false) {
                                    Ok(Some(job)) => {
                                        let outcome = handle_write(&job, &write_repo, &w);
                                        finish(&mut queue, &job, outcome, &write_tx);
                                    }
                                    Ok(None) => std::thread::sleep(poll_interval),
                                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                                }
                            }
                        }
                    }));
                    any_lane = true;
                }
                Err(e) => {
                    eprintln!("⚠ 后台队列 write 道启动失败（任务将保留在队列中）: {e}");
                }
            }
        }

        if !any_lane {
            return Self::broken();
        }

        Self {
            result_rx,
            stop_flag: stop,
            handles,
            queue_path: Some(probe_path),
        }
    }

    /// Is the state lane parked on a job that is still inside its backoff?
    ///
    /// The question the chat loop has to ask *before* it waits on its own
    /// settlement. The state lane is `strict_order`: while the oldest job is
    /// backing off, nothing behind it runs. So after one rate-limited round,
    /// every later round's settlement is queued but unrunnable until that
    /// backoff expires — and a barrier that waits for its own job would sit
    /// silent for the whole outage, round after round, looking exactly like a
    /// hung program.
    ///
    /// It is not a question about *this* job but about the lane in front of it,
    /// which is why it needs a probe rather than a peek at the job: the caller
    /// has no handle on the queue the lane thread owns.
    ///
    /// Failure answers `false` (assume the lane can run). That is the safe
    /// direction: a probe that cannot read says nothing about whether the job
    /// will run, and falling back to waiting preserves the old behaviour
    /// rather than inventing a stall.
    #[must_use]
    pub fn state_lane_backed_off(&self) -> bool {
        let Some(path) = self.queue_path.as_deref() else {
            return false;
        };
        dio_bg_queue::recovery::probe_lane_head_in_backoff(path, dio_bg_queue::JobKind::StateLlm)
            .unwrap_or(false)
    }

    /// Blocking recv with timeout. Returns `Err(Timeout)` if nothing arrives
    /// within `timeout`; `Err(Disconnected)` when all senders are dropped.
    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<BgJobOutcome, std::sync::mpsc::RecvTimeoutError> {
        self.result_rx.recv_timeout(timeout)
    }

    /// Wait for exactly one state-settlement job, ignoring unrelated write
    /// outcomes. A failed state job keeps its queue identity and is surfaced;
    /// callers must not proceed to state-dependent selection on that outcome.
    pub fn wait_for_job(
        &self,
        job_id: &str,
        timeout: Duration,
    ) -> Result<BgJobOutcome, std::sync::mpsc::RecvTimeoutError> {
        loop {
            let outcome = self.result_rx.recv_timeout(timeout)?;
            let matches = match &outcome {
                BgJobOutcome::WriteDone { job_id: id, .. }
                | BgJobOutcome::WriteTrouble { job_id: id, .. }
                | BgJobOutcome::StateEvaluated { job_id: id, .. }
                | BgJobOutcome::StateTrouble { job_id: id, .. }
                | BgJobOutcome::LongTermEvaluated { job_id: id, .. }
                | BgJobOutcome::LongTermTrouble { job_id: id, .. }
                | BgJobOutcome::RoleWorldSettled { job_id: id, .. }
                | BgJobOutcome::RoleWorldTrouble { job_id: id, .. } => id == job_id,
            };
            if matches {
                return Ok(outcome);
            }
        }
    }

    /// Take every outcome that has arrived so far, without blocking.
    pub fn drain(&self) -> Vec<BgJobOutcome> {
        let mut out = Vec::new();
        while let Ok(o) = self.result_rx.try_recv() {
            out.push(o);
        }
        out
    }

    /// A runner whose threads could not start. `drain` always returns empty;
    /// jobs stay queued on disk.
    fn broken() -> Self {
        let (tx, rx) = channel::<BgJobOutcome>();
        drop(tx);
        Self {
            result_rx: rx,
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            handles: Vec::new(),
            queue_path: None,
        }
    }
}

impl Drop for BgJobRunner {
    fn drop(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

/// Outcome of one handler run: `Ok` = job succeeded (even "nothing to do"),
/// `Err` carries the user-facing outcome plus the retry reason.
type Handled = Result<BgJobOutcome, (BgJobOutcome, String)>;

/// Commit a finished job: mark done on success, mark failed (retry path) on
/// trouble, and forward the outcome to the chat loop either way.
fn finish(queue: &mut Queue, job: &Job, outcome: Handled, tx: &Sender<BgJobOutcome>) {
    match outcome {
        Ok(o) => {
            let _ = queue.mark_done(&job.id);
            let _ = tx.send(o);
        }
        Err((o, why)) => {
            // Transient trouble → the queue retries (backoff cap 5min is
            // the breaker). max_retries=None on our submissions means this
            // never parks.
            let _ = queue.mark_failed(&job.id, &why);
            let _ = tx.send(o);
        }
    }
}

/// The card a job carries, brought to the current schema version.
///
/// A queued job outlives the build that enqueued it: the payload is JSON on
/// disk, written before an upgrade and read after one. So the card in it is
/// whatever shape it was serialized in, and a job left across a schema bump
/// would otherwise hand the writer a card missing a field this code expects —
/// or, once the field has a `#[serde(default)]`, quietly hand it a card whose
/// version label says otherwise.
///
/// The same [`crate::cards`] path the library uses, so a card from a queue and
/// a card from a file reach a model in the same shape.
fn card_from_payload(value: Option<&serde_json::Value>) -> Result<Option<CharacterCard>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    // Re-serialized rather than deserialized into the struct first: the
    // migration reads the version off the *document*, and a struct that has
    // already been parsed has forgotten whether it declared one.
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    match dio_core::card_schema::migrate_card_json(&text) {
        Ok(migration) => Ok(Some(migration.card)),
        // A card from a newer build is not retryable: retrying re-reads the same
        // payload and reaches the same refusal.
        Err(e) => Err(e.to_string()),
    }
}

/// Process one WriteLlm job: run the extraction pass for one character.
fn handle_write<X: WriteModel>(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    writer: &X,
) -> Handled {
    let session = match job.payload.get("session_id").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return Err(trouble_no_retry(job, "missing session_id in job payload")),
    };
    let character = match job.payload.get("character_id").and_then(|v| v.as_str()) {
        Some(c) => match CharacterId::try_new(c) {
            Ok(id) => id,
            Err(e) => return Err(trouble_no_retry(job, &format!("bad character_id: {e}"))),
        },
        None => return Err(trouble_no_retry(job, "missing character_id in job payload")),
    };
    let card: Option<CharacterCard> = match card_from_payload(job.payload.get("card")) {
        Ok(c) => c,
        Err(why) => return Err(trouble_no_retry(job, &format!("bad card: {why}"))),
    };

    // A fresh clone per attempt: the r2d2 pool is shared, so this is cheap
    // and safe alongside the main thread's repo.
    let mut repo = repo.clone();
    let session = SessionId::new(session);
    // BUG-14 fix: if the payload carries a dump_path, use a real
    // DumpObserver; otherwise fall back to the no-op unit observer.
    // The old code always passed &mut () so --dump was silently ignored
    // on the queue path.
    // feat/llm-tools Phase 1: build the current position map from
    // character_states so extraction filters by character perspective.
    // Missing rows (single-character sessions never write them) simply
    // stay absent → visible_turns fails open → old behaviour preserved.
    let mut positions: std::collections::HashMap<
        CharacterId,
        dio_core::session::position::CharacterPosition,
    > = std::collections::HashMap::new();
    if let Ok(rows) = repo.all_character_states(&session) {
        for (id, _health, pos) in rows {
            positions.insert(id, pos);
        }
    }

    // feat/llm-tools Phase 7: pre-load this scope's unconsumed chat marks.
    let pending = repo
        .pending_marks_for(&session, &character, 8)
        .unwrap_or_default();
    let mark_ids: Vec<i64> = pending.iter().map(|m| m.id).collect();
    let marks: Vec<dio_llm::MarkedSpan> = pending
        .into_iter()
        .map(|m| dio_llm::MarkedSpan {
            text: m.body,
            reason: m.reason,
        })
        .collect();

    let dump_path = job
        .payload
        .get("dump_path")
        .and_then(|v| v.as_str())
        .map(std::path::PathBuf::from);
    let mut observer: Option<DumpObserver> =
        dump_path.map(|p| DumpObserver::new(Some(Dump::new(p))));
    if let Some(ref mut obs) = observer {
        let result = extract_if_due(
            &mut repo,
            &session,
            &character,
            writer,
            obs,
            card.as_ref(),
            &positions,
            &marks,
        );
        // Consume marks only on a commit: Declined/NotDue/Stale leave them
        // pending so the next pass sees them again.
        if matches!(result, Ok(Extracted::Committed { .. })) {
            let _ = repo.mark_consumed(&mark_ids);
        }
        match result {
            Ok(result) => Ok(BgJobOutcome::WriteDone {
                job_id: job.id.clone(),
                character,
                result,
            }),
            Err(e) => Err((
                BgJobOutcome::WriteTrouble {
                    job_id: job.id.clone(),
                    character,
                    error: e.to_string(),
                },
                e.to_string(),
            )),
        }
    } else {
        let result = extract_if_due(
            &mut repo,
            &session,
            &character,
            writer,
            &mut (),
            card.as_ref(),
            &positions,
            &marks,
        );
        if matches!(result, Ok(Extracted::Committed { .. })) {
            let _ = repo.mark_consumed(&mark_ids);
        }
        match result {
            Ok(result) => Ok(BgJobOutcome::WriteDone {
                job_id: job.id.clone(),
                character,
                result,
            }),
            Err(e) => Err((
                BgJobOutcome::WriteTrouble {
                    job_id: job.id.clone(),
                    character,
                    error: e.to_string(),
                },
                e.to_string(),
            )),
        }
    }
}

/// A malformed payload is OUR bug, not a transient failure. We still surface
/// it through the trouble channel (visible, not silent) and let the queue
/// retry it — parse failures are instant (no LLM call), so retrying until a
/// code fix lands costs nothing.
fn trouble_no_retry(job: &Job, why: &str) -> (BgJobOutcome, String) {
    let why = why.to_owned();
    (
        BgJobOutcome::WriteTrouble {
            job_id: job.id.clone(),
            character: CharacterId::new("char_00000000"),
            error: why.clone(),
        },
        why,
    )
}

/// Process one RoleWorld job: ask the write model what this character has
/// worked out about the world's rules, and store it.
///
/// # Why the prompt is not built here
///
/// The payload carries the assembled prompt, frozen at submit time. That is the
/// whole reason a retry means the same thing twice — a handler that re-read the
/// store would ask a slightly different question on each attempt, and a role-
/// world is a *settled position* that every later prompt renders. See
/// `role_world_job`.
///
/// # Why a decline is a success
///
/// An empty answer means the character formed no view. Retrying would re-ask a
/// question already answered, so this reports `Declined` and the queue finishes
/// the job — the same distinction `WriteModel::extract` draws.
fn handle_role_world<X: WriteModel>(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    writer: &X,
) -> Handled {
    // Both unparseable-payload and unusable-character are **not retryable**:
    // each is re-read identically on every attempt, so retrying spends the whole
    // backoff schedule to arrive at the same refusal. They are reported as
    // troubles so the job fails visibly instead of looping quietly — and as
    // `RoleWorldTrouble` rather than `WriteTrouble`, so a role-world failure is
    // not filed under memory extraction in whatever reads these.
    let parsed = match crate::role_world_job::RoleWorldJob::from_payload(&job.payload) {
        Ok(p) => p,
        Err(why) => {
            return Err((
                BgJobOutcome::RoleWorldTrouble {
                    job_id: job.id.clone(),
                    character: CharacterId::new("char_00000000"),
                    error: why.clone(),
                },
                why,
            ));
        }
    };

    let character = match parsed.character() {
        Ok(c) => c,
        Err(why) => {
            return Err((
                BgJobOutcome::RoleWorldTrouble {
                    job_id: job.id.clone(),
                    character: CharacterId::new("char_00000000"),
                    error: why.clone(),
                },
                why,
            ));
        }
    };

    let answer = match writer.role_world(&parsed.prompt) {
        Ok(a) => a,
        // Retryable: a transport failure says nothing about the question, and
        // the queue's backoff is the right place to absorb it.
        Err(e) => {
            let why = format!("write model failed on a role-world pass: {e}");
            return Err((
                BgJobOutcome::RoleWorldTrouble {
                    job_id: job.id.clone(),
                    character,
                    error: why.clone(),
                },
                why,
            ));
        }
    };

    match crate::role_world_prompt::apply_role_world(repo, &parsed, &answer) {
        Ok(outcome) => Ok(BgJobOutcome::RoleWorldSettled {
            job_id: job.id.clone(),
            character,
            outcome: Box::new(outcome),
        }),
        // A store refusal here is retryable in principle and pointless in
        // practice — but it is reported as a trouble rather than a decline,
        // because "the position could not be written" and "the character formed
        // no view" are different facts and the user must not be told the latter.
        Err(why) => Err((
            BgJobOutcome::RoleWorldTrouble {
                job_id: job.id.clone(),
                character,
                error: why.clone(),
            },
            why,
        )),
    }
}

/// Process one StateLlm job (BUG-7: god's-eye view).
///
/// The FULL recent conversation goes to the state LLM in ONE call — state is
/// objective world fact, not per-character witness. The prompt itself
/// carries the conservative rule: only change state on conclusive evidence;
/// when in doubt, change nothing (killing a healthy character by mistake is
/// the state-domain version of "a wrong recall is far worse than no recall").
fn handle_state(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    state_llm: &Arc<dyn StateLlm>,
) -> Handled {
    let session = match job.payload.get("session_id").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => {
            return Err((
                BgJobOutcome::StateTrouble {
                    job_id: job.id.clone(),
                    error: "missing session_id".into(),
                },
                "missing session_id in job payload".into(),
            ))
        }
    };
    let characters: Vec<(CharacterId, CharacterCard, HealthStatus, String)> =
        match job.payload.get("characters") {
            Some(v) => match serde_json::from_value(v.clone()) {
                Ok(c) => c,
                Err(e) => {
                    return Err((
                        BgJobOutcome::StateTrouble {
                            job_id: job.id.clone(),
                            error: format!("bad characters: {e}"),
                        },
                        format!("bad characters payload: {e}"),
                    ))
                }
            },
            None => {
                return Err((
                    BgJobOutcome::StateTrouble {
                        job_id: job.id.clone(),
                        error: "missing characters".into(),
                    },
                    "missing characters in job payload".into(),
                ))
            }
        };

    // A settlement payload carries the complete user round captured by the
    // chat loop. Keep a repo fallback for older jobs so persisted jobs remain
    // runnable after upgrade.
    let visible: Vec<String> = match job.payload.get("transcript").and_then(|v| v.as_array()) {
        Some(turns) => turns
            .iter()
            .filter_map(|turn| turn.as_str().map(str::to_owned))
            .collect(),
        None => {
            let turns = match repo.recent_turns(&SessionId::new(session), 50) {
                Ok(t) => t,
                Err(e) => {
                    return Err((
                        BgJobOutcome::StateTrouble {
                            job_id: job.id.clone(),
                            error: format!("cannot read turns: {e}"),
                        },
                        format!("cannot read turns: {e}"),
                    ))
                }
            };
            turns.iter().map(|t| t.body.clone()).collect()
        }
    };

    if visible.is_empty() {
        return Ok(BgJobOutcome::StateEvaluated {
            job_id: job.id.clone(),
            changes: Vec::new(),
        });
    }

    // feat/llm-tools Phase 6: a chat-LLM proposal, if the job carries one,
    // routes through evaluate_state_with_proposal — the god's-eye judge
    // verifies the claim against the transcript.
    let proposal: Option<crate::state_llm::StateProposal> = job
        .payload
        .get("proposal")
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    // One evaluation for the whole roster. The observer id is a formality of
    // the trait signature (`StateLlm::evaluate_state` predates the god's-eye
    // design); the implementation ignores it.
    let observer = characters
        .first()
        .map(|(id, _, _, _)| id.clone())
        .unwrap_or_else(|| CharacterId::new("char_00000000"));
    let history: Vec<(String, Vec<String>)> = characters
        .iter()
        .map(|(id, _, _, _)| {
            let rows = repo
                .state_history_for(&SessionId::new(session), id, 20)
                .unwrap_or_default()
                .into_iter()
                .map(|entry| {
                    format!(
                        "{}:{}:{}:{}:{} ({})",
                        entry.health,
                        entry.realm,
                        entry.zone,
                        entry.scene,
                        entry.detail,
                        entry.reason
                    )
                })
                .collect();
            (id.as_str().to_string(), rows)
        })
        .collect();

    let evaluated = match &proposal {
        Some(p) => state_llm.evaluate_state_with_proposal_and_history(
            &observer,
            &characters,
            &visible,
            p,
            &history,
        ),
        None => state_llm.evaluate_state_with_history(&observer, &characters, &visible, &history),
    };
    match evaluated {
        Ok(changes) => {
            // Two-phase commit: confirm each change before applying.
            let confirmed: Vec<StateChange> = changes
                .into_iter()
                .filter(|c| state_llm.confirm_state_change(c).unwrap_or(false))
                .collect();
            Ok(BgJobOutcome::StateEvaluated {
                job_id: job.id.clone(),
                changes: confirmed,
            })
        }
        Err(e) => Err((
            BgJobOutcome::StateTrouble {
                job_id: job.id.clone(),
                error: e.to_string(),
            },
            e.to_string(),
        )),
    }
}

/// Process one `StateLongTerm` job (debt-2 phase 7).
///
/// The whole interval, then one question. A divergence counter reached its
/// threshold, so a character's state has sat away from the baseline its card
/// authored for a long continuous stretch; this asks whether the *card* is out
/// of date or the story simply moved, and turns the answer into mechanically
/// checked candidates.
///
/// Three things this handler cannot do, each enforced elsewhere and each worth
/// naming here:
///
/// - It never writes a card. The result is a value; phase 8 applies it.
/// - It never judges a relationship. Validation refuses those candidates even
///   when a card declares them mutable, because a feeling belongs to the
///   character who expressed it.
/// - It never loses a failure. A transport error, a malformed payload, or a
///   missing card all return trouble, and the queue re-queues with backoff —
///   the counter that scheduled this job has already been cleared, so a
///   dropped evaluation would leave a drifted character with no record that
///   anything was due.
fn handle_long_term(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    state_llm: &Arc<dyn StateLlm>,
    cards: &crate::cards::CardLibrary,
) -> Handled {
    let request = match crate::divergence::LongTermEvaluationRequest::from_payload(&job.payload) {
        Ok(request) => request,
        Err(e) => {
            let why = format!("bad long-term payload: {e}");
            return Err((
                BgJobOutcome::LongTermTrouble {
                    job_id: job.id.clone(),
                    character: CharacterId::new("char_00000000"),
                    error: why.clone(),
                },
                why,
            ));
        }
    };
    let character = match CharacterId::try_new(&request.character) {
        Ok(id) => id,
        Err(e) => {
            let why = format!("bad character id in the long-term job: {e}");
            return Err((
                BgJobOutcome::LongTermTrouble {
                    job_id: job.id.clone(),
                    character: CharacterId::new("char_00000000"),
                    error: why.clone(),
                },
                why,
            ));
        }
    };

    // The card is read from the *library*, not from the payload. Phase 6's
    // trigger deliberately submitted a pointer and some evidence, never a copy
    // of the card: a frozen copy would let a candidate be computed against a
    // version that has since moved, and the only honest baseline is the one on
    // disk right now. A character with no card on file is trouble, because
    // without a baseline there is nothing to compare and "nothing to change"
    // would be indistinguishable from a real conclusion.
    let repo = repo.clone();
    let context = match crate::long_term::gather_context(&repo, &request, cards) {
        Ok(context) => context,
        Err(e) => {
            return Err((
                BgJobOutcome::LongTermTrouble {
                    job_id: job.id.clone(),
                    character,
                    error: e.clone(),
                },
                e,
            ));
        }
    };

    match state_llm.evaluate_long_term(&context) {
        Ok(verdict) => {
            let evaluation = crate::long_term::validate(&context, &verdict);
            // Phase 8: the accepted candidates become a card version. This is
            // the only place in the crate that writes a card, it runs *after*
            // validation, and it is a separate module with no model in scope —
            // see `card_apply`'s header for why the handover is a value crossing
            // a call rather than a shared struct.
            //
            // A failure to apply is reported, never swallowed and never retried
            // as a job: the evaluation happened and its verdict is in the
            // outcome, so re-running the model would only produce a second
            // opinion about an interval already judged. The refused claims ride
            // along in the summary instead.
            let applied = apply_long_term(&repo, &evaluation, &context);
            Ok(BgJobOutcome::LongTermEvaluated {
                job_id: job.id.clone(),
                character,
                evaluation: Box::new(evaluation),
                applied,
            })
        }
        Err(e) => Err((
            BgJobOutcome::LongTermTrouble {
                job_id: job.id.clone(),
                character,
                error: e.to_string(),
            },
            e.to_string(),
        )),
    }
}

/// Apply one long-term evaluation to the character's card version chain.
///
/// Seeds the baseline first, so "restore the card as authored" is always
/// expressible: without a v0 there is nothing to roll back *to*.
///
/// Never returns an error. An evaluation whose candidates cannot be applied is a
/// conclusion — "this drift is not a change to the card" — and it is reported
/// through the summary's refused list. The one thing it will not do is fail the
/// job, because the job's job is done and re-running it would ask a model the
/// same question twice.
fn apply_long_term(
    repo: &SqliteCharacterMemoryRepository,
    evaluation: &crate::long_term::LongTermEvaluation,
    context: &crate::long_term::LongTermContext,
) -> Option<Box<crate::card_apply::AppliedSummary>> {
    let recorded_at = SqliteCharacterMemoryRepository::card_revision_now_millis();
    if let Err(e) =
        crate::card_apply::seed_baseline(repo, &evaluation.character, &context.card, recorded_at)
    {
        eprintln!(
            "⚠ 记录 {} 的角色卡基线失败，本次评估不写入新版本: {e} / \
             could not record {}'s card baseline, so this evaluation writes no \
             new version: {e}",
            evaluation.character, evaluation.character
        );
        return None;
    }
    // Through `commit_card_change`, not `apply_evaluation` directly. The
    // evaluation decided the card was out of date; the version it produces is a
    // new baseline, and the state's copy of the changed field plus that field's
    // divergence streak both have to follow it. The streak in particular is the
    // counter this whole job was scheduled by — routing around the re-base
    // would let it re-fire on every subsequent round for a field that has just
    // been agreed with.
    match crate::card_apply::commit_card_change(
        repo,
        &evaluation.session,
        &evaluation.character,
        || {
            crate::card_apply::apply_evaluation(repo, evaluation, recorded_at).and_then(|outcome| {
                // A batch that changed nothing has no version, and so nothing
                // to re-base against. The closure still has to answer, and the
                // answer is the head that is already in force — re-basing to
                // it is a no-op, which is exactly right.
                let revision = outcome
                    .revision
                    .clone()
                    .or_else(|| crate::card_apply::head_revision(repo, &evaluation.character).ok())
                    .ok_or(dio_core::card_revision::HistoryError::UnknownCharacter {
                        character: evaluation.character.clone(),
                    })?;
                Ok((outcome, revision))
            })
        },
    ) {
        Ok(outcome) => {
            if !outcome.refused.is_empty() {
                for refused in &outcome.refused {
                    eprintln!(
                        "⚠ 长期变更候选未被应用（{}）：{} / \
                         a long-term change candidate was not applied ({}): {}",
                        refused.field, refused.reason, refused.field, refused.reason
                    );
                }
            }
            crate::card_apply::AppliedSummary::of(&outcome).map(Box::new)
        }
        Err(crate::card_apply::CardChangeError::Apply(e)) => {
            eprintln!(
                "⚠ 应用长期评估失败，卡片未变: {e} / \
                 could not apply the long-term evaluation; the card did not move: {e}"
            );
            None
        }
        Err(e) => {
            eprintln!(
                "⚠ 长期评估已写入新版本，但状态与计数器未跟随: {e} / \
                 the evaluation wrote a new card version but the state and the \
                 counters did not follow it: {e}"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::extraction::TurnSeq;

    // ---------------------------------------------------------------------------
    // BgJobOutcomeDto conversion tests
    // ---------------------------------------------------------------------------

    const SENSITIVE_MARKER: &str = "SENSITIVE_MARKER_9f3a7c";

    fn write_done_outcome() -> BgJobOutcome {
        BgJobOutcome::WriteDone {
            job_id: "job-001".into(),
            character: CharacterId::new("char_00000001"),
            result: Extracted::Committed {
                proposed: 3,
                promoted: 2,
                through: TurnSeq::new(42),
            },
        }
    }

    fn write_trouble_outcome() -> BgJobOutcome {
        BgJobOutcome::WriteTrouble {
            job_id: "job-002".into(),
            character: CharacterId::new("char_00000001"),
            error: format!("endpoint https://{SENSITIVE_MARKER}.internal/v1 failed"),
        }
    }

    fn state_evaluated_outcome() -> BgJobOutcome {
        BgJobOutcome::StateEvaluated {
            job_id: "job-003".into(),
            changes: vec![StateChange::SetHealth {
                character: CharacterId::new("char_00000001"),
                health: HealthStatus::Injured,
            }],
        }
    }

    fn state_trouble_outcome() -> BgJobOutcome {
        BgJobOutcome::StateTrouble {
            job_id: "job-004".into(),
            error: format!("state LLM prompt leak: {SENSITIVE_MARKER}"),
        }
    }

    fn long_term_evaluated_outcome() -> BgJobOutcome {
        BgJobOutcome::LongTermEvaluated {
            job_id: "job-005".into(),
            character: CharacterId::new("char_00000001"),
            evaluation: Box::new(crate::long_term::LongTermEvaluation {
                session: SessionId::new("sess-001"),
                character: CharacterId::new("char_00000001"),
                divergent_field: "core_personality".into(),
                observations: 7,
                threshold: 5,
                summary: "drift detected".into(),
                accepted: vec![crate::long_term::AcceptedCandidate {
                    candidate: crate::long_term::CardChangeCandidate {
                        character: "char_00000001".into(),
                        field: format!("personality_{SENSITIVE_MARKER}"),
                        before: "calm".into(),
                        after: "anxious".into(),
                        reason: format!("observed repeatedly: {SENSITIVE_MARKER}"),
                        source_turn_ids: vec!["turn-1".into(), "turn-2".into()],
                    },
                    base_card_version: "v3".into(),
                }],
                rejected: vec![crate::long_term::RejectedCandidate {
                    candidate: crate::long_term::CardChangeCandidate {
                        character: "char_00000001".into(),
                        field: "relationship".into(),
                        before: "neutral".into(),
                        after: "close".into(),
                        reason: "relationship field".into(),
                        source_turn_ids: vec![],
                    },
                    reason: crate::long_term::LockedField::RelationshipOwnedElsewhere {
                        field: "relationship".into(),
                    },
                }],
            }),
            applied: None,
        }
    }

    fn long_term_trouble_outcome() -> BgJobOutcome {
        BgJobOutcome::LongTermTrouble {
            job_id: "job-006".into(),
            character: CharacterId::new("char_00000001"),
            error: format!("card revision {SENSITIVE_MARKER} unavailable"),
        }
    }

    fn role_world_settled_outcome() -> BgJobOutcome {
        BgJobOutcome::RoleWorldSettled {
            job_id: "job-007".into(),
            character: CharacterId::new("char_00000001"),
            outcome: Box::new(crate::role_world_prompt::RoleWorldOutcome::Stored { version: 5 }),
        }
    }

    fn role_world_trouble_outcome() -> BgJobOutcome {
        BgJobOutcome::RoleWorldTrouble {
            job_id: "job-008".into(),
            character: CharacterId::new("char_00000001"),
            error: format!("role-world prompt: {SENSITIVE_MARKER}"),
        }
    }

    #[test]
    fn write_done_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(write_done_outcome());
        assert_eq!(dto.job_id, "job-001");
        assert_eq!(dto.kind, "write_done");
        assert_eq!(dto.status, "done");
        assert_eq!(dto.retry_count, 0);
        assert!(dto.next_retry_at.is_none());
        assert!(dto.error_redacted.is_none());
    }

    #[test]
    fn write_trouble_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(write_trouble_outcome());
        assert_eq!(dto.job_id, "job-002");
        assert_eq!(dto.kind, "write_trouble");
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.error_redacted.as_deref(), Some("write_trouble"));
    }

    #[test]
    fn state_evaluated_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(state_evaluated_outcome());
        assert_eq!(dto.job_id, "job-003");
        assert_eq!(dto.kind, "state_evaluated");
        assert_eq!(dto.status, "done");
        assert!(dto.error_redacted.is_none());
    }

    #[test]
    fn state_trouble_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(state_trouble_outcome());
        assert_eq!(dto.job_id, "job-004");
        assert_eq!(dto.kind, "state_trouble");
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.error_redacted.as_deref(), Some("state_trouble"));
    }

    #[test]
    fn long_term_evaluated_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(long_term_evaluated_outcome());
        assert_eq!(dto.job_id, "job-005");
        assert_eq!(dto.kind, "long_term_evaluated");
        assert_eq!(dto.status, "done");
        assert!(dto.error_redacted.is_none());
    }

    #[test]
    fn long_term_trouble_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(long_term_trouble_outcome());
        assert_eq!(dto.job_id, "job-006");
        assert_eq!(dto.kind, "long_term_trouble");
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.error_redacted.as_deref(), Some("long_term_trouble"));
    }

    #[test]
    fn role_world_settled_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(role_world_settled_outcome());
        assert_eq!(dto.job_id, "job-007");
        assert_eq!(dto.kind, "role_world_settled");
        assert_eq!(dto.status, "done");
        assert!(dto.error_redacted.is_none());
    }

    #[test]
    fn role_world_trouble_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(role_world_trouble_outcome());
        assert_eq!(dto.job_id, "job-008");
        assert_eq!(dto.kind, "role_world_trouble");
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.error_redacted.as_deref(), Some("role_world_trouble"));
    }

    #[test]
    fn dto_serializes_to_json() {
        let dto = BgJobOutcomeDto::from(write_done_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(json.contains("\"job_id\":\"job-001\""));
        assert!(json.contains("\"kind\":\"write_done\""));
        assert!(json.contains("\"status\":\"done\""));
    }

    #[test]
    fn dto_is_redacted_no_sensitive_markers() {
        let outcomes = vec![
            write_done_outcome(),
            write_trouble_outcome(),
            state_evaluated_outcome(),
            state_trouble_outcome(),
            long_term_evaluated_outcome(),
            long_term_trouble_outcome(),
            role_world_settled_outcome(),
            role_world_trouble_outcome(),
        ];

        for outcome in outcomes {
            let dto = BgJobOutcomeDto::from(outcome);
            let json = serde_json::to_string(&dto).expect("serializes");
            assert!(
                !json.contains(SENSITIVE_MARKER),
                "DTO leaked sensitive marker: {json}"
            );
        }
    }

    #[test]
    fn dto_does_not_contain_character_ids() {
        let outcomes = vec![
            write_done_outcome(),
            write_trouble_outcome(),
            long_term_evaluated_outcome(),
            long_term_trouble_outcome(),
            role_world_settled_outcome(),
            role_world_trouble_outcome(),
        ];

        for outcome in outcomes {
            let dto = BgJobOutcomeDto::from(outcome);
            let json = serde_json::to_string(&dto).expect("serializes");
            assert!(
                !json.contains("char_00000001"),
                "DTO leaked character id: {json}"
            );
        }
    }

    #[test]
    fn dto_does_not_contain_revision_ids() {
        let dto = BgJobOutcomeDto::from(long_term_evaluated_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("v3"),
            "DTO leaked card revision: {json}"
        );
    }

    #[test]
    fn dto_does_not_contain_endpoints() {
        let dto = BgJobOutcomeDto::from(write_trouble_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("https://"),
            "DTO leaked endpoint URL: {json}"
        );
    }

    #[test]
    fn dto_does_not_contain_prompts() {
        let dto = BgJobOutcomeDto::from(role_world_trouble_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("prompt"),
            "DTO leaked prompt text: {json}"
        );
    }

    #[test]
    fn dto_does_not_contain_memory_contents() {
        let dto = BgJobOutcomeDto::from(long_term_evaluated_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("anxious"),
            "DTO leaked memory content: {json}"
        );
        assert!(
            !json.contains("calm"),
            "DTO leaked memory content: {json}"
        );
    }

    // ---------------------------------------------------------------------------
    // QueueStats tests
    // ---------------------------------------------------------------------------

    #[test]
    fn queue_stats_serializes_to_json() {
        let stats = QueueStats {
            pending: 3,
            running: 1,
            failed: 2,
            done: 10,
        };
        let json = serde_json::to_string(&stats).expect("serializes");
        assert!(json.contains("\"pending\":3"));
        assert!(json.contains("\"running\":1"));
        assert!(json.contains("\"failed\":2"));
        assert!(json.contains("\"done\":10"));
    }

    #[test]
    fn queue_stats_zero_values_serializes() {
        let stats = QueueStats {
            pending: 0,
            running: 0,
            failed: 0,
            done: 0,
        };
        let json = serde_json::to_string(&stats).expect("serializes");
        assert!(json.contains("\"pending\":0"));
        assert!(json.contains("\"running\":0"));
        assert!(json.contains("\"failed\":0"));
        assert!(json.contains("\"done\":0"));
    }

    #[test]
    fn dto_does_not_contain_raw_error_strings() {
        let outcomes = vec![
            write_trouble_outcome(),
            state_trouble_outcome(),
            long_term_trouble_outcome(),
            role_world_trouble_outcome(),
        ];

        for outcome in outcomes {
            let dto = BgJobOutcomeDto::from(outcome);
            let json = serde_json::to_string(&dto).expect("serializes");
            if let Some(ref redacted) = dto.error_redacted {
                assert!(
                    !redacted.contains(SENSITIVE_MARKER),
                    "error_redacted leaked sensitive data: {redacted}"
                );
            }
            assert!(
                !json.contains("endpoint"),
                "DTO leaked raw error: {json}"
            );
        }
    }

    // ---------------------------------------------------------------------------
    // Existing tests
    // ---------------------------------------------------------------------------

    #[test]
    fn a_broken_runner_drains_nothing() {
        let runner = BgJobRunner::broken();
        assert!(runner.drain().is_empty());
    }

    /// A card as an older build serialized it: no `long_term_goals`.
    fn legacy_payload() -> serde_json::Value {
        let card: CharacterCard = serde_json::from_value(serde_json::json!({
            "schema_version": "v0",
            "character_id": "char_00000001",
            "core": {
                "name": "画师",
                "species": "human",
                "core_identity": "沉默的画师",
                "core_personality": ["寡言"],
                "core_principles": [],
                "role_anchors": []
            }
        }))
        .expect("a v0 card parses as a struct");
        serde_json::to_value(card).expect("serializes")
    }

    #[test]
    fn a_job_queued_before_the_upgrade_still_carries_a_readable_card() {
        // The payload was written by the build that was running yesterday.
        let card = card_from_payload(Some(&legacy_payload()))
            .expect("a v0 payload is migrated, not refused")
            .expect("a card was there");

        assert_eq!(
            card.schema_version,
            dio_core::character_card::CARD_SCHEMA_VERSION
        );
        assert!(card.core.long_term_goals.is_empty());
        assert_eq!(card.core.name, "画师");
    }

    #[test]
    fn a_payload_with_no_card_is_still_no_card() {
        assert!(card_from_payload(None)
            .expect("no card is not an error")
            .is_none());
    }

    #[test]
    fn a_payload_carrying_a_card_from_a_newer_build_is_refused_rather_than_half_read() {
        let mut payload = legacy_payload();
        payload["schema_version"] = serde_json::json!("v9");
        let e = card_from_payload(Some(&payload)).expect_err("a future card is not readable");
        assert!(e.contains('9'), "the refusal names what it found: {e}");
    }
}
