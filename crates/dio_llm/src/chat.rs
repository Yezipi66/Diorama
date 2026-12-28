//! The conversation-side model seam: the port, the provider adapter, and their
//! types.
//!
//! # What was actually missing
//!
//! This module is **not** a second copy of [`crate::writer`]. The write port
//! judges one short body and returns a verdict; there was never a question of
//! how to lay that out on the wire. The conversation port has to answer a
//! question the tree has been deferring since B3b, in that module's own words:
//!
//! > Turning segments into a concrete provider payload (role mapping, message
//! > envelopes) is a later provider-adapter task.
//!
//! [`to_messages`] is that task. `dio_core::render` stops at a provider-neutral
//! [`RenderedInput`] — an ordered list of labelled segments — and deliberately
//! refuses to produce "a single prompt blob". Something has to turn that list
//! into messages, and this is the one place that does it.
//!
//! # Why the mapping is not allowed to be clever
//!
//! `dio_core::scope::ConversationScope` was reshaped from a flat blob into a
//! list of turns to obtain three properties, and two of them are this adapter's
//! to keep or lose:
//!
//! - **Real message boundaries**, so provider-side prefix caching can hit.
//!   Collapsing everything into one string would throw that away again.
//! - **User text kept out of the system message** — `scope.rs` names this an
//!   *injection surface*. So [`to_messages`] merges adjacent segments only when
//!   **both** map to [`ChatRole::System`]; nothing user-authored is ever
//!   appended to a system message. [`no_user_text_in_system`] states that as a
//!   checkable predicate rather than a comment.
//!
//! # Why an unknown label becomes System instead of being dropped
//!
//! The mapping is **total**. A label this adapter has never seen is emitted as
//! a system message, never skipped. Dropping it would be silent context loss —
//! precisely what `Compressibility::Forbidden` exists to make impossible, and
//! the Composer marks `system.handshake_protocol` and
//! `user.current_user_input` exactly that. An adapter that quietly discards a
//! segment defeats a guarantee the layer below it went to the trouble of
//! encoding in the type system.
//!
//! # Why this trait is synchronous
//!
//! Same reason as [`crate::writer`]: `dio_core` is sync throughout, and making
//! the port async would propagate a runtime up into the CLI. The async
//! containment line is drawn inside the networked backend.
//!
//! # Not here
//!
//! - **Streaming.** [`ChatModel::reply`] returns a whole reply. Streaming is an
//!   additive method on this same trait when it is wanted; it is deliberately
//!   not a second trait, which would fork every caller.
//! - **Prompt authoring.** The prompt is the Composer's product. This port
//!   receives it and must not edit, reorder, or re-rank it.

use std::fmt;

use dio_core::placeholder::CastNames;
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_core::scope::TurnSpeaker;

/// The cast a request carries when nobody filled one in.
///
/// A **lazily-built static**, so that [`ChatRequest::new`] can hand out a
/// borrow of it without every caller having to own a cast — and a static
/// rather than a `const` because a `BTreeMap` cannot be built at compile
/// time. It is empty on purpose: a request that names nobody is a request
/// whose speaker prefixes carry ids instead of names, which is degraded but
/// never invalid.
static EMPTY_NAMES: std::sync::OnceLock<CastNames> = std::sync::OnceLock::new();

/// The shared empty cast.
fn empty_names() -> &'static CastNames {
    EMPTY_NAMES.get_or_init(CastNames::empty)
}

/// The label the Composer gives the current user input segment.
///
/// Restated here rather than imported because it is a *wire* fact from this
/// adapter's side: the pairing is pinned by a golden-backed test, so if the
/// Composer ever renames the slot the test fails instead of this constant
/// silently mapping the user's own words to a system message.
pub const CURRENT_USER_INPUT_LABEL: &str = "user.current_user_input";

/// What joins two adjacent system segments merged into one message.
///
/// A blank line, because the segments are independent statements and running
/// them together with a single newline reads as one continued sentence.
pub const SEGMENT_JOIN: &str = "\n\n";

/// Which conversational role a message occupies on the wire.
///
/// The three roles every OpenAI-compatible provider agrees on. Provider-specific
/// extras (`tool`, `function`, `developer`) are absent on purpose: this enum is
/// the *neutral* vocabulary, and a backend that needs more should translate at
/// its own edge rather than widening what every caller has to match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChatRole {
    /// Instructions and world/character context. Not authored by the human.
    System,
    /// Authored by the human.
    User,
    /// Authored by a character, i.e. a previous model turn.
    Assistant,
}

impl ChatRole {
    /// The role name as OpenAI-compatible providers spell it.
    pub const fn as_str(self) -> &'static str {
        match self {
            ChatRole::System => "system",
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        }
    }
}

impl fmt::Display for ChatRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一张随消息发出的图片。
///
/// 只带编码后的内容，不带文件路径：`dio_llm` 不认识磁盘，读文件与编码是调用方
/// 的事。base64 也由调用方完成 —— 那个 crate 里没有 base64 依赖，为了两张图
/// 拉一个依赖不值得。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePart {
    /// MIME 类型，如 `image/png`、`image/jpeg`。
    pub media_type: String,
    /// base64 编码后的内容，**不含** `data:` 前缀 —— 前缀由适配层按各家的格式拼。
    pub data_base64: String,
}

impl ImagePart {
    /// A picture the message carries.
    pub fn new(media_type: impl Into<String>, data_base64: impl Into<String>) -> Self {
        Self {
            media_type: media_type.into(),
            data_base64: data_base64.into(),
        }
    }
}

/// One message in the payload handed to a conversation backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    /// Who this message is attributed to.
    pub role: ChatRole,
    /// The text, verbatim from the rendered segments it came from.
    pub content: String,
    /// 这条消息附带的图片；空表示纯文本。
    ///
    /// 与 `content` 并列而不是把 content 改成 part 数组：文本那条路径（组装、
    /// 合并、所有现有测试）逐字不变，图只是在发送前拼上去。
    pub images: Vec<ImagePart>,
    /// Who actually spoke this message, when the render carried that fact.
    ///
    /// `None` means the segment had no speaker — framing, world canon, or a
    /// user input the Composer did not attribute. The role is still correct
    /// (derived from the label), but the *speaker* is unknown, and a backend
    /// that wants to distinguish "the human" from "a character" needs to know
    /// the difference.
    pub speaker: Option<TurnSpeaker>,
}

impl ChatMessage {
    /// A message with the given role, content, and speaker.
    pub fn new(role: ChatRole, content: impl Into<String>, speaker: Option<TurnSpeaker>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
            speaker,
        }
    }

    /// 挂上图片。空列表等于没调用 —— 适配层据此决定 content 是字符串还是数组。
    #[must_use]
    pub fn with_images(mut self, images: Vec<ImagePart>) -> Self {
        self.images = images;
        self
    }
}

/// The wire role one rendered segment maps to.
///
/// Exhaustive over [`TurnSpeaker`] on purpose. `TurnSpeaker` is not
/// `#[non_exhaustive]`, so a new speaker kind — a Director, a second human —
/// becomes a compile error at this line, forcing somebody to decide how it is
/// attributed instead of letting it inherit `System` by default.
pub fn role_for(segment: &RenderedSegment) -> ChatRole {
    match &segment.speaker {
        // Attribution carried beside the text wins over anything the label says:
        // it is the only field that records who actually spoke.
        Some(TurnSpeaker::User { .. }) => ChatRole::User,
        Some(TurnSpeaker::Character { .. }) => ChatRole::Assistant,
        None if segment.label == CURRENT_USER_INPUT_LABEL => ChatRole::User,
        None => ChatRole::System,
    }
}

/// Turn the Composer's provider-neutral render into a message list.
///
/// Pure and total: every segment reaches the output, order is preserved, and
/// text is copied verbatim. No label, speaker name, or separator is injected
/// into the content — B3b copies text verbatim and so does this.
///
/// Adjacent segments are merged **only** when both map to [`ChatRole::System`].
/// The merge is what keeps a dozen framing segments from becoming a dozen
/// system messages (which some providers reject outright); restricting it to
/// System–System is what keeps user-authored text out of the system message.
#[must_use]
pub fn to_messages(input: &RenderedInput) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(input.segments.len());
    for segment in &input.segments {
        let role = role_for(segment);

        // Decided against an immutable borrow first, and taken as a mutable one
        // only after. `match out.last_mut() { .. , _ => out.push(..) }` reads
        // better and does not compile: the scrutinee's mutable borrow spans the
        // whole match, so the fallback arm is a second borrow.
        let extends_previous = role == ChatRole::System
            && matches!(out.last(), Some(last) if last.role == ChatRole::System);

        if !extends_previous {
            out.push(ChatMessage::new(
                role,
                segment.text.clone(),
                segment.speaker.clone(),
            ));
            continue;
        }
        if let Some(last) = out.last_mut() {
            last.content.push_str(SEGMENT_JOIN);
            last.content.push_str(&segment.text);
        }
    }
    out
}

/// 把排在最后一条 user 消息**之后**的 system 消息挪到它前面。
///
/// 组装表把生成策略（170）、工具清单（180）、开口前自查（185）排在玩家那句话
/// 之后，本意是「离生成位最近」。可落到线上，就是对话以一条 system 收尾：
/// 2026-12-08 安卓现场，sensenova 系的小模型读完这条尾巴后没有接玩家的话，
/// 而是把提示词复述成了台词（「先读自己的卡，再行动……」「现在请你作为米迦勒
/// 做出回应。注意规则……」）。不少 OpenAI 兼容端点对「user 之后再来 system」
/// 的处理本来就不一致：有的拼到开头，有的当成 user，有的直接让模型续写提示。
///
/// 挪到玩家那句话**紧前面**，这几段仍然是模型读到的最后一段说明，而对话以
/// 玩家的话结束 —— 模型要做的是回应它，而不是续写一份提示。
///
/// 只动 `messages()`（发给后端的那份），不动 [`to_messages`]：后者是 Composer
/// 渲染结果的逐段映射，顺序与表一致，测试和 dump 都按表读它。
/// 只在最后一条 user 之后**全是** system 时才挪；没有 user 消息就原样返回。
#[must_use]
pub fn hoist_trailing_system(mut messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let Some(last_user) = messages.iter().rposition(|m| m.role == ChatRole::User) else {
        return messages;
    };
    let tail = &messages[last_user + 1..];
    if tail.is_empty() || tail.iter().any(|m| m.role != ChatRole::System) {
        return messages;
    }
    let trailing: Vec<ChatMessage> = messages.drain(last_user + 1..).collect();
    let joined = trailing
        .into_iter()
        .map(|m| m.content)
        .collect::<Vec<_>>()
        .join(SEGMENT_JOIN);
    if last_user > 0 && messages[last_user - 1].role == ChatRole::System {
        let previous = &mut messages[last_user - 1];
        previous.content.push_str(SEGMENT_JOIN);
        previous.content.push_str(&joined);
    } else {
        messages.insert(last_user, ChatMessage::new(ChatRole::System, joined, None));
    }
    messages
}

/// Whether no user-authored segment ended up inside a system message.
///
/// The property `dio_core::scope` calls an *injection surface* if violated,
/// written as something a test can assert rather than a comment somebody has to
/// remember. Returns `true` when the mapping is safe.
#[must_use]
pub fn no_user_text_in_system(input: &RenderedInput) -> bool {
    let messages = to_messages(input);
    input
        .segments
        .iter()
        .filter(|s| role_for(s) == ChatRole::User)
        .all(|s| {
            !messages
                .iter()
                .any(|m| m.role == ChatRole::System && m.content.contains(&s.text))
        })
}

/// Machine-checkable identity of a conversation backend.
///
/// Deliberately narrower than [`crate::writer::WriteModelMetadata`], which also
/// carries `prompt_version` and `vocab_version`. A conversation backend owns
/// neither: the prompt is the Composer's product and there is no closed
/// vocabulary on this side. Carrying the fields anyway would invite somebody to
/// fill them in, and a version number that describes nothing is worse than an
/// absent one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatModelMetadata {
    /// Provider family, e.g. `"stub"`, `"openai-compatible"`.
    pub provider: String,
    /// Model identifier as the provider names it.
    pub model: String,
}

/// One tool the model may call, in the provider-neutral shape.
///
/// Deliberately a **JSON-Schema** description rather than a bespoke
/// parameter enum. The point of moving to the standard protocol is that the
/// model is handed a schema it has already been trained on; a schema invented
/// here is one more dialect to translate, which is the exact class of problem
/// the move is meant to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDefinition {
    /// The name the model calls it by.
    pub name: String,
    /// What it does, in the model's own reading.
    pub description: String,
    /// JSON Schema for the arguments object.
    pub parameters: serde_json::Value,
}

/// One tool call the model made, as the provider reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRequest {
    /// The provider's id for this call, echoed back with the result.
    ///
    /// Not optional: a provider that omits it cannot correlate a result with
    /// its call, and a call whose result cannot be correlated is a call the
    /// model will simply make again.
    pub id: String,
    /// Which tool.
    pub name: String,
    /// The arguments object. Providers send this as a JSON *string*; it is
    /// parsed here so no caller has to.
    pub arguments: serde_json::Map<String, serde_json::Value>,
}

impl ToolCallRequest {
    /// A call with the given id, name and arguments.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            arguments,
        }
    }

    /// A call spelled the way a provider spells it, with `arguments` still the
    /// JSON **string** it arrives as.
    ///
    /// A decode failure is not an error here: an unparseable argument list
    /// becomes empty arguments and the tool names the argument it is missing —
    /// a message the model can act on, rather than a lost turn.
    pub fn parsed(id: impl Into<String>, name: impl Into<String>, arguments: &str) -> Self {
        let arguments = serde_json::from_str::<serde_json::Value>(arguments)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        Self::new(id, name, arguments)
    }
}

/// One tool result on its way back to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResultMessage {
    /// The [`ToolCallRequest::id`] this answers.
    pub call_id: String,
    /// The tool's name, carried because some providers require it on the
    /// result message and it costs nothing to send.
    pub name: String,
    /// The result text.
    pub content: String,
    /// Whether the call succeeded.
    ///
    /// Carried rather than folded into `content` so a backend can render a
    /// failure the model can *read*: an error it cannot see is an error it
    /// repeats.
    pub ok: bool,
}

impl ToolResultMessage {
    /// A successful result for `call_id`.
    pub fn ok(
        call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
            content: content.into(),
            ok: true,
        }
    }

    /// A failed result for `call_id`.
    pub fn failed(
        call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            name: name.into(),
            content: content.into(),
            ok: false,
        }
    }
}

/// What the conversation port is asked to answer.
///
/// Carries the Composer's render rather than a prepared message list, so the
/// role mapping stays inside the backend boundary where [`to_messages`] can be
/// applied identically by every implementation. A caller that assembled
/// messages itself could quietly use a different mapping than the one the tests
/// pin.
///
/// `tools`, `prior_tool_calls` and `tool_results` are the standard-protocol
/// half, and they are **additive**: a request with none of them is byte-for-byte
/// the request this type made before, which is what keeps every existing caller
/// and every backend that does not speak the protocol working untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRequest<'a> {
    /// The composed, provider-neutral input for this turn.
    pub rendered: &'a RenderedInput,
    /// Tool definitions for this turn. Empty means "this turn has no tools",
    /// which is a different wire fact from sending an empty `tools` array.
    pub tools: Vec<ToolDefinition>,
    /// Calls the model made in an earlier turn of this same reply, already
    /// answered, replayed because the provider correlates a result with its
    /// call by id and has no other way to do it.
    pub prior_tool_calls: Vec<ToolCallRequest>,
    /// Results for [`Self::prior_tool_calls`], in the same order.
    pub tool_results: Vec<ToolResultMessage>,
    /// The names of the cast, keyed by identity.
    ///
    /// **Here because the speaker prefix needs a name.** A backend that
    /// attributes a message to its speaker writes `{{id:名字}}` in front of it,
    /// and the id alone is not a legal reference. The caller fills this in
    /// because the caller is the one holding the cast: the cards live in a
    /// directory that `dio_llm` does not know how to read.
    ///
    /// An identity the cast does not know falls back to its id as the label,
    /// so an empty cast is a degraded prefix and never an invalid one.
    pub names: &'a CastNames,
    /// 按「第几条 user 消息」挂的图，从 0 数。
    ///
    /// 重发历史图必须走这一条：历史里的图不属于最后一句，它们各自属于当时那句话。
    /// 用序号而不是 turn id，是因为 `to_messages` 之后 turn 身份已经丢了，而 user
    /// 消息**不会被合并**（只有相邻 System 会），序号是稳的。
    pub images_by_user: Vec<(usize, Vec<ImagePart>)>,
    /// 本轮玩家贴的图，挂在**最后一条 user 消息**上。
    ///
    /// 为什么不是让组装器产出带图的分段：图片不是「一段文本」，它是玩家那句话
    /// 的附件；而组装器（Composer 表）负责的是分段与顺序，不该知道磁盘和 base64。
    /// 空列表表示这一轮没有图 —— 此时请求与加图片之前逐字相同。
    pub images: Vec<ImagePart>,
    /// 传输层每次退避重试前要通知的人（见 [`RetryObserver`]）。
    ///
    /// 不参与请求内容：它不上线、不进 dump，相等性也不看它。
    pub retry_observer: RetryObserver<'a>,
}

/// 一次退避重试的通知：第几次、上限几次、因为什么、等多久。
///
/// 为什么要有它：传输层的重试原来只 `eprintln!` 一句「…重试中」，在手机上
/// 没有终端，用户看到的就是角色「怎么也回答不出来」—— 限流、超时、5xx 全都
/// 表现为沉默。重试循环在传输层里，能看见状态码和 `Retry-After` 的也只有它，
/// 所以由它报；报给谁、怎么显示，是调用方的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryNotice {
    /// 即将进行的是第几次尝试（从 2 数起，第 1 次不是重试）。
    pub next_attempt: u32,
    /// 尝试上限。
    pub max_attempts: u32,
    /// 上一次为什么失败。
    pub error: ChatModelError,
    /// 下一次尝试前等多久。
    pub delay: std::time::Duration,
}

/// 借来的重试回调。`Fn` 而不是 `FnMut`：请求按 `&` 传给后端。
///
/// 包一层是为了让 [`ChatRequest`] 继续派生 `Debug`/`Clone`/`PartialEq`：
/// 回调不是请求内容，两个只差回调的请求就是同一个请求。
#[derive(Clone, Copy, Default)]
pub struct RetryObserver<'a>(pub Option<&'a dyn Fn(&RetryNotice)>);

impl RetryObserver<'_> {
    /// 有人听就通知；没人听什么都不做。
    pub fn notify(&self, notice: &RetryNotice) {
        if let Some(f) = self.0 {
            f(notice);
        }
    }
}

impl fmt::Debug for RetryObserver<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "RetryObserver(Some)"
        } else {
            "RetryObserver(None)"
        })
    }
}

impl PartialEq for RetryObserver<'_> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for RetryObserver<'_> {}

impl<'a> ChatRequest<'a> {
    /// A request over one rendered input, with no tools.
    ///
    /// The cast is **empty**: a request that names nobody is a request whose
    /// speaker prefixes carry ids instead of names. Callers that hold a cast
    /// should use [`Self::with_names`] instead.
    pub fn new(rendered: &'a RenderedInput) -> Self {
        Self {
            rendered,
            tools: Vec::new(),
            prior_tool_calls: Vec::new(),
            tool_results: Vec::new(),
            names: empty_names(),
            images: Vec::new(),
            images_by_user: Vec::new(),
            retry_observer: RetryObserver(None),
        }
    }

    /// The same request, telling `observer` before each transport retry.
    #[must_use]
    pub fn with_retry_observer(mut self, observer: &'a dyn Fn(&RetryNotice)) -> Self {
        self.retry_observer = RetryObserver(Some(observer));
        self
    }

    /// The same request, with the cast it may name.
    #[must_use]
    pub fn with_names(mut self, names: &'a CastNames) -> Self {
        self.names = names;
        self
    }

    /// The same request, offering these tools.
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<ToolDefinition>) -> Self {
        self.tools = tools;
        self
    }

    /// 这一轮玩家贴的图。空列表等于没调用。
    #[must_use]
    pub fn with_images(mut self, images: Vec<ImagePart>) -> Self {
        self.images = images;
        self
    }

    /// 按「第几条 user 消息」挂图，用于重发历史图。空列表等于没调用。
    ///
    /// 序号从 0 数，指**组装结果里的第几条 user 消息**（不是第几个回合：一个回合
    /// 可能有多条 user 消息）。越界的序号不挂，也不报错 —— 一个对不上的图应当
    /// 丢掉，而不是让整次请求失败。
    #[must_use]
    pub fn with_images_by_user(mut self, images: Vec<(usize, Vec<ImagePart>)>) -> Self {
        self.images_by_user = images;
        self
    }

    /// The same request, replaying answered calls and their results.
    #[must_use]
    pub fn with_tool_exchange(
        mut self,
        calls: Vec<ToolCallRequest>,
        results: Vec<ToolResultMessage>,
    ) -> Self {
        self.prior_tool_calls = calls;
        self.tool_results = results;
        self
    }

    /// Whether this turn participates in the standard tool protocol at all.
    ///
    /// One predicate, because "does this request carry tools" is a question
    /// every backend must answer the same way — an answer that differs between
    /// them is a request some of them cannot serve.
    #[must_use]
    pub fn uses_tool_protocol(&self) -> bool {
        !self.tools.is_empty()
    }

    /// This request as a message list.
    #[must_use]
    pub fn messages(&self) -> Vec<ChatMessage> {
        let mut messages = hoist_trailing_system(to_messages(self.rendered));
        if self.images.is_empty() {
            return messages;
        }
        // 最后一条 user 消息就是玩家这一句：本轮的图属于它。
        //
        // 找不到 user 消息时**不挂**而不是挂到 system：图片挂错角色比丢掉更糟，
        // 那会让模型以为某个角色看见了图。
        if let Some(last_user) = messages.iter_mut().rev().find(|m| m.role == ChatRole::User) {
            last_user.images = self.images.clone();
        }
        messages
    }

    /// 组装结果里的 message 列表，历史的图按 user 序号挂好。
    ///
    /// 与 [`Self::messages`] 分开，是因为 `messages` 被所有后端当作纯函数调用；
    /// 这里只是把 `images_by_user` 归位，归位规则与 `to_messages` 的合并规则绑在
    /// 一起（只有相邻 System 会合并 → user 序号稳定）。
    #[must_use]
    pub fn messages_with_history_images(&self) -> Vec<ChatMessage> {
        let mut messages = self.messages();
        if self.images_by_user.is_empty() {
            return messages;
        }
        for (seen, message) in messages
            .iter_mut()
            .filter(|m| m.role == ChatRole::User)
            .enumerate()
        {
            for (index, images) in &self.images_by_user {
                if *index == seen && !images.is_empty() {
                    // 同一序号只应出现一次；多条声明取第一条，后面的丢掉。
                    if message.images.is_empty() {
                        message.images = images.clone();
                    }
                }
            }
        }
        messages
    }
}

/// One reply from a conversation backend.
///
/// `text` and `tool_calls` are **not** exclusive: a model may narrate and then
/// call in one breath, and both halves of that are real output. Which half
/// reaches the transcript is the caller's decision; silently dropping the prose
/// would be the same transcript-losing edit this type exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatReply {
    /// The character's utterance, verbatim as the backend produced it.
    ///
    /// Not trimmed, not post-processed, not stripped of anything. Cleaning up a
    /// model's output is a decision with a policy behind it, and silently doing
    /// it here would make the transcript disagree with what was generated.
    pub text: String,
    /// Structured tool calls, in the order the provider reported them.
    pub tool_calls: Vec<ToolCallRequest>,
}

impl ChatReply {
    /// A reply carrying the given text and no tool calls.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tool_calls: Vec::new(),
        }
    }

    /// A reply carrying these tool calls and no text.
    pub fn calls(tool_calls: Vec<ToolCallRequest>) -> Self {
        Self {
            text: String::new(),
            tool_calls,
        }
    }

    /// The same reply, with the given text.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }
}

/// A typed, user-safe conversation failure.
///
/// Unlike [`crate::writer::WriteModelError`], these are **not** degradable. A
/// lost memory write can be re-observed later; a lost reply is the turn the
/// user is waiting for, which is why `Role::chat()` defaults to
/// [`crate::FailurePolicy::Surface`]. Surfacing means the caller must show the
/// failure, not that it must end the session.
///
/// String payloads are user-safe — never raw URLs, keys, or stack traces.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChatModelError {
    /// No endpoint/credential configured for a networked backend.
    NotConfigured,
    /// Transport failed: DNS, TLS, connect, timeout — the request never came
    /// back with an HTTP status at all.
    ///
    /// A `5xx` is deliberately **not** folded in here. The transport worked
    /// perfectly; the provider answered, and its answer was "I broke". Calling
    /// that a transport failure was a convenient lie that happened to produce
    /// the right retry answer, and convenient lies stop being convenient the
    /// first time somebody reads one to debug something.
    Transport(String),
    /// The provider answered with a non-success HTTP status.
    ///
    /// `status` is the code when the rejection arrived over HTTP, and `None`
    /// when it did not — a stub, or a backend with no wire under it. It is
    /// carried separately from `message` because the retry decision depends on
    /// it: see [`crate::hub::chat_retry_advice`]. Grepping a digit out of the
    /// message would work right up until the day the message changed.
    Rejected {
        /// The HTTP status, when there was one.
        status: Option<u16>,
        /// User-safe description. Never a raw URL, key, or provider body.
        message: String,
    },
    /// The reply was not the agreed shape and could not be parsed.
    MalformedReply(String),
    /// The provider answered successfully with no text in it.
    ///
    /// Its own variant rather than an empty [`ChatReply`]: a blank turn is
    /// indistinguishable from a character choosing silence, and the caller must
    /// not be made to guess which happened.
    EmptyReply,
    /// The provider spent the whole reply on an internal reasoning trace and
    /// returned no answer.
    ///
    /// Split from [`ChatModelError::EmptyReply`] because the two need different
    /// things from the person reading them. An empty reply is a shrug; this one
    /// has a known cause and a known fix — a thinking-capable model was left
    /// thinking. Folding it into `EmptyReply` would hide the only diagnosable
    /// case inside the undiagnosable one.
    ReasoningOnly,
    /// The caller cancelled this request and the HTTP stream was dropped.
    Cancelled,
    /// The local concurrency threshold for this role is currently saturated.
    ///
    /// Nothing left this machine, no rate limit was consumed, and the condition
    /// clears as soon as an in-flight call returns. Distinct from
    /// [`ChatModelError::Rejected`] for the same reason as on the write side.
    Busy {
        /// The saturated role.
        role: String,
        /// The threshold that was hit.
        limit: usize,
    },
}

impl fmt::Display for ChatModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatModelError::NotConfigured => write!(f, "chat model is not configured"),
            ChatModelError::Transport(m) => write!(f, "chat model transport failed: {m}"),
            ChatModelError::Rejected {
                status: Some(s),
                message,
            } => write!(f, "chat model rejected the request (HTTP {s}): {message}"),
            ChatModelError::Rejected {
                status: None,
                message,
            } => write!(f, "chat model rejected the request: {message}"),
            ChatModelError::MalformedReply(m) => write!(f, "chat model reply malformed: {m}"),
            ChatModelError::EmptyReply => write!(f, "chat model returned an empty reply"),
            ChatModelError::ReasoningOnly => write!(
                f,
                "chat model returned only its internal reasoning and no reply \
                 (its thinking was not turned off)"
            ),
            ChatModelError::Cancelled => write!(f, "chat model call cancelled"),
            ChatModelError::Busy { role, limit } => write!(
                f,
                "chat model for role `{role}` is at its local concurrency threshold ({limit})"
            ),
        }
    }
}

impl std::error::Error for ChatModelError {}

/// The minimal conversation-side model capability.
///
/// Implementations are constructed by the **caller** with locally-supplied
/// configuration. The trait never reads environment variables, opens a socket at
/// construction time, or hardcodes an endpoint.
///
/// Deliberately **not** unified with [`crate::writer::WriteModel`]. The two
/// answer different questions with different failure semantics — one degradable
/// and background, one surfaced and user-visible — and a shared supertrait would
/// only be a name for the fact that both talk to a provider.
pub trait ChatModel {
    /// Identity + configuration of this backend.
    fn metadata(&self) -> &ChatModelMetadata;

    /// Produce one reply for a composed turn.
    ///
    /// Implementations must be **total**: any transport or protocol problem is
    /// reported as [`ChatModelError`], never a panic.
    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError>;

    /// Optional additive streaming path. Implementations that cannot stream
    /// keep the exact whole-reply semantics of [`Self::reply`].
    ///
    /// `on_delta` receives only newly generated answer text, never tool-call
    /// syntax. `cancel` is polled while the response is in flight; dropping
    /// the connection is what makes cancellation real rather than merely
    /// ignoring a completed reply.
    fn reply_streaming(
        &self,
        request: &ChatRequest<'_>,
        _on_delta: &dyn Fn(&str),
        _cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<ChatReply, ChatModelError> {
        self.reply(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::CharacterId;

    fn seg(label: &str, text: &str) -> RenderedSegment {
        RenderedSegment {
            label: label.to_owned(),
            text: text.to_owned(),
            speaker: None,
        }
    }

    // ── 图片挂在最后一条 user 消息上 ─────────────────────────────────────

    #[test]
    fn images_ride_on_the_last_user_message_and_nothing_else() {
        let input = RenderedInput {
            segments: vec![
                seg("system.framing", "你是一个角色"),
                seg(CURRENT_USER_INPUT_LABEL, "看看这张船票"),
            ],
        };
        let messages = ChatRequest::new(&input)
            .with_images(vec![ImagePart::new("image/png", "AAAA")])
            .messages();

        let user = messages
            .iter()
            .find(|m| m.role == ChatRole::User)
            .expect("user");
        assert_eq!(user.images.len(), 1, "图属于玩家那一句");
        for message in messages.iter().filter(|m| m.role != ChatRole::User) {
            assert!(message.images.is_empty(), "别的角色不该凭空看到图");
        }
    }

    #[test]
    fn no_images_means_the_message_list_is_unchanged() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "看看这张船票")],
        };
        let plain = ChatRequest::new(&input).messages();
        let empty = ChatRequest::new(&input).with_images(Vec::new()).messages();
        assert_eq!(plain, empty, "空列表等于没调用");
        assert!(plain.iter().all(|m| m.images.is_empty()));
    }

    /// 一条 user 消息都没有时，图**不挂**在 system 上。
    ///
    /// 挂错比丢掉更糟：那会让模型以为某个角色看见了图。
    #[test]
    fn images_are_dropped_when_there_is_no_user_message() {
        let input = RenderedInput {
            segments: vec![seg("system.framing", "你是一个角色")],
        };
        let messages = ChatRequest::new(&input)
            .with_images(vec![ImagePart::new("image/png", "AAAA")])
            .messages();
        assert!(messages.iter().all(|m| m.images.is_empty()));
    }

    /// 历史里的图挂在**它当时那句话**上，不是最后一句。
    #[test]
    fn history_images_ride_on_the_user_message_they_belong_to() {
        let input = RenderedInput {
            segments: vec![
                seg("system.framing", "框架"),
                seg(CURRENT_USER_INPUT_LABEL, "第一句"),
                spoken(
                    "character.speech",
                    "回答",
                    TurnSpeaker::Character {
                        id: CharacterId::new("char_00000001"),
                    },
                ),
                seg(CURRENT_USER_INPUT_LABEL, "第二句"),
            ],
        };
        let messages = ChatRequest::new(&input)
            .with_images_by_user(vec![(0, vec![ImagePart::new("image/png", "AAAA")])])
            .messages_with_history_images();

        let users: Vec<_> = messages
            .iter()
            .filter(|m| m.role == ChatRole::User)
            .collect();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].images.len(), 1, "图属于第一句");
        assert!(users[1].images.is_empty(), "第二句不该凭空有图");
    }

    /// 序号越界时丢掉，不报错：一张对不上的图不该让整次请求失败。
    #[test]
    fn an_out_of_range_index_is_dropped_silently() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "只有一句")],
        };
        let messages = ChatRequest::new(&input)
            .with_images_by_user(vec![(7, vec![ImagePart::new("image/png", "AAAA")])])
            .messages_with_history_images();
        assert!(messages.iter().all(|m| m.images.is_empty()));
    }

    /// 同一序号出现两次时取第一条 —— 两条声明指向同一条消息是调用方的 bug，
    /// 但让后一条覆盖前一条会让「多贴的图」静默替换掉真正的图。
    #[test]
    fn a_duplicate_index_keeps_the_first_declaration() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "一句")],
        };
        let messages = ChatRequest::new(&input)
            .with_images_by_user(vec![
                (0, vec![ImagePart::new("image/png", "FIRST")]),
                (0, vec![ImagePart::new("image/png", "SECOND")]),
            ])
            .messages_with_history_images();
        let user = messages
            .iter()
            .find(|m| m.role == ChatRole::User)
            .expect("user");
        assert_eq!(user.images[0].data_base64, "FIRST");
    }

    fn spoken(label: &str, text: &str, speaker: TurnSpeaker) -> RenderedSegment {
        RenderedSegment {
            label: label.to_owned(),
            text: text.to_owned(),
            speaker: Some(speaker),
        }
    }

    fn a_character() -> CharacterId {
        // The id the composer golden already carries, so this fixture cannot
        // drift away from the shape the rest of the tree renders.
        CharacterId::new("char_00000001")
    }

    fn a_user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    #[test]
    fn framing_segments_merge_into_one_system_message() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "one"),
                seg("system.rp_system_contract", "two"),
                seg("world.world_canon", "three"),
            ],
        };
        let messages = to_messages(&input);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0].role, ChatRole::System);
        assert_eq!(messages[0].content, "one\n\ntwo\n\nthree");
    }

    #[test]
    fn turns_become_their_own_messages_by_speaker() {
        let input = RenderedInput {
            segments: vec![
                spoken(
                    "conversation.recent_context[0]",
                    "it rained",
                    TurnSpeaker::User { id: a_user() },
                ),
                spoken(
                    "conversation.recent_context[1]",
                    "take the umbrella",
                    TurnSpeaker::Character { id: a_character() },
                ),
            ],
        };
        let messages = to_messages(&input);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0].role, ChatRole::User);
        assert_eq!(messages[1].role, ChatRole::Assistant);
    }

    #[test]
    fn current_user_input_is_a_user_message_even_without_a_speaker() {
        let input = RenderedInput {
            segments: vec![seg(CURRENT_USER_INPUT_LABEL, "hello")],
        };
        let messages = to_messages(&input);
        assert_eq!(
            messages,
            vec![ChatMessage::new(ChatRole::User, "hello", None)]
        );
    }

    #[test]
    fn an_unknown_label_is_kept_as_system_not_dropped() {
        let input = RenderedInput {
            segments: vec![seg("something.invented_later", "keep me")],
        };
        let messages = to_messages(&input);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, ChatRole::System);
        assert_eq!(messages[0].content, "keep me");
    }

    #[test]
    fn user_text_is_never_merged_into_a_system_message() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "framing"),
                seg(CURRENT_USER_INPUT_LABEL, "user words"),
                seg("generation_policy", "trailing framing"),
            ],
        };
        let messages = to_messages(&input);
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert_eq!(messages[1].role, ChatRole::User);
        assert!(no_user_text_in_system(&input));
    }

    #[test]
    fn every_segment_survives_the_mapping() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "a"),
                spoken(
                    "conversation.recent_context[0]",
                    "b",
                    TurnSpeaker::User { id: a_user() },
                ),
                seg("generation_policy", "c"),
            ],
        };
        let joined = to_messages(&input)
            .into_iter()
            .map(|m| m.content)
            .collect::<Vec<_>>()
            .join("|");
        for segment in &input.segments {
            assert!(
                joined.contains(&segment.text),
                "{} was dropped",
                segment.label
            );
        }
    }

    #[test]
    fn trailing_system_moves_before_the_last_user_line() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "framing"),
                spoken(
                    "conversation.recent_context[0]",
                    "earlier",
                    TurnSpeaker::Character { id: a_character() },
                ),
                seg(CURRENT_USER_INPUT_LABEL, "user words"),
                seg("generation_policy", "policy"),
                seg("tools.available", "tools"),
            ],
        };
        let messages = ChatRequest::new(&input).messages();
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert_eq!(messages[2].role, ChatRole::System);
        assert_eq!(messages[2].content, "policy\n\ntools");
        assert_eq!(messages[3].role, ChatRole::User);
        assert_eq!(messages[3].content, "user words");
        // to_messages itself keeps the Composer's order.
        assert_eq!(
            to_messages(&input).last().map(|m| m.role),
            Some(ChatRole::System)
        );
    }

    #[test]
    fn trailing_system_merges_into_an_adjacent_system_message() {
        let input = RenderedInput {
            segments: vec![
                seg("system.handshake_protocol", "framing"),
                seg(CURRENT_USER_INPUT_LABEL, "user words"),
                seg("generation_policy", "policy"),
            ],
        };
        let messages = ChatRequest::new(&input).messages();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0].content, "framing\n\npolicy");
        assert_eq!(messages[1].role, ChatRole::User);
    }

    #[test]
    fn nothing_moves_without_a_user_line_or_with_an_assistant_after_it() {
        let only_system = vec![ChatMessage::new(ChatRole::System, "a", None)];
        assert_eq!(hoist_trailing_system(only_system.clone()), only_system);
        let ends_on_assistant = vec![
            ChatMessage::new(ChatRole::User, "u", None),
            ChatMessage::new(ChatRole::Assistant, "a", None),
            ChatMessage::new(ChatRole::System, "s", None),
        ];
        assert_eq!(
            hoist_trailing_system(ends_on_assistant.clone()),
            ends_on_assistant
        );
    }

    #[test]
    fn an_empty_render_produces_no_messages() {
        let input = RenderedInput { segments: vec![] };
        assert!(to_messages(&input).is_empty());
    }

    #[test]
    fn role_names_match_the_openai_vocabulary() {
        assert_eq!(ChatRole::System.as_str(), "system");
        assert_eq!(ChatRole::User.as_str(), "user");
        assert_eq!(ChatRole::Assistant.as_str(), "assistant");
    }
}
