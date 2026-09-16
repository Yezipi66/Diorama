//! The force-write input — final user authorization that bypasses the ordinary
//! value gate (§9).
//!
//! A slash (`/remember`, `/mem`) or confirmed natural-language force write is
//! **final user authorization**. It bypasses Recorder generation, the ordinary
//! value/worth gate, triviality rejection, and the "Recorder must have selected
//! it" requirement — proceeding directly to formal `Active` Memory. Only
//! domain-/execution-integrity checks remain (valid owner, structural content,
//! idempotency, provenance); these must **not** reintroduce a value gate or a
//! safety judgment (DP4).

use serde::{Deserialize, Serialize};

use super::authority::WriteAuthority;
use super::content::MemoryContent;
use super::provenance::RevisionProvenance;
use super::scope::CharacterMemoryScope;
use super::source::SourceRef;

/// A single-target force-write request (§9).
///
/// Multi-target force writes are the caller invoking this once per resolved
/// target scope, producing one independent Memory per target — never a jointly
/// owned Memory. `write_authority` must be one of the two explicit tiers
/// ([`WriteAuthority::ExplicitIntentConfirmed`] / [`WriteAuthority::SlashCommand`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceWrite {
    /// The single, already-resolved target owner scope (explicit Session +
    /// character, B6aR).
    pub scope: CharacterMemoryScope,
    /// The natural-language content (validated only for structural storability).
    pub content: MemoryContent,
    /// The explicit write authority tier (must be a force-write tier).
    pub write_authority: WriteAuthority,
    /// The provenance sources for the write (may be empty for a pure user write).
    pub sources: Vec<SourceRef>,
    /// The v4 audit fields to stamp on the genesis revision.
    ///
    /// ⚠ This participates in structural equality, and structural equality is
    /// what drives force-write idempotency (M1). Replaying the same key with
    /// different provenance is therefore an `IdempotencyConflict`, not a silent
    /// replay — which is correct: two writes that disagree about where the
    /// content came from are not the same write.
    #[serde(default)]
    pub provenance: RevisionProvenance,
}

impl ForceWrite {
    /// Build a force-write request with no recorded provenance.
    ///
    /// Signature deliberately unchanged (see [`super::content::MemoryContent::new`]).
    pub fn new(
        scope: CharacterMemoryScope,
        content: MemoryContent,
        write_authority: WriteAuthority,
        sources: Vec<SourceRef>,
    ) -> Self {
        Self {
            scope,
            content,
            write_authority,
            sources,
            provenance: RevisionProvenance::unknown(),
        }
    }

    /// Build a force-write request carrying audit provenance.
    pub fn with_provenance(
        scope: CharacterMemoryScope,
        content: MemoryContent,
        write_authority: WriteAuthority,
        sources: Vec<SourceRef>,
        provenance: RevisionProvenance,
    ) -> Self {
        Self {
            scope,
            content,
            write_authority,
            sources,
            provenance,
        }
    }
}
