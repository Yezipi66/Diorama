//! Provisional hybrid evaluation ordering (§9, O-2) — the α-only, NON-final view.
//!
//! Verifies: union by MemoryId (no duplicates), Group A (both) → Group B
//! (semantic-only) → Group C (lexical-only); A/B by semantic similarity
//! descending; C retains lexical order.

use haremcore_core::memory::{
    ActiveMemoryHead, CharacterMemoryScope, LogicalSeq, MemoryContent, MemoryId, RevisionId,
};
use haremcore_core::session::{CharacterId, SessionId};
use haremcore_retrieval::eval::InMemoryHeadSource;
use haremcore_retrieval::semantic::attribution::HybridSource;
use haremcore_retrieval::semantic::gate::{revalidate, CandidateIdentity};
use haremcore_retrieval::semantic::order::{provisional_hybrid_order, LexicalEntry, SemanticEntry};
use haremcore_retrieval::LexicalScoreEvidence;

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("s"), CharacterId::new("c"))
}

fn head(mem: &str, seq: u64) -> ActiveMemoryHead {
    ActiveMemoryHead {
        memory: MemoryId::new(mem),
        head: RevisionId::new(format!("{mem}#head")),
        scope: scope(),
        content: MemoryContent::new(format!("body {mem}"), 1),
        seq: LogicalSeq(seq),
    }
}

fn ev(inter: u32, q_total: u32) -> LexicalScoreEvidence {
    LexicalScoreEvidence { inter, q_total }
}

#[test]
fn provisional_order_groups_both_then_semantic_then_lexical() {
    let mut src = InMemoryHeadSource::new();
    for m in ["m-both1", "m-both2", "m-sem", "m-lex"] {
        src.push(head(m, 0));
    }
    let ids = |m: &str| CandidateIdentity {
        memory: MemoryId::new(m),
        scored_revision: RevisionId::new(format!("{m}#head")),
    };
    let gate = revalidate(
        &src,
        &scope(),
        &[ids("m-both1"), ids("m-both2"), ids("m-sem"), ids("m-lex")],
    )
    .unwrap();

    // Semantic order (already similarity-desc): both1(0.9), both2(0.7), sem(0.5).
    let semantic = vec![
        SemanticEntry {
            memory: MemoryId::new("m-both1"),
            similarity: 0.9,
        },
        SemanticEntry {
            memory: MemoryId::new("m-both2"),
            similarity: 0.7,
        },
        SemanticEntry {
            memory: MemoryId::new("m-sem"),
            similarity: 0.5,
        },
    ];
    // Lexical order: lex, both1, both2.
    let lexical = vec![
        LexicalEntry {
            memory: MemoryId::new("m-lex"),
            evidence: ev(1, 1),
        },
        LexicalEntry {
            memory: MemoryId::new("m-both1"),
            evidence: ev(1, 2),
        },
        LexicalEntry {
            memory: MemoryId::new("m-both2"),
            evidence: ev(1, 3),
        },
    ];

    let view = provisional_hybrid_order(&gate, &lexical, &semantic);

    let order: Vec<(String, HybridSource)> = view
        .iter()
        .map(|h| (h.memory.as_str().to_string(), h.source))
        .collect();
    assert_eq!(
        order,
        vec![
            ("m-both1".to_string(), HybridSource::Both),
            ("m-both2".to_string(), HybridSource::Both),
            ("m-sem".to_string(), HybridSource::SemanticOnly),
            ("m-lex".to_string(), HybridSource::LexicalOnly),
        ]
    );

    // Positions are a dense 0..N range; no Memory appears twice.
    let positions: Vec<u64> = view.iter().map(|h| h.position).collect();
    assert_eq!(positions, vec![0, 1, 2, 3]);

    // Both-path entries carry both evidences; semantic-only lacks lexical.
    let both1 = &view[0];
    assert!(both1.semantic_similarity.is_some());
    assert!(both1.lexical.is_some());
    let sem = &view[2];
    assert!(sem.semantic_similarity.is_some());
    assert!(sem.lexical.is_none());
    let lex = &view[3];
    assert!(lex.semantic_similarity.is_none());
    assert!(lex.lexical.is_some());
}
