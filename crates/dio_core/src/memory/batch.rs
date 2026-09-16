//! Recorder batch intake — the authoritative container of source and visibility
//! authority (G2), and the structured Recorder result contract (§4).
//!
//! The **batch input**, not the Recorder output, owns source and visibility
//! authority. The Recorder cannot expand either set: every ingested Proposal
//! must belong to one existing batch, cite at least one source, cite **only**
//! sources contained in that batch, and have an owner authorized for **every**
//! cited source.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::content::MemoryContent;
use super::ids::{BatchIdempotencyKey, RecorderBatchId};
use super::provenance::RevisionProvenance;
use super::source::SourceRef;
use crate::session::CharacterId;

/// The authoritative input that records one Recorder batch (G2).
///
/// It owns the batch idempotency key, the **complete** authorized source set,
/// and the per-source knowledge visibility. Structural equality drives
/// idempotency-collision detection (M1): re-recording under the same key with a
/// different input is a conflict, not a silent replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderBatchInput {
    /// The batch-level idempotency key (DP3).
    pub idempotency_key: BatchIdempotencyKey,
    /// The complete authorized source set for this batch.
    pub sources: BTreeSet<SourceRef>,
    /// Per-source knowledge visibility (which character ids may know each source).
    pub visibility: BTreeMap<SourceRef, BTreeSet<CharacterId>>,
}

impl RecorderBatchInput {
    /// Build a batch input from its key, source set, and per-source visibility.
    pub fn new(
        idempotency_key: BatchIdempotencyKey,
        sources: BTreeSet<SourceRef>,
        visibility: BTreeMap<SourceRef, BTreeSet<CharacterId>>,
    ) -> Self {
        Self {
            idempotency_key,
            sources,
            visibility,
        }
    }

    /// Whether `owner` is authorized to know `source` under this batch.
    pub fn is_authorized(&self, source: &SourceRef, owner: &CharacterId) -> bool {
        self.visibility
            .get(source)
            .is_some_and(|set| set.contains(owner))
    }
}

/// One structured Proposal as emitted by the Recorder (a *hint*, not authority).
///
/// `proposed_owner` and `cites` are checked against the owning batch at intake;
/// the Recorder cannot introduce new source or recipient authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawProposal {
    /// The single proposed owner (exactly one internal `CharacterId`).
    pub proposed_owner: CharacterId,
    /// The natural-language content (validated only for structural storability).
    pub content: MemoryContent,
    /// The cited sources (must be non-empty and a subset of the batch sources).
    pub cites: Vec<SourceRef>,
    /// The v4 audit fields the Recorder observed while extracting.
    ///
    /// Like the rest of a `RawProposal` this is a **hint**, not authority: the
    /// intake caller remains free to drop or replace it. It is carried here
    /// because this is the only moment the source excerpt is still at hand.
    #[serde(default)]
    pub provenance: RevisionProvenance,
}

impl RawProposal {
    /// Build a raw proposal with no recorded provenance.
    pub fn new(proposed_owner: CharacterId, content: MemoryContent, cites: Vec<SourceRef>) -> Self {
        Self {
            proposed_owner,
            content,
            cites,
            provenance: RevisionProvenance::unknown(),
        }
    }

    /// Build a raw proposal carrying observed provenance.
    pub fn with_provenance(
        proposed_owner: CharacterId,
        content: MemoryContent,
        cites: Vec<SourceRef>,
        provenance: RevisionProvenance,
    ) -> Self {
        Self {
            proposed_owner,
            content,
            cites,
            provenance,
        }
    }
}

/// The structured result the Recorder returns for a processed batch (§4).
///
/// It always names its batch and carries zero or more proposals; an **empty**
/// proposal set is a valid result. Malformed single entries are dropped as
/// developer diagnostics by the intake caller while valid siblings proceed;
/// only a wholly unparseable response fails the batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderResult {
    /// The batch this result belongs to.
    pub batch: RecorderBatchId,
    /// Zero or more structured proposals (empty is valid).
    pub proposals: Vec<RawProposal>,
}

impl RecorderResult {
    /// Build a Recorder result for a batch.
    pub fn new(batch: RecorderBatchId, proposals: Vec<RawProposal>) -> Self {
        Self { batch, proposals }
    }
}
