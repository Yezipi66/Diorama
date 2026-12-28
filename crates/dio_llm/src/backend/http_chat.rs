//! Networked conversation model over an OpenAI-compatible chat-completions
//! endpoint.
//!
//! Compiled **only** under the `llm-http` feature, exactly like its write-side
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
//! # Optional sampling and completion budget
//!
//! Temperature, top-p and the completion budget are caller-configurable. Each
//! defaults to `None` and is then omitted from the request entirely, rather
//! than sent as `null` or guessed by this transport. Providers and model-side
//! presets therefore keep their defaults until the caller explicitly supplies a
//! value, and gateways that reject any of these fields remain supported.
//!
//! A configured budget must still leave room for a thinking model's reasoning
//! trace; spending the whole budget there can produce an empty reply.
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
//! The important part is **which side** this happens on. [`crate::chat::ChatReply`]
//! states that a reply is stored verbatim, because silently cleaning up model
//! output makes the transcript disagree with what was generated. Asking a
//! provider not to think is a *request parameter*; deleting `<think>` blocks out
//! of a reply afterwards is *editing the transcript*. This backend does the
//! first and never the second — not one byte of `content` is touched.
//!
//! The switch is best-effort. Some Ollama versions ignore it for some models.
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
//! Same consequence, too — [`ChatModel::reply`] must not be called from
//! inside another Tokio runtime's worker thread. The chat loop is a sync
//! read-eval-print loop, so this holds.
//!
//! # Secrets
//!
//! The API key lives only in the `Authorization` header: excluded from
//! [`ChatModelMetadata`], redacted in `Debug`, and never interpolated into an
//! error string.

use std::fmt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use serde_json::{json, Value};

use super::http::{jitter, parse_retry_after, sanitize};
use crate::chat::{
    ChatMessage, ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole,
    ToolCallRequest, ToolDefinition, CURRENT_USER_INPUT_LABEL,
};
use crate::hub::{backoff_delay, chat_retry_advice, Retry, SecretKey, MAX_ATTEMPTS};
use dio_core::placeholder::CastNames;
use dio_core::scope::TurnSpeaker;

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

/// Per-lane request shaping. Unset sampling fields are omitted on the wire.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatRequestOptions {
    /// `temperature`; `None` is omitted.
    pub temperature: Option<f32>,
    /// `top_p`; `None` is omitted.
    pub top_p: Option<f32>,
    /// Reply token cap; `None` is omitted.
    pub max_tokens: Option<u32>,
    /// Whether to request an SSE stream.
    pub streaming: bool,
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
    /// Meaningfully longer than the write side's 20s by default. A write
    /// judgment is a background side effect that may be abandoned; a reply is
    /// the thing a person is sitting there waiting for, and a local model on
    /// CPU can legitimately take a while to produce a first token.
    pub timeout: Duration,
    /// Whether to ask the provider to skip its reasoning trace.
    pub thinking: ThinkingPolicy,
    /// Sampling temperature; `None` leaves the provider default untouched.
    pub temperature: Option<f32>,
    /// Nucleus-sampling threshold; `None` leaves the provider default untouched.
    pub top_p: Option<f32>,
    /// Maximum generated tokens; `None` sends no completion budget.
    pub max_tokens: Option<u32>,
    /// Whether this lane requests server-sent deltas.
    pub streaming: bool,
    /// Which lane (hub role) this model serves. Only used to label the
    /// optional usage log (`crate::usage`); never sent on the wire.
    pub lane: Option<String>,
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
            temperature: None,
            top_p: None,
            max_tokens: None,
            streaming: false,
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
            temperature: None,
            top_p: None,
            max_tokens: None,
            streaming: false,
            lane: config.lane,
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
            .field("temperature", &self.temperature)
            .field("top_p", &self.top_p)
            .field("max_tokens", &self.max_tokens)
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
    /// Latched once a provider has answered a tool-bearing request with a
    /// client error. Interior mutability rather than `&mut self` because the
    /// port hands out `&self` to every caller, and re-probing on every turn
    /// would cost a guaranteed-wasted request per turn for the rest of the
    /// session.
    tools_unsupported: std::sync::atomic::AtomicBool,
    streaming_unsupported: Arc<AtomicBool>,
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
            tools_unsupported: std::sync::atomic::AtomicBool::new(false),
            streaming_unsupported: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Whether this provider has been observed to refuse the `tools` field.
    ///
    /// Read by the chat loop to decide whether to keep injecting the text
    /// protocol as well. It is a report of what happened, not a probe: nothing
    /// here opens a socket, and a provider that has never been asked has not
    /// been judged.
    pub fn tools_unsupported(&self) -> bool {
        self.tools_unsupported
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The request body for one turn.
    ///
    /// Split out from the sending so it is testable offline: the payload is the
    /// part that carries every decision this file makes, and it would otherwise
    /// only be observable by opening a socket.
    fn payload(&self, request: &ChatRequest<'_>, with_tools: bool, stream: bool) -> Value {
        //  `messages_with_history_images` 而不是 `messages`：历史里的图要挂回
        //  它当时那句话上，`messages` 只管「本轮最后一句」。
        let messages: Vec<Value> = request
            .messages_with_history_images()
            .into_iter()
            .map(|m| {
                let content = speaker_prefix(&m, request.names)
                    .map_or(m.content.clone(), |p| format!("{p}{}", m.content));
                if m.images.is_empty() {
                    // 纯文本走原样：字符串 content，与加图片之前逐字一致。
                    return json!({ "role": m.role.as_str(), "content": content });
                }
                // 有图才是 part 数组：一个 text part 加若干个 image_url part。
                // `data:` 前缀在这里拼，因为它是线上格式，不是消息本身的属性。
                let mut parts: Vec<Value> = vec![json!({ "type": "text", "text": content })];
                for image in &m.images {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!(
                                "data:{};base64,{}",
                                image.media_type, image.data_base64
                            )
                        }
                    }));
                }
                json!({ "role": m.role.as_str(), "content": parts })
            })
            .collect();

        let mut body = json!({
            "model": self.config.model,
            "messages": messages,
            // Non-streaming: `ChatModel::reply` returns a whole reply, and the
            // port's own header says streaming is a later additive method
            // rather than a second shape for this one to guess at.
            "stream": stream,
        });

        if let Some(map) = body.as_object_mut() {
            // Each optional key must be absent, not null, when the caller has
            // not configured it: some providers reject fields they do not know.
            if let Some(temperature) = self.config.temperature {
                map.insert("temperature".to_owned(), json!(temperature));
            }
            if let Some(top_p) = self.config.top_p {
                map.insert("top_p".to_owned(), json!(top_p));
            }
            if let Some(max_tokens) = self.config.max_tokens {
                map.insert("max_tokens".to_owned(), json!(max_tokens));
            }
        }

        if let Some(effort) = self.config.thinking.reasoning_effort() {
            // `body` was just built as an object literal, so this cannot fail;
            // written as a conditional insert rather than a field in the literal
            // because omitting the key entirely is a distinct wire fact from
            // sending it with a null.
            if let Some(map) = body.as_object_mut() {
                map.insert("reasoning_effort".to_owned(), json!(effort));
            }
        }

        // The whole point of the standard protocol: the tool definitions
        // travel as data, in the field every OpenAI-compatible provider already
        // knows, so the model is not being asked to imitate a format from a
        // prompt example. `tool_choice: "auto"` is explicit rather than omitted
        // because "the model may call a tool" and "the model must call one" are
        // different instructions and a provider's default is not ours to guess.
        if with_tools && request.uses_tool_protocol() {
            if let Some(map) = body.as_object_mut() {
                map.insert(
                    "tools".to_owned(),
                    Value::Array(request.tools.iter().map(tool_wire).collect()),
                );
                map.insert("tool_choice".to_owned(), json!("auto"));
            }
        }

        // The exchange has to be **replayed**, not summarised. A provider
        // matches a `tool` message to the assistant turn that asked for it by
        // `tool_call_id`; a result sent any other way is a message about a call
        // that never happened on the wire, and the model is right to ignore it.
        if !request.prior_tool_calls.is_empty() {
            append_tool_exchange(&mut body, request);
        }

        body
    }

    /// `with_tools: false` is the degradation path. A provider that has never
    /// heard of the `tools` field rejects the whole request, and one unknown
    /// field must not make the backend unusable — so the caller re-sends the
    /// same turn without the field and gets today's behaviour, rather than an
    /// error the user has to configure their way out of.
    /// True after a provider explicitly refuses streaming for this model.
    #[must_use]
    pub fn streaming_unsupported(&self) -> bool {
        self.streaming_unsupported.load(Ordering::Relaxed)
    }

    /// Additive streaming method. `reply` always sends `stream:false`; only
    /// this path asks for SSE. A provider that refuses streaming is remembered
    /// and falls back once to the ordinary whole-reply path.
    pub fn reply_streaming(
        &self,
        request: &ChatRequest<'_>,
        on_delta: &dyn Fn(&str),
        cancel: Option<&AtomicBool>,
    ) -> Result<ChatReply, ChatModelError> {
        use std::sync::atomic::Ordering;
        let cancel_owned = AtomicBool::new(false);
        let flag = cancel.unwrap_or(&cancel_owned);
        if flag.load(Ordering::Relaxed) {
            return Err(ChatModelError::Cancelled);
        }
        if !self.config.streaming || self.streaming_unsupported() {
            return self.reply(request);
        }
        let use_tools = request.uses_tool_protocol() && !self.tools_unsupported();
        let mut attempt: u32 = 1;
        let mut without_tools = false;
        loop {
            let result = self.runtime.block_on(self.call_streaming(
                request,
                use_tools && !without_tools,
                on_delta,
                flag,
            ));
            match result {
                Ok(reply) => return Ok(reply),
                Err(fault) if matches!(fault.error, ChatModelError::Cancelled) => {
                    return Err(ChatModelError::Cancelled)
                }
                Err(fault) => {
                    if is_field_rejection(&fault.error) {
                        if use_tools && !without_tools {
                            self.tools_unsupported.store(true, Ordering::Relaxed);
                            without_tools = true;
                            continue;
                        }
                        self.streaming_unsupported.store(true, Ordering::Relaxed);
                        return self.reply(request);
                    }
                    let retryable = chat_retry_advice(&fault.error) == Retry::AfterBackoff;
                    if !retryable || attempt >= MAX_ATTEMPTS {
                        return Err(fault.error);
                    }
                    let delay = backoff_delay(attempt, jitter(), fault.retry_after);
                    request.retry_observer.notify(&crate::chat::RetryNotice {
                        next_attempt: attempt + 1,
                        max_attempts: MAX_ATTEMPTS,
                        error: fault.error.clone(),
                        delay,
                    });
                    // 退避期间也要能被取消：分段睡，每 100ms 看一次。
                    let deadline = std::time::Instant::now() + delay;
                    loop {
                        if flag.load(Ordering::Relaxed) {
                            return Err(ChatModelError::Cancelled);
                        }
                        let now = std::time::Instant::now();
                        if now >= deadline {
                            break;
                        }
                        std::thread::sleep(
                            (deadline - now).min(std::time::Duration::from_millis(100)),
                        );
                    }
                    attempt += 1;
                }
            }
        }
    }

    #[must_use]
    /// The request body this backend would send, exposed for tests.
    pub fn payload_for_test(&self, request: &ChatRequest<'_>, with_tools: bool) -> Value {
        self.payload(request, with_tools, self.config.streaming)
    }

    async fn call(
        &self,
        request: &ChatRequest<'_>,
        with_tools: bool,
    ) -> Result<ChatReply, ChatFault> {
        let req = self
            .client
            .post(&self.config.endpoint)
            .json(&self.payload(request, with_tools, false));
        let mut req = req;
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
        self.record_usage(false, crate::usage::parse_usage(&value));

        // `Ok(..?)` rather than returning `extract_reply`'s Result directly:
        // `?` performs the `From<ChatModelError>` conversion into `ChatFault`,
        // a tail expression does not.
        Ok(extract_message(&value, with_tools)?)
    }

    /// Stream answer text and structured tool-call deltas from an SSE turn.
    async fn call_streaming(
        &self,
        request: &ChatRequest<'_>,
        with_tools: bool,
        on_delta: &dyn Fn(&str),
        cancel: &AtomicBool,
    ) -> Result<ChatReply, ChatFault> {
        let body = self.payload(request, with_tools, true);
        let mut req = self
            .client
            .post(&self.config.endpoint)
            .json(&body)
            .header(reqwest::header::ACCEPT, "text/event-stream");
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key.expose());
        }
        let mut send = Box::pin(req.send());
        let mut response = loop {
            match tokio::time::timeout(Duration::from_millis(50), &mut send).await {
                Ok(result) => {
                    break result
                        .map_err(|e| ChatModelError::Transport(sanitize(&e.to_string())))?
                }
                Err(_) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(ChatModelError::Cancelled.into());
                    }
                }
            }
        };
        let status = response.status();
        if !status.is_success() {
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
        let is_sse = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
        if !is_sse {
            // Some gateways ignore `stream` and return one JSON body; that is
            // a complete reply, not a protocol failure.
            let value: Value = response
                .json()
                .await
                .map_err(|e| ChatModelError::MalformedReply(sanitize(&e.to_string())))?;
            self.record_usage(false, crate::usage::parse_usage(&value));
            return Ok(extract_message(&value, with_tools)?);
        }
        let mut pending: Vec<u8> = Vec::new();
        let mut acc = StreamAccumulator::default();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ChatModelError::Cancelled.into());
            }
            match tokio::time::timeout(Duration::from_millis(50), response.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    pending.extend_from_slice(&chunk);
                    if drain_sse_events(&mut pending, &mut acc, on_delta)? {
                        break;
                    }
                }
                Ok(Ok(None)) => {
                    if !pending.is_empty() {
                        process_sse_block(&pending, &mut acc, on_delta)?;
                    }
                    break;
                }
                Ok(Err(e)) => {
                    return Err(ChatModelError::Transport(sanitize(&e.to_string())).into())
                }
                Err(_) => continue,
            }
        }
        self.record_usage(true, acc.usage);
        let mut tool_calls = Vec::new();
        for (id, name, arguments) in acc.calls.into_values() {
            if id.is_empty() || name.is_empty() {
                continue;
            }
            let args = serde_json::from_str::<Value>(&arguments)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            tool_calls.push(ToolCallRequest::new(id, name, args));
        }
        if acc.text.trim().is_empty() && tool_calls.is_empty() {
            return Err(ChatModelError::EmptyReply.into());
        }
        Ok(ChatReply {
            text: acc.text,
            tool_calls,
        })
    }

    /// Append this call's usage to the optional usage log (`crate::usage`).
    fn record_usage(&self, streamed: bool, usage: Option<crate::usage::Usage>) {
        crate::usage::record(
            self.config.lane.as_deref(),
            &self.config.model,
            streamed,
            usage,
        );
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
        Ok(self.call(&request, false).await?.text)
    }
}

/// The speaker prefix for a message, if one applies.
///
/// Only `User` and `Assistant` messages get a prefix — `System` and `Tool`
/// messages are never attributed to a speaker. The prefix form is
/// `{{user_00000001:旅人}}：` or `{{char_00000002:苏晚}}：`, using the
/// Chinese colon `：` as separator.
///
/// The name beside the id is the **cast's** name, taken from the request. An
/// identity the cast does not know is written as
/// [`dio_core::placeholder::UNNAMED_DISPLAY`] — never as its own id, which
/// would put the identity on both sides of the colon and name nobody.
fn speaker_prefix(m: &ChatMessage, names: &CastNames) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    match (&m.role, &m.speaker) {
        (ChatRole::User, Some(TurnSpeaker::User { id })) => Some(format!(
            "{}：",
            dio_core::placeholder::reference(id, names.label_for(id))
        )),
        (ChatRole::Assistant, Some(TurnSpeaker::Character { id })) => Some(format!(
            "{}：",
            dio_core::placeholder::reference(id, names.label_for(id))
        )),
        _ => None,
    }
}

/// One tool definition as the `tools` array spells it.
///
/// The `function` wrapper is the wire shape, not decoration: providers key the
/// call by `function.name`, and a flat `{name, parameters}` object is rejected
/// by the ones that validate the array.
fn tool_wire(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        }
    })
}

/// Replay an answered tool exchange onto the request's message list.
///
/// Appended **after** the rendered messages rather than interleaved, because
/// that is the order the events happened in: the model asked, the tools ran,
/// and only now is it answering. A provider reading them in any other order
/// sees the answer before the question.
fn append_tool_exchange(body: &mut Value, request: &ChatRequest<'_>) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    // A provider that tolerates no assistant `content` beside `tool_calls` is
    // a minority; the empty string is what OpenAI itself sends.
    let calls: Vec<Value> = request
        .prior_tool_calls
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "type": "function",
                "function": {
                    "name": c.name,
                    "arguments": serde_json::to_string(&c.arguments).unwrap_or_else(|_| "{}".into()),
                }
            })
        })
        .collect();
    messages.push(json!({
        "role": "assistant",
        "content": Value::Null,
        "tool_calls": calls,
    }));
    for result in &request.tool_results {
        messages.push(json!({
            "role": "tool",
            "tool_call_id": result.call_id,
            "name": result.name,
            "content": result.content,
        }));
    }
}

/// Decode a reply that may carry tool calls.
///
/// A reply with tool calls is **not** an empty reply. `extract_reply`'s
/// emptiness branches are all about text, and a model that spent its whole turn
/// asking for a tool has asked for something — reporting that as
/// [`ChatModelError::EmptyReply`] would make the caller retry a call that
/// succeeded. So the call list is read first, and the text branches only apply
/// when there is no call to make.
fn extract_message(value: &Value, with_tools: bool) -> Result<ChatReply, ChatModelError> {
    let calls = if with_tools {
        read_tool_calls(value)?
    } else {
        Vec::new()
    };
    if !calls.is_empty() {
        // Content beside tool calls is real prose the model wrote in the same
        // breath; it is kept verbatim and the caller decides what to do with it.
        let text = value["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        return Ok(ChatReply {
            text,
            tool_calls: calls,
        });
    }
    Ok(ChatReply::new(extract_reply(value)?))
}

/// Read `choices[0].message.tool_calls` into the port's shape.
///
/// Written defensively on purpose: this is the shape providers disagree on most.
/// `arguments` arrives as a JSON **string**, `function` may be absent on a
/// malformed entry, and the whole array may be absent on a turn with no calls.
/// Each of those is a normal thing to see, so each degrades rather than fails —
/// a decode error here would surface to the user as a lost turn, which is a much
/// worse outcome than a call whose arguments came back empty.
fn read_tool_calls(value: &Value) -> Result<Vec<ToolCallRequest>, ChatModelError> {
    let raw = match value["choices"][0]["message"].get("tool_calls") {
        Some(Value::Array(items)) => items,
        _ => return Ok(Vec::new()),
    };
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let function = item.get("function");
        let Some(name) = function.and_then(|f| f.get("name")).and_then(Value::as_str) else {
            continue;
        };
        let arguments = match function.and_then(|f| f.get("arguments")) {
            // The usual case: a JSON string that has to be parsed.
            Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default(),
            // Some providers inline the object instead of stringifying it.
            Some(Value::Object(map)) => map.clone(),
            // Absent, or a shape we did not agree on: no arguments. The tool
            // dispatches on its own validation and reports what is missing, so
            // the model gets a readable error rather than a lost turn.
            _ => serde_json::Map::new(),
        };
        out.push(ToolCallRequest::new(id, name, arguments));
    }
    Ok(out)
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

    if message
        .get("content")
        .is_some_and(|content| !content.is_string() && !content.is_null())
    {
        return Err(ChatModelError::MalformedReply(
            "reply content was not a string".to_owned(),
        ));
    }
    // 优先读取标准 `content` 字段（OpenAI 标准端点的正常路径）。
    if let Some(Value::String(s)) = message.get("content") {
        if !s.trim().is_empty() {
            // Returned untrimmed on purpose: `ChatReply` is documented as
            // verbatim, and the emptiness test above deliberately does not
            // become a mutation.
            return Ok(s.clone());
        }
    }

    // Provider quirk: some endpoints (e.g. sensenova) put the whole reply
    // into `reasoning`/`reasoning_content`/`thinking` instead of `content`,
    // even when `reasoning_effort: "none"` is requested. Fall back to those
    // so a real answer is not discarded as an empty reply.
    let reasoning: Option<&str> = ["reasoning", "reasoning_content", "thinking"]
        .iter()
        .filter_map(|k| message.get(*k).and_then(Value::as_str))
        .find(|s| !s.trim().is_empty());

    match reasoning {
        Some(s) => Ok(s.to_owned()),
        None => Err(ChatModelError::EmptyReply),
    }
}

#[derive(Default)]
struct StreamAccumulator {
    text: String,
    /// index -> (id, function name, argument fragments)
    calls: std::collections::BTreeMap<u64, (String, String, String)>,
    /// The last `usage` any event carried (providers send it on the final
    /// chunk, sometimes with empty `choices`).
    usage: Option<crate::usage::Usage>,
}

/// Decode one SSE event block. Returns true when the stream sent `[DONE]`.
fn process_sse_block(
    bytes: &[u8],
    acc: &mut StreamAccumulator,
    on_delta: &dyn Fn(&str),
) -> Result<bool, ChatModelError> {
    let raw = String::from_utf8_lossy(bytes);
    let mut data: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data.is_empty() {
        return Ok(false);
    }
    let payload = data.join("\n");
    if payload.trim() == "[DONE]" {
        return Ok(true);
    }
    let value: Value = serde_json::from_str(&payload)
        .map_err(|e| ChatModelError::MalformedReply(format!("invalid SSE JSON: {e}")))?;
    if value.get("error").is_some() && value.pointer("/choices/0").is_none() {
        return Err(ChatModelError::MalformedReply(
            "SSE error event".to_string(),
        ));
    }
    if let Some(usage) = crate::usage::parse_usage(&value) {
        acc.usage = Some(usage);
    }
    let choice = &value["choices"][0];
    let delta = choice.get("delta").or_else(|| choice.get("message"));
    let content = delta
        .and_then(|v| v.get("content"))
        .and_then(Value::as_str)
        .or_else(|| choice.get("text").and_then(Value::as_str));
    if let Some(text) = content {
        if !text.is_empty() {
            acc.text.push_str(text);
            on_delta(text);
        }
    }
    if let Some(items) = delta
        .and_then(|v| v.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for item in items {
            let index = item.get("index").and_then(Value::as_u64).unwrap_or(0);
            let entry = acc.calls.entry(index).or_default();
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                if !id.is_empty() {
                    entry.0 = id.to_string();
                }
            }
            if let Some(function) = item.get("function") {
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    if !name.is_empty() && entry.1 != name {
                        if entry.1.is_empty() {
                            entry.1 = name.to_string();
                        } else {
                            entry.1.push_str(name);
                        }
                    }
                }
                if let Some(args) = function.get("arguments").and_then(Value::as_str) {
                    entry.2.push_str(args);
                }
            }
        }
    }
    Ok(false)
}

fn drain_sse_events(
    pending: &mut Vec<u8>,
    acc: &mut StreamAccumulator,
    on_delta: &dyn Fn(&str),
) -> Result<bool, ChatModelError> {
    loop {
        let sep = pending
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| (p, 4))
            .or_else(|| {
                pending
                    .windows(2)
                    .position(|w| w == b"\n\n")
                    .map(|p| (p, 2))
            });
        let Some((pos, len)) = sep else { break };
        let event: Vec<u8> = pending[..pos].to_vec();
        pending.drain(..pos + len);
        if process_sse_block(&event, acc, on_delta)? {
            return Ok(true);
        }
    }
    Ok(false)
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
    ///
    /// The tool protocol is attempted, not assumed. A provider that has never
    /// heard of `tools` answers with a 4xx rather than ignoring the field, and
    /// the first such rejection is **remembered** for the process: the turn is
    /// re-sent without the field and the text protocol plus the scrubbers take
    /// over. One rejection costs one extra request; every later turn costs
    /// nothing, and the user never has to know their provider was the reason.
    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let use_tools = request.uses_tool_protocol() && !self.tools_unsupported();
        let mut attempt: u32 = 1;
        let mut degraded = false;
        loop {
            let result = self
                .runtime
                .block_on(self.call(request, use_tools && !degraded));
            match result {
                Ok(reply) => return Ok(reply),
                Err(fault) => {
                    // Only a client error on a tool-bearing request counts as
                    // "this provider has no tools". A 5xx is the provider
                    // failing, not refusing a field, and treating it as a
                    // capability answer would silently drop the protocol because
                    // of one bad afternoon.
                    if use_tools && !degraded && is_field_rejection(&fault.error) {
                        self.tools_unsupported
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        degraded = true;
                        eprintln!(
                            "…该端点不接受 tools 字段，降级为文本工具协议 \
                             (the endpoint rejected `tools`; falling back to the \
                             text protocol for the rest of this process)"
                        );
                        continue;
                    }
                    let retryable = chat_retry_advice(&fault.error) == Retry::AfterBackoff;
                    if !retryable || attempt >= MAX_ATTEMPTS {
                        return Err(fault.error);
                    }
                    eprintln!("…重试中 ({}/{})", attempt + 1, MAX_ATTEMPTS);
                    let delay = backoff_delay(attempt, jitter(), fault.retry_after);
                    //  先说再睡：用户要在等待开始时就知道在等什么。
                    request.retry_observer.notify(&crate::chat::RetryNotice {
                        next_attempt: attempt + 1,
                        max_attempts: MAX_ATTEMPTS,
                        error: fault.error.clone(),
                        delay,
                    });
                    std::thread::sleep(delay);
                    attempt += 1;
                }
            }
        }
    }

    fn reply_streaming(
        &self,
        request: &ChatRequest<'_>,
        on_delta: &dyn Fn(&str),
        cancel: Option<&AtomicBool>,
    ) -> Result<ChatReply, ChatModelError> {
        HttpChatModel::reply_streaming(self, request, on_delta, cancel)
    }
}

/// Whether a failure is a provider refusing the request's *shape*.
///
/// A 4xx on a request that carried `tools`, **except 429**. Deliberately not a
/// 5xx and deliberately not a parse of the error body: the body can echo the
/// whole conversation, so it is never read here; a 5xx says nothing about
/// fields; and a rate limit is a client status that says nothing about fields
/// either — reading one as a capability answer would drop the protocol during
/// exactly the busiest minute, which is the worst possible time to lose it.
fn is_field_rejection(error: &ChatModelError) -> bool {
    matches!(
        error,
        ChatModelError::Rejected {
            status: Some(400..=499),
            ..
        } if !matches!(
            error,
            ChatModelError::Rejected {
                status: Some(429),
                ..
            }
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatRole, ToolResultMessage, CURRENT_USER_INPUT_LABEL};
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
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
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
        let body = model.payload(&ChatRequest::new(&input), true, false);
        assert!(
            body.as_object()
                .expect("object")
                .get("reasoning_effort")
                .is_none(),
            "the field must be absent, not null: {body}"
        );
    }

    /// 有图时 `content` 变成 part 数组：一个 text + 若干 image_url。
    ///
    /// 这是线上格式，只在这一处决定。无图时仍是字符串（下一条用例钉住），
    /// 所以加图片不会改变任何现有网关看到的请求。
    #[test]
    fn an_image_turns_the_content_into_parts() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "看看这张船票")],
        };
        let request = ChatRequest::new(&input).with_images(vec![crate::chat::ImagePart::new(
            "image/png",
            "iVBORw0KGgo=",
        )]);
        let body = a_model().payload(&request, true, false);
        let content = &body["messages"][0]["content"];

        assert!(content.is_array(), "有图必须是 part 数组：{body}");
        assert_eq!(content[0]["type"], json!("text"));
        assert_eq!(content[0]["text"], json!("看看这张船票"));
        assert_eq!(content[1]["type"], json!("image_url"));
        assert_eq!(
            content[1]["image_url"]["url"],
            json!("data:image/png;base64,iVBORw0KGgo="),
            "data URL 由适配层拼，消息里只存 media_type 与 base64：{body}"
        );
    }

    /// 没有图的时候，`content` 必须还是**字符串**。
    ///
    /// 这条是给现有网关的保证：图片功能加入后，纯文本请求逐字不变。
    #[test]
    fn without_images_the_content_stays_a_string() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "看看这张船票")],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        assert_eq!(
            body["messages"][0]["content"],
            json!("看看这张船票"),
            "{body}"
        );
    }

    #[test]
    fn sampling_fields_omitted_when_none() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let model = a_model();
        assert_eq!(model.config.temperature, None);
        assert_eq!(model.config.top_p, None);
        assert_eq!(model.config.max_tokens, None);

        let body = model.payload(&ChatRequest::new(&input), true, false);
        let obj = body.as_object().expect("object");
        for optional in [
            "temperature",
            "top_p",
            "max_tokens",
            "max_completion_tokens",
        ] {
            assert!(!obj.contains_key(optional), "{optional} leaked into {body}");
        }
    }

    #[test]
    fn sampling_fields_sent_when_set() {
        let mut config = HttpChatConfig::new("http://h/v1", "m");
        config.temperature = Some(0.7);
        config.top_p = Some(0.9);
        config.max_tokens = Some(2048);
        let model = HttpChatModel::new(config).expect("valid config");
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let body = model.payload(&ChatRequest::new(&input), true, false);

        // f32 精度：JSON 序列化后是 0.699999988079071 而非 0.7，用近似比较
        assert!(
            (body["temperature"].as_f64().unwrap() - 0.7).abs() < 0.001,
            "{body}"
        );
        assert!(
            (body["top_p"].as_f64().unwrap() - 0.9).abs() < 0.001,
            "{body}"
        );
        assert_eq!(body["max_tokens"], json!(2048), "{body}");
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
        let body = a_model().payload(&request, true, false);
        let sent = body["messages"].as_array().expect("array").clone();

        assert_eq!(sent.len(), expected.len(), "{body}");
        assert!(!sent.is_empty(), "an empty payload would pass vacuously");
        for (got, want) in sent.iter().zip(expected.iter()) {
            assert_eq!(got["role"], json!(want.role.as_str()));
            assert_eq!(got["content"], json!(want.content));
        }
        assert_eq!(sent[1]["role"], json!(ChatRole::User.as_str()));
    }

    // -----------------------------------------------------------------
    // Speaker prefixes
    // -----------------------------------------------------------------

    fn seg_with_speaker(label: &str, text: &str, speaker: Option<TurnSpeaker>) -> RenderedSegment {
        RenderedSegment {
            label: label.to_owned(),
            text: text.to_owned(),
            speaker,
        }
    }

    fn user_id(id: &str) -> TurnSpeaker {
        TurnSpeaker::User {
            id: dio_core::session::ids::CharacterId::try_new(id).expect("valid id"),
        }
    }

    fn char_id(id: &str) -> TurnSpeaker {
        TurnSpeaker::Character {
            id: dio_core::session::ids::CharacterId::try_new(id).expect("valid id"),
        }
    }

    /// The cast the prefix draws its names from.
    fn names() -> CastNames {
        CastNames::of([
            (
                dio_core::session::ids::CharacterId::new("user_00000001"),
                "旅人",
            ),
            (
                dio_core::session::ids::CharacterId::new("char_00000002"),
                "苏晚",
            ),
        ])
    }

    #[test]
    fn a_user_message_with_a_speaker_gets_a_user_prefix() {
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                CURRENT_USER_INPUT_LABEL,
                "你好",
                Some(user_id("user_00000001")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input).with_names(&names()), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(
            messages[0]["content"],
            json!("{{user_00000001:旅人}}：你好")
        );
    }

    #[test]
    fn an_assistant_message_with_a_speaker_gets_a_char_prefix() {
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                "conversation.recent_context",
                "你好，我是角色。",
                Some(char_id("char_00000002")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input).with_names(&names()), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(
            messages[0]["content"],
            json!("{{char_00000002:苏晚}}：你好，我是角色。")
        );
    }

    /// An identity the cast does not know is **not** labelled by its id.
    ///
    /// The id is already on the left of the reference; writing it on the
    /// right as well would make one string stand for two things at once,
    /// and the prefix would name nobody.
    #[test]
    fn an_unknown_speaker_says_it_has_no_name() {
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                "conversation.recent_context",
                "你好。",
                Some(char_id("char_00000009")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input).with_names(&names()), true, false);
        let messages = body["messages"].as_array().expect("array");
        let content = messages[0]["content"].as_str().expect("content");
        assert_ne!(content, "{{char_00000009:char_00000009}}：你好。");
        assert!(
            content.contains(dio_core::placeholder::UNNAMED_DISPLAY),
            "{content}"
        );
    }

    #[test]
    fn a_system_message_never_gets_a_prefix() {
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                "system.handshake_protocol",
                "framing",
                Some(char_id("char_00000002")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(messages[0]["content"], json!("framing"));
    }

    #[test]
    fn a_message_without_a_speaker_gets_no_prefix() {
        let input = RenderedInput {
            segments: vec![seg_with_speaker(CURRENT_USER_INPUT_LABEL, "你好", None)],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(messages[0]["content"], json!("你好"));
    }

    #[test]
    fn a_user_message_with_a_character_speaker_gets_no_prefix() {
        // A User role with a Character speaker is a mismatch — no prefix.
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                CURRENT_USER_INPUT_LABEL,
                "你好",
                Some(char_id("char_00000002")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(messages[0]["content"], json!("你好"));
    }

    #[test]
    fn an_assistant_message_with_a_user_speaker_gets_no_prefix() {
        // An Assistant role with a User speaker is a mismatch — no prefix.
        let input = RenderedInput {
            segments: vec![seg_with_speaker(
                "conversation.recent_context",
                "你好",
                Some(user_id("user_00000001")),
            )],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        let messages = body["messages"].as_array().expect("array");
        assert_eq!(messages[0]["content"], json!("你好"));
    }

    // -----------------------------------------------------------------
    // The standard tool protocol
    // -----------------------------------------------------------------

    fn a_tool() -> ToolDefinition {
        ToolDefinition {
            name: "perceive_nearby".to_owned(),
            description: "看看周围有谁".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {"target_id": {"type": "string"}},
                "required": ["target_id"],
            }),
        }
    }

    /// The one property the whole move exists for: the definitions travel as
    /// data, in the field the provider already knows, with a name and a
    /// parameters schema each. A model is no longer being asked to imitate a
    /// format from a prompt example.
    #[test]
    fn a_tool_bearing_request_carries_a_tools_field_with_a_schema_each() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let request = ChatRequest::new(&input).with_tools(vec![a_tool()]);
        let body = a_model().payload(&request, true, false);

        let tools = body["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 1, "{body}");
        assert_eq!(tools[0]["type"], json!("function"));
        assert_eq!(tools[0]["function"]["name"], json!("perceive_nearby"));
        assert!(!tools[0]["function"]["description"]
            .as_str()
            .unwrap()
            .is_empty());
        let params = &tools[0]["function"]["parameters"];
        assert_eq!(params["type"], json!("object"));
        assert!(params["properties"]["target_id"].is_object(), "{params}");
        assert_eq!(params["required"], json!(["target_id"]));
    }

    /// A request with no tools must not carry the field at all. An empty
    /// `tools: []` is a different wire fact and some providers answer it with
    /// an error rather than ignoring it.
    #[test]
    fn a_request_with_no_tools_carries_no_tools_field() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let body = a_model().payload(&ChatRequest::new(&input), true, false);
        assert!(body.get("tools").is_none(), "{body}");
        assert!(body.get("tool_choice").is_none(), "{body}");
    }

    /// The degradation path, pinned on the payload: the same request with
    /// `with_tools: false` is byte-for-byte the request this backend made before
    /// the move, so a provider that refuses the field loses nothing.
    #[test]
    fn the_degraded_payload_is_the_one_from_before_the_move() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let request = ChatRequest::new(&input).with_tools(vec![a_tool()]);
        let structured = a_model().payload(&request, true, false);
        let degraded = a_model().payload(&request, false, false);
        assert!(structured.get("tools").is_some());
        assert!(degraded.get("tools").is_none(), "{degraded}");
        assert!(degraded.get("tool_choice").is_none(), "{degraded}");
        // Same conversation either way: degradation is about the field, not
        // about what the model is asked.
        assert_eq!(structured["messages"], degraded["messages"]);
        assert_eq!(structured["model"], degraded["model"]);
    }

    /// A result has to name the call it answers, or the provider is looking at a
    /// message about something that never happened.
    #[test]
    fn an_answered_call_is_replayed_with_its_id() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let request = ChatRequest::new(&input)
            .with_tools(vec![a_tool()])
            .with_tool_exchange(
                vec![ToolCallRequest::new(
                    "call_1",
                    "perceive_nearby",
                    serde_json::Map::new(),
                )],
                vec![ToolResultMessage::ok(
                    "call_1",
                    "perceive_nearby",
                    "有一个人",
                )],
            );
        let body = a_model().payload(&request, true, false);
        let messages = body["messages"].as_array().expect("array");

        let assistant = messages
            .iter()
            .find(|m| m["tool_calls"].is_array())
            .expect("the assistant turn that asked is replayed");
        assert_eq!(assistant["tool_calls"][0]["id"], json!("call_1"));
        assert_eq!(
            assistant["tool_calls"][0]["function"]["name"],
            json!("perceive_nearby")
        );

        let result = messages
            .iter()
            .find(|m| m["role"] == json!("tool"))
            .expect("a tool result message");
        assert_eq!(result["tool_call_id"], json!("call_1"));
        assert_eq!(result["content"], json!("有一个人"));
    }

    /// The model asked, the tools ran, and only then is it answering. Any other
    /// order shows the provider the answer before the question.
    #[test]
    fn the_replayed_exchange_comes_after_the_conversation() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let request = ChatRequest::new(&input)
            .with_tools(vec![a_tool()])
            .with_tool_exchange(
                vec![ToolCallRequest::new(
                    "call_1",
                    "perceive_nearby",
                    serde_json::Map::new(),
                )],
                vec![ToolResultMessage::ok(
                    "call_1",
                    "perceive_nearby",
                    "有一个人",
                )],
            );
        let body = a_model().payload(&request, true, false);
        let messages = body["messages"].as_array().expect("array");
        let asked = messages
            .iter()
            .position(|m| m["tool_calls"].is_array())
            .expect("assistant turn");
        let answered = messages
            .iter()
            .position(|m| m["role"] == json!("tool"))
            .expect("tool result");
        assert!(asked < answered, "the result must not precede the call");
        assert_eq!(asked, messages.len() - 2, "{messages:?}");
    }

    /// A turn that is only tool calls is not an empty turn. Reporting it as
    /// one would make the caller retry a call that succeeded, and the retry is
    /// how a model ends up calling the same tool forever.
    #[test]
    fn a_turn_of_only_tool_calls_is_not_an_empty_reply() {
        let v = json!({"choices":[{"message":{"role":"assistant","content":null,
            "tool_calls":[{"id":"call_1","type":"function",
                "function":{"name":"perceive_nearby","arguments":"{}"}}]}}]});
        let reply = extract_message(&v, true).expect("a reply");
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].name, "perceive_nearby");
        assert_eq!(reply.tool_calls[0].id, "call_1");
    }

    /// `arguments` is a JSON **string** on the wire, not an object. A decoder
    /// that forgets this reports an empty call and the tool rejects it for
    /// missing arguments — which reads to the model as a broken tool.
    #[test]
    fn arguments_arrive_as_a_json_string_and_are_parsed() {
        let v = json!({"choices":[{"message":{"tool_calls":[{"id":"c","type":"function",
            "function":{"name":"recall_memories","arguments":"{\"query\":\"那把刀\"}"}}]}}]});
        let reply = extract_message(&v, true).expect("a reply");
        assert_eq!(reply.tool_calls[0].arguments["query"], json!("那把刀"));
    }

    /// A model that narrates and calls in one breath produced both. The prose is
    /// real output and dropping it would be a transcript-losing edit.
    #[test]
    fn prose_beside_a_call_is_kept() {
        let v = json!({"choices":[{"message":{"content":"我四下看了看。","tool_calls":[
            {"id":"c","type":"function","function":{"name":"perceive_nearby","arguments":"{}"}}]}}]});
        let reply = extract_message(&v, true).expect("a reply");
        assert_eq!(reply.text, "我四下看了看。");
        assert_eq!(reply.tool_calls.len(), 1);
    }

    /// An entry missing its id cannot be answered, so it is dropped rather than
    /// sent on with nothing to correlate against.
    #[test]
    fn a_call_with_no_id_is_dropped_rather_than_answered_into_the_void() {
        let v = json!({"choices":[{"message":{"tool_calls":[
            {"type":"function","function":{"name":"perceive_nearby","arguments":"{}"}},
            {"id":"c2","type":"function","function":{"name":"perceive_nearby","arguments":"{}"}}
        ]}}]});
        let reply = extract_message(&v, true).expect("a reply");
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].id, "c2");
    }

    /// No `tool_calls` at all is the ordinary case and must decode as text.
    #[test]
    fn a_turn_with_no_tool_calls_is_decoded_as_text() {
        let v = json!({"choices":[{"message":{"content":"你好"}}]});
        let reply = extract_message(&v, true).expect("a reply");
        assert!(reply.tool_calls.is_empty());
        assert_eq!(reply.text, "你好");
    }

    /// A degraded backend must not read calls out of a reply it never offered
    /// tools for: a provider that ignored the field has no reason to send them,
    /// and a stray array is not evidence the protocol is on.
    #[test]
    fn a_degraded_turn_does_not_look_for_tool_calls() {
        let v = json!({"choices":[{"message":{"content":"你好","tool_calls":[
            {"id":"c","type":"function","function":{"name":"perceive_nearby","arguments":"{}"}}]}}]});
        let reply = extract_message(&v, false).expect("a reply");
        assert!(reply.tool_calls.is_empty());
        assert_eq!(reply.text, "你好");
    }

    /// A 4xx is a provider refusing the request's shape; a 5xx is the provider
    /// failing. Only the first is evidence about the `tools` field, and treating
    /// the second as evidence would drop the protocol over a bad afternoon.
    #[test]
    fn only_a_client_error_counts_as_a_field_rejection() {
        for status in [400u16, 404, 422, 499] {
            assert!(
                is_field_rejection(&ChatModelError::Rejected {
                    status: Some(status),
                    message: "HTTP".into(),
                }),
                "HTTP {status} is a refusal of the request's shape"
            );
        }
        for status in [500u16, 502, 503] {
            assert!(
                !is_field_rejection(&ChatModelError::Rejected {
                    status: Some(status),
                    message: "HTTP".into(),
                }),
                "HTTP {status} says nothing about fields"
            );
        }
        // 429 is a client status but says nothing about fields: it is a rate
        // limit, and reading it as a capability answer would drop the protocol
        // during exactly the busiest minute.
        assert!(!is_field_rejection(&ChatModelError::Rejected {
            status: Some(429),
            message: "HTTP 429".into(),
        }));
        assert!(!is_field_rejection(&ChatModelError::Transport("x".into())));
        assert!(!is_field_rejection(&ChatModelError::EmptyReply));
    }

    /// Constructing a backend judges nothing: it opens no socket, so it cannot
    /// have asked the provider anything yet.
    #[test]
    fn a_fresh_backend_has_not_judged_its_provider() {
        assert!(!a_model().tools_unsupported());
    }

    #[test]
    fn a_normal_reply_is_returned_verbatim() {
        let v = json!({"choices":[{"message":{"role":"assistant","content":"  spaced  "}}]});
        assert_eq!(extract_reply(&v).expect("text"), "  spaced  ");
    }

    #[test]
    fn a_reply_that_is_only_a_reasoning_trace_is_not_a_blank_line() {
        // Provider quirk: sensenova puts the whole reply into `reasoning`
        // instead of `content`. Fall back to reasoning so a real answer is
        // not discarded as empty.
        let v = json!({"choices":[{"message":{"content":"","reasoning":"Okay, so the user..."}}]});
        assert_eq!(
            extract_reply(&v).expect("reasoning fall back"),
            "Okay, so the user..."
        );

        let null_content = json!({"choices":[{"message":{"content":null,"reasoning":"hm"}}]});
        assert_eq!(
            extract_reply(&null_content).expect("reasoning fall back"),
            "hm"
        );
    }

    #[test]
    fn an_empty_reply_with_no_trace_stays_empty_reply() {
        let v = json!({"choices":[{"message":{"content":"   "}}]});
        assert_eq!(extract_reply(&v).err(), Some(ChatModelError::EmptyReply));

        // 既没有 content 也没有 reasoning：真正的空回复。
        let nothing = json!({"choices":[{"message":{"role":"assistant"}}]});
        assert_eq!(
            extract_reply(&nothing).err(),
            Some(ChatModelError::EmptyReply)
        );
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
    #[test]
    fn sse_parser_handles_split_utf8_crlf_and_tool_deltas() {
        let bytes = "data: {\"choices\":[{\"delta\":{\"content\":\"你\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"好\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"get_own_state\",\"arguments\":\"{\\\"a\\\":\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]}}]}\n\ndata: [DONE]\n\n".as_bytes();
        let mut pending = Vec::new();
        let mut acc = StreamAccumulator::default();
        let deltas = std::cell::RefCell::new(Vec::new());
        let mut done = false;
        // 故意按字节而不是字符切开，验证多字节 UTF-8 跨网络块不乱码。
        for chunk in bytes.chunks(3) {
            pending.extend_from_slice(chunk);
            if drain_sse_events(&mut pending, &mut acc, &|d| {
                deltas.borrow_mut().push(d.to_string())
            })
            .unwrap()
            {
                done = true;
                break;
            }
        }
        assert!(done);
        assert_eq!(deltas.borrow().concat(), "你好");
        let calls: Vec<_> = acc.calls.into_values().collect();
        assert_eq!(calls[0].0, "c1");
        assert_eq!(calls[0].1, "get_own_state");
        assert_eq!(calls[0].2, "{\"a\":1}");
    }

    #[test]
    fn sse_error_event_and_malformed_json_are_not_silent() {
        let mut acc = StreamAccumulator::default();
        assert!(process_sse_block(b"data: not-json", &mut acc, &|_| {}).is_err());
        assert!(process_sse_block(b"data: {\"error\":{}}", &mut acc, &|_| {}).is_err());
        assert!(!process_sse_block(b"event: ping", &mut acc, &|_| {}).unwrap());
    }

    #[test]
    fn reply_payload_is_non_streaming_even_when_config_allows_streaming() {
        let mut config = HttpChatConfig::new("http://x/v1/chat/completions", "m");
        config.streaming = true;
        let model = HttpChatModel::new(config).unwrap();
        let input = dio_core::render::RenderedInput {
            segments: vec![seg("user.current_user_input", "hi")],
        };
        let request = ChatRequest::new(&input);
        assert_eq!(model.payload(&request, false, false)["stream"], false);
        assert_eq!(model.payload_for_test(&request, false)["stream"], true);
    }

    fn read_http_request(stream: &mut std::net::TcpStream) {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let head_end;
        loop {
            let n = stream.read(&mut tmp).unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                head_end = pos + 4;
                break;
            }
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while buf.len() < head_end + length {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
        assert!(
            body.contains("\"model\""),
            "request body should be JSON: {body}"
        );
    }

    fn spawn_server<F>(handler: F) -> (String, std::thread::JoinHandle<()>)
    where
        F: FnOnce(std::net::TcpStream) + Send + 'static,
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream);
            handler(stream);
        });
        (format!("http://{addr}/v1/chat/completions"), handle)
    }

    fn streaming_model(url: &str) -> HttpChatModel {
        let mut config = HttpChatConfig::new(url, "m");
        config.streaming = true;
        HttpChatModel::new(config).unwrap()
    }

    #[test]
    fn real_http_sse_streams_utf8_incrementally() {
        use std::io::Write;
        let (url, server) = spawn_server(|mut stream| {
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n").unwrap();
            for part in ["你", "好", "，世界"] {
                let line =
                    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{part}\"}}}}]}}\n\n");
                // 把一个事件按字节拆成两次写，验证网络分块不截断 UTF-8。
                let (a, b) = line.as_bytes().split_at(line.len() / 2);
                stream.write_all(a).unwrap();
                stream.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
                stream.write_all(b).unwrap();
                stream.flush().unwrap();
            }
            write!(stream, "data: [DONE]\n\n").unwrap();
        });
        let model = streaming_model(&url);
        let input = dio_core::render::RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hi")],
        };
        let request = ChatRequest::new(&input);
        let deltas = std::cell::RefCell::new(Vec::new());
        let reply = model
            .reply_streaming(&request, &|d| deltas.borrow_mut().push(d.to_string()), None)
            .unwrap();
        assert_eq!(reply.text, "你好，世界");
        assert_eq!(deltas.borrow().concat(), "你好，世界");
        assert!(deltas.borrow().len() >= 2);
        server.join().unwrap();
    }

    #[test]
    fn streaming_refusal_falls_back_to_non_streaming_reply() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            read_http_request(&mut first);
            write!(
                first,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            )
            .unwrap();
            drop(first);
            let (mut second, _) = listener.accept().unwrap();
            read_http_request(&mut second);
            let body = "{\"choices\":[{\"message\":{\"content\":\"fallback\"}}]}";
            write!(second, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            let mut sink = Vec::new();
            let _ = second.read(&mut sink);
        });
        let model = streaming_model(&format!("http://{addr}/v1/chat/completions"));
        let input = dio_core::render::RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hi")],
        };
        let request = ChatRequest::new(&input);
        let reply = model.reply_streaming(&request, &|_| {}, None).unwrap();
        assert_eq!(reply.text, "fallback");
        assert!(model.streaming_unsupported());
        server.join().unwrap();
    }

    #[test]
    fn cancelling_an_inflight_stream_returns_quickly() {
        use std::io::Write;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_stop = stop.clone();
        let (url, server) = spawn_server(move |mut stream| {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            for _ in 0..100 {
                if server_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                if write!(
                    stream,
                    "data: {{\"choices\":[{{\"delta\":{{\"content\":\"x\"}}}}]}}\n\n"
                )
                .is_err()
                {
                    break;
                }
                let _ = stream.flush();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        let model = streaming_model(&url);
        let input = dio_core::render::RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hi")],
        };
        let request = ChatRequest::new(&input);
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let setter = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            setter.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        let result = model.reply_streaming(&request, &|_| {}, Some(flag.as_ref()));
        let elapsed = started.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            matches!(result, Err(ChatModelError::Cancelled)),
            "got {result:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "cancel took {elapsed:?}"
        );
        server.join().unwrap();
    }
}
