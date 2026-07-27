//! The authoritative natural-language Memory body (DP5).
//!
//! B6a keeps Memory content deliberately **simple and general**: a free
//! natural-language body plus a content/schema version. The body may be one or
//! many sentences and is **not** semantically parsed, scored, or validated by
//! B6a; it must be able to carry facts, preferences, relationships, promises,
//! shared experiences, and retrospective information that no rigid schema fits.
//!
//! Stable information needed for management, inspection, audit, validation, and
//! future retrieval lives **outside** this body as authoritative metadata on the
//! surrounding records (ids, owner, revision label, status, provenance, gate
//! decision, …). Embeddings, vectors, retrieval scores, index metadata, and
//! derived keywords are future B6c retrieval assets and are **not** part of this
//! authoritative body.

use serde::{Deserialize, Serialize};

/// The authoritative natural-language content of one Memory revision (DP5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryContent {
    /// The natural-language body. Free-form; never semantically parsed by B6a.
    pub body: String,
    /// The content/schema version of the body shape.
    pub schema_version: u32,
}

impl MemoryContent {
    /// Build a content body at a given schema version.
    pub fn new(body: impl Into<String>, schema_version: u32) -> Self {
        Self {
            body: body.into(),
            schema_version,
        }
    }

    /// Whether the body is structurally storable (non-empty after trimming).
    ///
    /// This is the **only** content judgment B6a makes: structural
    /// representability, never a semantic value/safety verdict (DP4).
    pub fn is_storable(&self) -> bool {
        !self.body.trim().is_empty()
    }
}
