//! One conversation, running **inside** this process.
//!
//! # Why this module exists
//!
//! Until now the desktop UI drove a conversation by spawning the `diorama`
//! binary: it built an argv, piped stdin/stdout/stderr, wrote each user turn as
//! a raw line into the child's stdin, parsed the child's stdout with the line
//! protocol, and stopped the conversation with `child.kill()`. Two things are
//! wrong with that arrangement once the app is a folder you can carry around in
//! a zip, and fatally wrong on Android, which cannot `exec` a bundled binary at
//! all. So the boundary goes away.
//!
//! What the boundary was *buying*, though, was real, and this module keeps every
//! piece of it:
//!
//! - **A line protocol, not a callback tree.** [`ProtocolWriter`] turns the
//!   engine's `Write` into complete lines on a channel, byte-for-byte what
//!   stdout used to carry — including the quirks the UI's parser already
//!   tolerates. Changing a byte here is a user-visible regression, so nothing
//!   here reformats, reorders, cleans up, or filters a line.
//! - **A place to block for input.** [`LineSource`] was already the engine's
//!   input seam; [`ChannelLines`] is the same seam with a channel behind it
//!   instead of a pipe.
//! - **Isolation from a crash.** The engine call runs on its own thread wrapped
//!   in [`std::panic::catch_unwind`]. A child process could not take the UI down
//!   with it; a thread inside the UI can, which is precisely why the unwind is
//!   caught here and turned into [`ChatOutcome::Aborted`] rather than allowed to
//!   reach the main thread's `JoinHandle`.
//! - **Identity that survives without a pid.** [`SessionToken`] is the
//!   generation the host compares when it decides whether the conversation that
//!   just reported an exit is the one in its slot — see [`ChatSlot`].
//! - **Three ways to finish, and they are not interchangeable.** See
//!   [`ChatOutcome`].
//!
//! # What is *not* here
//!
//! No turn logic, no model construction, no protocol knowledge. The engine is
//! the same [`crate::chat`] loop the CLI runs; this module only supplies its
//! reader, its writer, and the destination for the one line a lane thread emits
//! on its own (`@bg-job` — see [`crate::bg_jobs::Announcer`]).
//!
//! # Settings are data, never the environment
//!
//! [`ChatSessionRequest::settings`] carries the whole configuration. The old
//! path exported `DIORAMA_KEY_*` into the child's environment per conversation,
//! which was safe only because the child was a different process: inside one
//! process, `set_var` would leak one conversation's keys into every other one
//! and is not thread-safe to begin with. Nothing in this module reads or writes
//! the environment. (Two known ambient reads remain, both inherited from the
//! child rather than introduced here: the engine still consults a few variables
//! for defaults it had before this module existed, and [`ChatSession::start`]
//! runs the prompt-template install, which reads `DIORAMA_PROMPT_DIR` / the
//! config dir exactly as the child did once per conversation. Both fixes are
//! separate stages.)
//!
//! ```text
//!   host thread            engine thread                lane threads
//!   ─────────────          ─────────────                ────────────
//!   send_line("…")  ─┐
//!                    ├─►  ChannelLines ──► run_chat_* ──► BgJobRunner
//!   cancel()         │        (blocking)      │              │
//!   token, slot   ───┘                         │              │ @bg-job
//!                                              ▼              ▼
//!                                     ProtocolWriter ──► EventQueue ──► next_event()
//!                                        (splits on \n)    (bounded)
//! ```

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::bg_jobs::Announcer;
use crate::chat::{ChatArgs, LineSource, Spoken};
use crate::Settings;
use crate::AppError;

/// How many user lines the inbox holds before the host is told to wait.
///
/// A conversation consumes one line per round, so this is only reachable if the
/// engine is deep inside a round and somebody is typing very fast. Bounded,
/// because an unbounded inbox is a queue that grows at the speed of a UI event
/// handler and drains at the speed of a model.
pub const INPUT_CAPACITY: usize = 64;

/// How many protocol lines may sit unread before the engine is asked to slow
/// down.
///
/// The old path had the OS pipe buffer doing this job; this is the same
/// backpressure with a number attached. Generous on purpose: one round of one
/// turn is tens of lines, and a host that is rendering should not stall the
/// engine that is feeding it.
pub const EVENT_CAPACITY: usize = 1024;

/// How long [`ChatSession::cancel`] waits for the engine thread before reporting
/// that it is still winding down.
///
/// Long enough for a round to be written off, short enough that a button handler
/// can call it without freezing the interface: the wait only lasts this long,
/// and the conversation's terminal event arrives on the stream whenever the
/// engine actually returns. See [`CancelReport`].
pub const DEFAULT_CANCEL_BUDGET: Duration = Duration::from_millis(2000);

/// Generation 1 is the first conversation, not generation 0: `0` reads like a
/// sentinel for "no session", and a token that can be mistaken for "nothing" is
/// a token that will be compared against a default-constructed slot.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Which story this conversation is. The argv's `--new` / `--session` pair, as
/// data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChoice {
    /// Start a new story (`--new`).
    New,
    /// Resume the named one (`--session <ID>`).
    Existing(String),
}

/// Everything a conversation needs, passed as values.
///
/// The fields are what `start_chat` used to assemble into an argv; the mapping
/// is [`ChatSessionRequest::to_argv`], and it is deliberately the *only* place
/// that syntax exists, so a conversation driven in-process cannot drift away
/// from the one driven by `diorama chat` without the difference being one
/// function wide.
#[derive(Debug, Clone)]
pub struct ChatSessionRequest {
    /// `--cards`: the directory holding the cast.
    pub cards_dir: String,
    /// `--user`: the human side's own card.
    pub user: String,
    /// `--character`: who is being spoken to. Leave `None` to take the first
    /// entry of [`ChatSessionRequest::characters`], which is what the CLI does.
    pub character: Option<String>,
    /// `--characters`: the participating cast, in the argv form
    /// `id[@realm:zone:scene[:detail][:health]]`, comma-separated per element.
    pub characters: Vec<String>,
    /// `--store`: the memory database. `None` keeps the engine's own default.
    pub store: Option<String>,
    /// `--new` or `--session`.
    pub session: SessionChoice,
    /// `--window`: how many past turns reach the prompt.
    pub window: Option<usize>,
    /// `--dump`: where to append a readable record of every extraction.
    pub dump: Option<String>,
    /// `--dump-chat`: where to append the full prompt sent to the chat model.
    pub dump_chat: Option<String>,
    /// Every knob the engine reads, as data.
    ///
    /// This is the field that replaces `build_env()`. It is *copied* into the
    /// engine thread and read from nowhere else: two conversations in one
    /// process each carry their own, and neither can observe the other's keys.
    pub settings: Settings,
}

impl ChatSessionRequest {
    /// The argv the child process used to be handed.
    ///
    /// Public because a host that wants to log or show what a conversation *was*
    /// asked for should not have to rebuild this mapping from the field list.
    pub fn to_argv(&self) -> Vec<String> {
        let mut argv = vec![
            "--cards".to_owned(),
            self.cards_dir.clone(),
            "--user".to_owned(),
            self.user.clone(),
        ];
        if let Some(character) = &self.character {
            argv.push("--character".to_owned());
            argv.push(character.clone());
        }
        if !self.characters.is_empty() {
            argv.push("--characters".to_owned());
            argv.push(self.characters.join(","));
        }
        match &self.session {
            SessionChoice::New => argv.push("--new".to_owned()),
            SessionChoice::Existing(session) => {
                argv.push("--session".to_owned());
                argv.push(session.clone());
            }
        }
        for (flag, value) in [
            ("--store", self.store.as_ref()),
            ("--dump", self.dump.as_ref()),
            ("--dump-chat", self.dump_chat.as_ref()),
        ] {
            if let Some(value) = value {
                argv.push(flag.to_owned());
                argv.push(value.clone());
            }
        }
        if let Some(window) = self.window {
            argv.push("--window".to_owned());
            argv.push(window.to_string());
        }
        argv
    }

    /// Parse this request into the engine's own argument struct.
    ///
    /// Through [`ChatArgs::parse`] rather than a second builder, so that the
    /// position suffixes, the health words, the `user_`/`char_` namespace rules
    /// and every rejection the CLI already makes are the *same* rules here. A
    /// request that `diorama chat` would refuse is a request this driver
    /// refuses, before it has spawned anything.
    pub fn to_args(&self) -> Result<ChatArgs, AppError> {
        ChatArgs::parse(&self.to_argv())
    }
}

/// The identity of one conversation, replacing the child's pid.
///
/// A pid did three jobs: it stamped each stderr line so a reader could tell
/// whose warning it was, it let the slot refuse to clear a conversation that
/// was not its own ([`ChatSlot::take_if_current`]), and it made "is this
/// process still the current one" answerable without a protocol. A thread has no
/// pid worth comparing, so the driver mints a monotonic generation instead, and
/// hands it to the thread, the handle, and the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionToken {
    generation: u64,
}

impl SessionToken {
    /// The next generation. Monotonic for the life of the process.
    fn mint() -> Self {
        Self {
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The number itself, for logging and for a host that persists which
    /// conversation it was last looking at.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl fmt::Display for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "session#{}", self.generation)
    }
}

/// How a conversation ended. The three arms are the three things that used to be
/// distinguishable only from outside a process, and they mean different things
/// to the person watching the screen.
///
/// # The contract this preserves
///
/// An abort never looks clean. The old test for that fact was
/// `a_killed_process_reports_no_code`: a process killed by a signal has *no*
/// exit code, and inventing `0` for one would turn a crash into a successful
/// conversation. Exit codes are gone with the process, so the same rule is now
/// carried by the type: `Ended` is produced by exactly one path (the engine
/// returned `Ok` and nobody asked it to stop), and a panic or an `Err` is
/// `Aborted` whatever else was happening at the time.
///
/// `Cancelled` is still not a failure: the host asked for this, and showing an
/// error for it would teach the person that pressing stop breaks things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatOutcome {
    /// The host asked to stop. Not a failure, and never reported as one.
    Cancelled,
    /// The conversation reached its own end: `/quit`, or the input closing while
    /// nobody was asking for anything.
    Ended {
        /// Turns the loop recorded — the number the CLI's loop returns.
        recorded: usize,
    },
    /// The engine returned `Err`, or its thread panicked.
    Aborted {
        /// What to show the person: the panic message, or the error.
        ///
        /// Carries whatever context the driver can legitimately collect — for a
        /// panic that is the payload and the thread's name. It deliberately does
        /// *not* install a global panic hook to grab more: this is now a library
        /// inside somebody else's process, and a hook installed here would
        /// hijack the panic reporting of every other thread in it.
        message: String,
    },
}

impl ChatOutcome {
    /// Whether this is the clean end. The single place the question is answered.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        matches!(self, ChatOutcome::Ended { .. })
    }

    /// Whether the host asked for this. A cancel is not an abort either way.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        matches!(self, ChatOutcome::Cancelled)
    }

    /// The message to show, when there is one.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            ChatOutcome::Aborted { message } => Some(message),
            _ => None,
        }
    }
}

impl fmt::Display for ChatOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatOutcome::Cancelled => f.write_str("cancelled"),
            ChatOutcome::Ended { recorded } => write!(f, "ended ({recorded} turns recorded)"),
            ChatOutcome::Aborted { message } => write!(f, "aborted: {message}"),
        }
    }
}

/// One thing the conversation produced.
///
/// A single stream for both kinds of event is deliberate: the old reader had one
/// too (the child's stdout, followed by EOF), and two channels would mean a
/// consumer that can block on lines while the outcome sits unread on the other —
/// or worse, a `select` the standard library's channels do not offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    /// One complete protocol line, exactly as the CLI printed it, without the
    /// trailing `\n`.
    Line(String),
    /// The terminal event. Nothing follows it, ever.
    Ended(ChatOutcome),
}

impl ChatEvent {
    /// The line, if this one is a line.
    #[must_use]
    pub fn as_line(&self) -> Option<&str> {
        match self {
            ChatEvent::Line(text) => Some(text),
            ChatEvent::Ended(_) => None,
        }
    }
}

/// The bounded, interruptible queue behind [`ChatEvent`].
///
/// `sync_channel` would be the obvious std primitive, and it is the wrong one
/// for the *output* side: a thread blocked in `SyncSender::send` cannot be woken
/// by a host that has decided to stop waiting for it, so a UI that stopped
/// draining its receiver would wedge the engine thread — and `cancel()` would
/// return a promise it could not keep, because the conversation would never
/// reach the prompt where it could see the request. This queue is the same
/// bounded buffer with a `shut` flag that `cancel()` sets, so a full queue
/// drops lines instead of dropping the ability to stop.
///
/// Lines are only ever dropped while the session is already shutting down, and
/// the terminal event is never dropped.
struct EventQueue {
    inner: Mutex<Pending>,
    /// A consumer waits here when there is nothing to read.
    not_empty: Condvar,
    /// A producer waits here when the buffer is full and the host is still
    /// supposed to get what it asked for.
    not_full: Condvar,
    capacity: usize,
    shut: AtomicBool,
}

/// What an [`EventQueue`] is holding right now.
struct Pending {
    lines: VecDeque<ChatEvent>,
    /// Set once the terminal event has been queued: readers drain and then stop.
    closed: bool,
}

impl EventQueue {
    fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Pending {
                lines: VecDeque::new(),
                closed: false,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            capacity: capacity.max(1),
            shut: AtomicBool::new(false),
        }
    }

    /// Queue one protocol line.
    ///
    /// Returns `false` when the line was dropped — which happens only when the
    /// session is already shutting down *and* the host is not reading. That is
    /// the point: it is the difference between a cancel that completes and a
    /// cancel that waits for a consumer who has gone.
    fn push_line(&self, text: String) -> bool {
        let mut pending = lock(&self.inner);
        while pending.lines.len() >= self.capacity && !self.shut.load(Ordering::Relaxed) {
            pending = self
                .not_full
                .wait(pending)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if pending.lines.len() >= self.capacity {
            // Full, and shutting down: drop it. `shut()` notifies `not_full`, so
            // a producer can never be left asleep here.
            return false;
        }
        pending.lines.push_back(ChatEvent::Line(text));
        drop(pending);
        self.not_empty.notify_one();
        true
    }

    /// Queue the terminal event, and close the queue behind it.
    ///
    /// Cannot block: the terminal event is the one thing a host must not be
    /// deprived of, so it goes in even past the capacity — a queue that has to
    /// deliver one more item is not a backpressure problem.
    fn push_terminal(&self, outcome: ChatOutcome) {
        let mut pending = lock(&self.inner);
        pending.lines.push_back(ChatEvent::Ended(outcome));
        pending.closed = true;
        drop(pending);
        self.not_empty.notify_all();
    }

    /// Stop accepting waits: wake every blocked producer and let it drop its
    /// line rather than sit there.
    fn shut(&self) {
        self.shut.store(true, Ordering::Relaxed);
        // Take the lock before notifying, or a producer that checked `shut` and
        // is about to wait can miss the wakeup and sleep through the shutdown.
        let _pending = lock(&self.inner);
        self.not_full.notify_all();
    }

    /// Next event, blocking until one arrives or the queue is closed.
    ///
    /// `None` means "there will never be another event" — which after a normal
    /// run is `Some(ChatEvent::Ended(..))` followed by `None`.
    fn next_event(&self) -> Option<ChatEvent> {
        let mut pending = lock(&self.inner);
        loop {
            if let Some(event) = pending.lines.pop_front() {
                drop(pending);
                self.not_full.notify_one();
                return Some(event);
            }
            if pending.closed {
                return None;
            }
            pending = self
                .not_empty
                .wait(pending)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Next event if one is already there; `None` if nothing is waiting.
    fn try_next_event(&self) -> Option<ChatEvent> {
        let mut pending = lock(&self.inner);
        let event = pending.lines.pop_front();
        if event.is_some() {
            drop(pending);
            self.not_full.notify_one();
        }
        event
    }

    /// Next event, giving up after `timeout`. `None` covers both "nothing
    /// arrived" and "nothing will ever arrive"; a host that cares which is which
    /// looks at the event it got.
    fn next_event_within(&self, timeout: Duration) -> Option<ChatEvent> {
        let deadline = Instant::now() + timeout;
        let mut pending = lock(&self.inner);
        loop {
            if let Some(event) = pending.lines.pop_front() {
                drop(pending);
                self.not_full.notify_one();
                return Some(event);
            }
            if pending.closed {
                // Buffered events are drained by the `pop_front` above, so
                // reaching here with the queue closed means the terminal event
                // has already been handed over.
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (next, wait) = self
                .not_empty
                .wait_timeout(pending, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pending = next;
            if wait.timed_out() {
                return None;
            }
        }
    }
}

/// Take a lock, poisoning be damned.
///
/// A panic somewhere else in this process must not produce a second, unrelated
/// one here. The driver's job at that moment is to report the *first* failure
/// with its own message, and a poisoned mutex guard would report `LockPoisonError`
/// instead of the conversation's outcome.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the host pushes into a conversation: one line of input per event.
enum UserInput {
    /// One turn, exactly as it would have arrived on stdin (no trailing newline
    /// needed — the newline was the framing, and a channel does not need framing).
    Line(String),
    /// The host closed its side of the input.
    End,
}

/// A [`LineSource`] over the host's input channel.
///
/// The blocking read is the whole trick: the engine waits here the same way it
/// waited on a pipe, and the driver never spins.
pub struct ChannelLines {
    inbox: mpsc::Receiver<UserInput>,
    shared: Arc<Shared>,
}

impl LineSource for ChannelLines {
    fn next_line(&mut self, prompt: &str, out: &mut dyn Write) -> Result<Spoken, io::Error> {
        // The contract [`LineSource`] states for a reader that does not own the
        // terminal: draw the prompt, flush, then read. `PipedLines` does exactly
        // this, which is why a scripted conversation is byte-identical to one
        // driven from a keyboard — and why this does not get to skip it. (That
        // the prompt then sits in the buffer as a line prefix is a known defect
        // of the protocol, not of this reader; leaving it alone is the point.)
        write!(out, "{prompt}")?;
        out.flush()?;

        // Checked *before* the read: a cancel must not spend queued lines first.
        // A piped script that had three turns left in its stdin and was killed
        // did not get to run them either.
        if self.shared.is_shut() {
            return Ok(Spoken::EndOfInput);
        }
        match self.inbox.recv() {
            Ok(UserInput::Line(line)) => Ok(Spoken::Line(line)),
            // The host hung up its input without asking for the conversation to
            // stop. What a closed stdin has always meant to this loop.
            Ok(UserInput::End) | Err(_) => Ok(Spoken::EndOfInput),
        }
    }
}

/// The `Write` adapter the engine is handed: bytes in, complete lines out.
///
/// # The contract
///
/// Every byte the engine writes arrives at the event stream, in order, split on
/// `\n`, with the newline consumed and nothing else changed. A line is
/// forwarded as soon as its newline arrives, which is what a line-buffered
/// stdout did, and `flush` cannot send a partial line for the same reason: a
/// consumer that got `@bus` and then `y 1` would be reading a protocol that does
/// not exist.
///
/// So a prompt written without a newline stays in the buffer and prefixes
/// whatever line comes next — exactly as it did on the pipe. Preserving that
/// costs nothing here and keeps this refactor behaviour-neutral; the defect it
/// reflects is listed as untouched in the module's notes.
///
/// # UTF-8
///
/// Splitting on the `\n` *byte* is safe: no multi-byte sequence contains a
/// `0x0A`, so a line is never cut in the middle of a character.
pub struct ProtocolWriter {
    queue: Arc<EventQueue>,
    buffer: Vec<u8>,
}

impl ProtocolWriter {
    /// A writer that forwards complete lines into `queue`.
    ///
    /// Private: the queue is the driver's own, and a writer built over somebody
    /// else's would be a second protocol stream the host never hears about.
    fn new(queue: Arc<EventQueue>) -> Self {
        Self {
            queue,
            buffer: Vec::new(),
        }
    }

    /// Emit whatever is left when the conversation ends.
    ///
    /// A process exiting flushed its stdout, and a reader then saw the final
    /// partial line — usually the `> ` prompt of the turn nobody answered. The
    /// bytes were delivered before, so they are delivered now; a trailing empty
    /// buffer produces nothing, which is also what `BufRead::lines` did with it.
    pub fn finish(mut self) {
        if !self.buffer.is_empty() {
            let remainder = std::mem::take(&mut self.buffer);
            self.emit(remainder);
        }
    }

    fn emit(&self, bytes: Vec<u8>) {
        // `String::from_utf8_lossy` rather than an error: the engine writes
        // `&str`, so invalid UTF-8 here would mean a caller wrote raw bytes into
        // the protocol, and losing the line would be a worse report than
        // marking the odd byte.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.queue.push_line(text);
    }
}

impl Write for ProtocolWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut from = 0;
        while let Some(offset) = buf[from..].iter().position(|byte| *byte == b'\n') {
            let newline = from + offset;
            self.buffer.extend_from_slice(&buf[from..newline]);
            let line = std::mem::take(&mut self.buffer);
            self.emit(line);
            from = newline + 1;
        }
        self.buffer.extend_from_slice(&buf[from..]);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        // Nothing to do: a partial line is not a deliverable unit. See the
        // type's contract for why forwarding it would be a regression.
        Ok(())
    }
}

/// The [`Announcer`] that puts `@bg-job` lines on the same stream as everything
/// else.
struct QueueAnnouncer {
    queue: Arc<EventQueue>,
}

impl Announcer for QueueAnnouncer {
    fn announce(&self, line: &str) {
        // Called from a lane thread, after the conversation may already be over.
        // `push_line` is the whole policy: queue it, or drop it if the session is
        // shutting down and nobody is reading — never block a lane.
        self.queue.push_line(line.to_owned());
    }
}

/// The state a conversation shares between its handle and its thread.
struct Shared {
    token: SessionToken,
    queue: Arc<EventQueue>,
    /// The only sender. Held so that `cancel()` can *drop* it — which is what
    /// wakes the engine blocked in `ChannelLines::next_line` — and so that a
    /// later `send_line` can answer "there is no session to send to" instead of
    /// queueing a line that will never be read.
    inbox: Mutex<Option<SyncSender<UserInput>>>,
    /// The host asked to stop. Turns a clean-looking return into `Cancelled`,
    /// and an I/O error caused by that stop into `Cancelled` rather than a
    /// failure the user never saw.
    cancel_requested: AtomicBool,
    /// The engine thread's join handle, taken by whoever joins it. `None` once
    /// handed to a reaper.
    join: Mutex<Option<JoinHandle<()>>>,
    /// Finished, and with what. Paired with `finished_cv` so a waiter sleeps
    /// instead of polling.
    terminal: Mutex<Terminal>,
    finished_cv: Condvar,
}

struct Terminal {
    finished: bool,
    outcome: Option<ChatOutcome>,
}

impl Shared {
    fn is_shut(&self) -> bool {
        self.cancel_requested.load(Ordering::Relaxed) || self.queue.shut.load(Ordering::Relaxed)
    }

    /// Sleep until the engine thread has recorded its outcome, or `budget` runs
    /// out. True means the thread is done.
    fn wait_finished(&self, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        let mut terminal = lock(&self.terminal);
        while !terminal.finished {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, wait) = self
                .finished_cv
                .wait_timeout(terminal, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            terminal = next;
            if wait.timed_out() && !terminal.finished {
                return false;
            }
        }
        true
    }

    fn outcome(&self) -> ChatOutcome {
        lock(&self.terminal)
            .outcome
            .clone()
            // A thread that finished without recording an outcome would be a
            // bug in this module, and a bug here must not read as a clean end
            // there.
            .unwrap_or_else(|| ChatOutcome::Aborted {
                message: "the conversation thread finished without reporting an outcome".to_owned(),
            })
    }
}

/// What [`ChatSession::cancel`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelReport {
    /// The engine thread finished inside the budget. `outcome` is also on the
    /// event stream as `ChatEvent::Ended`.
    Joined {
        /// What the conversation reported. Also the `ChatEvent::Ended` still on
        /// the stream.
        outcome: ChatOutcome,
    },
    /// The thread was told to stop and is still inside something std cannot
    /// interrupt — a blocking model call. Its terminal event will arrive on the
    /// stream when that call returns; the join was handed to a one-shot reaper
    /// thread, so it does happen, just not on this call stack.
    Signalled,
}

impl CancelReport {
    /// Whether the conversation is definitively over.
    #[must_use]
    pub fn is_joined(&self) -> bool {
        matches!(self, CancelReport::Joined { .. })
    }
}

/// The control half of one running conversation.
///
/// Cheap to clone (every handle shares one [`Shared`]): keep one in the app
/// state for the button handlers and hand another to whatever owns the slot.
/// Cloning does **not** start a second conversation, and `cancel()` from any
/// clone cancels the one conversation.
#[derive(Clone)]
pub struct ChatSession {
    shared: Arc<Shared>,
}

impl ChatSession {
    /// Start a conversation on the real engine: the same
    /// [`crate::chat::run_chat_source`] the CLI runs, with the models built from
    /// [`ChatSessionRequest::settings`] and nothing read from the environment.
    ///
    /// Returns the control handle and the event stream. The stream is a separate
    /// value because it belongs on a reader thread while the handle belongs to
    /// whoever owns the buttons.
    ///
    /// The stream opens with one `@note` line per problem found while
    /// installing the owner's prompt rewrites
    /// ([`crate::prompt_templates::install_from_default_dir`]) — the lines the
    /// CLI child printed before its conversation loop. The child ran once per
    /// conversation, so running the install once per session start is
    /// behaviour-equivalent, not extra filesystem work. The host cannot
    /// misplace them: they are on the stream before the engine exists.
    pub fn start(
        request: ChatSessionRequest,
    ) -> Result<(ChatSession, ChatEventStream), AppError> {
        Self::start_with_notes(
            request,
            default_engine,
            crate::prompt_templates::install_from_default_dir(),
        )
    }

    /// Start a conversation with an injected engine.
    ///
    /// The seam tests need: the driver, the queue, the reader, the writer and
    /// the outcome mapping are all exercised with a scripted model in place of a
    /// provider, which is how every chat test in this crate has always worked.
    /// Production calls [`ChatSession::start`].
    ///
    /// `engine` receives the driver's [`LineSource`], its [`ProtocolWriter`],
    /// and the [`Announcer`] that keeps `@bg-job` on the same stream. Whatever it
    /// writes to `out` is what the host reads.
    ///
    /// The writer is the concrete [`ProtocolWriter`] rather than a
    /// `&mut dyn Write` for one reason: the engine loop coerces it to a trait
    /// object internally, and that coercion needs `Sized`. The type carries no
    /// information a caller needs — it is the thing that turns bytes into lines.
    ///
    /// Passes **no** prompt-template notes to the builder: what this seam
    /// produces is the engine's own output and nothing else, which is what the
    /// line-for-line comparisons against the reference runs claim. Production
    /// calls [`ChatSession::start`], which adds the notes.
    pub fn start_with<E>(
        request: ChatSessionRequest,
        engine: E,
    ) -> Result<(ChatSession, ChatEventStream), AppError>
    where
        E: FnMut(
                &ChatArgs,
                &Settings,
                &mut dyn LineSource,
                &mut ProtocolWriter,
                Arc<dyn Announcer>,
            ) -> Result<usize, AppError>
            + Send
            + 'static,
    {
        Self::start_with_notes(request, engine, Vec::new())
    }

    /// The one builder the two public entries delegate to.
    ///
    /// `notes` are the *content* of `@note` lines (no prefix, no newline — the
    /// builder frames them). They go onto the queue **before the engine thread
    /// is spawned**, so their position at the head of the stream is
    /// deterministic by construction rather than a race the host has to win:
    /// no engine or lane line can precede them, and the host's reader sees the
    /// prompt-template warnings first, exactly as the child's stdout put them
    /// first. A fresh queue is neither full nor shut, so no note can be
    /// dropped here.
    fn start_with_notes<E>(
        request: ChatSessionRequest,
        engine: E,
        notes: Vec<String>,
    ) -> Result<(ChatSession, ChatEventStream), AppError>
    where
        E: FnMut(
                &ChatArgs,
                &Settings,
                &mut dyn LineSource,
                &mut ProtocolWriter,
                Arc<dyn Announcer>,
            ) -> Result<usize, AppError>
            + Send
            + 'static,
    {
        // Validate before spawning: a request the CLI would reject is refused
        // here, on the caller's thread, with no thread and no half-written
        // conversation to clean up. A rejected request therefore prints no
        // notes either — nothing started, the same answer the child gave when
        // its argv refused to parse.
        let args = request.to_args()?;
        let settings = request.settings;

        let token = SessionToken::mint();
        let queue = Arc::new(EventQueue::new(EVENT_CAPACITY));
        for note in notes {
            queue.push_line(format!("@note {note}"));
        }
        let (sender, inbox) = mpsc::sync_channel::<UserInput>(INPUT_CAPACITY);
        let shared = Arc::new(Shared {
            token,
            queue: Arc::clone(&queue),
            inbox: Mutex::new(Some(sender)),
            cancel_requested: AtomicBool::new(false),
            join: Mutex::new(None),
            terminal: Mutex::new(Terminal {
                finished: false,
                outcome: None,
            }),
            finished_cv: Condvar::new(),
        });

        let thread_shared = Arc::clone(&shared);
        let handle_name = format!("diorama-chat-{}", token.generation);
        let join = std::thread::Builder::new()
            .name(handle_name)
            .spawn(move || run_engine(thread_shared, args, settings, inbox, engine))
            .map_err(|e| {
                AppError::Io(format!("cannot start the conversation thread: {e}"))
            })?;
        // Installed before the handle is reachable by anybody else, so `cancel()`
        // can never see the `None` that means "somebody else owns the join".
        *lock(&shared.join) = Some(join);

        Ok((
            ChatSession { shared },
            ChatEventStream {
                queue: Arc::clone(&queue),
            },
        ))
    }

    /// This conversation's identity: what a slot compares, and what a host
    /// stamps on anything it derives from a line, so a late report can be
    /// checked against the conversation it belongs to.
    #[must_use]
    pub fn token(&self) -> SessionToken {
        self.shared.token
    }

    /// The generation number, for hosts that only want to compare numbers.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.shared.token.generation
    }

    /// Hand one line to the conversation.
    ///
    /// The newline the old `writeln!` into the child's stdin carried is the
    /// framing of *that* pipe; here the value is the line. A text containing
    /// newlines is split and delivered as that many lines, in order, because
    /// that is what the reader on the other end of the pipe would have seen —
    /// including a trailing newline producing no extra empty line.
    pub fn send_line(&self, text: &str) -> Result<(), InputError> {
        let lines: Vec<&str> = if text.ends_with('\n') {
            text[..text.len() - 1].split('\n').collect()
        } else {
            text.split('\n').collect()
        };
        let mut sent = 0usize;
        for line in lines {
            let sender_guard = lock(&self.shared.inbox);
            let Some(sender) = sender_guard.as_ref() else {
                // No sender means the session is closing or closed: the same
                // answer `send_message` gave when the child was gone, except
                // without a process to name.
                return Err(InputError::Closed);
            };
            match sender.try_send(UserInput::Line(line.to_owned())) {
                Ok(()) => sent += 1,
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    // `Disconnected` cannot be reached while a reader lives; a
                    // dropped-but-not-cancelled session still answers `Closed`
                    // on the next call.
                    return Err(if sent == 0 {
                        InputError::Full
                    } else {
                        InputError::Partial { sent }
                    });
                }
            }
        }
        Ok(())
    }

    /// Close the input without asking the conversation to stop.
    ///
    /// Ctrl-D on a terminal, in channel form: the loop reaches the prompt, finds
    /// nothing coming, and ends on its own terms — which is
    /// [`ChatOutcome::Ended`], not [`ChatOutcome::Cancelled`]. Anything already
    /// queued is delivered first, exactly as the last lines of a piped script
    /// were.
    ///
    /// The difference from [`ChatSession::cancel`] is the whole point: a host
    /// that means "say goodbye" must not report a stop, and a host that means
    /// "stop" must not wait for a farewell round.
    pub fn end_input(&self) -> Result<(), InputError> {
        let guard = lock(&self.shared.inbox);
        let Some(sender) = guard.as_ref() else {
            return Err(InputError::Closed);
        };
        match sender.try_send(UserInput::End) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(InputError::Full),
            Err(TrySendError::Disconnected(_)) => Err(InputError::Closed),
        }
    }

    /// Ask the conversation to stop, and wait for it up to
    /// [`DEFAULT_CANCEL_BUDGET`].
    ///
    /// Safe to call from a button: it never blocks for longer than the budget,
    /// and it is idempotent — a second call reports the same outcome, and a call
    /// after the conversation ended does nothing but collect the outcome.
    pub fn cancel(&self) -> CancelReport {
        self.cancel_within(DEFAULT_CANCEL_BUDGET)
    }

    /// [`ChatSession::cancel`] with the wait chosen by the caller.
    pub fn cancel_within(&self, budget: Duration) -> CancelReport {
        let shared = &self.shared;
        // Order matters. The flag first: an engine that reaches the prompt
        // between these two steps must see it and stop, rather than blocking on
        // a channel whose sender is about to vanish.
        shared.cancel_requested.store(true, Ordering::Relaxed);
        // Close the input. Taking the sender out of the slot both wakes a thread
        // parked in `recv()` (`Err(Disconnected)` → `Spoken::EndOfInput`, the
        // same thing a closed stdin produced) and makes further sending
        // impossible, so no line can arrive after the host has asked for stop.
        let sender = lock(&shared.inbox).take();
        drop(sender);
        // Release anybody blocked on output space; see [`EventQueue`].
        shared.queue.shut();

        if shared.wait_finished(budget) {
            let outcome = shared.outcome();
            // The thread is finished, so this join cannot block; it just does
            // what a join does — release the OS handle and swallow the panic
            // that `catch_unwind` already turned into an outcome.
            if let Some(handle) = lock(&shared.join).take() {
                let _ = handle.join();
            }
            return CancelReport::Joined { outcome };
        }

        // Still inside a blocking model call. Give the join away rather than
        // drop it, so the thread is joined by *somebody* and the `BgJobRunner`
        // it owns is dropped by its own thread as it unwinds.
        if let Some(handle) = lock(&shared.join).take() {
            let name = format!("diorama-chat-reaper-{}", shared.token.generation);
            if let Ok(reaper) = std::thread::Builder::new()
                .name(name)
                .spawn(move || {
                    let _ = handle.join();
                })
            {
                // Detached on purpose: it exists only to own a join, and it
                // exits as soon as the engine thread does. Dropping its handle
                // cannot strand a conversation — the engine thread is the one
                // that carries the outcome.
                drop(reaper);
            }
        }
        CancelReport::Signalled
    }

    /// Whether the engine thread has finished. `false` means the conversation is
    /// either still talking or has not been started — never "stopped producing":
    /// a thread that stops produces an outcome, and an outcome sets this.
    #[must_use]
    pub fn is_live(&self) -> bool {
        !lock(&self.shared.terminal).finished
    }

    /// Sleep until this conversation's thread has recorded its outcome, or
    /// `budget` runs out. True means it is finished.
    ///
    /// The wait half of what `child.wait()` used to give a host, without the
    /// cancel half: [`ChatSession::cancel_within`] both asks for stop and waits,
    /// while a host that is closing the application wants to close the input
    /// (`end_input`, the stdin EOF the child used to see), let the conversation
    /// finish its turn on its own terms, and only reach for a cancel if that
    /// takes too long. There is no way to ask for that combination with the
    /// existing API, and inventing one on the host side would mean polling.
    ///
    /// Never blocks past `budget`, and returns `true` for a conversation that
    /// already ended — a second call after the outcome exists is free.
    #[must_use]
    pub fn wait_until_finished(&self, budget: Duration) -> bool {
        self.shared.wait_finished(budget)
    }

    /// The outcome, once there is one.
    #[must_use]
    pub fn outcome(&self) -> Option<ChatOutcome> {
        lock(&self.shared.terminal).outcome.clone()
    }
}

/// Read the conversation's output: protocol lines, then exactly one terminal
/// event.
///
/// `Send` so a host can move it onto its reader thread, which is what the old
/// design's stdout-reader loop was. Not `Sync`: one consumer per stream, which
/// is also what keeps line order meaningful.
pub struct ChatEventStream {
    queue: Arc<EventQueue>,
}

impl ChatEventStream {
    /// Block for the next event. `None` when there never will be another one.
    pub fn next_event(&mut self) -> Option<ChatEvent> {
        self.queue.next_event()
    }

    /// The next event if one is already buffered.
    pub fn try_next_event(&mut self) -> Option<ChatEvent> {
        self.queue.try_next_event()
    }

    /// The next event, giving up after `timeout`.
    pub fn next_event_within(&mut self, timeout: Duration) -> Option<ChatEvent> {
        self.queue.next_event_within(timeout)
    }

    /// Every line already buffered, up to and including a terminal event.
    ///
    /// A convenience for hosts that poll; a reader thread wants `next_event`.
    pub fn drain_lines(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        while let Some(event) = self.try_next_event() {
            match event {
                ChatEvent::Line(line) => lines.push(line),
                ChatEvent::Ended(_) => break,
            }
        }
        lines
    }
}

/// Why a line could not be handed to the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// The conversation is closed or closing: nothing will read this.
    Closed,
    /// The engine is still working on an earlier round and the inbox is full.
    Full,
    /// Some lines went through before the inbox filled; `sent` says how many.
    Partial {
        /// Lines delivered before the refusal.
        sent: usize,
    },
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::Closed => f.write_str("no active chat session"),
            InputError::Full => f.write_str("the conversation is not reading input yet"),
            InputError::Partial { sent } => {
                write!(f, "the conversation took {sent} line(s) and then filled up")
            }
        }
    }
}

/// The engine [`ChatSession::start`] runs: the CLI's own loop, models built
/// from the request's `Settings`.
fn default_engine(
    args: &ChatArgs,
    settings: &Settings,
    source: &mut dyn LineSource,
    out: &mut ProtocolWriter,
    announcer: Arc<dyn Announcer>,
) -> Result<usize, AppError> {
    crate::chat::run_chat_source_announcing(settings, args, source, out, announcer)
}

/// The engine thread's body: reader, writer, announcer, catch, outcome.
///
/// Kept a free function so the interesting part — the mapping from "what the
/// engine did" to `ChatOutcome` — is readable without a closure in the way.
fn run_engine<E>(
    shared: Arc<Shared>,
    args: ChatArgs,
    settings: Settings,
    inbox: mpsc::Receiver<UserInput>,
    mut engine: E,
) where
    E: FnMut(
            &ChatArgs,
            &Settings,
            &mut dyn LineSource,
            &mut ProtocolWriter,
            Arc<dyn Announcer>,
        ) -> Result<usize, AppError>,
{
    let mut source = ChannelLines {
        inbox,
        shared: Arc::clone(&shared),
    };
    let mut writer = ProtocolWriter::new(Arc::clone(&shared.queue));
    let announcer: Arc<dyn Announcer> = Arc::new(QueueAnnouncer {
        queue: Arc::clone(&shared.queue),
    });

    // One panic boundary, around everything the engine does. `AssertUnwindSafe`
    // is an assertion about *this* program, not a lie: the only state that
    // outlives the unwind is `shared` (atomics, mutexes that recover from
    // poisoning) and the queue, and a conversation whose thread panicked is
    // never resumed — the session goes terminal.
    let run = panic::catch_unwind(AssertUnwindSafe(|| {
        engine(&args, &settings, &mut source, &mut writer, announcer)
    }));

    // Whatever the loop managed to leave in the buffer still belongs to the
    // transcript the host is reading, exactly as a flushed stdout did.
    writer.finish();

    let outcome = match run {
        Ok(Ok(recorded)) => {
            if shared.cancel_requested.load(Ordering::Relaxed) {
                ChatOutcome::Cancelled
            } else {
                ChatOutcome::Ended { recorded }
            }
        }
        Ok(Err(error)) => {
            // A cancel that surfaces as an I/O failure is the cancel: the
            // engine tried to write a line into a stream the driver itself
            // stopped draining. Anything else — a store that refused a row, a
            // card that will not parse — is reported as it is, even if the host
            // also asked to stop at that moment: a stop must not swallow a real
            // failure.
            let caused_by_stop = matches!(error, AppError::Io(_))
                && shared.cancel_requested.load(Ordering::Relaxed);
            if caused_by_stop {
                ChatOutcome::Cancelled
            } else {
                ChatOutcome::Aborted {
                    message: error.to_string(),
                }
            }
        }
        Err(payload) => ChatOutcome::Aborted {
            message: panic_message(&payload, &shared.token),
        },
    };

    // Record before publishing, so a host that learns "finished" from
    // `cancel_within` reads the same outcome the stream is about to carry.
    {
        let mut terminal = lock(&shared.terminal);
        terminal.outcome = Some(outcome.clone());
        terminal.finished = true;
    }
    shared.finished_cv.notify_all();
    shared.queue.push_terminal(outcome);
    // A conversation that has ended needs no more input, and a sender left alive
    // would let a host queue lines into a session that is already terminal.
    let sender = lock(&shared.inbox).take();
    drop(sender);
}

/// The one marker that says "this abort came from a panic, not from an `Err`".
///
/// A host that has to distinguish them — a UI that reports a crash differently
/// from a refused turn — must not hard-code this sentence and hope it keeps
/// matching. It is published so the two sides cannot drift apart silently.
pub const PANIC_MARKER: &str = "the conversation thread panicked";

/// The message to show for a panic.
///
/// A panic payload is a `&str` or a `String` for `panic!("…")` and for
/// `.expect("…")`, and anything else for `panic!(some_struct)`. All three are
/// reduced to text here, because the alternative is showing the user nothing at
/// all. The thread name is included: with three conversations in one process it
/// is the only way to tell which one died, and it is the legitimate replacement
/// for the pid stamp the old stderr lines carried.
fn panic_message(payload: &Box<dyn std::any::Any + Send>, token: &SessionToken) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".to_owned());
    format!("{token}: {PANIC_MARKER}: {text}")
}

/// One host's slot: "the conversation that is live right now".
///
/// This is what `chat_process: Arc<Mutex<Option<Child>>>` was, with the pid
/// comparison generalized into a token comparison. It exists here rather than in
/// the host because the rule that makes it correct — *only ever clear the slot
/// that holds you* — is the rule the driver's own lifecycle knows, and it is the
/// one thing a restarted conversation gets wrong when it is reimplemented at
/// every call site.
#[derive(Default)]
pub struct ChatSlot {
    current: Mutex<Option<ChatSession>>,
}

impl ChatSlot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Put `session` in the slot, returning whoever was there before.
    ///
    /// The previous conversation is **not** cancelled: this returns it so the
    /// host decides, because "restart with a new cast" and "the user opened a
    /// second window" want different answers. A host that wants the old
    /// behaviour calls [`ChatSlot::replace_and_cancel`].
    pub fn install(&self, session: ChatSession) -> Option<ChatSession> {
        lock(&self.current).replace(session)
    }

    /// Replace whatever is in the slot and stop the conversation that was there,
    /// which is what `start_chat` did with `child.kill()` before handing over the
    /// new child.
    ///
    /// Bounded by `budget` per cancelled conversation; a conversation still
    /// inside a model call reports [`CancelReport::Signalled`] and finishes on
    /// its own.
    pub fn replace_and_cancel(
        &self,
        session: ChatSession,
        budget: Duration,
    ) -> Option<CancelReport> {
        let previous = self.install(session);
        previous.map(|previous| previous.cancel_within(budget))
    }

    /// Take the conversation out of the slot, but only if the slot is holding
    /// exactly that one.
    ///
    /// The anti-misfire rule the pid stamping existed for: an old reader that
    /// finally notices its own conversation ended must not clear a slot that
    /// has since been refilled, or the interface concludes there is no
    /// conversation while one is running.
    pub fn take_if_current(&self, token: SessionToken) -> Option<ChatSession> {
        let mut slot = lock(&self.current);
        match slot.as_ref().map(ChatSession::token) {
            Some(current) if current == token => slot.take(),
            _ => None,
        }
    }

    /// Whose conversation is in the slot, if anybody's.
    pub fn current_token(&self) -> Option<SessionToken> {
        lock(&self.current).as_ref().map(ChatSession::token)
    }

    /// Is `token` the conversation this host should still be listening to?
    pub fn is_current(&self, token: SessionToken) -> bool {
        self.current_token() == Some(token)
    }

    /// Cancel whoever is in the slot, and take them out. `None` when empty.
    pub fn cancel_current(&self, budget: Duration) -> Option<CancelReport> {
        let session = lock(&self.current).take();
        session.map(|session| session.cancel_within(budget))
    }
}

#[cfg(test)]
mod tests;
