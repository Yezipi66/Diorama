//! Stub-backed structural verification of the semantic core: cosine integrity,
//! deterministic ranked-universe ordering, batch-size invariance (SD-2, §5).
//!
//! JI-8: the stub is NOT a semantic claim — these tests verify *structure and
//! determinism* only, never semantic quality.

use haremcore_core::memory::{
    ActiveMemoryHead, CharacterMemoryScope, LogicalSeq, MemoryContent, MemoryId, RevisionId,
};
use haremcore_core::session::{CharacterId, SessionId};
use haremcore_retrieval::embedding::EmbeddingAdapter;
use haremcore_retrieval::{cosine, rank_universe, StubEmbeddingBackend};

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("s"), CharacterId::new("c"))
}

fn head(mem: &str, body: &str, seq: u64) -> ActiveMemoryHead {
    ActiveMemoryHead {
        memory: MemoryId::new(mem),
        head: RevisionId::new(format!("{mem}#head")),
        scope: scope(),
        content: MemoryContent::new(body, 1),
        seq: LogicalSeq(seq),
    }
}

#[test]
fn cosine_is_finite_and_bounded() {
    let stub = StubEmbeddingBackend::default();
    let a = stub.embed_query("你好世界").unwrap();
    let b = stub.embed_query("你好世界").unwrap();
    let s = cosine(&a, &b).unwrap();
    // Identical inputs -> cosine ~1.0.
    assert!((s.value() - 1.0).abs() < 1e-5, "got {}", s.value());
    assert!(s.value().is_finite());
}

#[test]
fn ranked_universe_is_complete_and_deterministic() {
    let stub = StubEmbeddingBackend::default();
    let heads = vec![
        head("m-a", "喝茶看书的日常记录", 0),
        head("m-b", "完全无关的水果苹果", 1),
        head("m-c", "喝茶看书的日常记录", 2),
    ];
    let r1 = rank_universe(&stub, "喝茶看书", &heads).unwrap();
    let r2 = rank_universe(&stub, "喝茶看书", &heads).unwrap();
    // Complete universe: every head is ranked (no threshold, no top-k).
    assert_eq!(r1.len(), heads.len());
    // Deterministic across runs.
    let ids1: Vec<_> = r1
        .iter()
        .map(|h| (h.memory.clone(), h.similarity.value()))
        .collect();
    let ids2: Vec<_> = r2
        .iter()
        .map(|h| (h.memory.clone(), h.similarity.value()))
        .collect();
    assert_eq!(ids1, ids2);
}

#[test]
fn matching_doc_outranks_disjoint_doc() {
    let stub = StubEmbeddingBackend::default();
    let heads = vec![
        head("m-match", "喝茶看书的日常", 0),
        head("m-far", "苹果香蕉葡萄西瓜", 1),
    ];
    let r = rank_universe(&stub, "喝茶看书", &heads).unwrap();
    assert_eq!(r[0].memory, MemoryId::new("m-match"));
}

#[test]
fn identical_docs_tie_break_by_seq_then_memory() {
    let stub = StubEmbeddingBackend::default();
    // Two identical bodies => equal similarity => deterministic tie-break.
    let heads = vec![head("m-z", "喝茶看书", 5), head("m-a", "喝茶看书", 5)];
    let r = rank_universe(&stub, "喝茶看书", &heads).unwrap();
    // Equal seq => MemoryId ascending: m-a before m-z.
    assert_eq!(r[0].memory, MemoryId::new("m-a"));
    assert_eq!(r[1].memory, MemoryId::new("m-z"));
}

#[test]
fn embedding_is_batch_size_invariant() {
    let stub = StubEmbeddingBackend::default();
    let all = ["记忆一", "记忆二", "记忆三"];
    let together = stub.embed_documents(&all).unwrap();
    let split_a = stub.embed_documents(&all[..1]).unwrap();
    let split_b = stub.embed_documents(&all[1..]).unwrap();
    assert_eq!(together[0], split_a[0]);
    assert_eq!(together[1], split_b[0]);
    assert_eq!(together[2], split_b[1]);
}
