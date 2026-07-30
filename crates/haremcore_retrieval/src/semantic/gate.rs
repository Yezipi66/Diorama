//! Two-read authority revalidation gate (B6c2-α §4, D-8).
//!
//! Read #1 bodies drive lexical scoring and semantic embedding, but those results
//! are only **hints**. Immediately before projection/injection this gate performs
//! **Read #2** — a fresh authoritative read of the same scope — and admits a
//! candidate identity `(MemoryId, scored RevisionId)` only if:
//!
//! - it is still `Active` (present in Read #2);
//! - its scope still matches;
//! - its **current head Revision equals the Revision that was embedded/scored**;
//!
//! and the model-visible body is taken from **Read #2**, never Read #1. A changed
//! head is omitted (never "old score + new body"); a Deprecated/SoftDeleted/
//! missing candidate is omitted; a scope mismatch is an integrity failure. The
//! gate is score-agnostic so the **same** revalidation governs the semantic-only
//! and provisional-hybrid views (both branches revalidate against one Read #2).

use std::collections::BTreeMap;

use haremcore_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryScope, LogicalSeq, MemoryError,
    MemoryId, RevisionId,
};

use super::attribution::{AuthorityOmission, OmissionReason};

/// One candidate identity entering the gate: a Memory and the Revision that was
/// embedded/scored from Read #1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateIdentity {
    pub memory: MemoryId,
    pub scored_revision: RevisionId,
}

/// A head that survived Read #2 and is authorized for injection.
///
/// `visible_text` comes from the **second** authoritative read.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorizedHead {
    pub memory: MemoryId,
    pub revision: RevisionId,
    pub scope: CharacterMemoryScope,
    pub seq: LogicalSeq,
    /// Model-visible body from Read #2 (authoritative-at-injection).
    pub visible_text: String,
}

/// The result of the authority gate: authorized heads + omission records.
#[derive(Debug, Clone, PartialEq)]
pub struct GateOutcome {
    /// Authorized heads, keyed by Memory for branch lookup.
    pub authorized: BTreeMap<MemoryId, AuthorizedHead>,
    /// Candidates omitted because authority changed between the two reads.
    pub omissions: Vec<AuthorityOmission>,
}

impl GateOutcome {
    /// Whether a Memory is authorized for injection this turn.
    pub fn is_authorized(&self, memory: &MemoryId) -> bool {
        self.authorized.contains_key(memory)
    }
}

/// A non-degradable-at-this-layer gate failure (whole semantic branch invalidates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateError {
    /// The Read #2 authoritative read itself failed.
    ReadFailed(MemoryError),
    /// A Read #2 head carried a scope different from the requested scope — an
    /// integrity/backend violation, treated as a backend failure (§4).
    ScopeMismatch,
}

/// Perform Read #2 and revalidate `candidates` against the current authoritative
/// Heads.
///
/// De-duplicates candidate identities by Memory (first occurrence wins). Returns
/// [`GateError`] only for a Read #2 read failure or scope-integrity violation;
/// individual changed/removed candidates are recorded as [`AuthorityOmission`]s.
pub fn revalidate<S: ActiveMemoryHeadSource + ?Sized>(
    source: &S,
    scope: &CharacterMemoryScope,
    candidates: &[CandidateIdentity],
) -> Result<GateOutcome, GateError> {
    let heads = source
        .active_memory_heads_for(scope)
        .map_err(GateError::ReadFailed)?;

    let mut current: BTreeMap<MemoryId, ActiveMemoryHead> = BTreeMap::new();
    for head in heads {
        if &head.scope != scope {
            return Err(GateError::ScopeMismatch);
        }
        current.insert(head.memory.clone(), head);
    }

    let mut authorized: BTreeMap<MemoryId, AuthorizedHead> = BTreeMap::new();
    let mut omissions = Vec::new();
    let mut seen: BTreeMap<MemoryId, ()> = BTreeMap::new();
    for cand in candidates {
        if seen.insert(cand.memory.clone(), ()).is_some() {
            continue; // already decided this Memory
        }
        match current.get(&cand.memory) {
            None => omissions.push(AuthorityOmission {
                memory: cand.memory.clone(),
                scored_revision: cand.scored_revision.clone(),
                reason: OmissionReason::Missing,
            }),
            Some(head) if head.head != cand.scored_revision => {
                omissions.push(AuthorityOmission {
                    memory: cand.memory.clone(),
                    scored_revision: cand.scored_revision.clone(),
                    reason: OmissionReason::HeadChanged,
                });
            }
            Some(head) => {
                authorized.insert(
                    head.memory.clone(),
                    AuthorizedHead {
                        memory: head.memory.clone(),
                        revision: head.head.clone(),
                        scope: head.scope.clone(),
                        seq: head.seq,
                        visible_text: head.content.body.clone(),
                    },
                );
            }
        }
    }

    Ok(GateOutcome {
        authorized,
        omissions,
    })
}
