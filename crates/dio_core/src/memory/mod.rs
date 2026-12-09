//! B6a — Character Memory write & management domain.
//!
//! This module defines **what a legitimate Character Memory is** — its identity,
//! single-[`CharacterMemoryScope`] ownership (one `CharacterId` inside one
//! `SessionId`, B6aR), the three authorized write tiers, the
//! Proposal → gate → formal-Memory lifecycle, non-destructive revisions with a
//! move-head rollback, provenance/audit, a retrieval-sync change log, and an
//! authoritative repository contract — as a **pure, offline, deterministically
//! testable domain**. There is no persistence backend, no embeddings/vectors, no
//! retrieval/injection, no slash parsing, and no UI here.
//!
//! ## Boundaries
//!
//! - **Trusted trigger (§4b, M3).** B6a consumes a
//!   [`CompletedTurnTrigger`] the upstream runner constructs *after* B5a
//!   completion validation. It carries no `OutputOutcome`; B6a never monitors the
//!   [`crate::session::SessionKernel`], looks up an `AttemptRecord`, schedules
//!   work, or re-checks an outcome. Correctness depends on the trusted runner
//!   boundary — the missing field is a type-shape guard, not a proof of
//!   unforgeability.
//! - **External value gate (§5, M2).** B6a never computes whether content is
//!   valuable or trivial. A future external gate producer supplies a
//!   [`GateDecision`]; B6a validates identity, persists the decision, and
//!   atomically promotes or rejects via
//!   [`CharacterMemoryRepository::apply_gate_decision`].
//! - **Idempotency (DP3, M1).** Batch and force-write use caller-supplied keys; a
//!   replay returns the original result only for a structurally identical
//!   request, otherwise [`MemoryError::IdempotencyConflict`]. Promotion reuses
//!   the [`MemoryProposalId`].
//! - **Authoritative store, no vectors (§13, CR-1).** The repository returns
//!   owned read models and exposes no embedding/vector/similarity method; a
//!   retrieval index is a separate B6c concern kept in sync via the
//!   [`MemoryChangeEvent`] log.
//! - **Character Memory only (§11).** `Scene_memory` is unrepresentable through
//!   these APIs; every Proposal and Memory has exactly one internal owner.

pub mod authority;
pub mod batch;
pub mod category;
pub mod change;
pub mod content;
pub mod error;
pub mod extraction;
pub mod head_source;
pub mod ids;
pub mod notification;
pub mod privacy;
pub mod proposal;
pub mod provenance;
pub mod record;
pub mod repository;
pub mod revision;
pub mod scope;
pub mod source;
pub mod subject;
pub mod visibility;
pub mod write;

pub use authority::{RecipientAuthority, WriteAuthority};
pub use batch::{RawProposal, RecorderBatchInput, RecorderResult};
pub use category::{Categories, CategoryError, MAX_CATEGORIES};
pub use change::{ChangeCursor, MemoryChangeEvent};
pub use content::MemoryContent;
pub use error::{MemoryError, MemoryResult};
pub use extraction::{
    arrears, bind_proposal, ExtractionArrears, ExtractionPass, ExtractionReceipt, TurnSeq,
};
pub use head_source::{ActiveMemoryHead, ActiveMemoryHeadSource};
pub use ids::{
    BatchIdempotencyKey, ForceWriteIdempotencyKey, MemoryId, MemoryIdSource, MemoryProposalId,
    RecorderBatchId, RevisionId, SequentialMemoryIds,
};
pub use notification::{ForceWriteResult, MemoryNotification, PromoteResult};
pub use proposal::{
    GateDecision, GateOutcome, NewProposal, ProposalRecord, ProposalStatus, RejectionReason,
};
pub use provenance::{GameTime, GameTimeError, RevisionProvenance, SourceType, WriteMode};
pub use record::{MemoryOrigin, MemoryRecord, MemoryStatus};
pub use repository::{
    validate_authority_combo, CharacterMemoryRepository, InMemoryCharacterMemoryRepository,
};
pub use revision::{LogicalSeq, NewRevision, Revision, RevisionLabel};
pub use scope::CharacterMemoryScope;
pub use source::{CompletedTurnTrigger, KnowledgeVisibility, SourceRef};
pub use subject::{SubjectRef, SubjectRefError};
pub use privacy::{has_inner_voice, inner_voice_parts, strip_inner_voice, PrivacyRow, TurnPrivacy};
pub use visibility::{judge_turns, visible_turns, SceneTrail, Verdict};
pub use write::ForceWrite;
