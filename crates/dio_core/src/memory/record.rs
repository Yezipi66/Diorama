//! Formal Memory status, provenance origin, and the authoritative owned read
//! model (§7, §9, CR-1).
//!
//! Formal Memory lifecycle is independent of Proposal lifecycle. A
//! `Deprecated`/`SoftDeleted` Memory *was* previously admitted (`Active`).
//! `MemoryRecord` is an **owned** snapshot (CR-1) so a future SQLite
//! implementation needs no internal object cache to satisfy lifetimes.

use serde::{Deserialize, Serialize};

use super::authority::{RecipientAuthority, WriteAuthority};
use super::ids::{ForceWriteIdempotencyKey, MemoryId, MemoryProposalId, RevisionId};
use super::scope::CharacterMemoryScope;
use super::source::SourceRef;

/// Independent formal Memory lifecycle (§7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MemoryStatus {
    /// Currently admitted and readable.
    Active,
    /// Was admitted, then superseded/aged out.
    Deprecated,
    /// Was admitted, then withdrawn; retained for audit.
    SoftDeleted,
}

/// How a formal Memory came to exist — its provenance origin (§9).
///
/// This distinguishes automatic-Recorder admission (via an accepted Proposal)
/// from an explicit user force-write, so audit can tell *why* the write was
/// authorized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryOrigin {
    /// Promoted from the identified accepted Proposal (automatic Recorder path).
    Promoted(MemoryProposalId),
    /// Created by an explicit user force-write under the given idempotency key.
    ForceWrite(ForceWriteIdempotencyKey),
}

/// The authoritative, owned read model of a formal Character Memory (CR-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    /// The stable memory id (survives revisions).
    pub id: MemoryId,
    /// The single owner scope (one character inside one Session fact space, B6aR).
    pub scope: CharacterMemoryScope,
    /// The lifecycle status.
    pub status: MemoryStatus,
    /// The current head revision (its content is the current Memory content).
    pub head: RevisionId,
    /// How the write was authorized (which tier).
    pub write_authority: WriteAuthority,
    /// Why the owner was a legitimate recipient.
    pub recipient_authority: RecipientAuthority,
    /// The provenance origin (promoted Proposal vs. force-write).
    pub origin: MemoryOrigin,
    /// The cited/authorizing sources retained for provenance.
    pub sources: Vec<SourceRef>,
}
