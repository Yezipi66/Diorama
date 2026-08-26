//! The write-side model seam: the port, its inputs, and its outputs.
//!
//! # Why this trait is synchronous
//!
//! The networked backend is unavoidably async internally, but this trait is
//! **sync on purpose**. `haremcore_core` is entirely sync; making the port async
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

use std::fmt;

use haremcore_core::memory::CharacterMemoryScope;

use crate::category::Categories;

/// The decision this port produces for one candidate memory.
///
/// Deliberately mirrors `haremcore_core::memory::GateDecision` in shape but is a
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
/// Carries the already-written body. This port does **not** author bodies — body
/// authoring follows the writing conventions the Owner fixed (single objective
/// sentence, `{{char:ID}}` / `{{user:ID}}` placeholders, no bare pronouns,
/// explicit participants, explicit causality, in-fiction time only) and is the
/// caller's responsibility.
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
    /// Transport failed (DNS, TLS, connect, timeout, 5xx).
    Transport(String),
    /// The provider rejected the request (4xx, quota, auth).
    Rejected(String),
    /// The reply was not the agreed shape and could not be parsed.
    MalformedReply(String),
    /// The reply named a category outside the closed vocabulary.
    UnknownCategory(String),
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
            WriteModelError::Rejected(m) => write!(f, "write model rejected the request: {m}"),
            WriteModelError::MalformedReply(m) => write!(f, "write model reply malformed: {m}"),
            WriteModelError::UnknownCategory(w) => {
                write!(
                    f,
                    "write model returned a category outside the vocabulary: {w}"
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
}
