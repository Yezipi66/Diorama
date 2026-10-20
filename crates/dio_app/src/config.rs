//! Turning the ambient environment into a [`Hub`].
//!
//! # Why this is a separate layer
//!
//! `dio_llm`'s backends are forbidden from reading the environment: their
//! behaviour must be fully determined by injected configuration, or a test can
//! pass on one machine and fail on another for reasons nothing in the test
//! mentions. That rule needs somewhere for the reading to actually happen, and
//! this is it — the composition root, the one place allowed to look outward.
//!
//! # Why [`Settings`] exists instead of just reading env inline
//!
//! The process environment is global mutable state, and `cargo test` runs tests
//! in threads of one process. A test that sets `DIORAMA_WRITE_MODEL` to assert
//! one thing would corrupt any test reading it concurrently — the classic
//! intermittent failure that gets "fixed" with `--test-threads=1` and hides
//! real races forever.
//!
//! So the env read is confined to [`Settings::from_env`], and everything below
//! it takes a plain [`Settings`] value. Tests construct one directly and never
//! touch the environment at all.

use std::time::Duration;

use dio_core::divergence::DivergenceConfig;
use dio_llm::hub::ChainKeyStore;
use dio_llm::{Endpoint, Hub, HubError, Role};

/// Endpoint used when nothing is configured: a local Ollama, OpenAI-compatible.
///
/// A local default is deliberate. The write gate should be *runnable* the
/// moment someone clones the repo and has Ollama up, with no key, no account,
/// and no traffic leaving the machine.
pub const DEFAULT_WRITE_ENDPOINT: &str = "http://127.0.0.1:11434/v1";

/// Model used when nothing is configured.
pub const DEFAULT_WRITE_MODEL: &str = "qwen3:8b";

/// Environment variable overriding [`DEFAULT_WRITE_ENDPOINT`].
pub const ENV_WRITE_ENDPOINT: &str = "DIORAMA_WRITE_ENDPOINT";

/// Environment variable overriding [`DEFAULT_WRITE_MODEL`].
pub const ENV_WRITE_MODEL: &str = "DIORAMA_WRITE_MODEL";

/// Environment variable overriding the per-request timeout, in whole seconds.
pub const ENV_WRITE_TIMEOUT_SECS: &str = "DIORAMA_WRITE_TIMEOUT_SECS";

/// Endpoint used for the conversation role when nothing is configured.
///
/// The same local gateway as the write role, and local for the same reason.
/// It is a **separate setting** rather than a reuse of
/// [`DEFAULT_WRITE_ENDPOINT`] because these two roles are the first thing
/// anybody splits: a small fast model judging candidate memories while a
/// larger one does the talking is the ordinary arrangement, not the exotic
/// one.
pub const DEFAULT_CHAT_ENDPOINT: &str = "http://127.0.0.1:11434/v1";

/// Model used for the conversation role when nothing is configured.
pub const DEFAULT_CHAT_MODEL: &str = "qwen3:8b";

/// Environment variable overriding [`DEFAULT_CHAT_ENDPOINT`].
pub const ENV_CHAT_ENDPOINT: &str = "DIORAMA_CHAT_ENDPOINT";

/// Environment variable overriding [`DEFAULT_CHAT_MODEL`].
pub const ENV_CHAT_MODEL: &str = "DIORAMA_CHAT_MODEL";

/// Environment variable overriding the chat role's per-request timeout,
/// in whole seconds.
pub const ENV_CHAT_TIMEOUT_SECS: &str = "DIORAMA_CHAT_TIMEOUT_SECS";

/// Per-request timeout for the conversation role when nothing is configured.
///
/// Six times the hub's generic `DEFAULT_TIMEOUT`, and the gap is the whole
/// point. That default was sized for the write role: a background judgment
/// nobody is waiting on, which may be abandoned without any visible loss. A
/// reply is the opposite — somebody is sitting in front of the terminal — and
/// the endpoint this workspace ships pointing at is a **local** model, where the
/// first request of a session also pays to load the weights off disk.
///
/// Twenty seconds is long enough to look reasonable and short enough to fire on
/// a perfectly healthy setup, and a timeout that fires on success is worse than
/// no timeout at all: it teaches the user that the feature is broken.
pub const DEFAULT_CHAT_TIMEOUT: Duration = Duration::from_secs(120);

/// Environment variable choosing whether the conversation model may think.
///
/// `on` leaves the provider's own behaviour alone; anything else, including
/// unset, asks it to skip its reasoning trace. See [`Settings::chat_thinking`].
pub const ENV_CHAT_THINKING: &str = "DIORAMA_CHAT_THINKING";

/// Environment variable overriding [`Settings::divergence_threshold`].
///
/// The name the Tauri settings page writes into `env.conf`, so the value a user
/// types in the app is the same value the next `diorama chat` process reads.
pub const ENV_DIVERGENCE_THRESHOLD: &str = "DIORAMA_DIVERGENCE_THRESHOLD";

/// Environment variable overriding [`Settings::self_write_rounds`].
///
/// Present for the same reason [`ENV_DIVERGENCE_THRESHOLD`] is: the
/// backstop's threshold is a tuning knob, and a knob that can only be changed
/// by editing source is not a knob. A user who wants the old every-five-rounds
/// cadence back — or a test that needs to reach the threshold without typing
/// fifty exchanges — can set it.
pub const ENV_SELF_WRITE_ROUNDS: &str = "DIORAMA_SELF_WRITE_ROUNDS";

/// Environment variable overriding [`Settings::role_anchor_unlock_turn`].
///
/// The first user turn on which a character is offered the tool that writes
/// its own role anchors. Same reason as the other two knobs: it is a tuning
/// value, and a tuning value that can only be changed by editing source is not
/// one. Zero means "offer it from the first turn", which is what a test that
/// wants the tool without typing fifty exchanges sets.
pub const ENV_ROLE_ANCHOR_UNLOCK_TURN: &str = "DIORAMA_ROLE_ANCHOR_UNLOCK_TURN";

/// The shipped default for [`Settings::role_anchor_unlock_turn`].
///
/// Fifty user turns. Below that, a role has not had time to become anything
/// the author did not write on the card, and a value the model supplies that
/// early is one it then defends for the rest of the session.
pub const DEFAULT_ROLE_ANCHOR_UNLOCK_TURN: u32 = 50;

/// Reply strategy for multi-character conversations.
///
/// Controls how the system picks which character responds next in a
/// multi-character scene. The setting travels from the Tauri settings
/// page through `env.conf` and is read here by [`Settings::from_env`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyStrategy {
    /// Natural order: director LLM decides, fallback to round-robin.
    Natural,
    /// List order: strict round-robin by character list order.
    List,
    /// Auto: pick the character with the fewest replies.
    Auto,
}

impl ReplyStrategy {
    /// Parse a strategy from a string (case-insensitive).
    ///
    /// Returns `None` for unrecognised values so the caller can fall back
    /// to [`ReplyStrategy::default`].
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "natural" => Some(Self::Natural),
            "list" => Some(Self::List),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

impl Default for ReplyStrategy {
    fn default() -> Self {
        Self::Natural
    }
}

/// Environment variable overriding [`Settings::reply_strategy`].
///
/// The name the Tauri settings page writes into `env.conf`, so the value
/// a user picks in the app is the same value the next `diorama chat`
/// process reads. Accepts `natural`, `list`, or `auto` (case-insensitive).
pub const ENV_REPLY_STRATEGY: &str = "DIORAMA_REPLY_STRATEGY";

/// Environment variable overriding [`Settings::world_name`].
///
/// The name the Tauri settings page writes into `env.conf`, so the world
/// name a user types in the app is the one a headless `diorama chat` reports.
/// An unset or blank value is "no world name" — the top bar then has nothing
/// to show, which is the honest state for a session nobody has named.
pub const ENV_WORLD_NAME: &str = "DIORAMA_WORLD_NAME";

/// Environment variable overriding [`Settings::unresolved_name`].
///
/// The word a **person** is shown for somebody nobody can name — a character
/// whose card was deleted, an id in a body that never resolved. The Tauri
/// settings page writes it into `env.conf`, so the word the owner picks in the
/// app is the word the next process prints.
///
/// It is **not** the model's word for the same situation: a model reads
/// `{{char_00000099:未具名}}` and is told that identity has no name, while a
/// person reads 「查无此人」. Two audiences, two words — a model copies what it
/// is shown, so a noun phrase in a prompt becomes a name in a memory.
///
/// An unset or blank value means "the default", not "no word": a blank would
/// put nothing where a person should be.
pub const ENV_UNRESOLVED_NAME: &str = "DIORAMA_UNRESOLVED_NAME";

/// Resolved configuration for the roles this layer can reach.
///
/// A plain value with no I/O in it, so every layer above can be tested by
/// constructing one.
///
/// The two roles are configured separately all the way down rather than sharing
/// one endpoint. Splitting them is the first thing anybody does -- a small local
/// model judging candidate memories while a larger one does the talking -- and a
/// shared field would have to be split later by every caller at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// OpenAI-compatible base URL for the write role.
    pub write_endpoint: String,
    /// Model name for the write role, as the provider spells it.
    pub write_model: String,
    /// Per-request timeout for the write role, or `None` for the endpoint's.
    pub write_timeout: Option<Duration>,
    /// OpenAI-compatible base URL for the conversation role.
    pub chat_endpoint: String,
    /// Model name for the conversation role, as the provider spells it.
    pub chat_model: String,
    /// Per-request timeout for the conversation role, or `None` for the
    /// endpoint's.
    ///
    /// Unlike [`Settings::write_timeout`] this is `Some` by default -- see
    /// [`DEFAULT_CHAT_TIMEOUT`] for why the generic endpoint default is the
    /// wrong length for a reply somebody is waiting on.
    pub chat_timeout: Option<Duration>,
    /// How long a failed background job waits before the next attempt, and
    /// the ceiling that doubling stops at.
    ///
    /// `None` means the queue's own default — 500 ms doubling to five minutes.
    /// Those are the right numbers for a real session: a provider that is rate
    /// limiting wants to be left alone, and hammering it is how a temporary
    /// limit becomes a ban.
    ///
    /// It is here because a test cannot wait out five minutes, not because
    /// production has any business changing it. A test that needs the retry path
    /// sets this to milliseconds and still exercises the same scheduling code —
    /// the backoff calculation, the deadline, the kick on a new submit — so what
    /// is shortened is the wall clock and not the behaviour under test.
    ///
    /// Nothing in the CLI sets it. If a value were ever read from the
    /// environment, a user could set a zero backoff and turn the anti-hammer
    /// protection off, which is exactly the failure the default exists to
    /// prevent.
    /// How long one round waits for its state settlement before deferring.
    ///
    /// Five minutes in production: state changes are applied in narrative order,
    /// so a round that returns before its settlement lets a later one overtake
    /// it. Shortening this does not skip that state — the job stays ordered
    /// behind the head and lands on a later round. It only moves the wait, which
    /// is what makes it safe for a test to shorten: a provider that is failing
    /// means every round otherwise waits out the full budget, and a test driving
    /// two of them would spend ten minutes proving a fact that takes a
    /// millisecond to check.
    pub state_settle_wait: Duration,
    /// The first retry delay for a failed background job; `None` keeps the
    /// queue's own 500 ms.
    pub queue_retry_base_delay: Option<Duration>,
    /// The ceiling the doubling above stops at; `None` keeps five minutes.
    pub queue_retry_max_backoff: Option<Duration>,
    /// Whether the conversation model is allowed to produce a reasoning trace.
    ///
    /// `false` by default, which asks the provider to skip it.
    ///
    /// This is a *request* setting and never a post-processing one. A reply is
    /// stored exactly as it was generated -- `ChatReply` is explicit that
    /// quietly cleaning up model output makes the transcript disagree with what
    /// the model actually said -- so the only honest moment to decline paying
    /// for a hidden reasoning trace is before it is produced.
    pub chat_thinking: bool,
    /// Optional endpoint for the director LLM role. When `Some`, the director
    /// role is registered in the hub and the director LLM decision layer is
    /// available in multi-character mode.
    pub director_endpoint: Option<String>,
    /// Model name for the director role, as the provider spells it.
    pub director_model: Option<String>,
    /// Per-request timeout for the director role.
    pub director_timeout: Option<Duration>,
    /// Maximum retry attempts for the director LLM before falling back to
    /// rule-based round-robin.
    ///
    /// Exponential backoff with jitter is applied between attempts, capped at
    /// 8 seconds. The schedule matches `dio_llm::hub::backoff_delay`.
    pub director_max_retries: u32,
    /// Base delay for the first retry. Each subsequent retry doubles this value
    /// (capped at 8s, with ±25% jitter).
    pub director_retry_base_delay: Duration,
    /// Optional endpoint for the state LLM role. When `Some`, the state
    /// role is registered in the hub and the state LLM decision layer is
    /// available in multi-character mode.
    pub state_endpoint: Option<String>,
    /// Model name for the state role, as the provider spells it.
    pub state_model: Option<String>,
    /// Per-request timeout for the state role.
    pub state_timeout: Option<Duration>,
    /// Maximum retry attempts for the state LLM before falling back to
    /// rule-based round-robin.
    pub state_max_retries: u32,
    /// Base delay for the first retry. Each subsequent retry doubles this value
    /// (capped at 8s, with ±25% jitter).
    pub state_retry_base_delay: Duration,
    /// debt-2 phase 10: how many consecutive divergent observations a
    /// character's field must accumulate before a long-term evaluation is due.
    ///
    /// A `Settings` field rather than a constant read at the call site, because
    /// the phase-6 contract says the threshold is a parameter and the phase-10
    /// acceptance criterion is that *changing it in the app changes what the
    /// runtime does* — which is only true if the value travels from the settings
    /// file into the watcher. Zero is rejected at parse time rather than clamped
    /// here: a zero threshold is not a threshold, it is a busy loop.
    ///
    /// Defaults to [`dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD`].
    pub divergence_threshold: u32,
    /// M2: how many user rounds a character may go without writing any of
    /// its own memories before the write-LLM backstop is scheduled for it.
    ///
    /// A `Settings` field for the reason the divergence threshold is one: the
    /// backstop is a fallback, and how long a fallback waits is a judgement the
    /// person running the story should make. Zero is rejected in
    /// [`SelfWriteCounter::with_threshold`](crate::self_write_counter::SelfWriteCounter::with_threshold)
    /// rather than clamped — a zero threshold is not a backstop, it is the main
    /// path this was moved out of the way for.
    ///
    /// Defaults to [`crate::self_write_counter::SELF_WRITE_ROUNDS`].
    pub self_write_rounds: u32,
    /// The first user turn on which a character is offered
    /// `set_own_role_anchors`.
    ///
    /// The role a character has moved into is the slowest thing about it to
    /// become, so it is the one field the model is not asked to supply early.
    /// Before this turn the tool is absent from the tool list entirely rather
    /// than rejecting a call: a model that cannot see a tool does not ask for
    /// it, and nothing has to explain a field it was not yet meant to hold.
    ///
    /// Zero means "offer it from the first turn" and is *not* rejected: unlike a
    /// threshold, zero here is a coherent reading (no wait at all), and a test
    /// that wants the tool without typing fifty exchanges needs it.
    ///
    /// Defaults to [`DEFAULT_ROLE_ANCHOR_UNLOCK_TURN`].
    pub role_anchor_unlock_turn: u32,
    /// Reply strategy for multi-character mode: which character speaks next.
    ///
    /// `Natural` (default) lets the director LLM or round-robin decide;
    /// `List` follows strict character-list order; `Auto` picks whoever
    /// has spoken least.
    pub reply_strategy: ReplyStrategy,
    /// The name of the world this session happens in, as the top bar shows it.
    ///
    /// Empty by default, and empty means "show nothing" — which is why this
    /// field must never be given a placeholder value ("未命名世界"). A filler
    /// string would be persisted as if the user had chosen it, and the next
    /// launch would render it as a real title. An unnamed world is a world
    /// with no title-bar entry.
    ///
    /// Session metadata rather than Lorebook content: the Lorebook holds what
    /// is true inside the world, and a title is not a fact about it. It lives
    /// with the user-tunable settings because the user names their own world
    /// once, not per turn.
    pub world_name: String,
    /// The word shown to a **person** for somebody nobody can name.
    ///
    /// The owner's setting (see [`ENV_UNRESOLVED_NAME`]). It is not empty
    /// when read: an unset or blank setting falls back to
    /// [`crate::display::UNRESOLVED`], so a caller never has to decide what
    /// to print when there is no name to print.
    ///
    /// Separate from the model's word for the same situation
    /// (`dio_core::placeholder::UNNAMED_DISPLAY`): a model is told a *state*,
    /// a person is shown a *word for a person*.
    pub unresolved_name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            write_endpoint: DEFAULT_WRITE_ENDPOINT.to_owned(),
            write_model: DEFAULT_WRITE_MODEL.to_owned(),
            write_timeout: None,
            chat_endpoint: DEFAULT_CHAT_ENDPOINT.to_owned(),
            chat_model: DEFAULT_CHAT_MODEL.to_owned(),
            chat_timeout: Some(DEFAULT_CHAT_TIMEOUT),
            state_settle_wait: Duration::from_secs(300),
            queue_retry_base_delay: None,
            queue_retry_max_backoff: None,
            chat_thinking: false,
            director_endpoint: None,
            director_model: None,
            director_timeout: None,
            director_max_retries: 3,
            director_retry_base_delay: Duration::from_millis(500),
            state_endpoint: None,
            state_model: None,
            state_timeout: None,
            state_max_retries: 3,
            state_retry_base_delay: Duration::from_millis(500),
            divergence_threshold: dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD,
            role_anchor_unlock_turn: DEFAULT_ROLE_ANCHOR_UNLOCK_TURN,
            self_write_rounds: crate::self_write_counter::SELF_WRITE_ROUNDS as u32,
            reply_strategy: ReplyStrategy::default(),
            world_name: String::new(),
            unresolved_name: crate::display::UNRESOLVED.to_owned(),
        }
    }
}

impl Settings {
    /// Read overrides from the process environment, falling back to defaults.
    ///
    /// The **only** function in this crate that reads the environment. An
    /// unparseable or zero timeout is ignored rather than fatal: a typo in an
    /// optional tuning knob should not stop the program from running, and the
    /// value it would have replaced is a sane default anyway.
    pub fn from_env() -> Self {
        let d = Settings::default();
        Settings {
            write_endpoint: non_empty_var(ENV_WRITE_ENDPOINT).unwrap_or(d.write_endpoint),
            write_model: non_empty_var(ENV_WRITE_MODEL).unwrap_or(d.write_model),
            write_timeout: non_empty_var(ENV_WRITE_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            chat_endpoint: non_empty_var(ENV_CHAT_ENDPOINT).unwrap_or(d.chat_endpoint),
            chat_model: non_empty_var(ENV_CHAT_MODEL).unwrap_or(d.chat_model),
            chat_timeout: non_empty_var(ENV_CHAT_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs)
                // Not present on the write arm above, and not symmetry that
                // was missed. There, a rejected override falls through to
                // `None`, which *is* the default. Here the default is
                // `Some(DEFAULT_CHAT_TIMEOUT)`, so without this a typo in the
                // override would silently drop the conversation role back onto
                // the 20s endpoint default -- the exact value this crate went
                // out of its way not to use.
                .or(d.chat_timeout),
            // The queue backoff is `..d.queue_retry_*` and nothing else.
            // Every other field here is settable from the environment; this one
            // is not, and that is the point rather than an omission — a user who
            // could set a zero backoff would turn off the anti-hammer protection
            // that keeps a rate-limited provider from being hammered into a ban.
            // The cost of a real five-minute backoff is paid by tests, which set
            // the field directly.
            // Not overridable from the environment either, and for the same
            // reason as the queue backoff below: a shorter wait is a test
            // affordance, and a user who set it would be weakening the ordering
            // guarantee above rather than tuning anything.
            state_settle_wait: d.state_settle_wait,
            queue_retry_base_delay: d.queue_retry_base_delay,
            queue_retry_max_backoff: d.queue_retry_max_backoff,
            chat_thinking: non_empty_var(ENV_CHAT_THINKING)
                .is_some_and(|v| v.eq_ignore_ascii_case("on")),
            director_endpoint: non_empty_var("DIORAMA_DIRECTOR_ENDPOINT"),
            director_model: non_empty_var("DIORAMA_DIRECTOR_MODEL"),
            director_timeout: non_empty_var("DIORAMA_DIRECTOR_TIMEOUT_SECS")
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            director_max_retries: non_empty_var("DIORAMA_DIRECTOR_MAX_RETRIES")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.director_max_retries),
            director_retry_base_delay: non_empty_var("DIORAMA_DIRECTOR_RETRY_DELAY_MS")
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_millis)
                .unwrap_or(d.director_retry_base_delay),
            state_endpoint: non_empty_var("DIORAMA_STATE_ENDPOINT"),
            state_model: non_empty_var("DIORAMA_STATE_MODEL"),
            state_timeout: non_empty_var("DIORAMA_STATE_TIMEOUT_SECS")
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            state_max_retries: non_empty_var("DIORAMA_STATE_MAX_RETRIES")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.state_max_retries),
            state_retry_base_delay: non_empty_var("DIORAMA_STATE_RETRY_DELAY_MS")
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_millis)
                .unwrap_or(d.state_retry_base_delay),
            // Zero is ignored rather than clamped to 1. Clamping would make
            // a typo (`DIORAMA_DIVERGENCE_THRESHOLD=`) evaluate every character
            // every single round, which looks like a working feature and costs a
            // State LLM call per field per turn. Falling back to the default
            // makes the typo invisible instead — the honest failure for an
            // optional tuning knob, and the same policy as every timeout above.
            divergence_threshold: non_empty_var(ENV_DIVERGENCE_THRESHOLD)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d.divergence_threshold),
            // Zero ignored rather than clamped, for the reason the divergence
            // threshold above gives: clamping would make a typo schedule an
            // extraction on every round, which is the cadence this setting
            // exists to move away from.
            self_write_rounds: non_empty_var(ENV_SELF_WRITE_ROUNDS)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d.self_write_rounds),
            // No `filter(|n| *n > 0)` here, unlike the two thresholds above.
            // For those, zero is a busy loop. For this one, zero is the plain
            // meaning of "do not wait" — and it is the only way a test gets the
            // tool without typing fifty exchanges. Filtering it would make the
            // knob un-turnable-down, which is the opposite of what a knob is for.
            role_anchor_unlock_turn: non_empty_var(ENV_ROLE_ANCHOR_UNLOCK_TURN)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.role_anchor_unlock_turn),
            reply_strategy: non_empty_var(ENV_REPLY_STRATEGY)
                .and_then(|s| ReplyStrategy::from_str(&s))
                .unwrap_or(d.reply_strategy),
            // Trimmed, like every other string knob. An unset or whitespace
            // world name means "no world name", not a single space the top
            // bar would render as a title consisting of nothing.
            world_name: non_empty_var(ENV_WORLD_NAME).unwrap_or_default(),
            // Trimmed like every other string knob, and falling back to the
            // default rather than to empty: a blank would leave a person
            // staring at nothing where a name should be.
            unresolved_name: non_empty_var(ENV_UNRESOLVED_NAME)
                .unwrap_or_else(|| crate::display::UNRESOLVED.to_owned()),
        }
    }

    /// The divergence configuration this app runs with.
    ///
    /// The one place [`Settings::divergence_threshold`] becomes a
    /// [`DivergenceConfig`]. Returning the config rather than the number is what
    /// keeps the phase-6 rule intact at the boundary: the watcher takes a
    /// validated config, so a threshold that `Settings` somehow held as zero
    /// cannot become a counter that fires every round — the call fails loudly
    /// instead.
    ///
    /// # Panics
    ///
    /// Never in practice. `from_env` and `Default` both refuse zero, and
    /// `DivergenceConfig::new` rejects only zero; a hand-built `Settings` with
    /// `divergence_threshold: 0` is the sole way in, and the message says so
    /// rather than silently substituting a threshold the caller did not choose.
    #[must_use]
    pub fn divergence_config(&self) -> DivergenceConfig {
        DivergenceConfig::new(self.divergence_threshold).unwrap_or_else(|e| {
            panic!("Settings::divergence_threshold is unusable ({e}); it must be a positive number")
        })
    }

    /// Build a hub with the `write` and `chat` roles registered.
    ///
    /// Concurrency and failure policy are left unset so the role defaults apply
    /// — this layer decides *where* to talk, not *how hard*. The defaults are
    /// not the same for the two roles, and must not be made the same: `write`
    /// degrades, `chat` surfaces. A chat failure that degraded would put
    /// invented text in a character's mouth.
    ///
    /// `chat` is registered **unconditionally**, including in a build that
    /// has no networked chat backend at all. `Hub::acquire` refuses a role it
    /// has never been told about, so an unregistered `chat` would make even the
    /// offline stub unreachable — metering is not optional, and a role that
    /// cannot take a lease cannot be metered. An endpoint that is never dialled
    /// costs nothing; a role that cannot be leased costs the whole command.
    ///
    /// Key lookup uses [`ChainKeyStore::standard`] (environment, then key
    /// file). Keys are **not required**: a local gateway legitimately needs
    /// none, and demanding one would make the default configuration fail.
    pub fn build_hub(&self) -> Result<Hub, HubError> {
        let mut write = Endpoint::new(self.write_endpoint.clone(), self.write_model.clone());
        if let Some(t) = self.write_timeout {
            write = write.with_timeout(t);
        }
        let mut chat = Endpoint::new(self.chat_endpoint.clone(), self.chat_model.clone());
        if let Some(t) = self.chat_timeout {
            chat = chat.with_timeout(t);
        }

        let mut hub = Hub::builder()
            .key_store(Box::new(ChainKeyStore::standard()))
            .register(Role::write(), write)
            .register(Role::chat(), chat);

        // Optional director role: only when the user explicitly configured it.
        // This is the "decision layer" for multi-character mode — without it,
        // the system falls back to round-robin + probabilistic decay.
        if let (Some(endpoint), Some(model)) = (&self.director_endpoint, &self.director_model) {
            let mut director_ep = Endpoint::new(endpoint.clone(), model.clone());
            if let Some(t) = self.director_timeout {
                director_ep = director_ep.with_timeout(t);
            }
            hub = hub.register(Role::director(), director_ep);
        }

        // Optional state role: only when the user explicitly configured it.
        // This is the "world evolution layer" — decides when character/world
        // state should change (health, position, card mutations, scene events).
        if let (Some(endpoint), Some(model)) = (&self.state_endpoint, &self.state_model) {
            let mut state_ep = Endpoint::new(endpoint.clone(), model.clone());
            if let Some(t) = self.state_timeout {
                state_ep = state_ep.with_timeout(t);
            }
            hub = hub.register(Role::state(), state_ep);
        }

        hub.build()
    }
}

/// A set, non-empty environment variable.
///
/// Empty is treated as unset. `FOO=` in a shell profile is how people disable
/// an override, and taking it literally would configure an endpoint of `""`.
fn non_empty_var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// debt-2 phase 10: the number the settings page writes must be the
    /// number the watcher runs with. A setting that is displayed but not read is
    /// the exact failure this test exists to prevent — the user changes 50 to 5
    /// and nothing happens, with no error anywhere.
    #[test]
    fn the_configured_divergence_threshold_reaches_the_watcher_config() {
        let s = Settings {
            divergence_threshold: 5,
            ..Default::default()
        };
        assert_eq!(s.divergence_config().threshold(), 5);
    }

    /// The shipped default is the named constant, not a literal restated here.
    #[test]
    fn the_default_divergence_threshold_is_the_documented_one() {
        let s = Settings::default();
        assert_eq!(
            s.divergence_threshold,
            dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD
        );
        assert_eq!(s.divergence_config().threshold(), s.divergence_threshold);
    }

    /// M2: the shipped default is the named constant, for the same reason
    /// the divergence default above is — a literal restated in two places is a
    /// number that changes in one of them.
    #[test]
    fn the_default_self_write_rounds_is_the_documented_one() {
        assert_eq!(
            Settings::default().self_write_rounds as usize,
            crate::self_write_counter::SELF_WRITE_ROUNDS
        );
    }

    /// A configured threshold reaches the counter the chat loop builds. A
    /// setting that is displayed but not read is a setting that changes nothing
    /// with no error anywhere, which is the exact failure this guards — and it
    /// is the failure that would otherwise be invisible here, because the
    /// `extraction_wire` suite is the only thing that reads this value and it
    /// sets it rather than inheriting it.
    #[test]
    fn a_configured_self_write_rounds_reaches_the_counter() {
        let s = Settings {
            self_write_rounds: 5,
            ..Default::default()
        };
        let counter = crate::self_write_counter::SelfWriteCounter::with_threshold(
            s.self_write_rounds as usize,
        );
        assert_eq!(counter.threshold(), 5);
    }

    /// Zero is ignored rather than clamped, for the same reason the
    /// divergence threshold above is: `SelfWriteCounter::with_threshold` panics
    /// on zero, and a panic on a mistyped env var would take down a chat session
    /// that a clamped value would have run.
    #[test]
    fn a_zero_self_write_rounds_falls_back_to_the_default() {
        std::env::set_var(ENV_SELF_WRITE_ROUNDS, "0");
        let s = Settings::from_env();
        std::env::remove_var(ENV_SELF_WRITE_ROUNDS);
        assert_eq!(s.self_write_rounds, Settings::default().self_write_rounds);
    }

    #[test]
    fn defaults_point_at_a_local_endpoint() {
        let s = Settings::default();
        assert!(
            s.write_endpoint.starts_with("http://127.0.0.1"),
            "the default must not send anybody's text off the machine: {}",
            s.write_endpoint
        );
        assert_eq!(s.write_model, DEFAULT_WRITE_MODEL);
        assert_eq!(s.write_timeout, None);
    }

    #[test]
    fn a_hub_builds_offline_from_defaults() {
        // `build_hub` must not need a socket: it is called before anybody has
        // decided whether to make a request.
        let hub = Settings::default().build_hub().expect("offline build");
        let ep = hub.resolve(&Role::write()).expect("write is registered");
        assert_eq!(ep.base_url(), DEFAULT_WRITE_ENDPOINT);
        assert_eq!(ep.model(), DEFAULT_WRITE_MODEL);
    }

    #[test]
    fn the_role_default_concurrency_survives_registration() {
        // This layer must not silently widen the write threshold.
        let hub = Settings::default().build_hub().unwrap();
        let ep = hub.resolve(&Role::write()).unwrap();
        assert_eq!(ep.max_concurrency(), Role::write().default_concurrency());
    }

    #[test]
    fn the_conversation_role_is_registered_even_with_no_backend_to_reach() {
        // The default build has no networked chat backend, and `chat` is
        // registered anyway: `Hub::acquire` refuses an unknown role, so leaving
        // it out would make the offline stub unreachable through the hub, which
        // is the only path to it.
        let hub = Settings::default().build_hub().expect("offline build");
        let ep = hub.resolve(&Role::chat()).expect("chat is registered");
        assert_eq!(ep.base_url(), DEFAULT_CHAT_ENDPOINT);
        assert_eq!(ep.model(), DEFAULT_CHAT_MODEL);
    }

    #[test]
    fn the_conversation_role_gets_a_longer_timeout_than_the_write_role() {
        // The generic endpoint default is sized for a background write. A person
        // waiting on a local model that is still loading its weights is the case
        // it would break, so this layer must override it -- and must keep
        // overriding it.
        let hub = Settings::default().build_hub().expect("offline build");
        let chat = hub.resolve(&Role::chat()).expect("chat is registered");
        let write = hub.resolve(&Role::write()).expect("write is registered");
        assert_eq!(chat.timeout(), DEFAULT_CHAT_TIMEOUT);
        assert!(
            chat.timeout() > write.timeout(),
            "a reply is waited on, a write is not: chat={:?} write={:?}",
            chat.timeout(),
            write.timeout()
        );
    }

    #[test]
    fn an_explicit_none_still_defers_to_the_endpoint() {
        // The override is a default, not a floor. Setting the field to `None`
        // must still hand the decision back to the endpoint, or the escape
        // hatch quietly stops existing.
        //
        // Named for what it actually asserts. The neighbouring behaviour --
        // `from_env` treating an unparseable DIORAMA_CHAT_TIMEOUT_SECS as
        // absent and landing on 120s rather than 20s -- is NOT covered here,
        // because exercising it means mutating process-global environment
        // state while the rest of this suite runs in parallel. It is held by
        // the `.or(d.chat_timeout)` line in `from_env` and by the static check
        // that the line is still there.
        let s = Settings {
            chat_timeout: None,
            ..Settings::default()
        };
        let hub = s.build_hub().unwrap();
        assert_ne!(
            hub.resolve(&Role::chat()).unwrap().timeout(),
            DEFAULT_CHAT_TIMEOUT,
            "an explicit None must not be overridden back to the chat default"
        );
    }

    #[test]
    fn thinking_is_off_unless_it_is_asked_for() {
        assert!(
            !Settings::default().chat_thinking,
            "a hidden reasoning trace must not be the default cost of a line of dialogue"
        );
    }

    #[test]
    fn the_two_roles_keep_their_own_failure_policies() {
        // Registering both from one place must not make them one thing.
        assert_ne!(
            Role::write().default_failure_policy(),
            Role::chat().default_failure_policy()
        );
    }

    /// An unnamed world must read back as empty rather than as a placeholder.
    ///
    /// The top bar renders whatever it is given; a filler title persisted as
    /// if the user had typed it would be indistinguishable from a real one on
    /// the next launch.
    #[test]
    fn the_default_world_name_is_empty_not_a_placeholder() {
        assert!(
            Settings::default().world_name.is_empty(),
            "no world has been named yet, and a placeholder would be a lie"
        );
    }

    /// The word for somebody nobody can name must read back as **the default**,
    /// not as an empty string.
    ///
    /// An empty word would leave a person looking at nothing where a name
    /// should be — a rendering bug, not a statement about the world. So the
    /// default is what an unset setting means, and the setter never has to
    /// decide what to do about "nobody".
    #[test]
    fn an_unset_unresolved_name_reads_back_as_the_default() {
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        let s = Settings::from_env();
        assert_eq!(s.unresolved_name, crate::display::UNRESOLVED);
        assert!(!s.unresolved_name.trim().is_empty());
    }

    /// The owner's word must survive the round trip, exactly like every other
    /// env-backed setting.
    #[test]
    fn a_named_unresolved_name_survives_the_environment_round_trip() {
        std::env::set_var(ENV_UNRESOLVED_NAME, "查无此人");
        let s = Settings::from_env();
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        assert_eq!(s.unresolved_name, "查无此人");
    }

    /// A blank setting is "unset", not "an empty word".
    #[test]
    fn a_blank_unresolved_name_reads_back_as_the_default() {
        std::env::set_var(ENV_UNRESOLVED_NAME, "   ");
        let s = Settings::from_env();
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        assert_eq!(
            s.unresolved_name,
            crate::display::UNRESOLVED,
            "空白不是「没有词」，是「没设」"
        );
    }

    /// The value typed in the app must be the value the next process reads —
    /// the same contract every other env-backed settings field holds.
    #[test]
    fn a_named_world_survives_the_environment_round_trip() {
        std::env::set_var(ENV_WORLD_NAME, "云隐剑冢");
        let s = Settings::from_env();
        std::env::remove_var(ENV_WORLD_NAME);
        assert_eq!(s.world_name, "云隐剑冢");
    }

    #[test]
    fn settings_are_carried_through_to_the_endpoint() {
        // `..default()` rather than naming every field: this test is about the
        // write role, and it should not have to be edited every time another
        // role is added -- an edit it cannot compile without, which is how a
        // test about one thing quietly becomes a test about all of them.
        let s = Settings {
            write_endpoint: "http://example.invalid/v1".to_owned(),
            write_model: "tiny".to_owned(),
            write_timeout: Some(Duration::from_secs(7)),
            ..Settings::default()
        };
        let hub = s.build_hub().unwrap();
        let ep = hub.resolve(&Role::write()).unwrap();
        assert_eq!(ep.base_url(), "http://example.invalid/v1");
        assert_eq!(ep.model(), "tiny");
        assert_eq!(ep.timeout(), Duration::from_secs(7));
    }
}

/// The first user turn on which a character is offered
/// `set_own_role_anchors`, read the same way [`Settings`] resolves every other
/// knob: the settings file first, then the environment, then the shipped
/// default.
///
/// Lives here rather than being passed into the tool list so that the gate has
/// exactly one definition. Two callers each resolving it would be two places
/// to forget, and the failure would be a gate that opens or stays shut
/// depending on who asked.
#[must_use]
pub fn role_anchor_unlock_turn() -> u32 {
    Settings::from_env().role_anchor_unlock_turn
}
