//! Proposal lifecycle, typed rejection reasons, and the externally-supplied gate
//! decision (§5, §7, M2).
//!
//! Proposal lifecycle and formal Memory lifecycle are **independently typed**.
//! A rejected Proposal never became formal Memory; an accepted Proposal
//! **structurally identifies** the formal [`MemoryId`] it produced (G1), so an
//! "accepted but un-locatable" Proposal is unrepresentable.
//!
//! **The value judgment is external (M2):** B6a does not compute whether content
//! is valuable or trivial. A future external gate producer supplies the
//! [`GateDecision`]; B6a validates identity, persists the decision, and
//! atomically promotes or rejects. `LowValue` remains a valid reason, but that
//! verdict is made upstream.

use serde::{Deserialize, Serialize};

use super::content::MemoryContent;
use super::ids::{MemoryId, MemoryProposalId, RecorderBatchId};
use super::notification::PromoteResult;
use super::provenance::RevisionProvenance;
use super::scope::CharacterMemoryScope;
use super::source::SourceRef;

/// Why a Proposal was rejected (§5).
///
/// `Copy` so a decision can be routed without moving. The value judgment behind
/// `LowValue` is made **externally** (M2); `Unstorable` means only structural
/// unrepresentability, never a semantic/safety verdict (DP4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum RejectionReason {
    /// The proposed owner is not knowledge-visible for one of its cited sources.
    UnauthorizedOwner,
    /// A cited source is not in the batch, or the Proposal cites none (G2).
    UnknownSource,
    /// The configured (external) worth gate judged it low-value — Lazy path only.
    LowValue,
    /// The owner is not a resolvable internal character id.
    UnknownCharacter,
    /// The payload cannot be structurally represented/stored (never a value verdict).
    Unstorable,
}

/// The per-Proposal gate decision supplied by the **external** gate producer (M2).
///
/// B6a never constructs `Rejected(LowValue)` from its own value model — it only
/// applies whatever decision the producer hands it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateDecision {
    /// Promote the Proposal to a formal Memory.
    Accepted,
    /// Reject the Proposal for the given typed reason.
    Rejected(RejectionReason),
}

/// The outcome of applying a [`GateDecision`] to a Proposal (M2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateOutcome {
    /// The Proposal was promoted; carries the complete promotion result — the
    /// formal `MemoryId` and the `Written` notification(s) (Fix 2). Gate
    /// acceptance and formal promotion are one domain operation, so the caller
    /// receives the full result rather than losing half of it.
    Promoted(PromoteResult),
    /// The Proposal was rejected for the given reason (audit record retained).
    Rejected(RejectionReason),
}

/// Independent Proposal lifecycle (never overlapping booleans).
///
/// `Accepted` **carries** the produced [`MemoryId`] (G1): the status *is* the
/// authoritative link to the formal Memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProposalStatus {
    /// Lazy: awaiting the per-Proposal gate decision.
    PendingGate,
    /// Promoted; structurally identifies its formal Memory (G1).
    Accepted {
        /// The formal memory produced by promotion.
        memory: MemoryId,
    },
    /// Rejected; remains an audit record but never became formal Memory.
    Rejected(RejectionReason),
}

/// Intake input for a new Proposal: the owning batch plus the raw Proposal body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProposal {
    /// The batch this Proposal belongs to (must already exist).
    pub batch: RecorderBatchId,
    /// The single proposed owner scope (Session + character), bound by the
    /// trusted caller — never by the untrusted Recorder (B6aR).
    pub scope: CharacterMemoryScope,
    /// The natural-language content.
    pub content: MemoryContent,
    /// The cited sources (non-empty, subset of the batch sources).
    pub cites: Vec<SourceRef>,
    /// The v4 audit fields, carried through the pending-gate hop.
    ///
    /// A Proposal is where provenance is actually *known* — the extractor just
    /// read the source turn. If it were only accepted at revision-append time it
    /// would have to be reconstructed after the fact at promotion, which is
    /// exactly the kind of guessing `created_at` forbids.
    #[serde(default)]
    pub provenance: RevisionProvenance,
}

impl NewProposal {
    /// Build an intake input for a new Proposal with no recorded provenance.
    pub fn new(
        batch: RecorderBatchId,
        scope: CharacterMemoryScope,
        content: MemoryContent,
        cites: Vec<SourceRef>,
    ) -> Self {
        Self {
            batch,
            scope,
            content,
            cites,
            provenance: RevisionProvenance::unknown(),
        }
    }

    /// Build an intake input carrying audit provenance.
    pub fn with_provenance(
        batch: RecorderBatchId,
        scope: CharacterMemoryScope,
        content: MemoryContent,
        cites: Vec<SourceRef>,
        provenance: RevisionProvenance,
    ) -> Self {
        Self {
            batch,
            scope,
            content,
            cites,
            provenance,
        }
    }
}

/// The authoritative, owned read model of a stored Proposal (CR-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalRecord {
    /// The Proposal id (also the promotion identity, DP3).
    pub id: MemoryProposalId,
    /// The batch the Proposal belongs to.
    pub batch: RecorderBatchId,
    /// The single owner scope (one character inside one Session fact space, B6aR).
    pub scope: CharacterMemoryScope,
    /// The natural-language content.
    pub content: MemoryContent,
    /// The cited sources.
    pub cites: Vec<SourceRef>,
    /// The Proposal lifecycle status.
    pub status: ProposalStatus,
    /// The v4 audit fields recorded at intake, handed to the genesis revision on
    /// promotion.
    #[serde(default)]
    pub provenance: RevisionProvenance,
}
