//! Diorama retrieval — B6c1: deterministic, pull-based **lexical** Character
//! Memory retrieval and injection.
//!
//! This crate reads authoritative Active Memory heads for one
//! [`dio_core::memory::CharacterMemoryScope`] through the neutral
//! [`dio_core::memory::ActiveMemoryHeadSource`] port, matches them against
//! the current user input with a Unicode-safe character n-gram / containment
//! metric, produces the **complete deterministic set** of matched Memories,
//! projects them into model-visible
//! [`dio_core::scope::MemoryCandidate`]s, and injects that complete set
//! into the existing B5b render pipeline via
//! [`dio_core::turn_render::render_binding_with_memory_candidates`].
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
//! - **Read-side, fault-isolated.** Retrieval depends on `dio_core` only
//!   (never on `dio_store`/SQLite): the concrete store is supplied by the
//!   application layer through the [`ActiveMemoryHeadSource`] trait. A recoverable
//!   backend failure degrades to empty candidates plus a typed diagnostic while
//!   rendering continues; it never affects Memory durability and never masks a
//!   genuine B5b render failure.
//!
//! [`ActiveMemoryHeadSource`]: dio_core::memory::ActiveMemoryHeadSource

pub mod attribution;
pub mod diagnostic;
pub mod error;
pub mod lexical;
pub mod project;
pub mod query;
pub mod rank;

mod orchestrate;

// --- B6c2-α: in-memory semantic spike (UNVERIFIED against a real model) -------
//
// The embedding adapter seam, deterministic stub backend, two-read authority
// gate, semantic ranked universe, degradation, provisional hybrid ordering, and
// evaluation runner build with the crate's default features (stub-backed
// structural verification only — JI-8: never a semantic claim). The real offline
// ONNX backend is behind `semantic-onnx` and must be built/run in the
// authoritative WSL environment against a caller-provided model (authorization
// C-1); no model weights ship in Git and nothing is downloaded automatically.
pub mod embedding;
pub mod eval;
pub mod mapping;
pub mod semantic;

pub use attribution::{LexicalScoreEvidence, RetrievalAttribution, RetrievalAttributionDto};
pub use diagnostic::RetrievalDiagnostic;
pub use error::{B6cError, RetrievalError};
pub use orchestrate::{
    retrieve_and_render, retrieve_candidates, B6cTurnOutcome, RetrievalCandidatesOutcome,
};
pub use query::RetrievalQuery;
pub use rank::{matched_candidates, RetrievedMemory};

pub use embedding::contract_v2::{
    ContractClass, ContractDescriptorV2, ContractIdV2, ContractProvenance, ContractV2Error,
    EffectiveEmbeddingContractV2, EmbeddingContractProvider, OutputCompatibilityProfile,
    PreprocessingDescriptorV2, PreprocessingId, UnverifiedRegistration, VerifiedModelAssets,
    CONTRACT_SCHEMA_VERSION_V2,
};
pub use embedding::metadata::{
    ArtifactFingerprint, BackendKind, ConfigId, ContractKey, EmbeddingConfigDescriptorV1,
    EmbeddingMetadata,
};
pub use embedding::stub::{StubEmbeddingBackend, StubMode};
pub use embedding::{Embedding, EmbeddingAdapter, EmbeddingError};
pub use semantic::diagnostic::SemanticDiagnostic;
pub use semantic::orchestrate::{
    retrieve_and_render_alpha, B6c2AlphaOutcome, SemanticBranchStatus,
};
pub use semantic::{cosine, rank_universe, SemanticHint, SemanticSimilarity};
