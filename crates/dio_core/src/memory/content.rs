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
//!
//! # Category anchors and DP5
//!
//! [`MemoryContent::categories`] is a retrieval asset stored **beside** the
//! body, never inside it. DP5 forbids derived keywords from entering the body
//! *string*, because the body is handed verbatim to the roleplay model and
//! derived tokens would corrupt the fiction. A sibling field does not violate
//! that rule — and [`MemoryContent::visible_text`] proves it structurally by
//! returning the body alone.
//!
//! Categories live here rather than on [`super::Revision`] for one concrete
//! reason: the retrieval side never sees a `Revision`. It reads
//! [`super::ActiveMemoryHead`], which carries `content`. Putting the field on
//! `MemoryContent` therefore reaches the write path *and* the read path with one
//! field, and leaves `NewRevision` untouched.
//!
//! They inherit the immutability of the enclosing `Revision`, which is what
//! makes vector invalidation automatic: `VectorKey` identity is
//! `(revision_id, contract_id)`, so re-categorizing mints a new `RevisionId` and
//! strands the old vector. Had categories lived in a mutable side-table, editing
//! them would leave `VectorKey` byte-identical and stale vectors would be served
//! silently.

use serde::{Deserialize, Serialize};

use super::category::Categories;
use super::subject::SubjectRef;

/// The authoritative natural-language content of one Memory revision (DP5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryContent {
    /// The natural-language body. Free-form; never semantically parsed by B6a.
    pub body: String,
    /// The content/schema version of the body shape.
    pub schema_version: u32,
    /// Retrieval-only category anchors (0..=3), assigned once at write time.
    ///
    /// **Empty is normal**, not missing: a writer that is unsure must assign
    /// none, because a wrong category measured *worse* than no category at all
    /// (hit@1 40.0% vs 43.3%, n=30).
    ///
    /// `#[serde(default)]` keeps every payload written before this field
    /// existed parseable — they decode to "no categories", which is exactly the
    /// truth about them.
    #[serde(default)]
    pub categories: Categories,
    /// Who this memory is **about** (v4), which is not the same question as
    /// whose scope it lives in — one scope routinely holds memories about the
    /// owner, their relatives, the player, and their cat.
    ///
    /// `None` is normal, not missing: pre-v4 content and any writer that could
    /// not attribute the memory both land here truthfully.
    ///
    /// ⛔ It is **not** part of [`MemoryContent::embedding_text`]. That is a
    /// measured decision, not an oversight — see [`super::subject`] for the
    /// bench readings. Keeping it out is what lets v4 ship without touching
    /// `PREPROCESSING_SCHEMA_VERSION_V2` or invalidating a single vector.
    #[serde(default)]
    pub subject_ref: Option<SubjectRef>,
}

impl MemoryContent {
    /// Build a content body at a given schema version, with no categories.
    ///
    /// The signature is deliberately unchanged so that all existing call sites
    /// keep compiling and keep meaning exactly what they meant before.
    pub fn new(body: impl Into<String>, schema_version: u32) -> Self {
        Self {
            body: body.into(),
            schema_version,
            categories: Categories::empty(),
            subject_ref: None,
        }
    }

    /// Build a content body carrying category anchors.
    pub fn with_categories(
        body: impl Into<String>,
        schema_version: u32,
        categories: Categories,
    ) -> Self {
        Self {
            body: body.into(),
            schema_version,
            categories,
            subject_ref: None,
        }
    }

    /// Build a content body carrying category anchors **and** a subject.
    ///
    /// Additive in the same style as [`MemoryContent::with_categories`]: the two
    /// older constructors keep their signatures and their exact former meaning,
    /// so every existing call site keeps compiling and keeps saying what it
    /// already said.
    pub fn with_subject_ref(
        body: impl Into<String>,
        schema_version: u32,
        categories: Categories,
        subject_ref: Option<SubjectRef>,
    ) -> Self {
        Self {
            body: body.into(),
            schema_version,
            categories,
            subject_ref,
        }
    }

    /// The subject this memory is about, if one was recorded.
    pub fn subject(&self) -> Option<&SubjectRef> {
        self.subject_ref.as_ref()
    }

    /// The text the roleplay model is allowed to see: the body, and only the
    /// body.
    ///
    /// This is DP5 made structural. Anchors are spliced in exactly one place —
    /// on the way into the embedder — and this method is the reason that splice
    /// cannot leak into the prompt.
    pub fn visible_text(&self) -> &str {
        &self.body
    }

    /// The text handed to the embedder: `"[类目…] "` prefix + body.
    ///
    /// With no categories this returns the body unchanged, so an uncategorized
    /// memory embeds byte-identically to how it did before this feature existed.
    /// That property is what makes the rollout safe for existing rows.
    ///
    /// ⚠ Changing this assembly changes every embedded document. It **must** be
    /// accompanied by a `PREPROCESSING_SCHEMA_VERSION_V2` bump, otherwise
    /// `VectorKey` — whose identity is `(revision_id, contract_id)` — stays
    /// byte-identical while the embedded text changes, and stale vectors are
    /// silently reused.
    ///
    /// ⛔ [`MemoryContent::subject_ref`] is **absent from this assembly on
    /// purpose** (measured `NO_EFFECT` on both shipped models, and the raw-id
    /// form actively *lost* ground). Its absence is what keeps v4 free: the
    /// embedded text is byte-identical to v3 for every row, so no vector is
    /// invalidated and `PREPROCESSING_SCHEMA_VERSION_V2` does not move.
    pub fn embedding_text(&self) -> String {
        format!("{}{}", self.categories.anchor_prefix(), self.body)
    }

    /// Whether the body is structurally storable (non-empty after trimming).
    ///
    /// This is the **only** content judgment B6a makes: structural
    /// representability, never a semantic value/safety verdict (DP4).
    pub fn is_storable(&self) -> bool {
        !self.body.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cats() -> Categories {
        Categories::new(["体质", "禁忌"]).expect("valid categories")
    }

    /// ⭐ The mechanical guarantee that v4 invalidates no existing vector.
    ///
    /// If a future edit ever splices `subject_ref` into the embedded text, this
    /// test fails and says so *before* the change ships without the
    /// accompanying `PREPROCESSING_SCHEMA_VERSION_V2` bump — which is the
    /// failure mode that silently reuses stale vectors.
    #[test]
    fn subject_ref_does_not_change_embedding_text() {
        let plain = MemoryContent::with_categories("畏光，白天出门必须戴帷帽", 1, cats());
        let with_subject = MemoryContent::with_subject_ref(
            "畏光，白天出门必须戴帷帽",
            1,
            cats(),
            Some(SubjectRef::new("苏晚").expect("valid subject")),
        );
        assert_eq!(plain.embedding_text(), with_subject.embedding_text());
    }

    /// The same property for a subject that is not any character card — the
    /// case free-text `SubjectRef` exists for.
    #[test]
    fn cardless_subject_does_not_change_embedding_text() {
        let plain = MemoryContent::new("怕水，从不靠近河边", 1);
        let with_subject = MemoryContent::with_subject_ref(
            "怕水，从不靠近河边",
            1,
            Categories::empty(),
            Some(SubjectRef::new("苏晚的母亲").expect("valid subject")),
        );
        assert_eq!(plain.embedding_text(), with_subject.embedding_text());
        assert_eq!(with_subject.embedding_text(), "怕水，从不靠近河边");
    }

    /// The subject must never reach the roleplay prompt either (DP5).
    #[test]
    fn subject_ref_is_not_visible_text() {
        let content = MemoryContent::with_subject_ref(
            "怕水",
            1,
            Categories::empty(),
            Some(SubjectRef::new("苏晚的母亲").expect("valid subject")),
        );
        assert_eq!(content.visible_text(), "怕水");
    }

    #[test]
    fn older_constructors_leave_no_subject() {
        assert!(MemoryContent::new("x", 1).subject().is_none());
        assert!(MemoryContent::with_categories("x", 1, cats())
            .subject()
            .is_none());
    }
}
