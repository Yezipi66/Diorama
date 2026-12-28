//! Networked write model over an OpenAI-compatible chat-completions endpoint.
//!
//! Compiled **only** under the `llm-http` feature. The default build never
//! sees this file, never links a TLS stack, and never starts a runtime — that is
//! what keeps the offline default build (D5) intact.
//!
//! # The async containment line
//!
//! `reqwest` is async, but [`WriteModel`] is sync, because making it async would
//! propagate `async` through the memory repository and the composer and
//! eventually force a runtime into every caller. So this backend owns a
//! **private** multi-thread runtime and blocks on it internally. Async stops
//! here.
//!
//! Consequence: neither `judge` nor `extract` may be called from inside
//! another Tokio runtime's worker thread — `block_on` panics there. Both are
//! sync, post-turn side effects, so this holds today; if the caller ever becomes
//! async, it must call them through `spawn_blocking`.
//!
//! # Configuration is injected, never discovered
//!
//! This backend does not read environment variables and does not hardcode an
//! endpoint. The caller supplies [`HttpWriteConfig`], matching the rule that the
//! embedding adapter never opens or downloads a model itself.
//!
//! # Secrets
//!
//! The API key lives only in the `Authorization` header. It is excluded from
//! [`WriteModelMetadata`], excluded from `Debug`, and never interpolated into an
//! error string — every [`WriteModelError`] payload here is a status code or a
//! short opaque reason, so logs and user-facing diagnostics cannot leak it.

use std::fmt;
use std::time::Duration;

use crate::extract;
use crate::hub::{backoff_delay, Retry, SecretKey, MAX_ATTEMPTS};
use crate::parse;
use crate::prompt;
use crate::vocab;
use crate::writer::{
    Extraction, ExtractionRequest, WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata,
    WriteRequest,
};
use dio_core::transcript::TurnRecord;

/// Caller-supplied configuration.
#[derive(Clone)]
pub struct HttpWriteConfig {
    /// Full chat-completions URL, e.g. `https://host/v1/chat/completions`.
    pub endpoint: String,
    /// Provider model identifier.
    pub model: String,
    /// Bearer token. `None` is valid for local gateways that need no auth.
    pub(crate) api_key: Option<SecretKey>,
    /// Per-request timeout. A slow write model must never stall a turn.
    pub timeout: Duration,
    /// Sampling policy; `None` keeps the provider default for each field.
    pub temperature: Option<f32>,
    /// `top_p`; `None` keeps the provider default.
    pub top_p: Option<f32>,
    /// Reply token cap; `None` keeps the provider default.
    pub max_tokens: Option<u32>,
    /// Which lane (hub role) this model serves; labels the optional usage log.
    pub lane: Option<String>,
}

impl HttpWriteConfig {
    /// Config with a 60s timeout.
    ///
    /// 60s is chosen for AI-RP workloads: at ~50 tok/s, a 300-token reply
    /// takes ~6s to generate. The extra headroom covers prompt processing and
    /// network latency without masking genuine failures.
    pub fn new(endpoint: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
            api_key: None,
            timeout: Duration::from_secs(60),
            temperature: None,
            top_p: None,
            max_tokens: None,
            lane: None,
        }
    }

    /// Attach a bearer token.
    pub(crate) fn with_api_key(mut self, key: SecretKey) -> Self {
        self.api_key = Some(key);
        self
    }

    /// Override the request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Apply optional sampling settings. Blank settings never reach the wire.
    pub fn with_sampling(
        mut self,
        temperature: Option<f32>,
        top_p: Option<f32>,
        max_tokens: Option<u32>,
    ) -> Self {
        self.temperature = temperature;
        self.top_p = top_p;
        self.max_tokens = max_tokens;
        self
    }
}

// Hand-written so the key can never reach a log through `{:?}`.
impl fmt::Debug for HttpWriteConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpWriteConfig")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("temperature", &self.temperature)
            .field("top_p", &self.top_p)
            .field("max_tokens", &self.max_tokens)
            .finish()
    }
}

/// An OpenAI-compatible [`WriteModel`] that delegates to a chat model.
///
/// Write and chat share the same endpoint, model, and HTTP client. The
/// write path constructs a 2-message chat (system + user) and delegates to
/// the inner [`HttpChatModel`]. This ensures extraction and roleplay use the
/// same model configuration, connection pool, retry logic, and — critically —
/// the same perspective.
///
/// Stores only the configuration, not the runtime. Each call creates a
/// new `HttpChatModel` (with its own tokio runtime), so this type is `Clone`
/// + `Send` + `Sync` and can be used from background threads.
#[derive(Debug, Clone)]
pub struct HttpWriteModel {
    config: HttpWriteConfig,
    metadata: WriteModelMetadata,
}

impl HttpWriteModel {
    /// Build a backend. Fails only on client/runtime construction — it performs
    /// **no** network I/O here, so constructing one offline is safe.
    pub fn new(config: HttpWriteConfig) -> Result<Self, WriteModelError> {
        if config.endpoint.trim().is_empty() || config.model.trim().is_empty() {
            return Err(WriteModelError::NotConfigured);
        }
        let metadata = WriteModelMetadata {
            provider: "openai-compatible".to_owned(),
            model: config.model.clone(),
            prompt_version: prompt::PROMPT_VERSION,
            vocab_version: vocab::VOCAB_VERSION,
        };
        Ok(Self { config, metadata })
    }

    /// Create a fresh chat model (with its own runtime) for one call.
    fn chat(&self) -> Result<super::http_chat::HttpChatModel, WriteModelError> {
        let mut chat_config = super::http_chat::HttpChatConfig::from(self.config.clone());
        chat_config.temperature = self.config.temperature;
        chat_config.top_p = self.config.top_p;
        chat_config.max_tokens = self.config.max_tokens;
        super::http_chat::HttpChatModel::new(chat_config)
            .map_err(|_| WriteModelError::NotConfigured)
    }
}

/// Strip anything that could carry a URL or credential out of a library error
/// string, keeping only a short opaque reason.
///
/// `pub(crate)` rather than private because [`super::http_chat`] needs exactly
/// this treatment for exactly this reason. Two copies of a redaction rule is one
/// copy that gets fixed and one that keeps leaking.
pub(crate) fn sanitize(raw: &str) -> String {
    let cleaned: String = raw
        .split_whitespace()
        .filter(|t| !t.contains("://") && !t.contains('@'))
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "request failed".to_owned()
    } else {
        cleaned.chars().take(120).collect()
    }
}

impl WriteModel for HttpWriteModel {
    fn metadata(&self) -> &WriteModelMetadata {
        &self.metadata
    }

    /// Send the judging prompt, retrying transient failures.
    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        let raw = self.send(
            prompt::system_prompt(),
            prompt::user_prompt(request.body, request.known),
        )?;
        parse::judgment(&raw)
    }

    /// Send the extraction prompt, retrying transient failures.
    ///
    /// The cast is computed **here, from the request** and handed to both the
    /// prompt and the validator, so the set of identities the model was shown
    /// and the set it is checked against are the same value and cannot drift
    /// apart into a gate that passes everything.
    fn extract(&self, request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError> {
        let cast = request.cast();
        let card_context = request.card.map(|c| {
            format!(
                "【角色卡信息】\n姓名：{}\n身份：{}\n性格：{}\n原则：{}\n",
                c.core.name,
                c.core.core_identity,
                c.core.core_personality.join("、"),
                c.core.core_principles.join("、"),
            )
        });
        let system_prompt = if let Some(card) = card_context {
            format!("{}\n{}", prompt::extraction_system_prompt(), card)
        } else {
            prompt::extraction_system_prompt()
        };
        let raw = self.send(
            system_prompt,
            prompt::extraction_user_prompt(
                &cast,
                request.turns,
                request.known,
                request.marks,
                request.names,
            ),
        )?;
        extract::extraction(&raw, request.turns.len(), &cast)
    }

    fn summarize(&self, turns: &[TurnRecord]) -> Result<String, WriteModelError> {
        let turns_text = turns
            .iter()
            .map(|t| format!("{}：{}", t.speaker, t.body))
            .collect::<Vec<_>>()
            .join("\n");
        let raw = self.send(prompt::summarize_system_prompt(), turns_text)?;
        Ok(raw.trim().to_owned())
    }

    fn role_world(&self, prompt: &str) -> Result<String, WriteModelError> {
        // The caller's prompt is already the whole instruction, so it goes in
        // the user slot with the system prompt asking the model to occupy the
        // role — the same shape as `summarize`, whose turns also arrive
        // pre-assembled.
        let raw = self.send(prompt::role_world_system_prompt(), prompt.to_owned())?;
        Ok(raw.trim().to_owned())
    }
}

impl HttpWriteModel {
    /// Run one prompt to a raw reply, retrying transient failures.
    ///
    /// Shares [`crate::hub::retry_advice_for_status`] with the chat side, so
    /// the two roles cannot disagree about what a `429` means. See
    /// [`super::http_chat`] for why the loop sleeps the thread rather than
    /// awaiting a timer.
    fn send(&self, system: String, user: String) -> Result<String, WriteModelError> {
        let mut attempt: u32 = 1;
        loop {
            let chat = self.chat()?;
            match chat
                .runtime
                .block_on(chat.call_with_messages(system.clone(), user.clone()))
            {
                Ok(raw) => return Ok(raw),
                Err(fault) => {
                    let retryable =
                        crate::hub::chat_retry_advice(&fault.error) == Retry::AfterBackoff;
                    if !retryable || attempt >= MAX_ATTEMPTS {
                        return Err(WriteModelError::Transport(fault.error.to_string()));
                    }
                    std::thread::sleep(backoff_delay(attempt, jitter(), fault.retry_after));
                    attempt += 1;
                }
            }
        }
    }
}

#[allow(dead_code)]
/// One failed attempt on the write side. Twin of `http_chat::ChatFault`.
pub(crate) struct WriteFault {
    pub(crate) error: WriteModelError,
    pub(crate) retry_after: Option<Duration>,
}

impl From<WriteModelError> for WriteFault {
    fn from(error: WriteModelError) -> Self {
        Self {
            error,
            retry_after: None,
        }
    }
}

/// Parse a `Retry-After` header value in delta-seconds form.
///
/// Integer seconds only; see the chat-side twin for why the HTTP-date form is
/// left alone. Shared by both backends so they cannot drift.
pub(crate) fn parse_retry_after(raw: Option<&str>) -> Option<Duration> {
    raw?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// A jitter multiplier in `0.75..=1.0`, drawn from the clock rather than an RNG
/// so the crate does not take a dependency for one multiplier.
pub(crate) fn jitter() -> f64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    0.75 + 0.25 * (f64::from(nanos % 1_000_000) / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_reads_delta_seconds_and_refuses_to_guess() {
        assert_eq!(parse_retry_after(Some("3")), Some(Duration::from_secs(3)));
        assert_eq!(
            parse_retry_after(Some("  7 ")),
            Some(Duration::from_secs(7))
        );
        assert_eq!(parse_retry_after(Some("0")), Some(Duration::ZERO));
        // Absent, empty, or not a number at all: fall back to our own schedule
        // rather than invent a wait.
        assert_eq!(parse_retry_after(None), None);
        assert_eq!(parse_retry_after(Some("")), None);
        assert_eq!(parse_retry_after(Some("soon")), None);
        assert_eq!(parse_retry_after(Some("-5")), None);
        assert_eq!(parse_retry_after(Some("1.5")), None);
        // The HTTP-date form is legal and deliberately unread: parsing it needs
        // a date parser and a trustworthy clock, and misreading it turns a
        // short wait into a very long one.
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            None
        );
    }

    #[test]
    fn jitter_stays_inside_the_documented_band() {
        // The band matters: above 1.0 it would breach MAX_RETRY_DELAY, below
        // 0.75 it would collapse the backoff toward zero.
        for _ in 0..1000 {
            let j = jitter();
            assert!((0.75..=1.0).contains(&j), "jitter out of band: {j}");
        }
    }

    #[test]
    fn empty_configuration_is_rejected_before_any_io() {
        assert_eq!(
            HttpWriteModel::new(HttpWriteConfig::new("", "m")).err(),
            Some(WriteModelError::NotConfigured)
        );
        assert_eq!(
            HttpWriteModel::new(HttpWriteConfig::new("https://h/v1", "")).err(),
            Some(WriteModelError::NotConfigured)
        );
    }
}
