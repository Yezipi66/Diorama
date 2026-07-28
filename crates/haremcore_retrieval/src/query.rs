//! The B6c1 retrieval query contract (§7).

use haremcore_core::memory::CharacterMemoryScope;

/// A scope-bound lexical retrieval query.
///
/// `current_user_input` is **read-only**: it is used only to derive query grams
/// and is never rewritten, compressed, replaced, or truncated (JI-2). Recent
/// Context is intentionally absent in B6c1 because it has no real producer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalQuery {
    /// The single authoritative ownership scope to retrieve within.
    pub scope: CharacterMemoryScope,
    /// The current user input, read-only, used only to build query grams.
    pub current_user_input: String,
}

impl RetrievalQuery {
    /// Build a scope-bound query from the current user input.
    pub fn new(scope: CharacterMemoryScope, current_user_input: impl Into<String>) -> Self {
        Self {
            scope,
            current_user_input: current_user_input.into(),
        }
    }
}
