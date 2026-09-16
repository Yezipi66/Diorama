//! Two-read authority gate (§4, D-8): the controlled revalidation race.
//!
//! Core assertion: a candidate scored against head Revision R1 is NEVER injected
//! if, at Read #2, the head has moved to R2 / become inactive / disappeared. The
//! old score is never applied to a new body.

use dio_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryScope, LogicalSeq, MemoryContent,
    MemoryError, MemoryId, MemoryResult, RevisionId,
};
use dio_core::session::{CharacterId, SessionId};
use dio_retrieval::eval::InMemoryHeadSource;
use dio_retrieval::semantic::attribution::OmissionReason;
use dio_retrieval::semantic::gate::{revalidate, CandidateIdentity, GateError};

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("s"), CharacterId::new("char_00000103"))
}

fn head(mem: &str, rev: &str, seq: u64) -> ActiveMemoryHead {
    ActiveMemoryHead {
        memory: MemoryId::new(mem),
        head: RevisionId::new(rev),
        scope: scope(),
        content: MemoryContent::new(format!("body of {mem} at {rev}"), 1),
        seq: LogicalSeq(seq),
    }
}

/// A source that always returns a head carrying the WRONG scope (integrity fault).
struct WrongScopeSource;
impl ActiveMemoryHeadSource for WrongScopeSource {
    fn active_memory_heads_for(
        &self,
        _scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        let mut h = head("m-x", "m-x#head", 0);
        h.scope =
            CharacterMemoryScope::new(SessionId::new("OTHER"), CharacterId::new("char_00000103"));
        Ok(vec![h])
    }
}

/// A source whose read always fails (Read #2 backend outage).
struct FailingSource;
impl ActiveMemoryHeadSource for FailingSource {
    fn active_memory_heads_for(
        &self,
        _scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        Err(MemoryError::Backend("read failed".into()))
    }
}

#[test]
fn unchanged_head_is_authorized_with_read2_body() {
    let mut src = InMemoryHeadSource::new();
    src.push(head("m-a", "m-a#head", 0));

    let cands = vec![CandidateIdentity {
        memory: MemoryId::new("m-a"),
        scored_revision: RevisionId::new("m-a#head"),
    }];
    let out = revalidate(&src, &scope(), &cands).unwrap();

    assert!(out.is_authorized(&MemoryId::new("m-a")));
    // Body comes from the (second) authoritative read.
    assert_eq!(
        out.authorized[&MemoryId::new("m-a")].visible_text,
        "body of m-a at m-a#head"
    );
    assert!(out.omissions.is_empty());
}

#[test]
fn changed_head_r1_to_r2_is_never_injected() {
    // Read #2 shows the head has moved R1 -> R2.
    let mut src = InMemoryHeadSource::new();
    src.push(head("m-a", "m-a#R2", 0));

    // Candidate was scored against R1.
    let cands = vec![CandidateIdentity {
        memory: MemoryId::new("m-a"),
        scored_revision: RevisionId::new("m-a#R1"),
    }];
    let out = revalidate(&src, &scope(), &cands).unwrap();

    assert!(!out.is_authorized(&MemoryId::new("m-a")));
    assert_eq!(out.omissions.len(), 1);
    assert_eq!(out.omissions[0].reason, OmissionReason::HeadChanged);
}

#[test]
fn deprecated_or_missing_candidate_is_omitted() {
    // Read #2 no longer contains the candidate (Active-only port => absent).
    let src = InMemoryHeadSource::new();
    let cands = vec![CandidateIdentity {
        memory: MemoryId::new("m-gone"),
        scored_revision: RevisionId::new("m-gone#head"),
    }];
    let out = revalidate(&src, &scope(), &cands).unwrap();

    assert!(!out.is_authorized(&MemoryId::new("m-gone")));
    assert_eq!(out.omissions[0].reason, OmissionReason::Missing);
}

#[test]
fn scope_mismatch_is_an_integrity_failure() {
    let cands = vec![CandidateIdentity {
        memory: MemoryId::new("m-x"),
        scored_revision: RevisionId::new("m-x#head"),
    }];
    let err = revalidate(&WrongScopeSource, &scope(), &cands).unwrap_err();
    assert_eq!(err, GateError::ScopeMismatch);
}

#[test]
fn read2_failure_is_reported_not_silently_dropped() {
    let cands = vec![CandidateIdentity {
        memory: MemoryId::new("m-a"),
        scored_revision: RevisionId::new("m-a#head"),
    }];
    let err = revalidate(&FailingSource, &scope(), &cands).unwrap_err();
    assert!(matches!(err, GateError::ReadFailed(_)));
}
