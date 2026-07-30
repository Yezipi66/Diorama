//! Provisional hybrid evaluation ordering (B6c2-α §9, O-2).
//!
//! **`provisional evaluation ordering` — NOT the final fusion contract.** This
//! α-only order exists solely to let evaluation observe a combined view; the
//! final fusion rule is decided later from real-model evidence (step 9). Only
//! authority-revalidated candidates ([`gate::GateOutcome`]) participate.
//!
//! Order (O-2):
//! 1. union by MemoryId, never the same Memory twice;
//! 2. Group A — both paths;
//! 3. Group B — semantic-only;
//! 4. Group C — lexical-only;
//! 5. Groups A & B sort by finite semantic similarity **descending**;
//! 6. Group C retains B6c1 lexical order;
//! 7. ties: `LogicalSeq` ascending, then `MemoryId` ascending.

use haremcore_core::memory::MemoryId;

use crate::attribution::LexicalScoreEvidence;

use super::attribution::{HybridAttribution, HybridSource};
use super::gate::GateOutcome;

/// One authorized lexical result, in B6c1 lexical order.
#[derive(Debug, Clone, PartialEq)]
pub struct LexicalEntry {
    pub memory: MemoryId,
    pub evidence: LexicalScoreEvidence,
}

/// One authorized semantic result, in semantic ranking order.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticEntry {
    pub memory: MemoryId,
    pub similarity: f32,
}

/// Build the provisional hybrid evaluation view over authorized candidates (O-2).
///
/// `lexical` must be in B6c1 lexical order and `semantic` in semantic ranking
/// order; both contain **only** authority-revalidated Memories. Positions are
/// assigned zero-based from the final provisional order.
pub fn provisional_hybrid_order(
    gate: &GateOutcome,
    lexical: &[LexicalEntry],
    semantic: &[SemanticEntry],
) -> Vec<HybridAttribution> {
    fn sim_of(semantic: &[SemanticEntry], m: &MemoryId) -> Option<f32> {
        semantic
            .iter()
            .find(|e| &e.memory == m)
            .map(|e| e.similarity)
    }
    fn ev_of(lexical: &[LexicalEntry], m: &MemoryId) -> Option<LexicalScoreEvidence> {
        lexical.iter().find(|e| &e.memory == m).map(|e| e.evidence)
    }

    // Ordered (memory, source) plan: Group A (both) then Group B (semantic-only)
    // preserve the incoming semantic order (already similarity-desc → seq-asc →
    // memory-asc from `rank_universe`); Group C (lexical-only) retains B6c1 order.
    let mut plan: Vec<(MemoryId, HybridSource)> = Vec::new();
    for s in semantic {
        let source = if ev_of(lexical, &s.memory).is_some() {
            HybridSource::Both
        } else {
            HybridSource::SemanticOnly
        };
        plan.push((s.memory.clone(), source));
    }
    // Reorder so all `Both` precede all `SemanticOnly`, each keeping semantic order.
    plan.sort_by_key(|(_, src)| match src {
        HybridSource::Both => 0u8,
        HybridSource::SemanticOnly => 1u8,
        HybridSource::LexicalOnly => 2u8,
    });
    // `sort_by_key` is stable, so intra-group semantic order is preserved.
    for l in lexical {
        if sim_of(semantic, &l.memory).is_none() {
            plan.push((l.memory.clone(), HybridSource::LexicalOnly));
        }
    }

    let mut out = Vec::new();
    for (memory, source) in plan {
        if let Some(head) = gate.authorized.get(&memory) {
            out.push(HybridAttribution {
                memory: head.memory.clone(),
                revision: head.revision.clone(),
                scope: head.scope.clone(),
                position: out.len() as u64,
                source,
                semantic_similarity: sim_of(semantic, &memory),
                lexical: ev_of(lexical, &memory),
            });
        }
    }
    out
}
