//! `hub` — role → backend resolution, credentials, and concurrency thresholds.
//!
//! # Why this lives inside `dio_llm` and not in its own crate
//!
//! Because a crate boundary is the only place Rust can *enforce* where a
//! plaintext API key is allowed to go.
//!
//! If the hub were its own crate, [`keys::SecretKey::expose`] would have to be
//! `pub` so the HTTP backend could read it — which means every crate in the
//! workspace could read it too. Inside `dio_llm`, `expose` is `pub(crate)`, so
//! the compiler guarantees the plaintext cannot leave this crate. Outside code
//! can only ever see [`keys::SecretKey::fingerprint`].
//!
//! That is the single machine-checkable defence we have against the real threat
//! model, which is **accidental leakage** (a key committed to git, printed to a
//! log, synced by a cloud backup, or pasted into a chat), not an attacker who
//! already owns the machine. On the user's own device nothing stops the device's
//! owner, and pretending otherwise would be theatre.
//!
//! A secondary reason: a separate crate would need `hub -> dio_llm` (to hand
//! keys to backends) *and* `dio_llm -> hub` (to be resolvable by role), which is
//! a cycle waiting to happen.
//!
//! # Scope — deliberately three things
//!
//! 1. Given a role name, produce a configured [`Endpoint`].
//! 2. Attach the credential for that role, without the credential ever becoming
//!    printable.
//! 3. Keep a background role from starving the foreground one ([`quota`]).
//!
//! # Non-scope
//!
//! - **No unified `Model` trait.** `write` and `chat` are different shapes
//!   (`chat` must stream; `write` must not block a turn), so forcing one trait
//!   would mean deciding the streaming type today for no benefit. Each side
//!   keeps its own trait.
//! - **No prompt content.** Prompts live in [`crate::prompt`].
//! - **No context-compression policy.** The hub reports a
//!   [`limits::ContextLimit`]; deciding what to send is the orchestration
//!   layer's job. This is on purpose: once real transcripts exist, the
//!   compression strategy can change without touching this contract.
//! - **No director implementation.** A `director` role can be registered and
//!   resolved today; what it *does* is out of scope until the character
//!   state/location model exists.
//!
//! # Network discipline
//!
//! The old rule was "never open a socket". That rule was about **construction
//! time and test time**, not about the product — an LLM client that refuses to
//! use the network is useless. The two parts that survive, and why:
//!
//! - [`HubBuilder::build`] performs **no network I/O**, so startup cannot hang
//!   on a socket and failures are reported structurally instead of as timeouts.
//!   It *may* read the environment and a key file, which is filesystem I/O.
//! - The default feature set compiles **no** network stack at all, so
//!   `cargo test` still passes with no egress. Probing is behind `llm-http`.
//!
//! # Failure handling is per-role, because the right answer differs
//!
//! See [`FailurePolicy`]. A dead write model should be swallowed; a dead chat
//! model must be surfaced; a dead director should fall back to the rules layer.
//! A single global error path cannot express that.
//!
//! # Retry
//!
//! See [`retry_advice_for_status`], which both roles delegate to. Transport
//! failures are worth retrying, and so are the statuses the provider SDKs
//! retry: `408`, `409`, `429` and `5xx`. Auth and shape rejections — `401`,
//! `403`, `400`, `404`, `422` — are **not**: they will fail identically every
//! time, and hammering them burns rate limit and can trip abuse detection.
//!
//! The distinction is computed from the status the provider sent, so a caller
//! cannot get it wrong by reading a string. It could not always be: while
//! `Rejected` carried only a message, a `429` and a `401` were the same value
//! and had to share one answer, and the safe shared answer was "never". Backoff
//! lives in [`backoff_delay`]; a retried `429` waits, which is what separates
//! retrying from hammering.
//!
//! # Worked example
//!
//! A runnable end-to-end wiring walkthrough lives in
//! `crates/dio_llm/tests/hub_wiring.rs`. It exists because this crate's own
//! module doc once complained about a contract that had tests but no callers —
//! and then became exactly that. A contract with no call site is a guess.
//!
//! ```ignore
//! let hub = Hub::builder()
//!     .key_store(Box::new(ChainKeyStore::standard()))
//!     .register(Role::chat(),  Endpoint::new("https://api.example/v1", "big-model"))
//!     .register(Role::write(), Endpoint::new("http://127.0.0.1:11434/v1", "qwen3:8b"))
//!     .build()?;
//!
//! // One resolve, one client, reused. The concurrency slot is taken and
//! // released *inside* each `judge` -- you cannot forget it, because there is
//! // no longer a public way to build a callable backend without it.
//! let model = hub.http_write_model(&Role::write())?;
//! let endpoint = hub.resolve(&Role::write())?;   // read-only: limits, fingerprints
//! match model.judge(&request) {
//!     Ok(j) => apply(j),
//!     Err(e) => match endpoint.on_failure() {
//!         FailurePolicy::Degrade => log_and_drop(e),
//!         FailurePolicy::Surface => return Err(e.into()),
//!         FailurePolicy::FallBackToRules => rules_only(),
//!     },
//! }
//! ```

pub mod keys;
pub mod limits;
pub mod metered;
pub mod probe;
pub mod quota;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::chat::ChatModelError;
use crate::writer::WriteModelError;

pub use keys::{ChainKeyStore, EnvKeyStore, FileKeyStore, KeyStore, KeyStoreError, SecretKey};
pub use limits::{ContextLimit, LimitSource};
pub use metered::Metered;
pub use probe::{CacheError, CredentialCheck, ProbeCache, ProbeRecord, ProbeReport};
pub use quota::{Lease, Quota};

/// Default per-request timeout when the caller does not set one.
///
/// A timeout is **mandatory** on every endpoint; this constant only supplies the
/// default. A request with no timeout can hang forever, and a hung *background*
/// request holds a concurrency slot that nobody is watching — the failure is
/// silent and permanent, which is the worst kind.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);

/// Default concurrency threshold for the conversation role.
pub const DEFAULT_CHAT_CONCURRENCY: usize = 4;

/// Default concurrency threshold for the memory-write role.
///
/// Set to 2: one slot for the main thread's rolling summary, one for
/// background extraction. The `bg_extraction.is_none()` guard in chat.rs
/// ensures at most one extraction is in flight, so 2 slots are enough.
pub const DEFAULT_WRITE_CONCURRENCY: usize = 2;

/// Default concurrency threshold for the director role.
pub const DEFAULT_DIRECTOR_CONCURRENCY: usize = 1;

/// A role name.
///
/// Open by construction: [`Role::new`] accepts any name, so a deployment can add
/// roles (`"summarizer"`, `"translator"`, …) without this type changing. The
/// three named constructors exist only because they are the roles that have
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Role(String);

impl Role {
    /// Wrap an arbitrary role name. Surrounding whitespace is trimmed.
    pub fn new(name: impl Into<String>) -> Self {
        Role(name.into().trim().to_string())
    }

    /// The roleplay / conversation role. Latency-critical, user-visible.
    pub fn chat() -> Self {
        Role::new("chat")
    }

    /// The memory-write role. Background, degradable.
    pub fn write() -> Self {
        Role::new("write")
    }

    /// The director role. Background, must run a turn ahead of the render it
    /// feeds, and falls back to the rules layer when unavailable.
    pub fn director() -> Self {
        Role::new("director")
    }

    /// The state role. Decides when world/character state should evolve:
    /// health transitions, position shifts, card mutations, scene transitions.
    /// Falls back to rule-based commands when unavailable.
    pub fn state() -> Self {
        Role::new("state")
    }

    /// The card-generation role. Produces a *new* character card from a prompt
    /// and a scene/roster snapshot; never edits an existing card, and never
    /// blocks a conversation turn (the design's hard boundary).
    pub fn card() -> Self {
        Role::new("card")
    }

    /// The role name as configured.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The suggested default concurrency threshold for this role.
    ///
    /// `None` means "no suggestion" — an unrecognised role is left unlimited.
    pub fn default_concurrency(&self) -> Option<usize> {
        match self.0.as_str() {
            "chat" => Some(DEFAULT_CHAT_CONCURRENCY),
            "write" => Some(DEFAULT_WRITE_CONCURRENCY),
            "director" => Some(DEFAULT_DIRECTOR_CONCURRENCY),
            _ => None,
        }
    }

    /// The suggested default failure policy for this role.
    pub fn default_failure_policy(&self) -> FailurePolicy {
        match self.0.as_str() {
            "chat" => FailurePolicy::Surface,
            "director" => FailurePolicy::FallBackToRules,
            _ => FailurePolicy::Degrade,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What the caller should do when this role's backend fails.
///
/// Carried per role because the correct answer genuinely differs, and a caller
/// that has to remember which is which will eventually get it backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FailurePolicy {
    /// Swallow it. The work was optional; losing it is recoverable because the
    /// same fact can be observed again on a later turn. Default for `write`.
    ///
    /// Chosen over a persisted retry queue deliberately: a durable queue needs
    /// its own storage, ordering, and replay-poisoning story. That is a bigger
    /// machine than the problem currently justifies. Revisit only with evidence
    /// that dropped writes actually cost something measurable.
    Degrade,
    /// Propagate it. The user asked for something and cannot get it; pretending
    /// otherwise is worse than an error. Default for `chat`.
    Surface,
    /// Fall back to the deterministic rules layer and continue without the
    /// model. Default for `director`.
    FallBackToRules,
}

/// Whether retrying a failure could plausibly help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Retrying is pointless or actively harmful. Do not.
    Never,
    /// A retry after backoff may succeed.
    AfterBackoff,
}

/// Classify a provider HTTP status for retry purposes.
///
/// This is the single policy both roles delegate to, keyed on the status code
/// rather than on a role-specific error enum. Provider SDKs put retry in the
/// shared HTTP layer for exactly this reason: the question "is this worth
/// sending again?" is a property of the response, not of what we wanted the
/// model to do.
///
/// Retryable: `408` (request timeout), `409` (conflict), `429` (rate limited)
/// and every `5xx`. Everything else in `4xx` is a statement about the request
/// itself — `400`, `401`, `403`, `404`, `422` will fail identically no matter
/// how many times they are sent, and hammering them burns rate limit and can
/// trip a provider's abuse detection.
///
/// # Why this is not "never retry a rejection"
///
/// It used to be. That blanket rule was not an independent judgement — it was
/// forced by [`WriteModelError::Rejected`] carrying only a string, which made
/// `429` and `401` the same value. Given a choice of one policy for both, the
/// conservative one was correct. Now that the status is carried, the module can
/// finally do what it always claimed: compute the distinction *from the type*
/// so a caller cannot get it wrong by reading a string.
///
/// A retried `429` is not "hammering": it is retried behind
/// [`backoff_delay`], and behind the provider's own `Retry-After` when one is
/// offered. That is the difference between backing off and busy-waiting.
pub fn retry_advice_for_status(status: u16) -> Retry {
    match status {
        408 | 409 | 429 => Retry::AfterBackoff,
        s if (500..600).contains(&s) => Retry::AfterBackoff,
        _ => Retry::Never,
    }
}

/// Classify a [`WriteModelError`] for retry purposes.
///
/// `WriteModelError` is `#[non_exhaustive]`, but this match is deliberately
/// written **without** a `_` arm. `#[non_exhaustive]` only forces a wildcard on
/// *foreign* crates; here we are inside the defining crate, so listing every
/// variant makes adding one a compile error at this exact line. That is the
/// behaviour we want: a new failure mode should force somebody to decide whether
/// it is retryable, not silently inherit a default.
pub fn retry_advice(err: &WriteModelError) -> Retry {
    match err {
        WriteModelError::Transport(_) => Retry::AfterBackoff,
        // Our own threshold, not the provider's. It clears as soon as an
        // in-flight request finishes -- typically milliseconds -- so this is the
        // one "too many requests" that is worth waiting out without having
        // consumed anything at the provider.
        WriteModelError::Busy { .. } => Retry::AfterBackoff,
        // A rejection that reached us over HTTP carries its status; one that did
        // not (a stub, a backend with no wire) has nothing to reason from, and
        // the safe reading of "somebody said no for an unknown reason" is to
        // stop.
        WriteModelError::Rejected { status, .. } => match status {
            Some(s) => retry_advice_for_status(*s),
            None => Retry::Never,
        },
        WriteModelError::NotConfigured
        | WriteModelError::MalformedReply(_)
        | WriteModelError::UnknownCategory(_)
        | WriteModelError::TooManyCategories { .. } => Retry::Never,
    }
}

/// Classify a [`ChatModelError`] for retry purposes.
///
/// The chat twin of [`retry_advice`]. Both delegate to
/// [`retry_advice_for_status`] so the two roles cannot drift apart on what a
/// `429` means; they are separate functions only because they take separate
/// error types.
///
/// As above, the match has no `_` arm on purpose.
pub fn chat_retry_advice(err: &ChatModelError) -> Retry {
    match err {
        ChatModelError::Transport(_) => Retry::AfterBackoff,
        ChatModelError::Busy { .. } => Retry::AfterBackoff,
        ChatModelError::Rejected { status, .. } => match status {
            Some(s) => retry_advice_for_status(*s),
            None => Retry::Never,
        },
        // Not retryable, and the reason differs per variant. `ReasoningOnly` in
        // particular looks transient but is not: the same request with the same
        // thinking budget spends itself the same way every time. The fix is a
        // different request, not another attempt at this one.
        ChatModelError::NotConfigured
        | ChatModelError::MalformedReply(_)
        | ChatModelError::EmptyReply
        | ChatModelError::ReasoningOnly
        | ChatModelError::Cancelled => Retry::Never,
    }
}

/// Attempts to make in total, i.e. one call plus [`MAX_RETRIES`] retries.
pub const MAX_ATTEMPTS: u32 = 4;

/// Retries after the first attempt. The schedule is 1s / 5s / 25s (5× growth):
/// a rate-limit window is counted in seconds, and the old SDK-aligned 0.5s/1s
/// pair spent both retries inside the very window that produced the 429.
/// Owner-requested (2026-12-09); judge and chat share it via
/// [`backoff_delay`], so the two roles cannot disagree about pacing.
pub const MAX_RETRIES: u32 = MAX_ATTEMPTS - 1;

/// Delay before the first retry.
pub const INITIAL_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Ceiling on the exponential growth, before jitter.
pub const MAX_RETRY_DELAY: Duration = Duration::from_secs(25);

/// Longest `Retry-After` we will honour.
///
/// A provider asking us to sleep for longer than this is not asking for a
/// retry, it is asking us to go away; waiting it out would hang the user's turn
/// with no way to tell that anything is still happening. Past this we stop and
/// surface, which at least lets a person decide.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// How long to wait before attempt number `attempt` (1-based: `attempt = 1` is
/// the delay before the *first retry*).
///
/// `min(1s * 5^(attempt-1), 25s)`, then multiplied by jitter. `jitter` is the
/// caller's random draw in `0.75..=1.0`, passed in rather than sampled here so
/// the schedule is a pure function and can be tested without a clock or an RNG.
///
/// The 5× ratio (not the SDKs' 2×) is deliberate: a 429 window lasts seconds,
/// so the first wait must already clear most short windows, and each further
/// wait must cost the provider meaningfully more than the last. 1s → 5s → 25s
/// covers 31 seconds of window; the old 0.5s → 1s pair covered 1.5.
///
/// Jitter only ever *shortens*. Spreading downward keeps the worst case bounded
/// by `MAX_RETRY_DELAY`; jittering upward would let a tail of retries drift past
/// a ceiling that exists precisely to be a ceiling.
///
/// `retry_after`, when the provider offered one and it is `0 < value <=`
/// [`MAX_RETRY_AFTER`], wins outright and is used unjittered. It is the one
/// number in this system that is not a guess.
pub fn backoff_delay(attempt: u32, jitter: f64, retry_after: Option<Duration>) -> Duration {
    if let Some(hinted) = retry_after {
        if !hinted.is_zero() && hinted <= MAX_RETRY_AFTER {
            return hinted;
        }
    }
    let shift = attempt.saturating_sub(1).min(16);
    let grown = INITIAL_RETRY_DELAY.saturating_mul(u32::saturating_pow(5, shift));
    let capped = grown.min(MAX_RETRY_DELAY);
    capped.mul_f64(jitter.clamp(0.75, 1.0))
}

/// Everything needed to call one backend for one role.
///
/// Fields are private with accessors rather than public, for two reasons:
///
/// - The credential must not be readable outside this crate at all.
/// - The builder needs to tell "left at the default" apart from "explicitly set
///   to the same value as the default". With a bare public field it cannot, and
///   an explicit `Some(1)` or `FailurePolicy::Degrade` would be silently
///   overwritten by a role default.
#[derive(Clone)]
pub struct Endpoint {
    base_url: String,
    model: String,
    timeout: Duration,
    max_concurrency: Option<usize>,
    concurrency_set: bool,
    on_failure: FailurePolicy,
    failure_set: bool,
    context_limit: ContextLimit,
    /// Bearer token. Crate-private: only the HTTP request builders should see it.
    pub(crate) key: Option<SecretKey>,
}

impl Endpoint {
    /// A new endpoint with the default timeout, no threshold, and no credential.
    ///
    /// Performs no I/O of any kind. A trailing `/` on `base_url` is trimmed so
    /// URL building never produces a double slash.
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Endpoint {
            base_url: base_url.into().trim().trim_end_matches('/').to_string(),
            model: model.into(),
            timeout: DEFAULT_TIMEOUT,
            max_concurrency: None,
            concurrency_set: false,
            on_failure: FailurePolicy::Degrade,
            failure_set: false,
            context_limit: ContextLimit::Unknown,
            key: None,
        }
    }

    /// Attach a credential.
    pub fn with_key(mut self, key: SecretKey) -> Self {
        self.key = Some(key);
        self
    }

    /// Override the timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Set the concurrency threshold explicitly. `None` means unlimited, and an
    /// explicit `None` is honoured — the role default will not be applied.
    pub fn with_concurrency(mut self, max: Option<usize>) -> Self {
        self.max_concurrency = max;
        self.concurrency_set = true;
        self
    }

    /// Set the failure policy explicitly.
    pub fn with_failure_policy(mut self, policy: FailurePolicy) -> Self {
        self.on_failure = policy;
        self.failure_set = true;
        self
    }

    /// Record an explicitly configured context limit.
    ///
    /// This is [`LimitSource::UserConfig`], which outranks everything the hub can
    /// discover — see [`limits`] for why that ordering is load-bearing.
    pub fn with_context_limit(mut self, tokens: u32) -> Self {
        self.context_limit = ContextLimit::Known {
            tokens,
            source: LimitSource::UserConfig,
        };
        self
    }

    /// API root, e.g. `https://api.example.com/v1`.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Model identifier as the provider names it.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Per-request timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Concurrency threshold, or `None` for unlimited.
    pub fn max_concurrency(&self) -> Option<usize> {
        self.max_concurrency
    }

    /// What to do when this endpoint fails.
    pub fn on_failure(&self) -> FailurePolicy {
        self.on_failure
    }

    /// Best known context limit. `Unknown` is a normal, supported state.
    pub fn context_limit(&self) -> ContextLimit {
        self.context_limit
    }

    /// Whether a credential is attached.
    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// Short, non-secret identifier for the attached credential.
    ///
    /// Safe to print. It answers "which key is loaded?" and never participates
    /// in authentication.
    pub fn key_fingerprint(&self) -> Option<String> {
        self.key.as_ref().map(|k| k.fingerprint())
    }

    /// The chat-completions URL for this endpoint.
    pub fn chat_completions_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    /// The model-listing URL for this endpoint.
    pub fn models_url(&self) -> String {
        format!("{}/models", self.base_url)
    }

    /// Build the existing [`crate::backend::http::HttpWriteConfig`] from this
    /// endpoint.
    ///
    /// This is the whole point of the hub: it is the one place where a role name
    /// turns into a callable, credentialed backend, so no call site ever has to
    /// assemble a URL and a key by hand.
    ///
    /// **Crate-private on purpose.** While this was public, any caller could
    /// turn a resolved endpoint straight into a working model and never take a
    /// concurrency slot, which made the threshold advisory. Demoting it leaves
    /// [`Hub::http_write_model`] as the only public route to a callable
    /// networked backend, and that route meters every call. This is the same
    /// argument that keeps [`Endpoint::expose_key`] crate-private: the guarantee
    /// is worth having only if the compiler enforces it.
    #[cfg(feature = "llm-http")]
    pub(crate) fn to_http_write_config(&self) -> crate::backend::http::HttpWriteConfig {
        let mut cfg = crate::backend::http::HttpWriteConfig::new(
            self.chat_completions_url(),
            self.model.clone(),
        )
        .with_timeout(self.timeout);
        if let Some(k) = self.key.as_ref() {
            cfg = cfg.with_api_key(k.clone());
        }
        cfg
    }

    /// Build a [`crate::backend::http_chat::HttpChatConfig`] from this endpoint.
    ///
    /// Crate-private for the same reason as [`Endpoint::to_http_write_config`]:
    /// while a caller can turn a resolved endpoint straight into a working
    /// model, it can also skip taking a concurrency slot, and an advisory
    /// threshold is not a threshold. [`Hub::http_chat_model`] is the only public
    /// route, and it meters.
    ///
    /// The thinking policy is a **parameter** rather than a field on
    /// [`Endpoint`]. An endpoint answers "where do I talk and with what
    /// credential"; whether a particular model should be asked to skip its
    /// reasoning trace is a property of the conversation, and putting it here
    /// would make every role carry a knob only one of them can use.
    #[cfg(feature = "llm-http")]
    pub(crate) fn to_http_chat_config(
        &self,
        thinking: crate::backend::http_chat::ThinkingPolicy,
    ) -> crate::backend::http_chat::HttpChatConfig {
        let mut cfg = crate::backend::http_chat::HttpChatConfig::new(
            self.chat_completions_url(),
            self.model.clone(),
        )
        .with_timeout(self.timeout)
        .with_thinking(thinking);
        if let Some(k) = self.key.as_ref() {
            cfg = cfg.with_api_key(k.clone());
        }
        cfg
    }

    /// Mutable access to the stored limit, for [`Hub::learn_limit`].
    fn limit_mut(&mut self) -> &mut ContextLimit {
        &mut self.context_limit
    }

    /// Structural validation. Never touches the network.
    fn validate(&self, role: &Role) -> Result<(), HubError> {
        let bad = |problem: &str| HubError::InvalidConfig {
            role: role.to_string(),
            problem: problem.to_string(),
        };

        if self.base_url.is_empty() {
            return Err(bad("base_url is empty"));
        }
        if !(self.base_url.starts_with("http://") || self.base_url.starts_with("https://")) {
            return Err(bad("base_url must start with http:// or https://"));
        }
        if self.model.trim().is_empty() {
            return Err(bad("model is empty"));
        }
        if self.timeout.is_zero() {
            return Err(bad("timeout must be greater than zero"));
        }
        if self.max_concurrency == Some(0) {
            return Err(bad(
                "max_concurrency of 0 would deadlock; use None for unlimited",
            ));
        }
        Ok(())
    }
}

// Hand-written so no `{:?}` anywhere can print the credential — the same
// treatment `HttpWriteConfig` already gets.
impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .field("max_concurrency", &self.max_concurrency)
            .field("on_failure", &self.on_failure)
            .field("context_limit", &self.context_limit)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A hub failure.
///
/// Every variant except [`HubError::AtCapacity`] is a *configuration* problem
/// detectable without the network, which is why none of them are retryable.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HubError {
    /// No endpoint registered under this role name.
    UnknownRole(String),
    /// The endpoint is structurally invalid.
    InvalidConfig {
        /// The role whose configuration is bad.
        role: String,
        /// User-safe description. Never contains a credential.
        problem: String,
    },
    /// A credential was required but no key store supplied one.
    MissingKey(String),
    /// The role is at its concurrency threshold right now.
    AtCapacity {
        /// The role that is saturated.
        role: String,
        /// The threshold that was hit.
        limit: usize,
    },
    /// The key store itself failed.
    KeyStore(KeyStoreError),
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubError::UnknownRole(r) => write!(f, "no backend registered for role `{r}`"),
            HubError::InvalidConfig { role, problem } => {
                write!(f, "role `{role}` is misconfigured: {problem}")
            }
            HubError::MissingKey(r) => write!(f, "no credential available for role `{r}`"),
            HubError::AtCapacity { role, limit } => {
                write!(f, "role `{role}` is at its concurrency threshold ({limit})")
            }
            HubError::KeyStore(e) => write!(f, "key store failed: {e}"),
        }
    }
}

impl std::error::Error for HubError {}

impl From<KeyStoreError> for HubError {
    fn from(e: KeyStoreError) -> Self {
        HubError::KeyStore(e)
    }
}

/// Resolves a role to a configured, credentialed backend.
#[derive(Debug)]
pub struct Hub {
    endpoints: BTreeMap<Role, Endpoint>,
    quota: Quota,
}

/// Hub: Clone via Quota (Arc<Mutex>).
impl Clone for Hub {
    fn clone(&self) -> Self {
        Self {
            endpoints: self.endpoints.clone(),
            quota: self.quota.clone(),
        }
    }
}

impl Hub {
    /// Start building a hub.
    pub fn builder() -> HubBuilder {
        HubBuilder::default()
    }

    /// The endpoint registered for `role`.
    pub fn resolve(&self, role: &Role) -> Result<&Endpoint, HubError> {
        self.endpoints
            .get(role)
            .ok_or_else(|| HubError::UnknownRole(role.to_string()))
    }

    /// Every registered role, in stable order.
    pub fn roles(&self) -> impl Iterator<Item = &Role> {
        self.endpoints.keys()
    }

    /// Take a concurrency slot for `role`.
    ///
    /// The returned [`Lease`] releases the slot when dropped — including during
    /// unwind, which is what stops a panicking request from permanently leaking
    /// capacity.
    pub fn acquire(&self, role: &Role) -> Result<Lease<'_>, HubError> {
        if !self.endpoints.contains_key(role) {
            return Err(HubError::UnknownRole(role.to_string()));
        }
        self.quota.try_acquire(role)
    }

    /// How many requests are currently in flight for `role`.
    pub fn in_flight(&self, role: &Role) -> usize {
        self.quota.in_flight(role)
    }

    /// Wrap `inner` so that every call it serves takes a concurrency slot for
    /// `role`.
    ///
    /// This is the supported way to obtain a [`WriteModel`] from a hub. It is
    /// generic so the metering itself is exercisable offline with
    /// [`crate::StubWriteModel`] -- the networked constructor below is a thin
    /// specialisation of exactly this path, not a separate one.
    pub fn meter<M>(&self, role: &Role, inner: M) -> Result<Metered<M>, HubError> {
        Metered::new(Arc::new(self.clone()), role.clone(), inner)
    }

    /// Resolve `role` to a live, credentialed, quota-metered write model.
    ///
    /// Construction resolves the endpoint and builds one HTTP client, which is
    /// then reused for every call; connection pooling would be lost if a client
    /// were built per request. The concurrency slot, by contrast, is taken
    /// per call -- see [`crate::hub::metered`] for why those two lifetimes
    /// deliberately differ.
    #[cfg(feature = "llm-http")]
    pub fn http_write_model(
        &self,
        role: &Role,
    ) -> Result<Metered<crate::backend::http::HttpWriteModel>, HubError> {
        self.http_write_model_with(role, None)
    }

    /// Build a write model with optional per-lane sampling settings.
    #[cfg(feature = "llm-http")]
    pub fn http_write_model_with(
        &self,
        role: &Role,
        options: Option<crate::backend::http_chat::ChatRequestOptions>,
    ) -> Result<Metered<crate::backend::http::HttpWriteModel>, HubError> {
        let mut config = self.resolve(role)?.to_http_write_config();
        config.lane = Some(role.to_string());
        if let Some(options) = options {
            config = config.with_sampling(options.temperature, options.top_p, options.max_tokens);
        }
        let inner = crate::backend::http::HttpWriteModel::new(config).map_err(|e| {
            HubError::InvalidConfig {
                role: role.to_string(),
                problem: e.to_string(),
            }
        })?;
        Metered::new(Arc::new(self.clone()), role.clone(), inner)
    }

    /// Resolve `role` to a live, credentialed, quota-metered conversation model.
    ///
    /// The chat-side twin of [`Hub::http_write_model`], with the same lifetimes:
    /// one HTTP client for the handle, one concurrency slot per call. A chat
    /// handle is built once for a whole conversation, which is precisely why the
    /// client must not be rebuilt per turn.
    #[cfg(feature = "llm-http")]
    pub fn http_chat_model(
        &self,
        role: &Role,
        thinking: crate::backend::http_chat::ThinkingPolicy,
    ) -> Result<Metered<crate::backend::http_chat::HttpChatModel>, HubError> {
        self.http_chat_model_with(role, thinking, None)
    }

    /// Build a chat model with optional sampling and stream policy.
    #[cfg(feature = "llm-http")]
    pub fn http_chat_model_with(
        &self,
        role: &Role,
        thinking: crate::backend::http_chat::ThinkingPolicy,
        request_options: Option<crate::backend::http_chat::ChatRequestOptions>,
    ) -> Result<Metered<crate::backend::http_chat::HttpChatModel>, HubError> {
        let mut config = self.resolve(role)?.to_http_chat_config(thinking);
        config.lane = Some(role.to_string());
        if let Some(options) = request_options {
            config.temperature = options.temperature;
            config.top_p = options.top_p;
            config.max_tokens = options.max_tokens;
            config.streaming = options.streaming;
        }
        let inner = crate::backend::http_chat::HttpChatModel::new(config).map_err(|e| {
            HubError::InvalidConfig {
                role: role.to_string(),
                problem: e.to_string(),
            }
        })?;
        Metered::new(Arc::new(self.clone()), role.clone(), inner)
    }

    /// Record a newly discovered context limit.
    ///
    /// Applies the precedence in [`limits`]: a lower-ranked source never
    /// overwrites a higher-ranked one. Returns whether the stored value changed.
    pub fn learn_limit(&mut self, role: &Role, candidate: ContextLimit) -> bool {
        match self.endpoints.get_mut(role) {
            Some(ep) => ep.limit_mut().absorb(candidate),
            None => false,
        }
    }
}

/// Builder for [`Hub`].
#[derive(Default)]
pub struct HubBuilder {
    endpoints: BTreeMap<Role, Endpoint>,
    store: Option<Box<dyn KeyStore>>,
    require_keys: bool,
}

impl fmt::Debug for HubBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubBuilder")
            .field("roles", &self.endpoints.keys().collect::<Vec<_>>())
            .field("has_key_store", &self.store.is_some())
            .field("require_keys", &self.require_keys)
            .finish()
    }
}

impl HubBuilder {
    /// Register an endpoint for a role.
    ///
    /// Role defaults for concurrency and failure policy are applied only if the
    /// caller did not set them explicitly, so a caller gets sane behaviour
    /// without knowing the table, and an explicit choice is never overwritten.
    pub fn register(mut self, role: Role, mut endpoint: Endpoint) -> Self {
        if !endpoint.concurrency_set {
            endpoint.max_concurrency = role.default_concurrency();
        }
        if !endpoint.failure_set {
            endpoint.on_failure = role.default_failure_policy();
        }
        self.endpoints.insert(role, endpoint);
        self
    }

    /// Supply the key store used to fill in credentials at build time.
    pub fn key_store(mut self, store: Box<dyn KeyStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// Fail the build if any role ends up without a credential.
    ///
    /// Off by default, because a local gateway legitimately needs no auth.
    pub fn require_keys(mut self, required: bool) -> Self {
        self.require_keys = required;
        self
    }

    /// Validate everything and resolve credentials.
    ///
    /// Reads the environment and possibly a key file. Performs **no network
    /// I/O**, so this cannot hang on a socket and offline construction is safe.
    pub fn build(mut self) -> Result<Hub, HubError> {
        let roles: Vec<Role> = self.endpoints.keys().cloned().collect();

        for role in &roles {
            if let Some(store) = self.store.as_ref() {
                let needs_key = self
                    .endpoints
                    .get(role)
                    .map(|e| !e.has_key())
                    .unwrap_or(false);
                if needs_key {
                    if let Some(key) = store.lookup(role)? {
                        if let Some(ep) = self.endpoints.get_mut(role) {
                            ep.key = Some(key);
                        }
                    }
                }
            }

            let ep = match self.endpoints.get(role) {
                Some(ep) => ep,
                None => continue,
            };
            ep.validate(role)?;
            if self.require_keys && !ep.has_key() {
                return Err(HubError::MissingKey(role.to_string()));
            }
        }

        let thresholds: BTreeMap<Role, Option<usize>> = self
            .endpoints
            .iter()
            .map(|(r, e)| (r.clone(), e.max_concurrency))
            .collect();

        Ok(Hub {
            endpoints: self.endpoints,
            quota: Quota::new(thresholds),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep() -> Endpoint {
        Endpoint::new("https://api.example.com/v1", "m")
    }

    #[test]
    fn role_defaults_apply_but_never_overwrite_an_explicit_choice() {
        let hub = Hub::builder()
            .register(Role::chat(), ep())
            .register(Role::write(), ep())
            .register(
                Role::new("summarizer"),
                ep().with_concurrency(Some(9))
                    .with_failure_policy(FailurePolicy::Surface),
            )
            // An explicit `Degrade` on `chat` must survive, even though the role
            // default for `chat` is `Surface`.
            .register(
                Role::new("chat-degrading"),
                ep().with_failure_policy(FailurePolicy::Degrade),
            )
            .build()
            .expect("valid");

        assert_eq!(
            hub.resolve(&Role::chat()).unwrap().max_concurrency(),
            Some(DEFAULT_CHAT_CONCURRENCY)
        );
        assert_eq!(
            hub.resolve(&Role::write()).unwrap().max_concurrency(),
            Some(DEFAULT_WRITE_CONCURRENCY)
        );
        assert_eq!(
            hub.resolve(&Role::new("summarizer"))
                .unwrap()
                .max_concurrency(),
            Some(9)
        );
        assert_eq!(
            hub.resolve(&Role::chat()).unwrap().on_failure(),
            FailurePolicy::Surface
        );
        assert_eq!(
            hub.resolve(&Role::new("chat-degrading"))
                .unwrap()
                .on_failure(),
            FailurePolicy::Degrade
        );
        assert!(
            hub.resolve(&Role::director()).is_err(),
            "unregistered roles must not resolve"
        );
    }

    #[test]
    fn an_explicit_unlimited_is_honoured() {
        let hub = Hub::builder()
            .register(Role::write(), ep().with_concurrency(None))
            .build()
            .unwrap();
        assert_eq!(hub.resolve(&Role::write()).unwrap().max_concurrency(), None);
    }

    #[test]
    fn the_card_role_is_named_and_degrades_on_failure() {
        assert_eq!(Role::card().as_str(), "card");
        // Card generation is user-triggered and off the turn loop: it gets no
        // concurrency suggestion (it is not a background daemon) and a failure
        // degrades rather than surfacing, because the story continues without it.
        assert_eq!(Role::card().default_concurrency(), None);
        assert_eq!(
            Role::card().default_failure_policy(),
            FailurePolicy::Degrade
        );
    }

    #[test]
    fn background_writing_cannot_starve_the_conversation() {
        let hub = Hub::builder()
            .register(Role::chat(), ep())
            .register(Role::write(), ep())
            .build()
            .expect("valid");

        // DEFAULT_WRITE_CONCURRENCY = 2: one for main thread summary,
        // one for background extraction.
        let _held1 = hub.acquire(&Role::write()).expect("first write slot");
        let _held2 = hub.acquire(&Role::write()).expect("second write slot");
        assert!(matches!(
            hub.acquire(&Role::write()),
            Err(HubError::AtCapacity { .. })
        ));

        // Chat is untouched by the writer being saturated.
        let mut chat_leases = Vec::new();
        for _ in 0..DEFAULT_CHAT_CONCURRENCY {
            chat_leases.push(hub.acquire(&Role::chat()).expect("chat slot"));
        }
        assert_eq!(hub.in_flight(&Role::chat()), DEFAULT_CHAT_CONCURRENCY);
    }

    #[test]
    fn a_lease_is_released_when_dropped() {
        let hub = Hub::builder()
            .register(Role::write(), ep())
            .build()
            .unwrap();
        {
            let _l = hub.acquire(&Role::write()).unwrap();
            assert_eq!(hub.in_flight(&Role::write()), 1);
        }
        assert_eq!(hub.in_flight(&Role::write()), 0);
        assert!(hub.acquire(&Role::write()).is_ok());
    }

    #[test]
    fn structural_problems_fail_at_build_time_not_at_first_request() {
        assert!(matches!(
            Hub::builder()
                .register(Role::chat(), Endpoint::new("", "m"))
                .build(),
            Err(HubError::InvalidConfig { .. })
        ));
        assert!(matches!(
            Hub::builder()
                .register(Role::chat(), Endpoint::new("api.example.com/v1", "m"))
                .build(),
            Err(HubError::InvalidConfig { .. })
        ));
        assert!(matches!(
            Hub::builder()
                .register(Role::chat(), Endpoint::new("https://a/v1", "  "))
                .build(),
            Err(HubError::InvalidConfig { .. })
        ));
        assert!(matches!(
            Hub::builder()
                .register(Role::chat(), ep().with_timeout(Duration::from_secs(0)))
                .build(),
            Err(HubError::InvalidConfig { .. })
        ));
        assert!(matches!(
            Hub::builder()
                .register(Role::chat(), ep().with_concurrency(Some(0)))
                .build(),
            Err(HubError::InvalidConfig { .. })
        ));
    }

    #[test]
    fn the_credential_never_reaches_a_debug_string() {
        let e = ep().with_key(SecretKey::new("sk-live-DO-NOT-LEAK-0123456789"));
        let rendered = format!("{e:?}");
        assert!(!rendered.contains("sk-live"));
        assert!(!rendered.contains("DO-NOT-LEAK"));
        assert!(rendered.contains("<redacted>"));

        let fp = e.key_fingerprint().expect("fingerprinted");
        assert!(!fp.contains("sk-live"));
        assert_eq!(fp.len(), 8);
    }

    #[test]
    fn a_whole_hub_can_be_debug_printed_without_leaking() {
        let hub = Hub::builder()
            .register(
                Role::chat(),
                ep().with_key(SecretKey::new("sk-secret-value")),
            )
            .build()
            .unwrap();
        let rendered = format!("{hub:?}");
        assert!(!rendered.contains("sk-secret-value"));
    }

    #[test]
    fn url_building_tolerates_a_trailing_slash() {
        let e = Endpoint::new("https://api.example.com/v1/", "m");
        assert_eq!(
            e.chat_completions_url(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(e.models_url(), "https://api.example.com/v1/models");
    }

    #[test]
    fn auth_rejections_are_never_retried_but_transport_is() {
        assert_eq!(
            retry_advice(&WriteModelError::Transport("connect".into())),
            Retry::AfterBackoff
        );
        assert_eq!(
            retry_advice(&WriteModelError::Rejected {
                status: Some(401),
                message: "HTTP 401".into()
            }),
            Retry::Never
        );
        assert_eq!(retry_advice(&WriteModelError::NotConfigured), Retry::Never);
        assert_eq!(
            retry_advice(&WriteModelError::MalformedReply("x".into())),
            Retry::Never
        );
    }

    #[test]
    fn the_retryable_status_set_matches_the_provider_sdks() {
        // 408 / 409 / 429 / 5xx, the set the OpenAI and Anthropic SDKs retry.
        for s in [408, 409, 429, 500, 502, 503, 504, 599] {
            assert_eq!(
                retry_advice_for_status(s),
                Retry::AfterBackoff,
                "HTTP {s} should be retryable"
            );
        }
        // Statements about the request itself. Sending them again changes
        // nothing except the rate limit they consume.
        for s in [400, 401, 403, 404, 422, 418] {
            assert_eq!(
                retry_advice_for_status(s),
                Retry::Never,
                "HTTP {s} should be terminal"
            );
        }
        // The 5xx range is half-open at both ends: 499 is not a server error
        // and 600 is not a status.
        assert_eq!(retry_advice_for_status(499), Retry::Never);
        assert_eq!(retry_advice_for_status(600), Retry::Never);
    }

    #[test]
    fn both_roles_agree_on_what_a_status_means() {
        // The point of sharing `retry_advice_for_status`: chat and write cannot
        // drift apart on the same code.
        for s in [408, 409, 429, 500, 400, 401, 403, 404, 422] {
            let write = retry_advice(&WriteModelError::Rejected {
                status: Some(s),
                message: String::new(),
            });
            let chat = chat_retry_advice(&ChatModelError::Rejected {
                status: Some(s),
                message: String::new(),
            });
            assert_eq!(write, chat, "roles disagree about HTTP {s}");
        }
    }

    #[test]
    fn reasoning_only_is_not_retried_however_transient_it_looks() {
        // Same request, same thinking budget, same outcome. Retrying spends the
        // budget again to reach the identical dead end.
        assert_eq!(
            chat_retry_advice(&ChatModelError::ReasoningOnly),
            Retry::Never
        );
        assert_eq!(chat_retry_advice(&ChatModelError::EmptyReply), Retry::Never);
        assert_eq!(
            chat_retry_advice(&ChatModelError::Transport("connect".into())),
            Retry::AfterBackoff
        );
    }

    #[test]
    fn backoff_grows_fivefold_then_flattens_at_the_ceiling() {
        // Jitter pinned to 1.0 to read the undisturbed schedule.
        assert_eq!(backoff_delay(1, 1.0, None), Duration::from_secs(1));
        assert_eq!(backoff_delay(2, 1.0, None), Duration::from_secs(5));
        assert_eq!(backoff_delay(3, 1.0, None), Duration::from_secs(25));
        assert_eq!(backoff_delay(4, 1.0, None), MAX_RETRY_DELAY);
        // Far past the ceiling, including where `5^n` would overflow a naive
        // implementation.
        assert_eq!(backoff_delay(60, 1.0, None), MAX_RETRY_DELAY);
    }

    #[test]
    fn jitter_only_ever_shortens_the_wait() {
        // Spreading downward keeps the worst case bounded by the ceiling that
        // exists to be a ceiling. Upward jitter would let a tail escape it.
        let full = backoff_delay(3, 1.0, None);
        let jittered = backoff_delay(3, 0.75, None);
        assert!(jittered < full);
        assert_eq!(jittered, Duration::from_millis(18_750));
        // Out-of-range draws are clamped, never amplified.
        assert_eq!(backoff_delay(3, 9.0, None), full);
        assert_eq!(backoff_delay(3, 0.0, None), Duration::from_millis(18_750));
    }

    #[test]
    fn a_usable_retry_after_wins_and_an_unusable_one_is_ignored() {
        // The provider knows something we are only guessing at.
        assert_eq!(
            backoff_delay(1, 1.0, Some(Duration::from_secs(3))),
            Duration::from_secs(3)
        );
        // Honoured unjittered, and it beats even the ceiling on the way up...
        assert_eq!(
            backoff_delay(1, 0.75, Some(Duration::from_secs(30))),
            Duration::from_secs(30)
        );
        // ...but past MAX_RETRY_AFTER we stop rather than hang the turn.
        assert_eq!(
            backoff_delay(1, 1.0, Some(MAX_RETRY_AFTER + Duration::from_secs(1))),
            Duration::from_secs(1)
        );
        // Zero is not an instruction to spin.
        assert_eq!(
            backoff_delay(1, 1.0, Some(Duration::ZERO)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn the_attempt_budget_is_one_call_plus_three_retries() {
        assert_eq!(MAX_ATTEMPTS, 4);
        assert_eq!(MAX_RETRIES, 3);
    }

    #[test]
    fn require_keys_is_opt_in_so_local_gateways_still_work() {
        let anonymous = Hub::builder()
            .register(
                Role::write(),
                Endpoint::new("http://127.0.0.1:11434/v1", "m"),
            )
            .build();
        assert!(anonymous.is_ok());

        let strict = Hub::builder()
            .register(
                Role::write(),
                Endpoint::new("http://127.0.0.1:11434/v1", "m"),
            )
            .require_keys(true)
            .build();
        assert!(matches!(strict, Err(HubError::MissingKey(_))));
    }

    #[test]
    fn learning_a_limit_respects_source_precedence() {
        let mut hub = Hub::builder()
            .register(Role::chat(), ep().with_context_limit(128_000))
            .build()
            .unwrap();

        // A probe must not overwrite what the user configured.
        let changed = hub.learn_limit(
            &Role::chat(),
            ContextLimit::known(8_192, LimitSource::Probed),
        );
        assert!(!changed);
        assert_eq!(
            hub.resolve(&Role::chat()).unwrap().context_limit().tokens(),
            Some(128_000)
        );
    }
}
