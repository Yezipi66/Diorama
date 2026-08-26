//! Networked write model over an OpenAI-compatible chat-completions endpoint.
//!
//! ⚠ Compiled **only** under the `llm-http` feature. The default build never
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
//! ⚠ Consequence: `judge` must never be called from inside another Tokio
//! runtime's worker thread — `block_on` panics there. The write path is a sync,
//! post-turn side effect, so this holds today; if the caller ever becomes async,
//! it must call this through `spawn_blocking`.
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

use serde_json::json;

use crate::parse;
use crate::prompt;
use crate::vocab;
use crate::writer::{WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata, WriteRequest};

/// Caller-supplied configuration.
#[derive(Clone)]
pub struct HttpWriteConfig {
    /// Full chat-completions URL, e.g. `https://host/v1/chat/completions`.
    pub endpoint: String,
    /// Provider model identifier.
    pub model: String,
    /// Bearer token. `None` is valid for local gateways that need no auth.
    pub api_key: Option<String>,
    /// Per-request timeout. A slow write model must never stall a turn.
    pub timeout: Duration,
}

impl HttpWriteConfig {
    /// Config with a 20s timeout.
    pub fn new(endpoint: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
            api_key: None,
            timeout: Duration::from_secs(20),
        }
    }

    /// Attach a bearer token.
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// Override the request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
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
            .finish()
    }
}

/// An OpenAI-compatible [`WriteModel`].
#[derive(Debug)]
pub struct HttpWriteModel {
    config: HttpWriteConfig,
    metadata: WriteModelMetadata,
    client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
}

impl HttpWriteModel {
    /// Build a backend. Fails only on client/runtime construction — it performs
    /// **no** network I/O here, so constructing one offline is safe.
    pub fn new(config: HttpWriteConfig) -> Result<Self, WriteModelError> {
        if config.endpoint.trim().is_empty() || config.model.trim().is_empty() {
            return Err(WriteModelError::NotConfigured);
        }

        let client = reqwest::Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|e| WriteModelError::Transport(sanitize(&e.to_string())))?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| WriteModelError::Transport(sanitize(&e.to_string())))?;

        let metadata = WriteModelMetadata {
            provider: "openai-compatible".to_owned(),
            model: config.model.clone(),
            prompt_version: prompt::PROMPT_VERSION,
            vocab_version: vocab::VOCAB_VERSION,
        };

        Ok(Self {
            config,
            metadata,
            client,
            runtime,
        })
    }

    async fn call(&self, body: &str, known: &[&str]) -> Result<String, WriteModelError> {
        let payload = json!({
            "model": self.config.model,
            // Deterministic decoding: the same memory must not land in
            // different categories on different turns, or two related memories
            // stop sharing a key and the anchor stops helping recall.
            "temperature": 0.0,
            "messages": [
                { "role": "system", "content": prompt::system_prompt() },
                { "role": "user",   "content": prompt::user_prompt(body, known) }
            ]
        });

        let mut req = self.client.post(&self.config.endpoint).json(&payload);
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key);
        }

        let response = req
            .send()
            .await
            .map_err(|e| WriteModelError::Transport(sanitize(&e.to_string())))?;

        let status = response.status();
        if !status.is_success() {
            // Status only — a provider error body can echo the request, which
            // may contain memory text or the key.
            let msg = format!("HTTP {}", status.as_u16());
            return Err(if status.is_server_error() {
                WriteModelError::Transport(msg)
            } else {
                WriteModelError::Rejected(msg)
            });
        }

        let value: serde_json::Value = response
            .json()
            .await
            .map_err(|e| WriteModelError::MalformedReply(sanitize(&e.to_string())))?;

        value["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| {
                WriteModelError::MalformedReply("reply had no message content".to_owned())
            })
    }
}

/// Strip anything that could carry a URL or credential out of a library error
/// string, keeping only a short opaque reason.
fn sanitize(raw: &str) -> String {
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

    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        let raw = self
            .runtime
            .block_on(self.call(request.body, request.known))?;
        parse::judgment(&raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn debug_never_prints_the_key() {
        let c = HttpWriteConfig::new("https://h/v1/chat/completions", "m")
            .with_api_key("sk-super-secret");
        let s = format!("{c:?}");
        assert!(!s.contains("sk-super-secret"));
        assert!(s.contains("<redacted>"));
    }

    #[test]
    fn sanitize_strips_urls_and_credentials() {
        let s = sanitize("error sending request for url https://host/v1?key=sk-abc");
        assert!(!s.contains("sk-abc"));
        assert!(!s.contains("://"));
        assert!(!s.is_empty());
    }

    #[test]
    fn sanitize_is_total() {
        assert!(!sanitize("").is_empty());
        assert!(!sanitize("https://only-a-url/").is_empty());
    }
}
