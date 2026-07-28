//! Projection of matched Memories into model-visible candidates (§9).
//!
//! Each matched Memory becomes an `Annotated<MemoryCandidate>` whose `text` is
//! the **complete** authoritative head body. Annotations are fixed and
//! deterministic — `Priority::Middle` / `Compressibility::Summarizable`,
//! matching the Composer's static slot-80 row — never a subjective
//! importance/quality/confidence judgment. The model-visible text carries no
//! `MemoryId`, `RevisionId`, score, `SourceRef`, or provenance.

use haremcore_core::axes::{Annotated, Compressibility, Priority};
use haremcore_core::scope::MemoryCandidate;

use crate::rank::RetrievedMemory;

/// Project one matched Memory into a model-visible annotated candidate.
pub fn project_one(matched: &RetrievedMemory) -> Annotated<MemoryCandidate> {
    Annotated::new(
        MemoryCandidate {
            text: matched.visible_text.clone(),
        },
        Priority::Middle,
        Compressibility::Summarizable,
    )
}

/// Project the **complete** matched set, preserving its deterministic order.
///
/// The resulting `Vec` order becomes the Composer sub-index order at slot 80.
pub fn project_all(matches: &[RetrievedMemory]) -> Vec<Annotated<MemoryCandidate>> {
    matches.iter().map(project_one).collect()
}
