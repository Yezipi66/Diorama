//! Identity newtypes, idempotency keys, and the injected id source for the B6a
//! Character Memory domain.
//!
//! Every B6a identity is its own `String`-backed newtype so a batch id can never
//! be confused with a proposal id, a memory id, a revision id, or an idempotency
//! key at the type level (the same discipline as [`crate::session::ids`]). The
//! character/session/attempt identities are **reused unchanged** from B5a via
//! [`crate::session`] — B6a never mints them.
//!
//! Idempotency keys ([`BatchIdempotencyKey`], [`ForceWriteIdempotencyKey`]) are
//! **caller-supplied** external keys (DP3); the internal ids below are minted by
//! an [`MemoryIdSource`] so they are system-generated *and* deterministic under
//! test.

use serde::{Deserialize, Serialize};

/// System-generated identity of one background Recorder batch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RecorderBatchId(String);

impl RecorderBatchId {
    /// Wrap a raw string as a batch id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// System-generated identity of one structured Proposal.
///
/// Also serves as the **promotion identity** (DP3): one accepted
/// `MemoryProposalId` maps to at most one formal [`MemoryId`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MemoryProposalId(String);

impl MemoryProposalId {
    /// Wrap a raw string as a proposal id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// System-generated identity of one formal Character Memory (stable across
/// revisions).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MemoryId(String);

impl MemoryId {
    /// Wrap a raw string as a memory id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Immutable internal identity of one revision (CR-3).
///
/// It is assigned once at creation and **never** rewritten or re-keyed, even on
/// rollback; only a revision's effective/archive *label* changes. Parent links
/// and audit always resolve through this id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RevisionId(String);

impl RevisionId {
    /// Wrap a raw string as a revision id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Caller-supplied external idempotency key for a Recorder batch (DP3 / M1).
///
/// Re-submitting the same logical batch under the same key returns the existing
/// batch **only** when the normalized request is structurally identical; a reuse
/// with a different request is a typed conflict, never a silent replay.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BatchIdempotencyKey(String);

impl BatchIdempotencyKey {
    /// Wrap a raw string as a batch idempotency key.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Caller-supplied external idempotency key for a force write (DP3 / M1).
///
/// Distinguishes a retry of the same user-authorized write from a genuinely new
/// authorization that merely contains similar text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ForceWriteIdempotencyKey(String);

impl ForceWriteIdempotencyKey {
    /// Wrap a raw string as a force-write idempotency key.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Injected source of system-generated B6a ids.
///
/// The repository never invents identity inline; it asks a `MemoryIdSource`, so
/// ids are system-generated *and* deterministic under test. It mints only the
/// ids B6a owns — batches, proposals, memories, and revisions. It deliberately
/// does **not** mint idempotency keys (those are caller-supplied external keys).
pub trait MemoryIdSource {
    /// Produce the next unique batch id.
    fn next_batch(&mut self) -> RecorderBatchId;

    /// Produce the next unique proposal id.
    fn next_proposal(&mut self) -> MemoryProposalId;

    /// Produce the next unique memory id.
    fn next_memory(&mut self) -> MemoryId;

    /// Produce the next unique (immutable) revision id.
    fn next_revision(&mut self) -> RevisionId;
}

/// Deterministic sequential [`MemoryIdSource`] (no `uuid` dependency,
/// reproducible under test). Ids are `"{prefix}B-{n}"` / `"{prefix}P-{n}"` /
/// `"{prefix}M-{n}"` / `"{prefix}R-{n}"`.
#[derive(Debug, Clone, Default)]
pub struct SequentialMemoryIds {
    prefix: String,
    batch: u64,
    proposal: u64,
    memory: u64,
    revision: u64,
}

impl SequentialMemoryIds {
    /// A source with no prefix.
    pub fn new() -> Self {
        Self::default()
    }

    /// A source whose ids are prefixed (useful to keep independent id spaces
    /// distinct in a deterministic test).
    pub fn with_prefix(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            batch: 0,
            proposal: 0,
            memory: 0,
            revision: 0,
        }
    }
}

impl MemoryIdSource for SequentialMemoryIds {
    fn next_batch(&mut self) -> RecorderBatchId {
        self.batch += 1;
        RecorderBatchId::new(format!("{}B-{}", self.prefix, self.batch))
    }

    fn next_proposal(&mut self) -> MemoryProposalId {
        self.proposal += 1;
        MemoryProposalId::new(format!("{}P-{}", self.prefix, self.proposal))
    }

    fn next_memory(&mut self) -> MemoryId {
        self.memory += 1;
        MemoryId::new(format!("{}M-{}", self.prefix, self.memory))
    }

    fn next_revision(&mut self) -> RevisionId {
        self.revision += 1;
        RevisionId::new(format!("{}R-{}", self.prefix, self.revision))
    }
}
