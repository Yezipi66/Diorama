//! `dio_llm` — the **write-side** model seam.
//!
//! This crate supplies the producer that the memory store has always been
//! missing. `apply_gate_decision` and every `RejectionReason` have existed and
//! been tested since B6a with **no caller in product code**; the gate has only
//! ever been constructed inside tests. This crate is the other end of that
//! contract.
//!
//! # Scope
//!
//! It has two calls, and they are different jobs.
//!
//! [`WriteModel::judge`] answers two questions about **one candidate memory the
//! caller already wrote**:
//!
//! 1. **Is this worth recording?** → a gate decision.
//! 2. **What is it about?** → 0..=3 categories from a **closed** vocabulary.
//!
//! Both come from a single call, because they are one judgment about one piece
//! of text and splitting them would double latency and cost for no gain.
//!
//! [`WriteModel::extract`] reads **a stretch of conversation** and answers one
//! question: which durable facts are in here, written as memories. Also a single
//! call — asking first "what is worth keeping" and then "write it down" would
//! pay twice to send the same transcript, and the second call would be
//! rewriting text it can no longer check against the source.
//!
//! # Non-scope
//!
//! - **Not** the roleplay model. Nothing here is ever shown to it.
//! - **Not** compression or merging of memories — that is context management,
//!   in a different crate.
//! - **Not** deciding *when* to extract, or writing anything down. This crate is
//!   a port: it returns proposals. Which turns are owed, whether a pass may run,
//!   and what is stored belong to `dio_core::memory::extraction` and the
//!   repository, where the watermark makes them a single transaction.
//!
//! **Changed in prompt version 2.** Body authoring used to be listed here as
//! out of scope, and for [`WriteModel::judge`] it still is — that call never
//! touches the text it is given. But an extractor that reads a conversation has
//! nothing to judge *until* something is written, so the writing conventions
//! (single objective sentence, `{{ID:名字}}` placeholders, no
//! bare pronouns, explicit participants, in-fiction time) moved from being the
//! caller's undocumented responsibility into
//! [`prompt::extraction_system_prompt`]. That is where they are now stated, and
//! it is the first time they have been written down anywhere the model can read.
//!
//! # Why categories never reach the roleplay model
//!
//! A category is a **retrieval** asset, not fiction. It is stored beside the
//! body, spliced onto the front of the text only on the way into the embedder,
//! and dropped everywhere else. The visible path reads the body alone, so the RP
//! model's input is byte-identical to what it was before categories existed.
//! This is DP5: derived keywords must never enter the body string.
//!
//! # Offline by default
//!
//! `default = []` compiles the deterministic [`backend::stub`] only — no TLS, no
//! async runtime, no egress. The networked backend is behind `llm-http`. This is
//! the same arrangement `dio_retrieval` uses for `semantic-onnx`, and for
//! the same reason.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backend;
pub mod category;
pub mod chat;
pub mod extract;
pub mod hub;
pub mod parse;
pub mod prompt;
pub mod template;
pub mod usage;
pub mod vocab;
pub mod writer;

pub use backend::stub::{StubMode, StubWriteModel};
pub use backend::stub_chat::{StubChatMode, StubChatModel};
pub use category::{validate, Categories};
pub use chat::{
    ChatMessage, ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole,
    ImagePart, RetryNotice, RetryObserver, ToolCallRequest, ToolDefinition, ToolResultMessage,
    CURRENT_USER_INPUT_LABEL,
};
pub use hub::{Endpoint, FailurePolicy, Hub, HubBuilder, HubError, Metered, Role};
pub use writer::{
    Extraction, ExtractionRequest, MarkedSpan, ProposalAction, ProposedMemory, SkipReason,
    WorthVerdict, WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata, WriteRequest,
    MAX_PROPOSALS,
};

#[cfg(feature = "llm-http")]
pub use backend::http::{HttpWriteConfig, HttpWriteModel};

#[cfg(feature = "llm-http")]
pub use backend::http_chat::{HttpChatConfig, HttpChatModel, ThinkingPolicy, DEFAULT_CHAT_TIMEOUT};
