//! The transcript: what was actually said, kept verbatim and append-only.
//!
//! The session layer already owns *identity and outcome* of each generation
//! ([`crate::session`]); it stores no text, and its own documentation says the
//! ledger is a spine that "a later record store attaches text to". This module
//! is that record store, and it is deliberately the smallest thing that closes
//! the gap:
//!
//! - [`NewTurn`] / [`TurnRecord`] — one utterance, verbatim, with the speaker
//!   as an ordinary [`crate::session::CharacterId`] so the human side needs no
//!   parallel enum.
//! - [`TurnId`] — the identity a memory's provenance can point at, covering
//!   user turns that have no `OutputAttemptId` to point at.
//! - [`TranscriptStore`] — append plus two reads, nothing more.
//!
//! Out of scope on purpose: token budgets, window trimming, summarisation,
//! and multi-character broadcast ordering. Those are context-management
//! decisions; putting them here would make every consumer inherit a policy it
//! did not ask for.

pub mod store;
pub mod turn;

pub use store::{InMemoryTranscript, TranscriptError, TranscriptResult, TranscriptStore};
pub use turn::{
    NewAttachment, NewTurn, ToolCallEvent, ToolCallMeta, TurnAttachment, TurnError, TurnId,
    TurnRecord,
};
