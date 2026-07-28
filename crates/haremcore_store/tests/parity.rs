//! Contract-parity suite: every scenario runs against the pure in-memory
//! reference and the SQLite store, proving behavior equivalence (§13, B6b).

mod common;

use common::*;
use haremcore_core::memory::{
    ChangeCursor, CharacterMemoryRepository, GateDecision, GateOutcome,
    InMemoryCharacterMemoryRepository, MemoryChangeEvent, MemoryContent, MemoryError, MemoryStatus,
    NewProposal, NewRevision, ProposalStatus, RejectionReason, WriteAuthority,
};
use haremcore_store::SqliteCharacterMemoryRepository;

/// Run a scenario against a fresh in-memory repo and a fresh SQLite repo.
fn both(scenario: fn(&mut dyn CharacterMemoryRepository)) {
    let mut mem = InMemoryCharacterMemoryRepository::new();
    scenario(&mut mem);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut sql = SqliteCharacterMemoryRepository::open(&path).unwrap();
    scenario(&mut sql);
}

fn event_scope_cols(e: &MemoryChangeEvent) -> (String, String) {
    let scope = match e {
        MemoryChangeEvent::Created { scope, .. }
        | MemoryChangeEvent::RevisionAdded { scope, .. }
        | MemoryChangeEvent::EffectiveRevisionChanged { scope, .. }
        | MemoryChangeEvent::Deprecated { scope, .. }
        | MemoryChangeEvent::SoftDeleted { scope, .. }
        | MemoryChangeEvent::Reactivated { scope, .. } => scope,
        _ => panic!("change event missing scope"),
    };
    (
        scope.session().as_str().to_string(),
        scope.character().as_str().to_string(),
    )
}

fn event_kind(e: &MemoryChangeEvent) -> &'static str {
    match e {
        MemoryChangeEvent::Created { .. } => "Created",
        MemoryChangeEvent::RevisionAdded { .. } => "RevisionAdded",
        MemoryChangeEvent::EffectiveRevisionChanged { .. } => "EffectiveRevisionChanged",
        MemoryChangeEvent::Deprecated { .. } => "Deprecated",
        MemoryChangeEvent::SoftDeleted { .. } => "SoftDeleted",
        MemoryChangeEvent::Reactivated { .. } => "Reactivated",
        _ => "Unknown",
    }
}

#[test]
fn force_write_reads_back_within_scope() {
    both(|repo| {
        let res = repo
            .force_write(force_write(scope("s1", "alice"), "hi"), fw_key("k1"))
            .unwrap();
        let mem = repo.memory(&res.memory).unwrap();
        assert_eq!(mem.scope, scope("s1", "alice"));
        assert_eq!(mem.status, MemoryStatus::Active);
        assert_eq!(res.notifications.len(), 1);
        assert_eq!(repo.memories_for(&scope("s1", "alice")).unwrap().len(), 1);
        assert!(repo.memories_for(&scope("s2", "alice")).unwrap().is_empty());
    });
}

#[test]
fn same_character_different_sessions_are_isolated() {
    both(|repo| {
        repo.force_write(force_write(scope("s1", "alice"), "in s1"), fw_key("k1"))
            .unwrap();
        repo.force_write(force_write(scope("s2", "alice"), "in s2"), fw_key("k2"))
            .unwrap();

        let s1 = repo.memories_for(&scope("s1", "alice")).unwrap();
        let s2 = repo.memories_for(&scope("s2", "alice")).unwrap();
        assert_eq!(s1.len(), 1);
        assert_eq!(s2.len(), 1);
        assert_ne!(s1[0].id, s2[0].id);
        // A brand-new session scope inherits nothing.
        assert!(repo.memories_for(&scope("s3", "alice")).unwrap().is_empty());
    });
}

#[test]
fn different_characters_same_session_are_isolated() {
    both(|repo| {
        repo.force_write(force_write(scope("s1", "alice"), "a"), fw_key("k1"))
            .unwrap();
        repo.force_write(force_write(scope("s1", "bob"), "b"), fw_key("k2"))
            .unwrap();
        assert_eq!(repo.memories_for(&scope("s1", "alice")).unwrap().len(), 1);
        assert_eq!(repo.memories_for(&scope("s1", "bob")).unwrap().len(), 1);
    });
}

#[test]
fn proposal_promotion_preserves_scope_and_is_idempotent() {
    both(|repo| {
        let src = source("s1", "a1", "alice");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["alice"]))
            .unwrap();
        let pid = repo
            .insert_proposal(NewProposal::new(
                bid,
                scope("s1", "alice"),
                content("a shared fact"),
                vec![src],
            ))
            .unwrap();
        let pending = repo.proposals_for(&scope("s1", "alice")).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].status, ProposalStatus::PendingGate);

        let promoted = repo.promote_proposal(&pid).unwrap();
        let mem = repo.memory(&promoted.memory).unwrap();
        assert_eq!(mem.scope, scope("s1", "alice"));

        // Proposal now Accepted and carries its memory id.
        let after = repo.proposals_for(&scope("s1", "alice")).unwrap();
        assert_eq!(
            after[0].status,
            ProposalStatus::Accepted {
                memory: promoted.memory.clone()
            }
        );
        // Re-promotion replays the same memory (idempotent on proposal id).
        let again = repo.promote_proposal(&pid).unwrap();
        assert_eq!(again.memory, promoted.memory);

        // Isolation: the same character in another session sees no proposal.
        assert!(repo
            .proposals_for(&scope("s2", "alice"))
            .unwrap()
            .is_empty());
    });
}

#[test]
fn apply_gate_decision_routes_promote_and_reject() {
    both(|repo| {
        let src = source("s1", "a1", "alice");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["alice"]))
            .unwrap();
        let accept_pid = repo
            .insert_proposal(NewProposal::new(
                bid.clone(),
                scope("s1", "alice"),
                content("keep me"),
                vec![src.clone()],
            ))
            .unwrap();
        let reject_pid = repo
            .insert_proposal(NewProposal::new(
                bid,
                scope("s1", "alice"),
                content("drop me"),
                vec![src],
            ))
            .unwrap();

        match repo
            .apply_gate_decision(&accept_pid, GateDecision::Accepted)
            .unwrap()
        {
            GateOutcome::Promoted(r) => {
                assert_eq!(repo.memory(&r.memory).unwrap().scope, scope("s1", "alice"))
            }
            GateOutcome::Rejected(_) => panic!("expected promotion"),
        }
        match repo
            .apply_gate_decision(
                &reject_pid,
                GateDecision::Rejected(RejectionReason::LowValue),
            )
            .unwrap()
        {
            GateOutcome::Rejected(reason) => assert_eq!(reason, RejectionReason::LowValue),
            GateOutcome::Promoted(_) => panic!("expected rejection"),
        }
    });
}

#[test]
fn batch_idempotency_replay_and_conflict() {
    both(|repo| {
        let src = source("s1", "a1", "alice");
        let id1 = repo
            .record_batch(batch_input("bkey", src.clone(), &["alice"]))
            .unwrap();
        // Identical request replays.
        let id2 = repo
            .record_batch(batch_input("bkey", src.clone(), &["alice"]))
            .unwrap();
        assert_eq!(id1, id2);
        // Same key, different request (different visibility) conflicts.
        let conflict = repo.record_batch(batch_input("bkey", src, &["alice", "bob"]));
        assert_eq!(conflict, Err(MemoryError::IdempotencyConflict));
    });
}

#[test]
fn force_write_idempotency_conflicts_on_scope() {
    both(|repo| {
        repo.force_write(force_write(scope("s1", "alice"), "text"), fw_key("k"))
            .unwrap();
        // Same key + identical request replays.
        let replay = repo
            .force_write(force_write(scope("s1", "alice"), "text"), fw_key("k"))
            .unwrap();
        assert_eq!(
            repo.memory(&replay.memory).unwrap().scope,
            scope("s1", "alice")
        );
        // Same key, different SESSION conflicts.
        assert_eq!(
            repo.force_write(force_write(scope("s2", "alice"), "text"), fw_key("k")),
            Err(MemoryError::IdempotencyConflict)
        );
        // Same key, different CHARACTER conflicts.
        assert_eq!(
            repo.force_write(force_write(scope("s1", "bob"), "text"), fw_key("k")),
            Err(MemoryError::IdempotencyConflict)
        );
    });
}

#[test]
fn source_session_does_not_override_target_scope() {
    both(|repo| {
        // Source material lives in session A; the trusted caller targets scope B.
        let src = source("session-A", "a1", "alice");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["alice"]))
            .unwrap();
        let pid = repo
            .insert_proposal(NewProposal::new(
                bid,
                scope("session-B", "alice"),
                content("bound to B"),
                vec![src],
            ))
            .unwrap();
        let promoted = repo.promote_proposal(&pid).unwrap();
        let mem = repo.memory(&promoted.memory).unwrap();
        assert_eq!(mem.scope, scope("session-B", "alice"));
        assert!(repo
            .memories_for(&scope("session-A", "alice"))
            .unwrap()
            .is_empty());
    });
}

#[test]
fn revisions_and_rollback() {
    both(|repo| {
        let m = repo
            .force_write(force_write(scope("s1", "alice"), "rev1"), fw_key("k"))
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::new(content("rev2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        let genesis = repo.effective_revisions(&m).unwrap()[0].id.clone();
        repo.add_revision(
            &m,
            NewRevision::new(content("rev3"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        assert_eq!(repo.effective_revisions(&m).unwrap().len(), 3);
        assert_eq!(repo.revision_history(&m).unwrap().len(), 3);

        repo.rollback_to(&m, &genesis).unwrap();
        assert_eq!(repo.memory(&m).unwrap().head, genesis);
        assert_eq!(repo.effective_revisions(&m).unwrap().len(), 1);
        // History preserved (immutable ids), superseded revisions retained.
        assert_eq!(repo.revision_history(&m).unwrap().len(), 3);
    });
}

#[test]
fn lifecycle_transitions_and_guards() {
    both(|repo| {
        let m = repo
            .force_write(force_write(scope("s1", "alice"), "x"), fw_key("k"))
            .unwrap()
            .memory;
        assert_eq!(
            repo.reactivate_memory(&m),
            Err(MemoryError::InvalidStatusTransition)
        );
        repo.deprecate_memory(&m).unwrap();
        assert_eq!(repo.memory(&m).unwrap().status, MemoryStatus::Deprecated);
        repo.soft_delete_memory(&m).unwrap();
        assert_eq!(repo.memory(&m).unwrap().status, MemoryStatus::SoftDeleted);
        assert_eq!(
            repo.add_revision(
                &m,
                NewRevision::new(content("no"), WriteAuthority::SlashCommand)
            ),
            Err(MemoryError::InvalidStatusTransition)
        );
        repo.reactivate_memory(&m).unwrap();
        assert_eq!(repo.memory(&m).unwrap().status, MemoryStatus::Active);
    });
}

#[test]
fn unknown_ids_are_typed_errors() {
    both(|repo| {
        use haremcore_core::memory::{MemoryId, MemoryProposalId};
        assert_eq!(
            repo.memory(&MemoryId::new("nope")),
            Err(MemoryError::UnknownMemory {
                memory: MemoryId::new("nope")
            })
        );
        assert_eq!(
            repo.promote_proposal(&MemoryProposalId::new("nope")),
            Err(MemoryError::UnknownProposal {
                proposal: MemoryProposalId::new("nope")
            })
        );
    });
}

#[test]
fn all_six_change_events_carry_repository_derived_scope() {
    both(|repo| {
        let sc = scope("s1", "alice");
        let m = repo
            .force_write(force_write(sc.clone(), "rev1"), fw_key("k"))
            .unwrap()
            .memory;
        let genesis = repo.effective_revisions(&m).unwrap()[0].id.clone();
        repo.add_revision(
            &m,
            NewRevision::new(content("rev2"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        repo.add_revision(
            &m,
            NewRevision::new(content("rev3"), WriteAuthority::SlashCommand),
        )
        .unwrap();
        repo.rollback_to(&m, &genesis).unwrap();
        repo.deprecate_memory(&m).unwrap();
        repo.soft_delete_memory(&m).unwrap();
        repo.reactivate_memory(&m).unwrap();

        let (events, _next) = repo.changes_since(ChangeCursor::start()).unwrap();
        let mut kinds: Vec<&str> = Vec::new();
        for e in &events {
            assert_eq!(
                event_scope_cols(e),
                (
                    sc.session().as_str().to_string(),
                    sc.character().as_str().to_string()
                ),
                "every event must carry the owning scope"
            );
            kinds.push(event_kind(e));
        }
        for expected in [
            "Created",
            "RevisionAdded",
            "EffectiveRevisionChanged",
            "Deprecated",
            "SoftDeleted",
            "Reactivated",
        ] {
            assert!(
                kinds.contains(&expected),
                "missing event variant {expected}"
            );
        }
    });
}

#[test]
fn changes_cursor_advances_and_drains() {
    both(|repo| {
        repo.force_write(force_write(scope("s1", "alice"), "x"), fw_key("k"))
            .unwrap();
        let (first, next) = repo.changes_since(ChangeCursor::start()).unwrap();
        assert_eq!(first.len(), 1);
        let (rest, next2) = repo.changes_since(next).unwrap();
        assert!(rest.is_empty());
        assert_eq!(next, next2);
    });
}

#[test]
fn empty_content_is_unstorable() {
    both(|repo| {
        let fw = haremcore_core::memory::ForceWrite::new(
            scope("s1", "alice"),
            MemoryContent::new("   ", 1),
            WriteAuthority::SlashCommand,
            Vec::new(),
        );
        assert_eq!(
            repo.force_write(fw, fw_key("k")),
            Err(MemoryError::Unstorable)
        );
    });
}

#[test]
fn lazy_force_write_is_rejected() {
    both(|repo| {
        let fw = haremcore_core::memory::ForceWrite::new(
            scope("s1", "alice"),
            content("x"),
            WriteAuthority::Lazy,
            Vec::new(),
        );
        assert_eq!(
            repo.force_write(fw, fw_key("k")),
            Err(MemoryError::NonForceWriteAuthority)
        );
    });
}
