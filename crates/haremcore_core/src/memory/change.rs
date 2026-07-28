//! The durable, ordered retrieval-sync change log (§10, CR-2).
//!
//! These are **index-synchronization facts** a future B6c retrieval/index
//! consumes to stay consistent (add/refresh/drop vectors on create/revision/
//! delete). They are authoritative-fact-derived, so an index can always be
//! rebuilt from the log; the store never depends on the index. The authoritative
//! repository exposes **no** embedding/vector/keyword/similarity method.
//!
//! Rollback emits **one** minimal [`MemoryChangeEvent::EffectiveRevisionChanged`]
//! (CR-2) — an index-sync fact, **not** a rollback audit object: it carries only
//! the memory id and the now-current revision id, with no invalidation reason,
//! rollback tree, or heavy metadata.

use serde::{Deserialize, Serialize};

use super::ids::{MemoryId, RevisionId};
use super::scope::CharacterMemoryScope;

/// A typed, ordered change event for retrieval-index synchronization (§10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MemoryChangeEvent {
    /// A formal Memory was created with its genesis head.
    Created {
        /// The new memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
        /// The genesis head revision.
        head: RevisionId,
    },
    /// A new effective revision was appended to a Memory's head.
    RevisionAdded {
        /// The memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
        /// The newly appended revision.
        revision: RevisionId,
    },
    /// The effective head moved (rollback / head move) (CR-2).
    EffectiveRevisionChanged {
        /// The memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
        /// The now-current head revision.
        current_revision: RevisionId,
    },
    /// A Memory was deprecated.
    Deprecated {
        /// The memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
    },
    /// A Memory was soft-deleted.
    SoftDeleted {
        /// The memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
    },
    /// A soft-deleted Memory was reactivated.
    Reactivated {
        /// The memory.
        memory: MemoryId,
        /// The owning scope, repository-derived from `MemoryRecord.scope` (B6aR).
        scope: CharacterMemoryScope,
    },
}

/// A monotonic cursor into the change log for incremental consumption (§10).
///
/// It is an opaque position; `changes_since` returns all events at or after the
/// cursor plus the next cursor to resume from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct ChangeCursor(pub u64);

impl ChangeCursor {
    /// The starting cursor (before any event).
    pub fn start() -> Self {
        ChangeCursor(0)
    }

    /// The underlying position value.
    pub fn value(&self) -> u64 {
        self.0
    }
}
