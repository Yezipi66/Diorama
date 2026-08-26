//! `haremcore_llm` — the **write-side** model seam.
//!
//! This crate supplies the producer that the memory store has always been
//! missing. `apply_gate_decision` and every `RejectionReason` have existed and
//! been tested since B6a with **no caller in product code**; the gate has only
//! ever been constructed inside tests. This crate is the other end of that
//! contract.
//!
//! # Scope
//!
//! It answers two questions about one candidate memory:
//!
//! 1. **Is this worth recording?** → a gate decision.
//! 2. **What is it about?** → 0..=3 categories from a **closed** vocabulary.
//!
//! Both come from a single call, because they are one judgment about one piece
//! of text and splitting them would double latency and cost for no gain.
//!
//! # Non-scope
//!
//! - **Not** the roleplay model. Nothing here is ever shown to it.
//! - **Not** compression or merging of memories — that is context management,
//!   in a different crate.
//! - **Not** body authoring. Bodies follow the fixed writing conventions
//!   (single objective sentence, `{{char:ID}}` / `{{user:ID}}` placeholders,
//!   no bare pronouns, explicit participants and causality, in-fiction time)
//!   and are the caller's responsibility.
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
//! the same arrangement `haremcore_retrieval` uses for `semantic-onnx`, and for
//! the same reason.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backend;
pub mod category;
pub mod parse;
pub mod prompt;
pub mod vocab;
pub mod writer;

pub use backend::stub::{StubMode, StubWriteModel};
pub use category::{validate, Categories};
pub use writer::{
    SkipReason, WorthVerdict, WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata,
    WriteRequest,
};

#[cfg(feature = "llm-http")]
pub use backend::http::{HttpWriteConfig, HttpWriteModel};
