//! HaremCore retrieval — B6c1: deterministic, pull-based **lexical** Character
//! Memory retrieval and injection.
//!
//! This crate reads authoritative Active Memory heads for one
//! [`haremcore_core::memory::CharacterMemoryScope`] through the neutral
//! [`haremcore_core::memory::ActiveMemoryHeadSource`] port, matches them against
//! the current user input with a Unicode-safe character n-gram / containment
//! metric, produces the **complete deterministic set** of matched Memories,
//! projects them into model-visible
//! [`haremcore_core::scope::MemoryCandidate`]s, and injects that complete set
//! into the existing B5b render pipeline via
//! [`haremcore_core::turn_render::render_binding_with_memory_candidates`].
//!
//! ## What this is — and is not
//!
//! - **Lexical, not semantic.** Matching is word-form (character-bigram)
//!   overlap only. There is no embedding, vector, model, or semantic-relevance
//!   claim. Real local semantic retrieval and a persistent derived index are a
//!   deferred, separate concern (B6c2); no mock here is a completed semantic
//!   backend.
//! - **Complete matched set, no product limits.** Every Active head participates
//!   in matching; every lexical match is retained, attributed, projected, and
//!   injected. There is **no** top-k, candidate-count ceiling, token/context
//!   budget, or query/body truncation. `MemoryId`-based deduplication only
//!   prevents one authoritative Memory appearing twice — it is not truncation.
//! - **Read-side, fault-isolated.** Retrieval depends on `haremcore_core` only
//!   (never on `haremcore_store`/SQLite): the concrete store is supplied by the
//!   application layer through the [`ActiveMemoryHeadSource`] trait. A recoverable
//!   backend failure degrades to empty candidates plus a typed diagnostic while
//!   rendering continues; it never affects Memory durability and never masks a
//!   genuine B5b render failure.
//!
//! [`ActiveMemoryHeadSource`]: haremcore_core::memory::ActiveMemoryHeadSource

pub mod attribution;
pub mod diagnostic;
pub mod error;
pub mod lexical;
pub mod project;
pub mod query;
pub mod rank;

mod orchestrate;

pub use attribution::{LexicalScoreEvidence, RetrievalAttribution};
pub use diagnostic::RetrievalDiagnostic;
pub use error::{B6cError, RetrievalError};
pub use orchestrate::{retrieve_and_render, B6cTurnOutcome};
pub use query::RetrievalQuery;
pub use rank::{matched_candidates, RetrievedMemory};
