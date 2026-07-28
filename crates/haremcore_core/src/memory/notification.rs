//! User-notification events and the structured operation results that deliver
//! them (§6, G3).
//!
//! User-notification events are a **distinct channel** from the durable
//! retrieval-sync [`super::change::MemoryChangeEvent`]s. A `Written`
//! notification leaves the domain by being **part of the operation's return
//! value** ([`PromoteResult`] / [`ForceWriteResult`]) — never via a hidden side
//! channel. Idempotent retry replays the original result, so no logically
//! duplicate notification is produced.

use serde::{Deserialize, Serialize};

use super::authority::WriteAuthority;
use super::ids::MemoryId;
use super::scope::CharacterMemoryScope;

/// A user-facing notification event (§6).
///
/// This is *not* a durable index-sync fact; a presentation layer renders it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MemoryNotification {
    /// An accepted write (auto-promote or forced) produced a formal Memory.
    Written {
        /// The formal memory that was written.
        memory: MemoryId,
        /// The owner scope of the written memory (Session + character, B6aR).
        scope: CharacterMemoryScope,
        /// How the write was authorized.
        source: WriteAuthority,
    },
}

/// The structured result of an atomic promotion (§6, §7a).
///
/// Carries the produced `MemoryId` **and** the notification(s) it produced.
/// Replayed verbatim on idempotent retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromoteResult {
    /// The formal memory produced by promotion.
    pub memory: MemoryId,
    /// The user notification(s) produced (empty on nothing to notify).
    pub notifications: Vec<MemoryNotification>,
}

/// The structured result of a single-target force write (§6, §9).
///
/// A multi-target force write is the caller invoking `force_write` once per
/// target, yielding one `ForceWriteResult` per target — never a jointly owned
/// Memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceWriteResult {
    /// The formal memory produced by the force write.
    pub memory: MemoryId,
    /// The user notification(s) produced.
    pub notifications: Vec<MemoryNotification>,
}
