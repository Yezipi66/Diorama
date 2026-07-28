//! Shared builders for the store test suites.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use haremcore_core::memory::{
    BatchIdempotencyKey, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey, MemoryContent,
    RecorderBatchInput, SourceRef, WriteAuthority,
};
use haremcore_core::session::{CharacterId, OutputAttemptId, SessionId};

/// A `(session, character)` target scope.
pub fn scope(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character))
}

/// A source reference in `session`, spoken by `speaker`, attempt `attempt`.
pub fn source(session: &str, attempt: &str, speaker: &str) -> SourceRef {
    SourceRef::new(
        SessionId::new(session),
        OutputAttemptId::new(attempt),
        CharacterId::new(speaker),
    )
}

pub fn content(body: &str) -> MemoryContent {
    MemoryContent::new(body, 1)
}

/// A batch input whose single source is visible to every listed character.
pub fn batch_input(key: &str, src: SourceRef, visible_to: &[&str]) -> RecorderBatchInput {
    let mut sources = BTreeSet::new();
    sources.insert(src.clone());
    let mut visibility = BTreeMap::new();
    let who: BTreeSet<CharacterId> = visible_to.iter().map(|c| CharacterId::new(*c)).collect();
    visibility.insert(src, who);
    RecorderBatchInput::new(BatchIdempotencyKey::new(key), sources, visibility)
}

/// A confirmed force write into `target` scope.
pub fn force_write(target: CharacterMemoryScope, body: &str) -> ForceWrite {
    ForceWrite::new(
        target,
        content(body),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
    )
}

pub fn fw_key(key: &str) -> ForceWriteIdempotencyKey {
    ForceWriteIdempotencyKey::new(key)
}
