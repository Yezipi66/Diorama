//! In-memory semantic retrieval core (B6c2-α).
//!
//! Honest terminology (§5): this module builds the **semantic ranked universe** —
//! *every* valid, scope-bound Active Head scored by cosine similarity and ordered
//! deterministically. It is **not** a threshold-filtered "match set"; α invents
//! no cosine threshold. A high or low score is only a ranking signal, never a
//! product claim of relevance.
//!
//! The result is a set of **hints** ([`SemanticHint`]) carrying identity + score
//! only. A hint is **not authorized for injection** — the authority gate
//! ([`gate`]) re-reads the scope and revalidates every candidate against the
//! current authoritative Head before any body is projected.
//!
//! Determinism (SD-2): real finite `f32` cosine; non-finite is rejected; total
//! order via [`f32::total_cmp`] descending; ties break `LogicalSeq` ascending
//! then `MemoryId` ascending. No quantization.

pub mod attribution;
pub mod diagnostic;
pub mod gate;
pub mod orchestrate;
pub mod order;

use haremcore_core::memory::{ActiveMemoryHead, LogicalSeq, MemoryId, RevisionId};

use crate::embedding::{Embedding, EmbeddingAdapter, EmbeddingError};

/// A finite cosine similarity in `[-1.0, 1.0]` (construction rejects non-finite).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticSimilarity(f32);

impl SemanticSimilarity {
    /// Wrap a similarity, rejecting `NaN`/`±∞` (SD-2, O-1).
    pub fn new_finite(v: f32) -> Result<Self, EmbeddingError> {
        if v.is_finite() {
            Ok(SemanticSimilarity(v))
        } else {
            Err(EmbeddingError::NonFiniteOutput)
        }
    }

    /// The raw finite value.
    pub fn value(self) -> f32 {
        self.0
    }
}

/// A semantic ranking **hint** — identity + score, never a body (§4 read #1).
///
/// `revision` is the exact head Revision that was embedded and scored. The
/// authority gate later refuses to apply this score to any *different* Revision.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticHint {
    /// The scored Memory.
    pub memory: MemoryId,
    /// The head Revision embedded/scored (the score is bound to *this* Revision).
    pub revision: RevisionId,
    /// Deterministic tie-break only (never freshness/relevance).
    pub seq: LogicalSeq,
    /// Finite cosine similarity of the query against this head body.
    pub similarity: SemanticSimilarity,
}

/// Cosine similarity of two equal-dimension finite embeddings.
///
/// Returns [`EmbeddingError::DimensionMismatch`] on unequal dimensions and
/// [`EmbeddingError::NonFiniteOutput`] if the computed value is non-finite (e.g.
/// underflow to a degenerate norm). A zero-norm vector yields `0.0`.
pub fn cosine(a: &Embedding, b: &Embedding) -> Result<SemanticSimilarity, EmbeddingError> {
    if a.dimension() != b.dimension() {
        return Err(EmbeddingError::DimensionMismatch {
            expected: a.dimension() as u32,
            actual: b.dimension() as u32,
        });
    }
    let mut dot = 0f32;
    let mut na = 0f32;
    let mut nb = 0f32;
    for (x, y) in a.values().iter().zip(b.values().iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    let sim = if denom > 0.0 { dot / denom } else { 0.0 };
    SemanticSimilarity::new_finite(sim)
}

/// Build the **semantic ranked universe** from Read #1 heads (§4/§5).
///
/// Embeds the query and every head body (the exact Read #1 `(MemoryId,
/// RevisionId)` pairs), computes cosine, and returns hints ordered by
/// `similarity` descending → `LogicalSeq` ascending → `MemoryId` ascending.
///
/// This is the full universe — **no threshold, no top-k** (D-10). Any backend or
/// integrity fault (non-finite, dimension mismatch, output-count mismatch, embed
/// failure, …) is returned as a typed [`EmbeddingError`] so the orchestrator can
/// invalidate the *whole* semantic branch (§6) — never a silent per-candidate drop.
pub fn rank_universe<A: EmbeddingAdapter + ?Sized>(
    adapter: &A,
    query_text: &str,
    heads: &[ActiveMemoryHead],
) -> Result<Vec<SemanticHint>, EmbeddingError> {
    let query_vec = adapter.embed_query(query_text).map_err(map_query_err)?;

    // ⭐ The single point where category anchors enter the pipeline.
    //
    // `embedding_text()` prepends `"[类目…] "`; the visible path
    // (`rank.rs` lexical scoring, `gate.rs`, the composer) keeps reading
    // `content.body`, so the roleplay model's input is byte-identical to what
    // it was before anchors existed. That split is DP5 made structural: derived
    // keywords help retrieval without ever entering the fiction.
    //
    // With no categories `embedding_text()` returns the body unchanged, so
    // uncategorized memories embed exactly as before — which is what makes this
    // safe for every pre-existing row.
    //
    // ⚠ Because each head is embedded independently and scored by its own
    // cosine against the query, an anchor on one memory cannot perturb another
    // memory's score. There is no cross-document pooling here.
    let documents: Vec<String> = heads.iter().map(|h| h.content.embedding_text()).collect();
    let doc_refs: Vec<&str> = documents.iter().map(String::as_str).collect();
    let doc_vecs = adapter.embed_documents(&doc_refs).map_err(map_doc_err)?;

    if doc_vecs.len() != heads.len() {
        return Err(EmbeddingError::OutputCountMismatch {
            expected: heads.len(),
            actual: doc_vecs.len(),
        });
    }

    let expected_dim = adapter.metadata().dimension;
    if query_vec.dimension() as u32 != expected_dim {
        return Err(EmbeddingError::DimensionMismatch {
            expected: expected_dim,
            actual: query_vec.dimension() as u32,
        });
    }

    let mut hints = Vec::with_capacity(heads.len());
    for (head, doc_vec) in heads.iter().zip(doc_vecs.iter()) {
        if doc_vec.dimension() as u32 != expected_dim {
            return Err(EmbeddingError::DimensionMismatch {
                expected: expected_dim,
                actual: doc_vec.dimension() as u32,
            });
        }
        let similarity = cosine(&query_vec, doc_vec)?;
        hints.push(SemanticHint {
            memory: head.memory.clone(),
            revision: head.head.clone(),
            seq: head.seq,
            similarity,
        });
    }

    hints.sort_by(|a, b| {
        b.similarity
            .value()
            .total_cmp(&a.similarity.value())
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.memory.cmp(&b.memory))
    });
    Ok(hints)
}

/// Normalize any query-side embedding failure to a query-embed category.
fn map_query_err(e: EmbeddingError) -> EmbeddingError {
    match e {
        EmbeddingError::ArtifactUnavailable
        | EmbeddingError::RuntimeInit(_)
        | EmbeddingError::ContractMismatch => e,
        EmbeddingError::NonFiniteOutput => EmbeddingError::NonFiniteOutput,
        other => EmbeddingError::QueryEmbedFailed(other.to_string()),
    }
}

/// Normalize any document-side embedding failure to a document-embed category.
fn map_doc_err(e: EmbeddingError) -> EmbeddingError {
    match e {
        EmbeddingError::ArtifactUnavailable
        | EmbeddingError::RuntimeInit(_)
        | EmbeddingError::OutputCountMismatch { .. }
        | EmbeddingError::DimensionMismatch { .. }
        | EmbeddingError::ContractMismatch => e,
        EmbeddingError::NonFiniteOutput => EmbeddingError::NonFiniteOutput,
        other => EmbeddingError::DocumentEmbedFailed(other.to_string()),
    }
}
