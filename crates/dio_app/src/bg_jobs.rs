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
//!   State settlement is the exception: it carries the configured retry
//!   budget and parks as `failed` when exhausted (kept for replay).
//! - A model refusal (`Extracted::Declined`) is a *successful* job.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use dio_bg_queue::queue::Job;
use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig};
use dio_core::session::position::HealthStatus;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_core::CharacterCard;
use dio_llm::WriteModel;
use dio_store::SqliteCharacterMemoryRepository;

use crate::config::Settings;
use crate::dump::{Dump, DumpObserver};
use crate::extract::{extract_if_due, Extracted};
use crate::state_llm::{StateChange, StateLlm};
#[cfg(feature = "llm-http")]
use dio_core::card_gen::Importance;

/// What a finished background job reports back to the chat loop.
///
/// `Clone` because the outcome is also *read*: the stdout announce derives its
/// labels from one and the owning DTO conversion consumes another, so a caller
/// holding one outcome for the result channel can ask about it without building
/// a second. `Debug` is unchanged in kind; this adds nothing to what already
/// crosses a thread boundary.
#[derive(Debug, Clone)]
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
    /// A card generation finished and its proposal was staged.
    ///
    /// Carries no proposal: the proposal is on disk under
    /// `<cards>/.pending/<id>/`, and the approval surface reads it from there.
    /// This outcome says only "a proposal is waiting", which is what the chat
    /// loop needs to tell the user; the panel already knows how to list it.
    CardGenDone {
        /// Persistent queue identity for correlation.
        job_id: String,
    },
    /// A card generation failed; the queue will retry it.
    ///
    /// A separate variant from `CardGenDone`, and not cosmetic: a generation
    /// that never staged a proposal is work still owed, and reporting it as
    /// done would tell the user a card was waiting when nothing is.
    CardGenTrouble {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// User-safe description of the failure.
        error: String,
    },
    /// The job's result was **discarded**: the conversation it rested on was
    /// replaced while it ran, so the answer describes a world that no longer
    /// exists.
    ///
    /// # Why this is a variant and not a `*Trouble`
    ///
    /// A trouble says "try again" — the queue hands the job back with a
    /// backoff. This says "do not try again": the premise is gone. Reporting
    /// it as a trouble would have the retry machinery pick the job up again,
    /// which is exactly what the `superseded` state exists to prevent.
    ///
    /// And it is not a success either: nothing was applied to the world, so
    /// claiming the work landed would be a lie. It is its own terminal
    /// outcome, and the queue row goes to `superseded` beside it.
    Superseded {
        /// Persistent queue identity for correlation.
        job_id: String,
        /// Which lane's work was dropped — `"state"`, `"role_world"`.
        ///
        /// Named `lane` rather than `kind` because this outcome's own label
        /// is `"superseded"`, and a field called `kind` inside it would read
        /// as a second, competing name for the same thing.
        lane: &'static str,
    },
}

/// Queue statistics snapshot for the frontend.
///
/// # Why this has no `superseded` column
///
/// The queue's own [`dio_bg_queue::QueueStats`] counts superseded jobs, and
/// that is where the number lives. This struct is the frontend-facing mirror,
/// and it is kept to the four counters the status bar already shows.
///
/// The per-job visibility does not depend on it: a superseded job reaches the
/// frontend through `get_recent_outcomes`, which reports each job's own
/// status — and that status is `"superseded"`.
#[derive(Serialize)]
pub struct QueueStats {
    /// Accepted and not yet started.
    pub pending: usize,
    /// A worker is on it right now.
    pub running: usize,
    /// Ended in an error; kept visible, never silently retried.
    pub failed: usize,
    /// Finished successfully.
    pub done: usize,
}

/// The one line a finished job puts on stdout, as `@bg-job {json}`.
///
/// The stdout protocol is a *notification* channel, not a second way to read
/// the queue: every field here is already duplicated by the persists-to-disk
/// job row that `get_recent_outcomes` reads, so a missed line costs a poll and
/// nothing else. What the line buys is that the frontend no longer has to
/// poll to find out that something finished.
///
/// The redaction contract is inherited from [`BgJobOutcomeDto`] — same fields,
/// same coarse `error` label — and this type is what the Tauri side emits, so
/// the wire shape is identical whether a line arrives or a command returns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

/// The outcome's own answers about itself, so a label is named in one place.
///
/// A borrowing accessor rather than a second conversion because the stdout
/// announce and this DTO's owning conversion must agree about every label:
/// the frontend is allowed to pin one shape and `get_recent_outcomes` already
/// returns it. Two matches naming "write_trouble" twice is exactly the drift
/// that leaves an event describing a job the command then contradicts.
///
/// The owning [`From`] below is built on these, so adding a variant is one
/// arm here and not two.
impl BgJobOutcome {
    /// The queue identity, whatever variant this is.
    pub fn job_id(&self) -> &str {
        match self {
            Self::WriteDone { job_id, .. }
            | Self::WriteTrouble { job_id, .. }
            | Self::StateEvaluated { job_id, .. }
            | Self::StateTrouble { job_id, .. }
            | Self::LongTermEvaluated { job_id, .. }
            | Self::LongTermTrouble { job_id, .. }
            | Self::RoleWorldSettled { job_id, .. }
            | Self::RoleWorldTrouble { job_id, .. }
            | Self::CardGenDone { job_id, .. }
            | Self::CardGenTrouble { job_id, .. }
            | Self::Superseded { job_id, .. } => job_id,
        }
    }

    /// The frontend-facing name of this outcome ("write_done", "state_trouble").
    pub fn kind(&self) -> &'static str {
        match self {
            Self::WriteDone { .. } => "write_done",
            Self::WriteTrouble { .. } => "write_trouble",
            Self::StateEvaluated { .. } => "state_evaluated",
            Self::StateTrouble { .. } => "state_trouble",
            Self::LongTermEvaluated { .. } => "long_term_evaluated",
            Self::LongTermTrouble { .. } => "long_term_trouble",
            Self::RoleWorldSettled { .. } => "role_world_settled",
            Self::RoleWorldTrouble { .. } => "role_world_trouble",
            Self::CardGenDone { .. } => "card_gen_done",
            Self::CardGenTrouble { .. } => "card_gen_trouble",
            Self::Superseded { .. } => "superseded",
        }
    }

    /// Whether the job's work is finished for good.
    ///
    /// A *refusal* is a success — a model that declined, a gate that did not
    /// trip and a watermark already past are all answers, and the queue marks
    /// those jobs done. Only the `*Trouble` half is work still owed, which the
    /// queue keeps retrying.
    ///
    /// A superseded job is finished too — but not *successfully*: nothing was
    /// applied. It is terminal without being owed, which is why it is not in
    /// the trouble list and not in the success list either.
    pub fn succeeded(&self) -> bool {
        !matches!(
            self,
            Self::WriteTrouble { .. }
                | Self::StateTrouble { .. }
                | Self::LongTermTrouble { .. }
                | Self::RoleWorldTrouble { .. }
                | Self::CardGenTrouble { .. }
                | Self::Superseded { .. }
        )
    }
}

impl From<BgJobOutcome> for BgJobOutcomeDto {
    fn from(outcome: BgJobOutcome) -> Self {
        Self::from_outcome(&outcome)
    }
}

impl BgJobOutcomeDto {
    /// The borrowed form, shared by the owning conversion and the stdout
    /// announce so neither can label a variant the other does not.
    pub fn from_outcome(outcome: &BgJobOutcome) -> Self {
        let done = outcome.succeeded();
        // A superseded job is labelled by what happened to it, not by the
        // lane it was in. It is not "trouble" — nothing is being retried, and
        // a trouble label would say the opposite — and it is not "done",
        // because nothing landed in the world.
        let superseded = matches!(outcome, BgJobOutcome::Superseded { .. });
        Self {
            job_id: outcome.job_id().to_string(),
            kind: outcome.kind().to_string(),
            status: if superseded {
                "superseded".to_string()
            } else if done {
                "done".to_string()
            } else {
                "trouble".to_string()
            },
            retry_count: 0,
            next_retry_at: None,
            // The trouble label is the variant's own name, so a reader can tell
            // a refused write pass from a failed settlement without the queue
            // knowing about either.
            error_redacted: if superseded {
                Some("superseded".to_string())
            } else {
                (!done).then(|| outcome.kind().to_string())
            },
        }
    }
}

impl From<Job> for BgJobOutcomeDto {
    fn from(job: Job) -> Self {
        let done = job.status == JobStatus::Done;
        // A superseded job is neither done nor troubled: it was dropped, and
        // nothing will be retried. Labelling it "trouble" would tell the
        // reader the opposite of what is true.
        let superseded = job.status == JobStatus::Superseded;
        let next_retry_at = match (done, job.next_retry_at) {
            (false, Some(millis)) => {
                chrono::DateTime::from_timestamp_millis(millis).map(|dt| dt.to_rfc3339())
            }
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
            status: if superseded {
                "superseded".into()
            } else if done {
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

/// Where a finished job's `@bg-job` line is written.
///
/// # Why this exists
///
/// The announcement used to be a `println!`, which is correct for a process
/// whose stdout *is* the protocol and wrong for everything else: a caller that
/// runs a conversation inside its own process has no stdout of its own to hand
/// the engine, and a `println!` from a lane thread would bypass the writer the
/// engine was handed and land wherever the host's standard output happens to
/// go — which for a GUI host is nowhere. The line still has to arrive, because
/// the panel that shows background work reads nothing else.
///
/// So the destination is passed in rather than assumed. The default is
/// [`StdoutAnnouncer`], which prints exactly what the `println!` printed, and a
/// host that collects protocol lines hands over something that appends to its
/// own collection instead.
///
/// # The contract
///
/// `line` arrives **without** its newline: an implementation that writes bytes
/// owns the newline, and one that forwards to a line-based consumer must not
/// have to strip one. The string itself is byte-for-byte what stdout used to
/// get: `@bg-job {json}`.
///
/// Called from lane threads, so it must be cheap and must not block on the
/// conversation; it is allowed to fail silently, exactly as the best-effort
/// `println!` was — the job's outcome is durable on disk either way.
pub trait Announcer: Send + Sync + 'static {
    /// Deliver one `@bg-job …` protocol line.
    fn announce(&self, line: &str);
}

/// The announcer that prints to this process's stdout — what every caller got
/// before [`Announcer`] existed, and the default every existing call site keeps.
pub struct StdoutAnnouncer;

impl Announcer for StdoutAnnouncer {
    fn announce(&self, line: &str) {
        println!("{line}");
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
    ///
    /// Since #53 this is one world's file, so the probe below answers about
    /// this world's lane without being told which world this is. It used to
    /// be paired with an `active_session` field, which narrowed the probe to
    /// the worlds this process would actually take work from; with a file per
    /// world, which world "this process" means is already answered by the
    /// path, and the second field had nothing left to say.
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
    /// State-lane-only first retry delay. `None` means "share `base_delay`",
    /// which is what every other lane and every existing caller gets.
    ///
    /// The state lane has its own knob (`DIORAMA_STATE_RETRY_DELAY_MS`) because
    /// it sits on a strict-order queue: a stuck settlement blocks every later
    /// one, so retrying it faster than the write lane is a user-visible choice.
    pub state_base_delay: Option<Duration>,
}

impl QueueBackoff {
    /// `None` falls back to the shared base delay, keeping every caller that
    /// does not opt in (including `Default`) on the previous behaviour.
    pub fn state_base_delay(&self) -> Duration {
        self.state_base_delay.unwrap_or(self.base_delay)
    }
}

impl Default for QueueBackoff {
    fn default() -> Self {
        Self {
            base_delay: dio_bg_queue::QueueConfig::default().base_delay,
            max_backoff: dio_bg_queue::QueueConfig::default().max_backoff,
            state_base_delay: None,
        }
    }
}

impl BgJobRunner {
    /// Spawn the lane consumers, announcing every finished job on stdout.
    ///
    /// This is [`Self::spawn_with_announcer`] with [`StdoutAnnouncer`] — the
    /// behaviour every caller here had before the announcement could be
    /// redirected. A host that does not own this process's stdout (a GUI
    /// running a conversation in its own process) calls
    /// [`Self::spawn_with_announcer`] instead.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn<X>(
        queue_path: PathBuf,
        repo: SqliteCharacterMemoryRepository,
        writer: Option<X>,
        state_llm: Option<Box<dyn StateLlm>>,
        cards: Option<crate::cards::CardLibrary>,
        poll_interval: Duration,
        queue_backoff: QueueBackoff,
        main_session: String,
        card_settings: Option<crate::config::Settings>,
    ) -> Self
    where
        X: WriteModel + Send + Sync + Clone + 'static,
    {
        Self::spawn_with_announcer(
            queue_path,
            repo,
            writer,
            state_llm,
            cards,
            poll_interval,
            queue_backoff,
            main_session,
            card_settings,
            Arc::new(StdoutAnnouncer),
        )
    }

    /// Spawn the lane consumers, announcing finished jobs through `announcer`.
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
    ///
    /// `announcer` is where each `@bg-job {json}` line goes. It is a parameter
    /// rather than a `println!` because a lane thread has no writer in hand —
    /// the conversation's writer belongs to the thread that runs the loop — and
    /// a job that finished after that thread's last write still owes its line
    /// to the same protocol stream the UI reads. See [`Announcer`].
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_announcer<X>(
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
        // The world this process is talking to (#53 step 3).
        //
        // The delegation thread must never drain *this* world — its work is
        // the lanes' job, and it is the world whose quiet the drain measures.
        // It also has to skip it when listing worlds, so the session is passed
        // in rather than derived from the queue path: the path is a filename
        // and parsing one back out would be a second opinion about identity.
        main_session: String,
        // The card generation lane's configuration. `None` means the lane is
        // not spawned at all — the same "nothing to evaluate against" rule the
        // long-term lane follows, here because a card job with no card role
        // configured could only ever fail.
        card_settings: Option<crate::config::Settings>,
        // Where `@bg-job` lines go, cloned per lane before any thread starts:
        // three lanes announce, and a lane cannot share a `dyn Write` with the
        // conversation's thread. An `Arc` over a channel is the whole of it.
        announcer: Arc<dyn Announcer>,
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

        // The write lane needs the **cards** — not a cast built from them.
        //
        // The cast itself is built per job, because it depends on the job's
        // own session: the roster is that world's `character_states` and the
        // player is that job's persona. A cast frozen at spawn time would
        // be a cast for a session nobody knows yet, and the earlier shape —
        // the whole card directory — was a cast for every session at once,
        // which is the "the system prompt carries a map of the library" the
        // owner ruled out.
        //
        // The library is cloned because the state lane takes the original
        // by value; the cards are the only place a name lives, and the
        // write lane needs names for the two lanes it is allowed to name.
        let write_cards = cards.clone();

        // Shared before any lane takes it: the state lane, the long-term lane
        // and the delegation thread all talk to the same endpoint, and the
        // delegation thread needs the handle even when the state lane failed
        // to open its queue. One `Arc` for all three (#53 step 3).
        let state_arc_for_drain: Option<Arc<dyn StateLlm>> = state_llm.map(Arc::from);

        // State lane: strict temporal order — an "injure" must never be
        // applied after a later "heal". Faster poll (soft-real-time). Its
        // retry delay is the state-only knob; the other lanes keep the shared
        // one. See `QueueBackoff::state_base_delay`.
        if let Some(state) = state_arc_for_drain.clone() {
            match Queue::open(QueueConfig {
                db_path: queue_path.clone(),
                base_delay: queue_backoff.state_base_delay(),
                max_backoff: queue_backoff.max_backoff,
            }) {
                Ok(mut queue) => {
                    let state_arc: Arc<dyn StateLlm> = state;
                    // Cloned before either lane takes it: the state lane and
                    // the long-term lane share one model handle rather than
                    // each owning a second one over the same endpoint.
                    let long_term_arc = Arc::clone(&state_arc);
                    let state_repo = repo.clone();
                    let state_tx = result_tx.clone();
                    let state_stop = stop.clone();
                    let state_announcer = Arc::clone(&announcer);
                    let state_poll = poll_interval / 2;
                    handles.push(std::thread::spawn(move || {
                        while !state_stop.load(std::sync::atomic::Ordering::Relaxed) {
                            match queue.fetch_next_of(JobKind::StateLlm, true) {
                                Ok(Some(job)) => {
                                    let outcome = handle_state(&job, &state_repo, &state_arc);
                                    finish(&mut queue, &job, outcome, &state_tx, &*state_announcer);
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
                                let long_announcer = Arc::clone(&announcer);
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
                                                finish(
                                                    &mut queue,
                                                    &job,
                                                    outcome,
                                                    &long_tx,
                                                    &*long_announcer,
                                                );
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

        // Card generation lane (llm-http only). A character asked for somebody
        // new through `request_card_generation`; the tool only *submits* the
        // job, and this lane runs the bounded model loop that stages a proposal.
        //
        // Its own lane, and not the write lane, because a card generation is a
        // multi-round model loop that ends in a user-approval panel — work of a
        // different shape and latency than memory extraction, which must not
        // have to wait behind it (or hold it up). `strict_order = false`: each
        // request is independent, and one character's card must not be held
        // behind another's.
        #[cfg(feature = "llm-http")]
        if let Some(card_settings) = card_settings {
            match Queue::open(QueueConfig {
                db_path: queue_path.clone(),
                base_delay: queue_backoff.base_delay,
                max_backoff: queue_backoff.max_backoff,
            }) {
                Ok(mut queue) => {
                    let card_repo = repo.clone();
                    let card_tx = result_tx.clone();
                    let card_stop = stop.clone();
                    let card_announcer = Arc::clone(&announcer);
                    let card_poll = poll_interval;
                    handles.push(std::thread::spawn(move || {
                        while !card_stop.load(std::sync::atomic::Ordering::Relaxed) {
                            match queue.fetch_next_of(JobKind::CardGen, false) {
                                Ok(Some(job)) => {
                                    let outcome = handle_card_gen(&job, &card_repo, &card_settings);
                                    finish(&mut queue, &job, outcome, &card_tx, &*card_announcer);
                                }
                                Ok(None) => std::thread::sleep(card_poll),
                                Err(_) => std::thread::sleep(Duration::from_millis(200)),
                            }
                        }
                    }));
                    any_lane = true;
                }
                Err(e) => {
                    eprintln!("⚠ 后台队列车卡生成道启动失败（任务将保留在队列中）: {e}");
                }
            }
        }
        // The lane is compiled out offline, so the settings are consumed either
        // way rather than left as an unused parameter.
        #[cfg(not(feature = "llm-http"))]
        let _ = card_settings;

        // Write lane: no strict order — the extraction watermark naturally
        // serializes passes (a later pass covers an earlier un-extracted
        // segment; the earlier job then returns Stale).
        // Cloned before the write lane takes the originals: the delegation
        // thread needs its own handle on both. `WriteModel: Clone` is already
        // a bound on this function, and a clone of a model handle is a second
        // client over the same endpoint — not a second lease.
        let writer_for_drain: Option<X> = writer.clone();
        let drain_repo = repo.clone();
        let write_cards_for_drain = write_cards.clone();
        // The store's own path, asked of the store. Deriving it from the queue
        // path would mean stripping a known suffix and re-joining a guessed
        // filename — a second opinion about which file this repository is,
        // which is the class of bug this codebase keeps deleting.
        let drain_store_path = drain_repo.database_path().to_path_buf();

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
                    let write_announcer = Arc::clone(&announcer);
                    let write_cards = write_cards.clone();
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
                                    finish(&mut queue, &job, outcome, &write_tx, &*write_announcer);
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
                                        let outcome = handle_write(
                                            &job,
                                            &write_repo,
                                            &w,
                                            write_cards.as_ref(),
                                        );
                                        finish(
                                            &mut queue,
                                            &job,
                                            outcome,
                                            &write_tx,
                                            &*write_announcer,
                                        );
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

        // Delegation (#53 step 3): when this world goes quiet for five
        // minutes, spend the idle time on another world's backlog.
        //
        // Spawned after the lanes so its context can borrow their handles
        // (`write_cards`, the state model) instead of cloning a second set.
        // The stop flag is shared: dropping the runner stops the drain too.
        //
        // The store path is derived from the queue path's parent's parent —
        // no: it is passed in below as `store_path`, because deriving a store
        // from a queue path is exactly the kind of "second opinion about
        // identity" this codebase keeps deleting.
        let _drain_handle = if state_arc_for_drain.is_some() || writer_for_drain.is_some() {
            crate::drain::spawn(
                crate::drain::DrainContext {
                    main_session: main_session.clone(),
                    repo: drain_repo,
                    writer: writer_for_drain,
                    state_llm: state_arc_for_drain.clone(),
                    cards: write_cards_for_drain,
                    queue_backoff,
                    store_path: drain_store_path,
                },
                stop.clone(),
            )
        } else {
            None
        };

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
        // The probe reads this process's own queue file, which since #53 holds
        // one world's jobs — so the question it answers is about this world's
        // lane by construction. It used to be handed an `ActiveWorld` to skip
        // switched-away worlds in the shared file; with one file per world
        // that argument had nothing left to say and was removed.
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
                | BgJobOutcome::RoleWorldTrouble { job_id: id, .. }
                | BgJobOutcome::CardGenDone { job_id: id, .. }
                | BgJobOutcome::CardGenTrouble { job_id: id, .. }
                | BgJobOutcome::Superseded { job_id: id, .. } => id == job_id,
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
///
/// This is also the one place a job's outcome is announced on the stdout
/// protocol (`@bg-job {json}`), because it is the one place the queue's own
/// status write happens. Announcing anywhere else — at the call site, or in
/// the handler that returned the outcome — would either miss the lane that
/// marks a job failed, or announce a status the queue then did not commit.
/// `mark_failed`'s return is what distinguishes "retrying" from "retries
/// exhausted" (`Err` only parks a job when a retry budget existed to spend),
/// so the announcement reports the path the queue actually took.
///
/// Nothing else may be written to stdout: it is the frontend's protocol pipe.
///
/// # The superseded check
///
/// A job that was running when its premise disappeared cannot be applied: its
/// result describes a version of the conversation that no longer exists. The
/// job is **not interrupted** — the handler has already done its work and
/// there is no way to un-say it — but the result is thrown away here, before
/// it reaches the chat loop.
///
/// The check is here rather than in the chat loop because this is the last
/// moment the lane still owns the job: once the outcome is sent, the chat
/// loop has a set of state changes with no way to ask whether they are still
/// true.
fn finish(
    queue: &mut Queue,
    job: &Job,
    outcome: Handled,
    tx: &Sender<BgJobOutcome>,
    announcer: &dyn Announcer,
) {
    // The premise can disappear while the handler runs. If it did, the
    // result is about a world that is gone.
    if queue.is_superseded(&job.id).unwrap_or(false) {
        // The row is already `superseded`; `mark_done` would leave it alone
        // anyway (it refuses to overwrite a superseded row), but saying so
        // explicitly keeps the two facts — "the work was dropped" and "the
        // work finished" — from being conflated by a later reader.
        let o = BgJobOutcome::Superseded {
            job_id: job.id.clone(),
            lane: lane_of(&job.kind),
        };
        announce(job, &o, false, announcer);
        let _ = tx.send(o);
        return;
    }

    match outcome {
        Ok(o) => {
            // A handler that discovered the premise was gone reports it as
            // `Superseded`, and the row follows: the work is terminal, and
            // the queue must not pick it up again. `mark_done` would leave
            // the row as `done`, which claims the work landed — and it did
            // not.
            if matches!(o, BgJobOutcome::Superseded { .. }) {
                let _ = queue.mark_superseded(&job.id);
            } else {
                let _ = queue.mark_done(&job.id);
                // The lanes that write inside their handler have consumed the
                // result by now: the write landed, the reading was stored, the
                // card version was committed. Recording that is what keeps
                // their finished rows from looking like the settlement's
                // "computed but not applied" window.
                //
                // The settlement lane does **not** come here: its result is
                // applied by the chat loop, which is the only place that
                // knows whether it was applied.
                if !matches!(job.kind, JobKind::StateLlm) {
                    let _ = queue.mark_consumed(&job.id);
                }
            }
            announce(job, &o, false, announcer);
            let _ = tx.send(o);
        }
        Err((_, why)) if dio_store::is_write_refused(&why) => {
            // The store's write gate refused the landing write: a turn this
            // job read was deleted after the job last checked (契约 §5.12).
            // That is not transient trouble — a retry would be refused the
            // same way — so the job is dropped like a superseded one.
            eprintln!(
                "…后台任务 {} 的结果已作废：依据的发言已删除（{why}）",
                job.id
            );
            let _ = queue.mark_superseded(&job.id);
            let o = BgJobOutcome::Superseded {
                job_id: job.id.clone(),
                lane: lane_of(&job.kind),
            };
            announce(job, &o, false, announcer);
            let _ = tx.send(o);
        }
        Err((o, why)) => {
            // Transient trouble → the queue retries (backoff cap 5min is
            // the breaker). max_retries=None on our submissions means this
            // never parks.
            let parked = !queue.mark_failed(&job.id, &why).unwrap_or(false);
            // Either way the queue recorded one more attempt, so the count the
            // frontend sees is the attempt that just failed, not the one
            // before it.
            announce(job, &o, parked, announcer);
            let _ = tx.send(o);
        }
    }
}

/// The lane label a job belongs to.
///
/// Used by the `Superseded` outcome so the reader can tell *which* work was
/// dropped without reading the job's payload.
fn lane_of(kind: &JobKind) -> &'static str {
    match kind {
        JobKind::StateLlm => "state",
        JobKind::StateLongTerm => "long_term",
        JobKind::RoleWorld => "role_world",
        JobKind::CardGen => "card_gen",
        JobKind::WriteLlm => "write",
    }
}

/// Write one `@bg-job {json}` line through the runner's [`Announcer`].
///
/// Best-effort by construction: stdout is already the protocol pipe for
/// `@turn`/`@tools`/`@speaker`, so a write failure here is the same failure
/// those already accept. The job's outcome is durable on disk either way.
///
/// The bytes are built here and not at the call site, so that the default
/// `println!` path and a host-injected sink cannot drift apart on formatting.
fn announce(job: &Job, outcome: &BgJobOutcome, parked: bool, announcer: &dyn Announcer) {
    let dto = announced_dto(job, outcome, parked);
    announcer.announce(&format!(
        "@bg-job {}",
        serde_json::to_string(&dto).unwrap_or_else(|_| "{}".to_string())
    ));
}

/// What one announced line says, as the DTO the Tauri reader parses.
///
/// Borrows the outcome rather than cloning it: this is on the announce path,
/// and a long-term evaluation carries a whole card that the announce would
/// only read two strings out of before forwarding the same outcome over the
/// result channel anyway.
fn announced_dto(job: &Job, outcome: &BgJobOutcome, parked: bool) -> BgJobOutcomeDto {
    let mut dto = BgJobOutcomeDto::from_outcome(outcome);
    // `next_retry_at` is always `None`, and that is not an omission:
    // [`Queue::mark_failed`] computes the new backoff deadline internally and
    // does not return it, and the deadline the fetched row carries is either
    // `None` or already past. Reporting either would be a lie about when the
    // job runs next, and `null` is what the frontend's DTO already treats as
    // "no deadline". Reading the row back would answer it, and that is exactly
    // what `get_recent_outcomes` is for.

    // A success keeps the row's own retry count (what it took to succeed); a
    // failure reports the attempt that just failed, which is one more than the
    // count the fetch saw.
    dto.retry_count = if outcome.succeeded() {
        job.retry_count
    } else {
        job.retry_count.saturating_add(1)
    };
    if parked {
        // A parked job is not waiting for anything. The DTO's trouble label is
        // the variant name — right for "transient failure, retrying", wrong for
        // "gave up" — so the terminal case names the queue's own status.
        dto.error_redacted = Some("retries_exhausted".to_string());
    }
    dto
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
///
/// `cards` is the card directory, and it is read **per job** rather than
/// once at spawn time: the cast this job may name depends on the job's own
/// session, and a session is not known until the job arrives.
pub(crate) fn handle_write<X: WriteModel>(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    writer: &X,
    cards: Option<&crate::cards::CardLibrary>,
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
    // The player, on the player's own lane.
    //
    // **缺 `user_id` 是拒绝，不是「当作没有玩家」。**
    //
    // 所有者开发期原则：不做兼容层，旧数据直接删。那么一个**没有** `user_id`
    // 的旧任务只有两种可能：它是**旧的**（该丢），或者它是**坏的**（该报错）。
    // 两种都不该是「静默当成没有玩家」—— 那会让它跑完，产出一份**没有主人
    // 的**记忆，而界面上看不出任何异常。
    //
    // 同一 lane 上 `session_id` 与 `character_id` 缺失都是
    // `trouble_no_retry`（明确拒绝并留记录）。`user_id` 现在**一样** ——
    // 三者的判据是同一条：**载荷缺了什么，就说什么，不猜。**
    //
    // 至于「玩家的 id 该是什么」—— 那是 `args.user`，由入队时写进载荷
    // （`chat.rs` 的 `"user_id": args.user.as_str()`）。这里不编。
    let user: CharacterId =
        match job.payload.get("user_id").and_then(|v| v.as_str()) {
            Some(u) => match CharacterId::try_new(u) {
                Ok(id) => id,
                Err(e) => return Err(trouble_no_retry(job, &format!("bad user_id: {e}"))),
            },
            None => return Err(trouble_no_retry(
                job,
                "missing user_id in job payload — 旧任务（没有玩家）直接丢弃，不静默当成没有玩家",
            )),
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
    // A character with no row, or a row whose tiers are empty, is unplaced:
    // `visible_turns` then keeps only the user's lines and its own, which is
    // what a single-character session holds anyway.
    let mut positions: std::collections::HashMap<
        CharacterId,
        dio_core::session::position::CharacterPosition,
    > = std::collections::HashMap::new();
    // The **roster** comes out of the same read: the ids in this world's
    // `character_states` are the people in this world, and the player is
    // not among them (the player has no health, position or interior in
    // the world — they are the narrator's voice).
    let mut roster: Vec<CharacterId> = Vec::new();
    if let Ok(rows) = repo.all_character_states(&session) {
        for (id, _health, pos) in rows {
            positions.insert(id.clone(), pos);
            roster.push(id);
        }
    }

    // Where this character stood over time, for the perspective filter.
    //
    // The filter used to compare every line against where its *speaker* stands
    // now, which re-judged the past by the present. It now asks "was this
    // listener in that room, at that seq" — a question `state_history.at_seq`
    // can answer and `turns.scene_id` can be compared against. Only the
    // observer's trail is needed: the speaker's scene is frozen on the row.
    //
    // A failed read is an empty trail, which reads as "never placed" and hides
    // everyone else's lines rather than showing them. That is the same
    // direction [`dio_core::session::position::is_audible`] takes, and it is the
    // recoverable one: nothing was written, so the next pass can still be right.
    let trail = {
        let stops = repo.scene_trail(&session, &character).unwrap_or_default();
        let present = positions
            .get(&character)
            .map(|pos| pos.scene_path())
            .unwrap_or_default();
        //  私语与心声同一道闸：一个角色的记忆里不能有它没听见的私语，也不能有
        //  它读不到的心声。读不出私密记录时是空表 —— 心声仍然对它剥掉。
        let privacy = repo.load_turn_privacy(&session).unwrap_or_default();
        //  地图完全为空 = 一屋：记忆不按地点筛（私语与心声照旧）。读不出地图
        //  按「有地图」算，那是原来的规则。
        let one_room = repo.scene_map_is_empty(session.as_str()).unwrap_or(false);
        dio_core::memory::SceneTrail::new(stops, present)
            .with_privacy(privacy)
            .with_one_room(one_room)
    };

    // The cast this job may name, on the two lanes: this world's roster and
    // the player. The card the job carries is the fresher truth about the
    // character it writes for, so it wins over the card on disk.
    let names = match cards {
        None => dio_core::placeholder::CastNames::empty(),
        Some(library) => {
            let known: Vec<(CharacterId, String)> = card
                .as_ref()
                .map(|c| (c.character_id.clone(), c.core.name.clone()))
                .into_iter()
                .collect();
            //  `user` 现在**一定存在**（缺它的任务已经被拒了），
            //  所以不再需要「没有玩家就退回角色自己」那个兜底。
            library.world_names_with(&roster, &user, &known)
        }
    };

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
    let dump_chat_path = job
        .payload
        .get("dump_chat_path")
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
            &names,
            &trail,
            &marks,
            dump_chat_path.as_deref(),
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
            &names,
            &trail,
            &marks,
            None,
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
///
/// # Why the reading is discarded when a memory's source turn was replaced
///
/// The prompt was assembled from the character's *memories*, and every memory
/// records the turn it was extracted from. So the reading rests on those turns
/// — and a turn the user has since edited is a turn whose text no longer
/// exists, which makes the memory a claim about something nobody said.
///
/// The scheduled path catches this before the job runs (the job declares its
/// dependency, and the edit path supersedes it). This check is the second
/// line: it covers the path that assembles the prompt without declaring the
/// dependency, and it covers the window where a turn was edited *after* the
/// job was queued but *before* it ran.
///
/// The reading is thrown away rather than stored. A stored reading is rendered
/// into every later prompt, so a wrong one is not a mistake in a row — it is a
/// mistake in the character's understanding, forever.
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

    // The premise check, before the model is asked anything.
    //
    // Reading the memories is cheap and the question is exact: does the
    // character still remember anything that was said in a turn the user has
    // since replaced? If so, the reading would be formed from a claim about
    // text that does not exist.
    let session = SessionId::new(&parsed.session_id);
    let rests_on_replaced_text =
        crate::role_world_tool::dependency_turns_of(repo, &session, &character)
            .iter()
            .any(|turn_id| turn_is_replaced(repo, turn_id));
    if rests_on_replaced_text {
        // Terminal, and terminal *without* being owed: the premise is gone,
        // so the queue must not retry it. The row is marked `superseded` by
        // `finish`, which owns the queue write.
        return Ok(BgJobOutcome::Superseded {
            job_id: job.id.clone(),
            lane: "role_world",
        });
    }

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

/// Whether a turn has been replaced or removed.
///
/// The transcript's own version chain: a turn that was edited or deleted has
/// a non-empty `superseded_by` — the id of the turn that took its place, or
/// the `"deleted"` marker. A turn that cannot be read is treated as replaced:
/// the safe direction, because the cost of dropping a reading is a position
/// that arrives late, and the cost of keeping a wrong one is a character who
/// holds a view nobody supports.
fn turn_is_replaced(repo: &SqliteCharacterMemoryRepository, turn_id: &str) -> bool {
    use dio_core::transcript::TranscriptStore;
    match repo.turn(&dio_core::transcript::TurnId::new(turn_id)) {
        Ok(record) => !record.superseded_by.is_empty(),
        Err(_) => true,
    }
}

/// Process one `CardGen` job: run the bounded card-generation loop and stage
/// the resulting proposal.
///
/// The tool that accepts the request only *submits* it; this is the half that
/// does the model work. It mirrors the other lanes' failure contract: a
/// malformed payload and a model/transport failure are both troubles, and the
/// queue retries with backoff (`max_retries = None` at submit, so LLM work
/// retries until it lands). A staged proposal is `CardGenDone`; the proposal
/// itself is on disk under `<cards>/.pending/`, not in the outcome, because the
/// approval surface reads it from there and the chat loop only needs to know
/// that one is waiting.
#[cfg(feature = "llm-http")]
fn handle_card_gen(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    settings: &Settings,
) -> Handled {
    let trouble = |job: &Job, why: String| {
        Err((
            BgJobOutcome::CardGenTrouble {
                job_id: job.id.clone(),
                error: why.clone(),
            },
            why,
        ))
    };

    let intent = match job.payload.get("intent").and_then(|v| v.as_str()) {
        Some(s) => s.to_owned(),
        None => return trouble(job, "missing intent in job payload".into()),
    };
    let importance = match job.payload.get("importance") {
        Some(value) => match serde_json::from_value::<Importance>(value.clone()) {
            Ok(importance) => importance,
            Err(e) => return trouble(job, format!("bad importance: {e}")),
        },
        None => return trouble(job, "missing importance in job payload".into()),
    };
    let session_id = match job.payload.get("session_id").and_then(|v| v.as_str()) {
        Some(s) => s.to_owned(),
        None => return trouble(job, "missing session_id in job payload".into()),
    };
    let cards_dir = match job.payload.get("cards_dir").and_then(|v| v.as_str()) {
        Some(s) => s.to_owned(),
        None => return trouble(job, "missing cards_dir in job payload".into()),
    };
    let source_turn_ids: Vec<String> = job
        .payload
        .get("source_turn_ids")
        .and_then(|v| v.as_array())
        .map(|ids| {
            ids.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let tool = crate::card_gen_tools::SqliteCardGenTool::new(repo.clone(), &cards_dir);
    let pending = crate::card_pending::PendingStore::new(&cards_dir);
    let request = crate::card_gen_handler::CardGenRequest {
        intent,
        importance,
        caller: crate::card_gen::ProposalCaller::Chat,
        session_id: Some(SessionId::new(session_id)),
        source_turn_ids,
        created_at: chrono::Utc::now().timestamp_millis(),
        name_hint: None,
        species_hint: None,
        position: None,
    };
    match crate::card_gen_handler::generate_card_with_settings(settings, &tool, &pending, request) {
        Ok(_) => Ok(BgJobOutcome::CardGenDone {
            job_id: job.id.clone(),
        }),
        Err(e) => trouble(job, e.to_string()),
    }
}

/// The offline stand-in for [`handle_card_gen`].
///
/// The card lane is compiled out without `llm-http`, so this exists only so
/// the lane's call site has one shape to compile against. It can never be
/// reached in a build that has no lane, and it reports the truth rather than
/// pretending a card was staged.
#[cfg(not(feature = "llm-http"))]
#[allow(dead_code)]
fn handle_card_gen(
    job: &Job,
    _repo: &SqliteCharacterMemoryRepository,
    _settings: &Settings,
) -> Handled {
    Err((
        BgJobOutcome::CardGenTrouble {
            job_id: job.id.clone(),
            error: "card generation needs the llm-http build".into(),
        },
        "card generation needs the llm-http build".into(),
    ))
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
    //
    // Two shapes are read, because the payload changed: a job written before
    // the turn ids existed carries plain `"{speaker}: {body}"` strings, and a
    // job written after carries `{turn_id, speaker, body}` objects. The model
    // sees the same `"{speaker}: {body}"` lines either way — the ids are
    // carried alongside, so the prompt does not change.
    let visible: Vec<String> = match job.payload.get("transcript").and_then(|v| v.as_array()) {
        Some(turns) => turns
            .iter()
            .filter_map(|turn| match turn {
                // The new shape: an object carrying the text and the id of the
                // row it came from.
                serde_json::Value::Object(_) => {
                    let speaker = turn.get("speaker").and_then(|v| v.as_str());
                    let body = turn.get("body").and_then(|v| v.as_str());
                    match (speaker, body) {
                        (Some(speaker), Some(body)) => Some(format!("{speaker}: {body}")),
                        _ => None,
                    }
                }
                // The old shape: the text alone.
                serde_json::Value::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        None => {
            // The fallback reads the transcript from the store, and it reads
            // the **current** turns only — the same rule the chat loop follows
            // when it writes the payload.
            //
            // A superseded turn is history, not part of "now this version of
            // the conversation". Showing both versions to the model would
            // have it read a conversation that never happened.
            //
            // (This path only runs for a job written before the transcript
            // was in the payload at all, so it also carries no dependency
            // list — which is why a superseded turn here cannot strand a
            // settlement the way one in the dependency list does. The filter
            // is still the right thing: it is the same conversation the
            // model would be shown by any other route.)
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
            turns
                .iter()
                .filter(|turn| turn.superseded_by.is_empty())
                .map(|t| t.body.clone())
                .collect()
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

    //  #53 activity stamp — the State lane. Stamped once before the branch:
    //  both arms make exactly one model call, so this is one firing of the
    //  lane whichever arm runs.
    crate::world_activity::record_llm_activity();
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
pub(crate) fn handle_long_term(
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

    //  #53 activity stamp — the long-term State lane, the fourth of the four
    //  the owner's idle rule counts.
    crate::world_activity::record_llm_activity();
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
            let applied = apply_long_term(&repo, &evaluation);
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

/// Apply one long-term evaluation to the session's card instance.
///
/// Never returns an error. An evaluation whose candidates cannot be applied is a
/// conclusion — "this drift is not a change to the card" — and it is reported
/// through the summary's refused list. The one thing it will not do is fail the
/// job, because the job's job is done and re-running it would ask a model the
/// same question twice.
///
/// The global chain is deliberately untouched. The evaluation is this session's
/// conclusion about the card it is talking to; appending it to the shared
/// history would make one conversation's drift everybody's baseline. The streak
/// that scheduled the evaluation was already cleared by the trigger, so a job
/// that lands, applies nothing, or finds no instance still leaves the counter
/// honest.
fn apply_long_term(
    repo: &SqliteCharacterMemoryRepository,
    evaluation: &crate::long_term::LongTermEvaluation,
) -> Option<Box<crate::card_apply::AppliedSummary>> {
    let recorded_at = SqliteCharacterMemoryRepository::card_revision_now_millis();
    match crate::card_apply::apply_evaluation_to_instance(
        repo,
        &evaluation.session,
        &evaluation.character,
        evaluation,
        recorded_at,
    ) {
        Ok(outcome) => {
            for refused in &outcome.refused {
                eprintln!(
                    "⚠ 长期变更候选未被应用（{}）：{} / \
                     a long-term change candidate was not applied ({}): {}",
                    refused.field, refused.reason, refused.field, refused.reason
                );
            }
            outcome.applied.map(Box::new)
        }
        Err(e) => {
            eprintln!(
                "⚠ 应用长期评估失败，会话卡实例未变: {e} / \
                 could not apply the long-term evaluation; the session's card \
                 instance did not move: {e}"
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
    // State-lane retry wiring
    // ---------------------------------------------------------------------------

    #[test]
    fn state_retry_delay_falls_back_to_the_shared_base_when_unset() {
        let backoff = QueueBackoff {
            base_delay: Duration::from_millis(700),
            max_backoff: Duration::from_secs(30),
            state_base_delay: None,
        };
        assert_eq!(
            backoff.state_base_delay(),
            Duration::from_millis(700),
            "an unset state delay must not change the other lanes' behaviour"
        );
    }

    #[test]
    fn state_retry_delay_uses_its_own_value_when_set() {
        let backoff = QueueBackoff {
            base_delay: Duration::from_millis(700),
            max_backoff: Duration::from_secs(30),
            state_base_delay: Some(Duration::from_millis(120)),
        };
        assert_eq!(
            backoff.state_base_delay(),
            Duration::from_millis(120),
            "the state knob must be applied to the state lane only"
        );
        assert_eq!(
            backoff.base_delay,
            Duration::from_millis(700),
            "the shared base must stay untouched for other lanes"
        );
    }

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

    fn card_gen_done_outcome() -> BgJobOutcome {
        BgJobOutcome::CardGenDone {
            job_id: "job-009".into(),
        }
    }

    fn card_gen_trouble_outcome() -> BgJobOutcome {
        BgJobOutcome::CardGenTrouble {
            job_id: "job-010".into(),
            error: format!("card model endpoint {SENSITIVE_MARKER} failed"),
        }
    }

    #[test]
    fn card_gen_done_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(card_gen_done_outcome());
        assert_eq!(dto.job_id, "job-009");
        assert_eq!(dto.kind, "card_gen_done");
        assert_eq!(dto.status, "done");
        assert!(dto.error_redacted.is_none());
    }

    #[test]
    fn card_gen_trouble_converts_to_dto() {
        let dto = BgJobOutcomeDto::from(card_gen_trouble_outcome());
        assert_eq!(dto.job_id, "job-010");
        assert_eq!(dto.kind, "card_gen_trouble");
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.error_redacted.as_deref(), Some("card_gen_trouble"));
    }

    /// The two accessors every variant must answer: the queue identity is the
    /// same string the caller submitted, and the trouble half is not a success.
    #[test]
    fn card_gen_outcomes_answer_their_own_identity() {
        let done = card_gen_done_outcome();
        assert_eq!(done.job_id(), "job-009");
        assert_eq!(done.kind(), "card_gen_done");
        assert!(done.succeeded());

        let trouble = card_gen_trouble_outcome();
        assert_eq!(trouble.job_id(), "job-010");
        assert_eq!(trouble.kind(), "card_gen_trouble");
        assert!(!trouble.succeeded());
    }

    #[cfg(not(feature = "llm-http"))]
    #[test]
    fn offline_the_card_handler_reports_a_trouble_rather_than_a_phantom_success() {
        let job = Job {
            id: "job-card-offline".into(),
            kind: JobKind::CardGen,
            payload: serde_json::json!({}),
            status: JobStatus::Pending,
            retry_count: 0,
            max_retries: None,
            next_retry_at: None,
            created_at: 0,
            updated_at: 0,
            consumed_at: None,
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let repo =
            SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).expect("repo opens");
        let (outcome, why) = handle_card_gen(&job, &repo, &Settings::default())
            .expect_err("offline cannot generate a card");
        assert!(matches!(outcome, BgJobOutcome::CardGenTrouble { .. }));
        assert!(why.contains("llm-http"), "{why}");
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
        assert!(!json.contains("v3"), "DTO leaked card revision: {json}");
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
        assert!(!json.contains("prompt"), "DTO leaked prompt text: {json}");
    }

    #[test]
    fn dto_does_not_contain_memory_contents() {
        let dto = BgJobOutcomeDto::from(long_term_evaluated_outcome());
        let json = serde_json::to_string(&dto).expect("serializes");
        assert!(
            !json.contains("anxious"),
            "DTO leaked memory content: {json}"
        );
        assert!(!json.contains("calm"), "DTO leaked memory content: {json}");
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
            assert!(!json.contains("endpoint"), "DTO leaked raw error: {json}");
        }
    }

    // ---------------------------------------------------------------------------
    // stdout announce tests
    // ---------------------------------------------------------------------------

    /// One job row, as a lane would have fetched it.
    fn a_job() -> Job {
        Job {
            id: "job-9f3a7c".to_string(),
            kind: JobKind::WriteLlm,
            payload: serde_json::json!({}),
            status: JobStatus::Pending,
            retry_count: 0,
            max_retries: None,
            next_retry_at: None,
            created_at: 0,
            updated_at: 0,
            // Not consumed: the result has not been applied to the world.
            consumed_at: None,
        }
    }

    /// The DTO a success announces: the variant's label, the row's own retry
    /// count, no error, and no deadline.
    #[test]
    fn a_success_announces_done_with_the_retry_count_it_took() {
        let dto = announced_dto(&a_job(), &write_done_outcome(), false);
        assert_eq!(dto.job_id, "job-001");
        assert_eq!(dto.kind, "write_done");
        assert_eq!(dto.status, "done");
        assert_eq!(dto.retry_count, 0);
        assert!(dto.error_redacted.is_none());
        assert!(dto.next_retry_at.is_none());
    }

    /// A job that succeeded on the third attempt reports *three*. The frontend
    /// shows "retries", and a row that succeeded after retries reading zero
    /// makes the panel claim a job never struggled.
    #[test]
    fn a_success_after_retries_reports_the_count_it_took() {
        let mut job = a_job();
        job.retry_count = 2;
        let dto = announced_dto(&job, &write_done_outcome(), false);
        assert_eq!(dto.retry_count, 2);
    }

    /// The retrying half of trouble: still labelled by its variant, and the
    /// count is the attempt that just failed.
    #[test]
    fn a_retrying_failure_reports_one_more_attempt_than_it_had() {
        let mut job = a_job();
        job.retry_count = 4;
        let dto = announced_dto(&job, &write_trouble_outcome(), false);
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.kind, "write_trouble");
        assert_eq!(dto.retry_count, 5, "the attempt that just failed");
        assert_eq!(dto.error_redacted.as_deref(), Some("write_trouble"));
    }

    /// The parked half of trouble is terminal, and the label must not read as
    /// "that variant failed" — the job is finished, not waiting.
    #[test]
    fn a_parked_job_is_labelled_retries_exhausted() {
        let mut job = a_job();
        job.retry_count = 5;
        let dto = announced_dto(&job, &write_trouble_outcome(), true);
        assert_eq!(dto.status, "trouble");
        assert_eq!(dto.retry_count, 6);
        assert_eq!(dto.error_redacted.as_deref(), Some("retries_exhausted"));
    }

    /// Each lane's trouble variant keeps its own label, so the frontend can
    /// tell "the write pass failed" from "the settlement failed" without the
    /// queue knowing about either.
    #[test]
    fn every_trouble_variant_announces_under_its_own_name() {
        let problems = [
            announced_dto(&a_job(), &write_trouble_outcome(), false),
            announced_dto(&a_job(), &state_trouble_outcome(), false),
            announced_dto(&a_job(), &long_term_trouble_outcome(), false),
            announced_dto(&a_job(), &role_world_trouble_outcome(), false),
        ];
        let labels: Vec<&str> = problems.iter().map(|d| d.kind.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "write_trouble",
                "state_trouble",
                "long_term_trouble",
                "role_world_trouble"
            ]
        );
        assert!(problems.iter().all(|d| d.status == "trouble"));
    }

    /// The redaction contract is inherited, not re-stated: whatever the owning
    /// conversion strips, the announce strips too, because it goes through the
    /// same conversion rather than assembling its own DTO.
    #[test]
    fn the_announced_dto_is_as_redacted_as_the_commanded_one() {
        for outcome in [
            write_done_outcome(),
            write_trouble_outcome(),
            state_trouble_outcome(),
            long_term_evaluated_outcome(),
            role_world_trouble_outcome(),
        ] {
            let announced = announced_dto(&a_job(), &outcome, false);
            let commanded = BgJobOutcomeDto::from(outcome);
            assert_eq!(announced.job_id, commanded.job_id);
            assert_eq!(announced.kind, commanded.kind);
            assert_eq!(announced.status, commanded.status);
            assert_eq!(announced.error_redacted, commanded.error_redacted);
            assert_eq!(announced.next_retry_at, commanded.next_retry_at);
            // The one field that may differ, because only the announce knows
            // which attempt just failed. It differs for every trouble outcome
            // (zero in the command's own DTO, one here) and cannot differ for
            // a success, whose count the announce passes through unchanged.
            if announced.status == "trouble" {
                assert_ne!(announced.retry_count, commanded.retry_count);
            } else {
                assert_eq!(announced.retry_count, commanded.retry_count);
            }
        }
    }

    /// `next_retry_at` is deliberately never announced, so the DTO the frontend
    /// receives is a conclusion rather than a guess about a deadline. `null` is
    /// what the existing DTO treats as "no deadline".
    #[test]
    fn no_announce_ever_claims_a_retry_deadline() {
        let mut job = a_job();
        job.next_retry_at = Some(1_700_000_000_000);
        for parked in [false, true] {
            let dto = announced_dto(&job, &write_trouble_outcome(), parked);
            assert!(
                dto.next_retry_at.is_none(),
                "a deadline the queue did not hand back is not ours to claim"
            );
        }
    }

    /// The wire format itself: one prefix, one JSON object, one line. The
    /// parser reads by line, so an embedded newline would split one event into
    /// two and the frontend would see a truncated payload.
    #[test]
    fn the_wire_line_is_one_prefix_one_object_one_line() {
        let dto = announced_dto(&a_job(), &write_done_outcome(), false);
        let line = format!(
            "@bg-job {}",
            serde_json::to_string(&dto).expect("serializes")
        );
        assert!(
            line.starts_with("@bg-job "),
            "the reader strips this exact prefix"
        );
        let rest = line.strip_prefix("@bg-job ").expect("the prefix is there");
        let parsed: BgJobOutcomeDto = serde_json::from_str(rest).expect("round trips");
        assert_eq!(parsed, dto, "nothing is lost on the way to the wire");
        assert!(
            !line.contains('\n'),
            "an embedded newline would become two events"
        );
    }

    /// The whole decision the lane depends on: which DTO a job gets depends
    /// only on its outcome and whether the queue parked it.
    #[test]
    fn the_parked_flag_not_the_variant_decides_the_terminal_label() {
        let retrying = announced_dto(&a_job(), &write_trouble_outcome(), false);
        let parked = announced_dto(&a_job(), &write_trouble_outcome(), true);
        assert_ne!(
            retrying.error_redacted, parked.error_redacted,
            "the same job must read differently when it stopped for good"
        );
        assert_eq!(retrying.status, parked.status, "both are trouble");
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

    /// ⭐ 缺 `user_id` 的任务被**明确拒绝**，不是「当作没有玩家」。
    ///
    /// Hark 在 #28 验收时提的：「旧任务缺 `user_id` 时应当明确拒绝或丢弃并留记录，
    /// 不要静默套默认值」。
    ///
    /// 所有者开发期原则：不做兼容层，旧数据直接删。那么一个没有 `user_id` 的
    /// 旧任务只有两种可能：它是**旧的**（该丢）或者它是**坏的**（该报错）。
    /// 两种都不该是「静默当成没有玩家」—— 那会让它跑完，产出一份**没有主人
    /// 的**记忆，而界面上看不出任何异常。
    ///
    /// 同一 lane 上 `session_id` 与 `character_id` 缺失都是 `trouble_no_retry`
    /// （拒绝 + 留记录）。`user_id` 现在**一样**。
    #[test]
    fn a_job_without_a_user_id_is_refused_rather_than_treated_as_playerless() {
        let job = Job {
            id: "job-no-user".to_string(),
            kind: JobKind::WriteLlm,
            payload: serde_json::json!({
                "session_id": "story_00000001",
                "character_id": "char_00000001",
                // 故意**不**给 user_id
            }),
            status: JobStatus::Pending,
            retry_count: 0,
            max_retries: None,
            next_retry_at: None,
            created_at: 0,
            updated_at: 0,
            consumed_at: None,
        };

        // 走**真路径**：`handle_write` 真的会拒绝它。
        let dir = tempfile::tempdir().expect("temp dir");
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).expect("a store");
        let handled = handle_write(&job, &repo, &dio_llm::StubWriteModel::default(), None);

        // 拒绝 + 留记录（不是静默成功，也不是静默丢弃）。
        let (outcome, why) = handled.expect_err("缺 user_id 的任务必须被拒绝");
        assert!(why.contains("user_id"), "拒绝的理由要说出缺的是什么：{why}");
        assert!(
            matches!(outcome, BgJobOutcome::WriteTrouble { .. }),
            "必须是留了记录的 trouble，不是静默丢弃"
        );
    }

    #[test]
    fn a_payload_carrying_a_card_from_a_newer_build_is_refused_rather_than_half_read() {
        let mut payload = legacy_payload();
        payload["schema_version"] = serde_json::json!("v9");
        let e = card_from_payload(Some(&payload)).expect_err("a future card is not readable");
        assert!(e.contains('9'), "the refusal names what it found: {e}");
    }
}
