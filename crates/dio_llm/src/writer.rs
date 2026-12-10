//! The write-side model seam: the port, its inputs, and its outputs.
//!
//! # Why this trait is synchronous
//!
//! The networked backend is unavoidably async internally, but this trait is
//! **sync on purpose**. `dio_core` is entirely sync; making the port async
//! would make every caller async, which propagates up through the memory
//! repository and the composer and eventually forces a runtime into the CLI.
//! Instead the async containment line is drawn *inside* the backend: the HTTP
//! backend owns a private runtime and blocks on it (see `backend/http.rs`).
//!
//! This mirrors the existing embedding seam, where `EmbeddingAdapter` is sync
//! while the ONNX backend behind it is heavy and stateful.
//!
//! # What this port decides, and what it must never decide
//!
//! It answers exactly two questions about one candidate memory:
//!
//! 1. **Is this worth recording at all?** → [`GateDecision`] (this is the
//!    producer the store has always been missing; `apply_gate_decision` on the
//!    repository side has existed and been tested since B6a, with no caller).
//! 2. **What is it about?** → 0..=3 categories from the closed vocabulary.
//!
//! It must **not**:
//! - rewrite, summarize, translate, or merge memory bodies at recall time
//!   (compression/merging is context-management's job, a different crate);
//! - see or produce anything the roleplay model will read — categories are a
//!   retrieval/embedding asset and never reach the RP prompt.
//!
//! # Authoring: what changed, and what did not
//!
//! This module used to say, three times over, that the port never authors a
//! body. [`WriteModel::extract`] makes that false for **new** bodies: reading a
//! conversation and writing the sentence is the whole of what it does, and the
//! conventions that used to be a note to the human caller are now instructions
//! inside [`crate::prompt::extraction_system_prompt`].
//!
//! The prohibition it does **not** lift is the one that was load-bearing:
//! **an existing stored body is still never rewritten.** Authoring happens once,
//! at the moment a conversation becomes a memory, and never again. Recall still
//! reads bytes back verbatim, so no stored memory can drift under a reader, and
//! compression/merging remains somebody else's crate.

use std::fmt;

use dio_core::memory::CharacterMemoryScope;
use dio_core::placeholder::CastNames;
use dio_core::session::CharacterId;
use dio_core::transcript::TurnRecord;
use dio_core::CharacterCard;

use crate::category::Categories;

/// The decision this port produces for one candidate memory.
///
/// Deliberately mirrors `dio_core::memory::GateDecision` in shape but is a
/// **separate type**: this one is the model's *proposal*, the core one is the
/// *applied* decision. Keeping them distinct means a malformed or malicious
/// model reply can never be handed straight to `apply_gate_decision` without
/// passing through [`crate::parse`] first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorthVerdict {
    /// Record it.
    Record,
    /// Do not record it. The reason is advisory (logging/inspection only).
    Skip(SkipReason),
}

/// Why the model declined to record. Advisory only — never a safety verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// Small talk, filler, or content with no durable fact in it.
    NoDurableFact,
    /// The same fact is already recorded.
    AlreadyKnown,
    /// Purely transient state that will be false within the turn.
    Transient,
}

/// One candidate memory, judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteJudgment {
    /// Whether to record.
    pub verdict: WorthVerdict,
    /// Categories, already validated against the closed vocabulary,
    /// de-duplicated, canonically ordered, and length-capped.
    ///
    /// **Empty is normal and expected.** An unsure model must return none:
    /// measured, a wrong category (hit@1 40.0%) is worse than no category
    /// (43.3%). Never coerce this into "pick at least one".
    pub categories: Categories,
}

impl WriteJudgment {
    /// The judgment for content that should not be recorded.
    pub fn skip(reason: SkipReason) -> Self {
        Self {
            verdict: WorthVerdict::Skip(reason),
            categories: Categories::empty(),
        }
    }

    /// Whether this judgment says to record.
    pub fn is_record(&self) -> bool {
        matches!(self.verdict, WorthVerdict::Record)
    }
}

/// What the port is asked to judge.
///
/// Carries an **already-written** body: this request authors nothing, and the
/// caller supplies the sentence. The writing conventions the Owner fixed —
/// single objective sentence, `{{ID:名字}}` placeholders, no bare pronouns,
/// explicit participants, explicit causality, in-fiction time only — are the
/// caller's to honour here. [`ExtractionRequest`] is the path where the model
/// honours them instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRequest<'a> {
    /// The owning scope. Passed so the backend can be scope-aware for
    /// duplicate detection; it is **never** interpolated into the body.
    pub scope: &'a CharacterMemoryScope,
    /// The candidate memory body, in placeholder form.
    pub body: &'a str,
    /// Bodies already recorded in this scope, for `AlreadyKnown` detection.
    /// May be empty; the backend must tolerate that.
    pub known: &'a [&'a str],
}

/// The most memories one extraction pass may propose.
///
/// A **blast radius**, not a density judgement. It answers one question —
/// how much can a single malformed or runaway reply commit into a permanent
/// store before something stops it — and that question is arithmetic. It does
/// **not** answer "how many memories should a good pass find", which is a matter
/// of taste that nobody in this project has a reading for, and which a low
/// ceiling would quietly decide by turning every dense conversation into a
/// rejection.
///
/// It was eight, which conflated the two: eight is a plausible guess at a *good*
/// pass and far too tight for a *safe* one, so a model that behaved perfectly on
/// a long exchange would have its whole reply thrown away. Raised to a number
/// chosen for the property that actually matters — small enough that a runaway
/// reply is bounded, large enough that no honest answer hits it.
///
/// [`crate::extract`] **rejects** an over-long reply rather than truncating it,
/// for the same reason [`WriteModelError::TooManyCategories`] rejects: silently
/// keeping the first N would hide the failure and store a decision nobody made.
/// Rejection costs nothing — the watermark does not move and the turns stay on
/// disk, so the segment is read again.
///
/// Still unmeasured, and it stays a knob until it is not. Every pass records
/// its proposal count on the receipt it writes, so the real distribution is a
/// SQL query away once conversations have actually been extracted; this number
/// should be revisited from that, not from another guess.
pub const MAX_PROPOSALS: usize = 64;

/// What the port is asked to extract from.
///
/// The turn slice is exactly what
/// `dio_core::memory::extraction::visible_turns` hands back, so the caller does
/// not reshape anything between deciding *which* turns a character may have
/// extracted and asking for the extraction. Order is the transcript's order and
/// is load-bearing: [`ProposedMemory::cites`] indexes into it.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractionRequest<'a> {
    /// Whose memory this pass writes into, in which story.
    pub scope: &'a CharacterMemoryScope,
    /// The conversation segment, oldest first.
    pub turns: &'a [&'a TurnRecord],
    /// Bodies already recorded in this scope, so the model does not re-propose
    /// them. May be empty; the backend must tolerate that.
    pub known: &'a [&'a str],
    /// The character card for OOC detection. When present, the model should
    /// compare extracted facts against the card and emit `card_suggestions`
    /// for any conflicts.
    pub card: Option<&'a CharacterCard>,
    /// feat/llm-tools Phase 7: spans the chat LLM marked as worth
    /// remembering. A mark is a **hint**: the write model weighs it, but the
    /// final judgement stays here. May be empty; every backend must tolerate
    /// that.
    pub marks: &'a [MarkedSpan],
    /// The names of the cast, keyed by identity.
    ///
    /// **Here because the reference form needs a name.** A placeholder is
    /// written `{{id:名字}}`, and the id alone is not a legal reference — so
    /// the prompt that teaches the form, and the prefix that shows it, both
    /// need a name for every identity they mention.
    ///
    /// The caller fills it because the caller is the one holding the cast: the
    /// cards live in a directory that `dio_llm` does not know how to read.
    /// An identity the cast does not know falls back to its id as the label,
    /// so an empty cast is a degraded prompt and never an invalid one.
    pub names: &'a CastNames,
}

/// One chat-LLM memory mark, as the write model sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedSpan {
    /// The marked text, verbatim.
    pub text: String,
    /// Why the chat LLM thought it mattered.
    pub reason: String,
}

impl ExtractionRequest<'_> {
    /// Every identity a proposed body is allowed to name.
    ///
    /// The speakers in the segment, plus the scope's own character even when
    /// they said nothing — a memory about being talked *about* is still theirs.
    /// Deduplicated, and ordered by first appearance with the scope character
    /// last, so the same segment always produces the same prompt and the same
    /// prompt always produces the same cache key.
    ///
    /// This is also the closed set [`crate::extract`] validates against. A
    /// body naming somebody who was not there is a hallucinated participant, and
    /// at a **write** boundary the rule is refuse, not degrade — see
    /// `dio_core::placeholder`, which draws exactly that line.
    pub fn cast(&self) -> Vec<CharacterId> {
        let mut out: Vec<CharacterId> = Vec::new();
        for turn in self.turns {
            if !out.contains(&turn.speaker) {
                out.push(turn.speaker.clone());
            }
        }
        if !out.contains(&self.scope.character) {
            out.push(self.scope.character.clone());
        }
        out
    }
}

/// One memory the model proposes writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedMemory {
    /// The authored body, in placeholder form.
    pub body: String,
    /// Categories, validated exactly as on the judging path.
    ///
    /// **Empty is normal and expected**, for the measured reason spelled out on
    /// [`WriteJudgment::categories`].
    pub categories: Categories,
    /// Which turns this body rests on, as **indices into
    /// [`ExtractionRequest::turns`]**.
    ///
    /// Indices and not `TurnId`s on purpose: the model is shown line numbers and
    /// can only echo those, so it has no way to name a turn it was never shown.
    /// Translating an index back into a source is the caller's step, and the
    /// caller is the one holding the batch that says which sources are
    /// authorized.
    ///
    /// Guaranteed non-empty, in range, ascending, and free of duplicates.
    pub cites: Vec<usize>,
    /// Whether this is a new memory or an update to an existing one.
    ///
    /// `Create` = new memory. `Update` = supersedes an existing memory.
    pub action: ProposalAction,
    /// When `action` is `Update`, the body of the memory being superseded.
    /// The caller uses this to find the target revision.
    pub target: Option<String>,
    /// 这条替换已记录记忆里的第几条（下标，对应 [`ExtractionRequest::known`]）。
    ///
    /// 模型可以不给；不给时由调用方按字面相似度兜底判断（`dio_app::memory_merge`）。
    pub replaces: Option<usize>,
    /// When `action` is `Update`, a short human-readable reason for the update.
    /// Stored in `RevisionProvenance.write_reason` for traceability.
    pub reason: Option<String>,
}

/// What one extraction pass produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extraction {
    /// The proposals, in the order the model offered them.
    ///
    /// **Empty is a valid, complete answer** — "this conversation contained
    /// nothing worth recording" is a finding, and the watermark advances for it.
    pub proposals: Vec<ProposedMemory>,
    /// Suggestions to modify the character card, when the model found OOC.
    pub card_suggestions: Vec<CardSuggestion>,
}

/// Whether a proposal creates a new memory or updates an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProposalAction {
    /// A new memory that had no prior counterpart.
    #[default]
    Create,
    /// A revision that supersedes an existing memory's content.
    Update,
}

/// A suggestion to update the character card when an extracted fact
/// conflicts with the current card state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardSuggestion {
    /// The field that needs updating (e.g., "core_principles", "core_personality").
    pub field: String,
    /// The current value on the card.
    pub current: String,
    /// The proposed new value based on the extracted fact.
    pub proposed: String,
    /// The extracted fact that triggered this suggestion.
    pub evidence: String,
}

impl Extraction {
    /// A pass that found nothing.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Whether nothing was proposed.
    pub fn is_empty(&self) -> bool {
        self.proposals.is_empty()
    }

    /// How many memories were proposed.
    pub fn len(&self) -> usize {
        self.proposals.len()
    }
}

/// A typed, user-safe write-model failure.
///
/// Every variant is **degradable**: the caller's correct response is to skip the
/// gate for this turn, not to fail the turn. Losing a memory write is
/// recoverable (the fact can be re-observed); failing the user's turn is not.
/// String payloads are user-safe — never raw URLs, keys, or stack traces.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteModelError {
    /// No endpoint/credential configured for a networked backend.
    NotConfigured,
    /// Transport failed: DNS, TLS, connect, timeout — the request never came
    /// back with an HTTP status at all. A `5xx` is a [`WriteModelError::Rejected`],
    /// not this: the transport worked and the provider answered.
    Transport(String),
    /// The provider answered with a non-success HTTP status.
    ///
    /// `status` is the code when the rejection arrived over HTTP, and `None`
    /// when it did not. The retry decision reads it: see
    /// [`crate::hub::retry_advice`].
    Rejected {
        /// The HTTP status, when there was one.
        status: Option<u16>,
        /// User-safe description. Never a raw URL, key, or provider body.
        message: String,
    },
    /// The reply was not the agreed shape and could not be parsed.
    MalformedReply(String),
    /// The reply named a category outside the closed vocabulary.
    UnknownCategory(String),
    /// The local concurrency threshold for this role is currently saturated.
    ///
    /// Distinct from [`WriteModelError::Rejected`] on purpose: nothing left this
    /// machine. No request was sent, no rate limit was consumed, and the
    /// condition clears on its own as soon as an in-flight call returns --
    /// which is why [`crate::hub::retry_advice`] treats it as retryable while
    /// treating a provider-side refusal as terminal.
    Busy {
        /// The saturated role.
        role: String,
        /// The threshold that was hit.
        limit: usize,
    },
    /// The reply carried more than [`crate::vocab::MAX_CATEGORIES`] categories.
    TooManyCategories {
        /// The enforced ceiling, i.e. [`crate::vocab::MAX_CATEGORIES`].
        max: usize,
        /// How many categories the reply actually carried.
        actual: usize,
    },
}

impl fmt::Display for WriteModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteModelError::NotConfigured => write!(f, "write model is not configured"),
            WriteModelError::Transport(m) => write!(f, "write model transport failed: {m}"),
            WriteModelError::Rejected {
                status: Some(s),
                message,
            } => write!(f, "write model rejected the request (HTTP {s}): {message}"),
            WriteModelError::Rejected {
                status: None,
                message,
            } => write!(f, "write model rejected the request: {message}"),
            WriteModelError::MalformedReply(m) => write!(f, "write model reply malformed: {m}"),
            WriteModelError::UnknownCategory(w) => {
                write!(
                    f,
                    "write model returned a category outside the vocabulary: {w}"
                )
            }
            WriteModelError::Busy { role, limit } => {
                write!(
                    f,
                    "write model for role `{role}` is at its local concurrency threshold ({limit})"
                )
            }
            WriteModelError::TooManyCategories { max, actual } => {
                write!(f, "write model returned {actual} categories, max is {max}")
            }
        }
    }
}

impl std::error::Error for WriteModelError {}

/// Machine-checkable identity of a write-model backend.
///
/// Mirrors `EmbeddingMetadata` in intent: two backends are interchangeable iff
/// these tuples agree. Endpoints, hostnames, and credentials are **never** part
/// of identity — only things that can change the *output*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteModelMetadata {
    /// Provider family, e.g. `"stub"`, `"openai-compatible"`.
    pub provider: String,
    /// Model identifier as the provider names it.
    pub model: String,
    /// Prompt template revision (see `crate::prompt::PROMPT_VERSION`).
    pub prompt_version: u32,
    /// Vocabulary revision (see `crate::vocab::VOCAB_VERSION`).
    pub vocab_version: u32,
}

/// The minimal write-side model capability.
///
/// Implementations are constructed by the **caller** with locally-supplied
/// configuration. The trait never reads environment variables, opens a socket at
/// construction time, or hardcodes an endpoint.
pub trait WriteModel {
    /// Identity + configuration of this backend.
    fn metadata(&self) -> &WriteModelMetadata;

    /// Judge one candidate memory.
    ///
    /// Implementations must be **total**: any transport or protocol problem is
    /// reported as [`WriteModelError`], never a panic.
    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError>;

    /// Read a conversation segment and propose the memories in it.
    ///
    /// Total, like [`WriteModel::judge`]: every failure is a
    /// [`WriteModelError`]. `Ok(Extraction::empty())` is a **success** and means
    /// the segment held nothing durable — it is not an error and must never be
    /// reported as one.
    ///
    /// # Why this is a second method on the same trait
    ///
    /// A sibling trait would have been the smaller diff and the worse design:
    /// [`crate::hub::Metered`] wraps this trait to take a concurrency lease
    /// inside every call, and a second trait it did not wrap would be a route to
    /// a callable model that spends no quota. That is the exact hole `Metered`
    /// was introduced to close, so it may not be reopened one method at a time.
    fn extract(&self, request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError>;

    /// Summarize a conversation segment that falls outside the sliding window.
    ///
    /// Total, like [`WriteModel::judge`]: every failure is a
    /// [`WriteModelError`]. The summary is a single paragraph, written from
    /// the character's perspective, preserving key facts and emotional arcs.
    /// It is placed in `conversation_cue` so the roleplay model can see the
    /// shape of the conversation it is walking into.
    ///
    /// This is NOT for the current window — that is `recent_context`. This
    /// is for the turns *before* the window, the ones the sliding window drops.
    fn summarize(&self, turns: &[TurnRecord]) -> Result<String, WriteModelError>;

    /// Form one character's reading of the world's rules.
    ///
    /// `prompt` is the **frozen, fully assembled** input built at submit time —
    /// the roleplay card, the lorebook and what the character has just lived
    /// through — and it is passed through verbatim. Nothing is assembled here,
    /// which is what makes a retried job mean the same thing twice: see
    /// `dio_app::role_world_job` for why the prompt travels in the payload
    /// instead of being rebuilt at consumption time.
    ///
    /// Total, like every other method on this trait. An **empty** return is a
    /// legitimate answer meaning "this character has formed no view", and is
    /// not an error — the caller records it as declined and must not retry.
    fn role_world(&self, prompt: &str) -> Result<String, WriteModelError>;
}
