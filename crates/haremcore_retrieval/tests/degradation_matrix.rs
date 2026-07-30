//! Full semantic-backend degradation matrix (§6).
//!
//! Every backend/integrity fault invalidates the WHOLE semantic branch (never a
//! partial per-candidate drop) and maps to a typed, user-safe diagnostic. The
//! lexical branch and rendering are unaffected (verified end-to-end in
//! `alpha_integration.rs`).

use haremcore_core::memory::{
    ActiveMemoryHead, CharacterMemoryScope, LogicalSeq, MemoryContent, MemoryId, RevisionId,
};
use haremcore_core::session::{CharacterId, SessionId};
use haremcore_retrieval::embedding::EmbeddingError;
use haremcore_retrieval::semantic::diagnostic::SemanticDiagnostic;
use haremcore_retrieval::{rank_universe, StubEmbeddingBackend, StubMode};

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("s"), CharacterId::new("c"))
}

fn heads() -> Vec<ActiveMemoryHead> {
    vec![
        ActiveMemoryHead {
            memory: MemoryId::new("m-a"),
            head: RevisionId::new("m-a#head"),
            scope: scope(),
            content: MemoryContent::new("喝茶看书", 1),
            seq: LogicalSeq(0),
        },
        ActiveMemoryHead {
            memory: MemoryId::new("m-b"),
            head: RevisionId::new("m-b#head"),
            scope: scope(),
            content: MemoryContent::new("苹果香蕉", 1),
            seq: LogicalSeq(1),
        },
    ]
}

fn run(mode: StubMode) -> Result<(), (EmbeddingError, SemanticDiagnostic)> {
    let stub = StubEmbeddingBackend::new(mode);
    match rank_universe(&stub, "喝茶", &heads()) {
        Ok(_) => Ok(()),
        Err(e) => {
            let diag = SemanticDiagnostic::from_embedding_error(&e);
            Err((e, diag))
        }
    }
}

#[test]
fn healthy_stub_produces_a_universe() {
    assert!(run(StubMode::Healthy).is_ok());
}

#[test]
fn artifact_unavailable_degrades_to_backend_unavailable() {
    let (_, d) = run(StubMode::ArtifactUnavailable).unwrap_err();
    assert_eq!(d, SemanticDiagnostic::BackendUnavailable);
}

#[test]
fn runtime_init_degrades_to_backend_unavailable() {
    let (_, d) = run(StubMode::RuntimeInit).unwrap_err();
    assert_eq!(d, SemanticDiagnostic::BackendUnavailable);
}

#[test]
fn query_embed_failure_degrades_to_invalid_output() {
    let (_, d) = run(StubMode::QueryEmbedFailed).unwrap_err();
    assert_eq!(d, SemanticDiagnostic::BackendInvalidOutput);
}

#[test]
fn document_embed_failure_degrades_to_invalid_output() {
    let (_, d) = run(StubMode::DocumentEmbedFailed).unwrap_err();
    assert_eq!(d, SemanticDiagnostic::BackendInvalidOutput);
}

#[test]
fn non_finite_degrades_to_invalid_output() {
    let (e, d) = run(StubMode::NonFinite).unwrap_err();
    assert_eq!(e, EmbeddingError::NonFiniteOutput);
    assert_eq!(d, SemanticDiagnostic::BackendInvalidOutput);
}

#[test]
fn wrong_dimension_degrades_to_contract_mismatch() {
    let (_, d) = run(StubMode::WrongDimension).unwrap_err();
    assert_eq!(d, SemanticDiagnostic::ContractMismatch);
}

#[test]
fn output_count_mismatch_degrades_to_invalid_output() {
    let (e, d) = run(StubMode::DropOneDocument).unwrap_err();
    assert!(matches!(e, EmbeddingError::OutputCountMismatch { .. }));
    assert_eq!(d, SemanticDiagnostic::BackendInvalidOutput);
}

#[test]
fn diagnostics_never_expose_backend_detail() {
    // The user-safe Display carries no path/model bytes for any variant.
    for mode in [
        StubMode::ArtifactUnavailable,
        StubMode::RuntimeInit,
        StubMode::QueryEmbedFailed,
        StubMode::DocumentEmbedFailed,
        StubMode::NonFinite,
        StubMode::WrongDimension,
        StubMode::DropOneDocument,
    ] {
        if let Err((_, d)) = run(mode) {
            let s = format!("{d:?}");
            assert!(!s.contains('/'), "diagnostic leaked a path-like token: {s}");
        }
    }
}
