//! Typed domain errors for the Character Memory repository.
//!
//! Variants are the machine contract; [`std::fmt::Display`] is presentation
//! only. Every error is a **domain-/execution-integrity** failure (DP4): B6a
//! performs no content-safety or semantic-value validation, so no variant here
//! encodes a value or safety verdict. In particular [`MemoryError::Unstorable`]
//! means only *structural* unrepresentability.

use std::fmt;

use super::ids::{MemoryId, MemoryProposalId, RecorderBatchId, RevisionId};
use crate::session::CharacterId;

/// Result alias for repository operations.
pub type MemoryResult<T> = Result<T, MemoryError>;

/// The typed error set for Character Memory repository operations.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryError {
    /// An operation referenced a memory id that does not exist.
    UnknownMemory {
        /// The unknown memory.
        memory: MemoryId,
    },
    /// An operation referenced a proposal id that does not exist.
    UnknownProposal {
        /// The unknown proposal.
        proposal: MemoryProposalId,
    },
    /// A proposal referenced a batch id that does not exist.
    UnknownBatch {
        /// The unknown batch.
        batch: RecorderBatchId,
    },
    /// A proposal cited a source not contained in its batch, or cited none (G2).
    UnknownSource,
    /// A proposed/target owner is not authorized (knowledge-visible) for a cite.
    UnauthorizedOwner {
        /// The unauthorized owner.
        owner: CharacterId,
    },
    /// The payload cannot be structurally represented/stored (never a value
    /// verdict, DP4).
    Unstorable,
    /// A lifecycle transition was invalid (e.g. promoting an already-rejected
    /// Proposal, or deprecating a non-active Memory).
    InvalidStatusTransition,
    /// A rollback target is unknown or not in the current effective lineage.
    InvalidRollbackTarget {
        /// The offending target revision.
        target: RevisionId,
    },
    /// The same idempotency key was reused with a different normalized request
    /// (M1): never a silent replay, overwrite, or second write.
    IdempotencyConflict,
    /// A force write was attempted with a non-force-write `WriteAuthority`
    /// (e.g. `Lazy`). Such content may enter formal Memory only via
    /// Proposal -> external gate -> promotion (Fix 3).
    NonForceWriteAuthority,
    /// The `WriteAuthority` and `RecipientAuthority` are each individually
    /// recognizable but contradict each other for the selected path (Fix 3).
    InvalidAuthorityCombination,
    /// A persistence-backend (execution-integrity) failure surfaced from a
    /// storage implementation (B6b): e.g. a failed SQLite transaction, pool
    /// checkout, migration, or serialization of replay evidence.
    ///
    /// This is **not** a domain verdict (DP4): it never encodes value or safety.
    /// The pure in-memory [`super::repository::InMemoryCharacterMemoryRepository`]
    /// never produces it; it exists so a persistent store can honestly report a
    /// write **failure** (D1) through the shared `MemoryResult` contract instead
    /// of panicking or masquerading as a domain error.
    Backend(String),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemoryError::UnknownMemory { memory } => {
                write!(f, "unknown memory: {}", memory.as_str())
            }
            MemoryError::UnknownProposal { proposal } => {
                write!(f, "unknown proposal: {}", proposal.as_str())
            }
            MemoryError::UnknownBatch { batch } => {
                write!(f, "unknown batch: {}", batch.as_str())
            }
            MemoryError::UnknownSource => {
                write!(f, "proposal cites a source not in its batch, or cites none")
            }
            MemoryError::UnauthorizedOwner { owner } => write!(
                f,
                "owner not knowledge-visible for a cited source: {}",
                owner.as_str()
            ),
            MemoryError::Unstorable => {
                write!(f, "content is not structurally storable")
            }
            MemoryError::InvalidStatusTransition => {
                write!(f, "invalid lifecycle transition")
            }
            MemoryError::InvalidRollbackTarget { target } => {
                write!(f, "invalid rollback target: {}", target.as_str())
            }
            MemoryError::IdempotencyConflict => {
                write!(f, "idempotency key reused with a different request")
            }
            MemoryError::NonForceWriteAuthority => {
                write!(f, "force write requires a force-write authority tier")
            }
            MemoryError::InvalidAuthorityCombination => {
                write!(f, "write and recipient authority contradict the path")
            }
            MemoryError::Backend(detail) => {
                write!(f, "persistence backend failure: {detail}")
            }
        }
    }
}

impl std::error::Error for MemoryError {}
