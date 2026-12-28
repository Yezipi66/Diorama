//! Non-destructive revisions with immutable ids and reusable effective labels
//! (DP2, CR-3, §8).
//!
//! Three distinct identifiers are kept separate:
//!
//! 1. an **immutable internal [`RevisionId`]** — assigned once, never rewritten
//!    or re-keyed, even on rollback;
//! 2. a **reusable effective [`RevisionLabel`]** (`rev1`, `rev2`, …) — the
//!    user-visible number retrieval follows; it lives on exactly one revision at
//!    a time and may be reused by a later (new-id) revision after rollback;
//! 3. a **lightweight archive label** (`invalid_1_rev3`) — a display-only marker
//!    on a superseded revision, distinguishing repeated supersessions.
//!
//! A revision is either **effective** (`effective_label = Some`, `archive_label
//! = None`) or **superseded** (`effective_label = None`, `archive_label =
//! Some`); its `RevisionId` is identical in both states — only the labels flip.

use serde::{Deserialize, Serialize};

use super::authority::WriteAuthority;
use super::content::MemoryContent;
use super::ids::{MemoryId, RevisionId};
use super::provenance::RevisionProvenance;

/// A reusable effective revision number, rendered as `rev{n}` (CR-3).
///
/// This is **not** the immutable id: the same label value may be reused by a
/// later revision after a rollback frees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RevisionLabel(pub u32);

impl RevisionLabel {
    /// The genesis effective label (`rev1`).
    pub const GENESIS: RevisionLabel = RevisionLabel(1);

    /// The numeric value of the label.
    pub fn value(&self) -> u32 {
        self.0
    }

    /// The next label in the effective lineage.
    pub fn next(&self) -> RevisionLabel {
        RevisionLabel(self.0 + 1)
    }

    /// Render the user-visible label string (`rev{n}`).
    pub fn render(&self) -> String {
        format!("rev{}", self.0)
    }
}

/// A monotonically increasing logical sequence stamp (creation order in B6a).
///
/// B6a uses logical order, not wall-clock time; this preserves original creation
/// order for `revision_history` inspection even after labels are reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LogicalSeq(pub u64);

/// One immutable, non-destructive revision of a Memory (§8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    /// Immutable internal identity — never rewritten or re-keyed (CR-3).
    pub id: RevisionId,
    /// Present (`Some`) while the revision is in the effective lineage.
    pub effective_label: Option<RevisionLabel>,
    /// Present (`Some`, e.g. `"invalid_1_rev3"`) once the revision is superseded.
    pub archive_label: Option<String>,
    /// The memory this revision belongs to.
    pub memory: MemoryId,
    /// The parent revision (by immutable id); `None` for the genesis revision.
    pub parent: Option<RevisionId>,
    /// The authoritative natural-language content of this revision.
    pub content: MemoryContent,
    /// Logical creation order (not wall-clock).
    pub seq: LogicalSeq,
    /// How this revision's write was authorized.
    pub authority: WriteAuthority,
    /// The v4 audit fields (version layer).
    ///
    /// Lives here rather than on [`MemoryContent`] because the retrieval path
    /// never sees a `Revision` — which is exactly the property that keeps audit
    /// data out of recall. [`RevisionProvenance::unknown`] is the honest value
    /// for every revision written before v4.
    #[serde(default)]
    pub provenance: RevisionProvenance,
}

impl Revision {
    /// Whether this revision is currently in the effective lineage.
    pub fn is_effective(&self) -> bool {
        self.effective_label.is_some()
    }
}

/// Input for appending a new revision to a Memory's current head (§8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRevision {
    /// The new revision's content.
    pub content: MemoryContent,
    /// How this revision's write was authorized.
    pub authority: WriteAuthority,
    /// The v4 audit fields to stamp on the resulting revision.
    #[serde(default)]
    pub provenance: RevisionProvenance,
    /// Every turn this revision rests on, for the state journal (contract §5.3).
    ///
    /// `provenance.source_turn` names one turn; an extraction update cites a
    /// whole window. The store journals the write with all of them as sources,
    /// so deleting any one retracts the revision. Not persisted on the revision
    /// row itself: the journal's source table is where it lives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<crate::transcript::TurnId>,
}

impl NewRevision {
    /// Build a new-revision input with no recorded provenance.
    ///
    /// The signature is deliberately unchanged so every existing call site keeps
    /// compiling and keeps meaning exactly what it meant before.
    pub fn new(content: MemoryContent, authority: WriteAuthority) -> Self {
        Self {
            content,
            authority,
            provenance: RevisionProvenance::unknown(),
            evidence: Vec::new(),
        }
    }

    /// Build a new-revision input carrying audit provenance.
    pub fn with_provenance(
        content: MemoryContent,
        authority: WriteAuthority,
        provenance: RevisionProvenance,
    ) -> Self {
        Self {
            content,
            authority,
            provenance,
            evidence: Vec::new(),
        }
    }

    /// The turns this revision rests on (see [`Self::evidence`]).
    #[must_use]
    pub fn with_evidence(mut self, turns: Vec<crate::transcript::TurnId>) -> Self {
        self.evidence = turns;
        self
    }
}
