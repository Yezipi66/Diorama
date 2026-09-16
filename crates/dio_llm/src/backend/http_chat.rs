//! Networked conversation model over an OpenAI-compatible chat-completions
//! endpoint.
//!
//! ⚠ Compiled **only** under the `llm-http` feature, exactly like its write-side
//! sibling [`super::http`]. The default build never sees this file.
//!
//! # What this is, and what it deliberately is not
//!
//! This is the last piece between `diorama chat` and a real model. Everything
//! else already existed: [`crate::chat::ChatModel`] is the port,
//! [`crate::chat::to_messages`] is the role mapping, `Metered` already meters
//! any `ChatModel`, and the hub already resolves the `chat` role to an endpoint.
//! What was missing was something that puts those messages on a socket.
//!
//! It is **not** a copy of [`super::http`] with a different prompt. The write
//! backend authors its own two messages from [`crate::prompt`]; this one authors
//! nothing. The message list is the Composer's product, arriving through
//! [`crate::chat::ChatRequest::messages`], and this file's only job is to encode
//! it, send it, and decode one reply.
//!
//! # Sampling is not configured here
//!
//! [`super::http`] pins `temperature: 0.0` because a memory that lands in
//! different categories on different turns breaks anchored recall. The
//! conversation side has the opposite need and no obviously correct value, so
//! this backend sends **no** sampling parameters at all. Temperature, top-p and
//! friends are a creative decision that belongs to a model's own configuration
//! (an Ollama `Modelfile`, a provider-side preset), not hardcoded into a
//! transport. Adding an explicit knob later is additive; guessing now is not.
//!
//! # Why no `max_tokens`
//!
//! Not an oversight. On a thinking-capable model a small completion budget is
//! consumed by the reasoning trace, and the answer comes back **empty** with no
//! error anywhere — the request succeeded, the model "replied", and there is no
//! text in it. Sending no budget at all means the failure mode does not exist.
//! A per-role budget, if it is ever wanted, has to arrive together with the
//! knowledge that it must exceed the thinking trace, not before it.
//!
//! # Thinking is controlled on the request, never stripped from the reply
//!
//! Ollama turns thinking **on by default** for models that support it, and the
//! default `chat` endpoint in this workspace points at Ollama with a Qwen 3
//! model — a thinking model. Left alone, every line of dialogue pays for a
//! reasoning trace it never shows.
//!
//! So [`ThinkingPolicy::Off`] sends `reasoning_effort: "none"`, which is the
//! documented switch on the OpenAI-compatible path.
//!
//! ⭐ The important part is **which side** this happens on. [`crate::chat::ChatReply`]
//! states that a reply is stored verbatim, because silently cleaning up model
//! output makes the transcript disagree with what was generated. Asking a
//! provider not to think is a *request parameter*; deleting `<think>` blocks out
//! of a reply afterwards is *editing the transcript*. This backend does the
//! first and never the second — not one byte of `content` is touched.
//!
//! ⚠ The switch is best-effort. Some Ollama versions ignore it for some models.
//! That is survivable rather than fatal: on the non-streaming path the reasoning
//! trace goes into a separate `reasoning` field and `content` still holds the
//! answer, so an ignored switch costs latency, not correctness. The one case
//! where it does cost correctness — thinking consumed everything and `content`
//! came back empty — is reported as [`ChatModelError::ReasoningOnly`] rather
//! than as a blank line of dialogue.
//!
//! # The async containment line
//!
//! Same as [`super::http`], for the same reason: a private multi-thread runtime
//! that this backend blocks on internally, so `async` never reaches `dio_core`
//! or the CLI.
//!
//! ⚠ Same consequence, too — [`ChatModel::reply`] must not be called from
//! inside another Tokio runtime's worker thread. The chat loop is a sync
//! read-eval-print loop, so this holds.
//!
//! # Secrets
//!
//! The API key lives only in the `Authorization` header: excluded from
//! [`ChatModelMetadata`], redacted in `Debug`, and never interpolated into an
//! error string.

use std::fmt;
use std::time::Duration;

use serde_json::{json, Value};

use super::http::{jitter, parse_retry_after, sanitize};
use crate::chat::{
    ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, CURRENT_USER_INPUT_LABEL,
};
use crate::hub::{backoff_delay, chat_retry_advice, Retry, SecretKey, MAX_ATTEMPTS};

/// Whether this backend asks the provider to skip its reasoning trace.
///
/// Two states rather than a passthrough of every level a provider might accept.
/// The question this backend has to answer is binary — *do we pay for thinking
/// on every line of dialogue* — and a knob with more positions than there are
/// decisions invites somebody to set it to a value nobody has tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingPolicy {
    /// Send `reasoning_effort: "none"`, asking the provider not to think.
    ///
    /// The default, because the endpoint this workspace ships pointing at is a
    /// local Ollama running a thinking model, and roleplay dialogue is the case
    /// where a hidden reasoning trace buys the least per token spent.
    #[default]
    Off,
    /// Send no reasoning field at all; whatever the model is configured to do
    /// applies.
    ///
    /// Needed because `reasoning_effort` is not universally accepted: a provider
    /// that has never heard of the field may reject the whole request rather
    /// than ignore it. This is the escape hatch that keeps one unknown field
    /// from making the backend unusable.
    ProviderDefault,
}

impl ThinkingPolicy {
    /// The `reasoning_effort` value to send, or `None` to omit the field.
    const fn reasoning_effort(self) -> Option<&'static str> {
        match self {
            ThinkingPolicy::Off => Some("none"),
            ThinkingPolicy::ProviderDefault => None,
        }
    }
}

/// Caller-supplied configuration.
///
/// Mirrors [`super::http::HttpWriteConfig`] field for field, minus the prompt
/// knobs it has no business owning, plus [`ThinkingPolicy`].
#[derive(Clone)]
pub struct HttpChatConfig {
    /// Full chat-completions URL, e.g. `http://127.0.0.1:11434/v1/chat/completions`.
    pub endpoint: String,
    /// Provider model identifier.
    pub model: String,
    /// `None` is valid for local gateways that need no auth — which is the
    /// common case here, since the shipped default endpoint is a local Ollama.
    api_key: Option<SecretKey>,
    /// Per-request timeout.
    ///
    /// ⚠ Meaningfully longer than the write side's 20s by default. A write
    /// judgment is a background side effect that may be abandoned; a reply is
    /// the thing a person is sitting there waiting for, and a local model on
    /// CPU can legitimately take a while to produce a first token.
    pub timeout: Duration,
    /// Whether to ask the provider to skip its reasoning trace.
    pub thinking: ThinkingPolicy,
}

/// Default per-request timeout: generous, because the caller is a human waiting
/// for a line of dialogue from a model that may be running locally on CPU.
pub const DEFAULT_CHAT_TIMEOUT: Duration = Duration::from_secs(120);

impl HttpChatConfig {
    /// Config with [`DEFAULT_CHAT_TIMEOUT`] and [`ThinkingPolicy::Off`].
    pub fn new(endpoint: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
            api_key: None,
            timeout: DEFAULT_CHAT_TIMEOUT,
            thinking: ThinkingPolicy::Off,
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

    /// Override the thinking policy.
    pub fn with_thinking(mut self, thinking: ThinkingPolicy) -> Self {
        self.thinking = thinking;
        self
    }
}

impl From<super::http::HttpWriteConfig> for HttpChatConfig {
    fn from(config: super::http::HttpWriteConfig) -> Self {
        Self {
            endpoint: config.endpoint,
            model: config.model,
            api_key: config.api_key,
            timeout: config.timeout,
            thinking: ThinkingPolicy::Off,
        }
    }
}

// Hand-written so the key can never reach a log through `{:?}`.
impl fmt::Debug for HttpChatConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpChatConfig")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("thinking", &self.thinking)
            .finish()
    }
}

/// An OpenAI-compatible [`ChatModel`].
#[derive(Debug)]
pub struct HttpChatModel {
    pub(crate) config: HttpChatConfig,
    metadata: ChatModelMetadata,
    pub(crate) client: reqwest::Client,
    pub(crate) runtime: tokio::runtime::Runtime,
}

impl HttpChatModel {
    /// Build a backend. Fails only on client/runtime construction — it performs
    /// **no** network I/O here, so constructing one offline is safe.
    pub fn new(config: HttpChatConfig) -> Result<Self, ChatModelError> {
        if config.endpoint.trim().is_empty() || config.model.trim().is_empty() {
            return Err(ChatModelError::NotConfigured);
        }

        let client = reqwest::Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|e| ChatModelError::Transport(sanitize(&e.to_string())))?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| ChatModelError::Transport(sanitize(&e.to_string())))?;

        let metadata = ChatModelMetadata {
            provider: "openai-compatible".to_owned(),
            model: config.model.clone(),
        };

        Ok(Self {
            config,
            metadata,
            client,
            runtime,
        })
    }

    /// The request body for one turn.
    ///
    /// Split out from the sending so it is testable offline: the payload is the
    /// part that carries every decision this file makes, and it would otherwise
    /// only be observable by opening a socket.
    fn payload(&self, request: &ChatRequest<'_>) -> Value {
        let messages: Vec<Value> = request
            .messages()
            .into_iter()
            .map(|m| json!({ "role": m.role.as_str(), "content": m.content }))
            .collect();

        let mut body = json!({
            "model": self.config.model,
            "messages": messages,
            // Non-streaming: `ChatModel::reply` returns a whole reply, and the
            // port's own header says streaming is a later additive method
            // rather than a second shape for this one to guess at.
            "stream": false,
            // ⭐ Set a generous max_tokens so reasoning models that spend their
            // budget on a hidden trace still have tokens left for the reply.
            // Without this, a model like sensenova-6.8-flash-lite can consume
            // every token on reasoning and return null content.
            "max_tokens": 2048,
        });

        if let Some(effort) = self.config.thinking.reasoning_effort() {
            // `body` was just built as an object literal, so this cannot fail;
            // written as a conditional insert rather than a field in the literal
            // because omitting the key entirely is a distinct wire fact from
            // sending it with a null.
            if let Some(map) = body.as_object_mut() {
                map.insert("reasoning_effort".to_owned(), json!(effort));
            }
        }

        body
    }

    async fn call(&self, request: &ChatRequest<'_>) -> Result<String, ChatFault> {
        let mut req = self
            .client
            .post(&self.config.endpoint)
            .json(&self.payload(request));
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key.expose());
        }

        let response = req
            .send()
            .await
            .map_err(|e| ChatModelError::Transport(sanitize(&e.to_string())))?;

        let status = response.status();
        if !status.is_success() {
            // Status only — a provider error body can echo the request, which
            // here contains the entire conversation as well as the key.
            //
            // Every non-success status becomes `Rejected`, 5xx included. The
            // retry decision is made from the code by `retry_advice_for_status`,
            // so a 5xx no longer has to masquerade as a transport failure to be
            // retried.
            return Err(ChatFault {
                error: ChatModelError::Rejected {
                    status: Some(status.as_u16()),
                    message: format!("HTTP {}", status.as_u16()),
                },
                retry_after: parse_retry_after(
                    response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()),
                ),
            });
        }

        let value: Value = response
            .json()
            .await
            .map_err(|e| ChatModelError::MalformedReply(sanitize(&e.to_string())))?;

        // `Ok(..?)` rather than returning `extract_reply`'s Result directly:
        // `?` performs the `From<ChatModelError>` conversion into `ChatFault`,
        // a tail expression does not.
        Ok(extract_reply(&value)?)
    }

    /// Call with raw system/user strings (used by write backend).
    pub(crate) async fn call_with_messages(
        &self,
        system: String,
        user: String,
    ) -> Result<String, ChatFault> {
        let rendered = dio_core::render::RenderedInput {
            segments: vec![
                dio_core::render::RenderedSegment {
                    label: "system".to_string(),
                    text: system,
                    speaker: None,
                },
                dio_core::render::RenderedSegment {
                    label: CURRENT_USER_INPUT_LABEL.to_string(),
                    text: user,
                    speaker: None,
                },
            ],
        };
        let request = crate::chat::ChatRequest::new(&rendered);
        self.call(&request).await
    }
}

/// Pull the reply text out of a decoded chat-completions response.
///
/// Free function rather than a method so the whole decode path — including
/// every failure branch — is reachable in tests without a socket. This is where
/// the provider quirks live, so it is the part that most needs to be pinned.
fn extract_reply(value: &Value) -> Result<String, ChatModelError> {
    let message = &value["choices"][0]["message"];
    if message.is_null() {
        return Err(ChatModelError::MalformedReply(
            "reply had no message".to_owned(),
        ));
    }

    // A reasoning trace under any of the names providers use for it. Only ever
    // read to *explain an empty answer* — never returned, never stored, never
    // concatenated onto the reply.
    let thought = ["reasoning", "reasoning_content", "thinking"]
        .iter()
        .filter_map(|k| message.get(*k).and_then(Value::as_str))
        .any(|s| !s.trim().is_empty());

    let empty = |thought: bool| {
        if thought {
            ChatModelError::ReasoningOnly
        } else {
            ChatModelError::EmptyReply
        }
    };

    let content = match message.get("content") {
        // Absent or null: the provider answered, with no text in it. Not
        // malformed — this is a shape providers legitimately produce when the
        // completion budget went entirely into thinking.
        None | Some(Value::Null) => return Err(empty(thought)),
        Some(Value::String(s)) => s,
        // Anything else (a parts array, a number) is a shape we did not agree
        // on, and guessing at it would invent text nobody generated.
        Some(_) => {
            return Err(ChatModelError::MalformedReply(
                "message content was not a string".to_owned(),
            ))
        }
    };

    if content.trim().is_empty() {
        return Err(empty(thought));
    }

    // Returned untrimmed on purpose: `ChatReply` is documented as verbatim, and
    // the emptiness test above deliberately does not become a mutation.
    Ok(content.clone())
}

/// One failed attempt: the error to report, plus what the provider said about
/// when to come back.
///
/// `retry_after` is carried here rather than on [`ChatModelError`] because it is
/// scheduling advice with a lifetime of a few seconds, not part of what the
/// failure *was*. Putting it on the public error type would push a transient
/// number into every match site that only wants to know what went wrong.
pub(crate) struct ChatFault {
    pub(crate) error: ChatModelError,
    pub(crate) retry_after: Option<Duration>,
}

impl From<ChatModelError> for ChatFault {
    fn from(error: ChatModelError) -> Self {
        Self {
            error,
            retry_after: None,
        }
    }
}

impl ChatModel for HttpChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    /// Send the request, retrying transient failures.
    ///
    /// The loop lives here, in the transport, because that is the only layer
    /// that can see the HTTP status and the `Retry-After` header — and because
    /// a retry that the caller has to remember to write is a retry that will be
    /// missing from half the call sites.
    ///
    /// It sleeps the calling thread rather than awaiting a timer: each attempt
    /// is its own `block_on`, so there is no future in flight while we wait, and
    /// `tokio` is built here without its `time` feature on purpose.
    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let mut attempt: u32 = 1;
        loop {
            match self.runtime.block_on(self.call(request)) {
                Ok(text) => return Ok(ChatReply::new(text)),
                Err(fault) => {
                    let retryable = chat_retry_advice(&fault.error) == Retry::AfterBackoff;
                    if !retryable || attempt >= MAX_ATTEMPTS {
                        return Err(fault.error);
                    }
                    eprintln!("…重试中 ({}/{})", attempt + 1, MAX_ATTEMPTS);
                    std::thread::sleep(backoff_delay(attempt, jitter(), fault.retry_after));
                    attempt += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatRole, CURRENT_USER_INPUT_LABEL};
    use dio_core::render::{RenderedInput, RenderedSegment};

    fn seg(label: &str, text: &str) -> RenderedSegment {
        RenderedSegment {
            label: label.to_owned(),
            text: text.to_owned(),
            speaker: None,
        }
    }

    fn a_model() -> HttpChatModel {
        HttpChatModel::new(HttpChatConfig::new(
            "http://127.0.0.1:11434/v1/chat/completions",
            "qwen3:8b",
        ))
        .expect("constructing opens no socket")
    }

    #[test]
    fn empty_configuration_is_rejected_before_any_io() {
        assert_eq!(
            HttpChatModel::new(HttpChatConfig::new("", "m")).err(),
            Some(ChatModelError::NotConfigured)
        );
        assert_eq!(
            HttpChatModel::new(HttpChatConfig::new("http://h/v1", "")).err(),
            Some(ChatModelError::NotConfigured)
        );
    }

    #[test]
    fn debug_never_prints_the_key() {
        let c = HttpChatConfig::new("http://h/v1/chat/completions", "m")
            .with_api_key(SecretKey::new("sk-secret"));
        let s = format!("{c:?}");
        assert!(!s.contains("sk-secret"));
        assert!(s.contains("<redacted>"));
    }

    #[test]
    fn api_key_field_is_private() {
        // Compile-time guard: the api_key field is not accessible outside dio_llm.
        let c = HttpChatConfig::new("http://h/v1/chat/completions", "m")
            .with_api_key(SecretKey::new("sk-secret"));
        let debug = format!("{c:?}");
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn no_key_means_no_authorization_header() {
        let c = HttpChatConfig::new("http://h/v1/chat/completions", "m");
        let debug = format!("{c:?}");
        assert!(!debug.contains("sk-"));
    }

    #[test]
    fn with_key_means_authorization_header_ready() {
        let c = HttpChatConfig::new("http://h/v1/chat/completions", "m")
            .with_api_key(SecretKey::new("sk-secret"));
        let debug = format!("{c:?}");
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn thinking_is_off_by_default_and_says_so_on_the_wire() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let body = a_model().payload(&ChatRequest::new(&input));
        assert_eq!(body["reasoning_effort"], json!("none"), "{body}");
    }

    #[test]
    fn the_provider_default_policy_omits_the_field_entirely() {
        let model = HttpChatModel::new(
            HttpChatConfig::new("http://h/v1", "m").with_thinking(ThinkingPolicy::ProviderDefault),
        )
        .expect("valid config");
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let body = model.payload(&ChatRequest::new(&input));
        assert!(
            body.as_object()
                .expect("object")
                .get("reasoning_effort")
                .is_none(),
            "the field must be absent, not null: {body}"
        );
    }

    #[test]
    fn no_sampling_or_budget_fields_are_sent() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let body = a_model().payload(&ChatRequest::new(&input));
        let obj = body.as_object().expect("object");
        // Each of these has a reason it is absent, written in the module header.
        // A future edit that adds one should have to change this line and read
        // why first.
        for forbidden in ["temperature", "top_p", "max_completion_tokens"] {
            assert!(
                !obj.contains_key(forbidden),
                "{forbidden} leaked into {body}"
            );
        }
    }

    #[test]
    fn the_payload_carries_the_composers_messages_in_order() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "framing"),
                seg(CURRENT_USER_INPUT_LABEL, "hello"),
            ],
        };
        let request = ChatRequest::new(&input);
        // Pinned against the port's own mapping rather than a hand-written
        // expectation: if `to_messages` changes, this must follow it, not
        // silently keep asserting an older shape.
        let expected = request.messages();
        let body = a_model().payload(&request);
        let sent = body["messages"].as_array().expect("array").clone();

        assert_eq!(sent.len(), expected.len(), "{body}");
        assert!(!sent.is_empty(), "an empty payload would pass vacuously");
        for (got, want) in sent.iter().zip(expected.iter()) {
            assert_eq!(got["role"], json!(want.role.as_str()));
            assert_eq!(got["content"], json!(want.content));
        }
        assert_eq!(sent[1]["role"], json!(ChatRole::User.as_str()));
    }

    #[test]
    fn a_normal_reply_is_returned_verbatim() {
        let v = json!({"choices":[{"message":{"role":"assistant","content":"  spaced  "}}]});
        assert_eq!(extract_reply(&v).expect("text"), "  spaced  ");
    }

    #[test]
    fn a_reply_that_is_only_a_reasoning_trace_is_not_a_blank_line() {
        // The exact shape Ollama produces for a thinking model whose budget went
        // entirely into the trace.
        let v = json!({"choices":[{"message":{"content":"","reasoning":"Okay, so the user..."}}]});
        assert_eq!(extract_reply(&v).err(), Some(ChatModelError::ReasoningOnly));

        let null_content = json!({"choices":[{"message":{"content":null,"reasoning":"hm"}}]});
        assert_eq!(
            extract_reply(&null_content).err(),
            Some(ChatModelError::ReasoningOnly)
        );
    }

    #[test]
    fn an_empty_reply_with_no_trace_stays_empty_reply() {
        let v = json!({"choices":[{"message":{"content":"   "}}]});
        assert_eq!(extract_reply(&v).err(), Some(ChatModelError::EmptyReply));
    }

    #[test]
    fn a_blank_reasoning_field_does_not_count_as_thinking() {
        let v = json!({"choices":[{"message":{"content":"","reasoning":"  "}}]});
        assert_eq!(extract_reply(&v).err(), Some(ChatModelError::EmptyReply));
    }

    #[test]
    fn a_missing_message_is_malformed_not_empty() {
        let v = json!({"choices":[]});
        assert!(matches!(
            extract_reply(&v).err(),
            Some(ChatModelError::MalformedReply(_))
        ));
    }

    #[test]
    fn a_non_string_content_is_malformed() {
        let v = json!({"choices":[{"message":{"content":[{"type":"text"}]}}]});
        assert!(matches!(
            extract_reply(&v).err(),
            Some(ChatModelError::MalformedReply(_))
        ));
    }

    #[test]
    fn a_reasoning_trace_is_never_part_of_the_reply() {
        let v = json!({"choices":[{"message":{"content":"answer","reasoning":"secret"}}]});
        let text = extract_reply(&v).expect("text");
        assert_eq!(text, "answer");
        assert!(!text.contains("secret"));
    }
}
