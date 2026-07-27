//! B6a integration tests — deterministic, in-memory Character Memory domain.
//!
//! Covers batch/proposal intake and G2 authorization, the external gate decision
//! (M2), atomic promotion (G1) and force-write results (G3), layered idempotency
//! with collision detection (M1), non-destructive revisions with immutable ids
//! and reusable labels + move-head rollback (DP2/CR-3), the retrieval-sync change
//! log (§10/CR-2), owned reads (CR-1), character isolation (§11), and serde
//! round-trips (B6b prep).

use std::collections::{BTreeMap, BTreeSet};

use haremcore_core::{
    validate_authority_combo, BatchIdempotencyKey, ChangeCursor, CharacterId,
    CharacterMemoryRepository, ForceWrite, ForceWriteIdempotencyKey, GateDecision, GateOutcome,
    InMemoryCharacterMemoryRepository, MemoryChangeEvent, MemoryContent, MemoryError,
    MemoryNotification, MemoryStatus, NewProposal, NewRevision, OutputAttemptId, ProposalStatus,
    RecipientAuthority, RecorderBatchInput, RejectionReason, RevisionLabel, SessionId, SourceRef,
    WriteAuthority,
};

fn src(session: &str, attempt: &str, speaker: &str) -> SourceRef {
    SourceRef::new(
        SessionId::new(session),
        OutputAttemptId::new(attempt),
        CharacterId::new(speaker),
    )
}

fn content(body: &str) -> MemoryContent {
    MemoryContent::new(body, 1)
}

fn rev(body: &str) -> NewRevision {
    NewRevision::new(content(body), WriteAuthority::SlashCommand)
}

/// A batch input with a single source visible to the given character ids.
fn batch_input(key: &str, source: SourceRef, visible: &[&str]) -> RecorderBatchInput {
    let mut sources = BTreeSet::new();
    sources.insert(source.clone());
    let visible_set: BTreeSet<CharacterId> = visible.iter().map(|c| CharacterId::new(*c)).collect();
    let mut visibility = BTreeMap::new();
    visibility.insert(source, visible_set);
    RecorderBatchInput::new(BatchIdempotencyKey::new(key), sources, visibility)
}

/// The id of `owner`'s first (single) Memory, for concise assertions.
fn first_mem_id(repo: &InMemoryCharacterMemoryRepository, owner: &str) -> haremcore_core::MemoryId {
    let all = repo.memories_for(&CharacterId::new(owner)).unwrap();
    all[0].id.clone()
}

// ---- Batch idempotency & collision (M1) ---------------------------------

#[test]
fn record_batch_is_idempotent_on_identical_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let input = batch_input("k1", src("s1", "o1", "alice"), &["alice"]);

    let first = repo.record_batch(input.clone()).unwrap();
    let second = repo.record_batch(input).unwrap();
    assert_eq!(first, second);
}

#[test]
fn record_batch_conflict_on_divergent_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let input = batch_input("k1", src("s1", "o1", "alice"), &["alice"]);
    repo.record_batch(input).unwrap();

    // same key, different visibility set
    let divergent = batch_input("k1", src("s1", "o1", "alice"), &["alice", "bob"]);
    assert_eq!(
        repo.record_batch(divergent),
        Err(MemoryError::IdempotencyConflict)
    );
}

// ---- Proposal intake & G2 authorization ---------------------------------

#[test]
fn insert_proposal_rejects_unknown_and_unauthorized_sources() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let source = src("s1", "o1", "alice");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["alice"]))
        .unwrap();

    // zero cites → UnknownSource
    let none = NewProposal::new(
        batch.clone(),
        CharacterId::new("alice"),
        content("x"),
        vec![],
    );
    assert_eq!(repo.insert_proposal(none), Err(MemoryError::UnknownSource));

    // cite not in batch → UnknownSource
    let foreign = src("s1", "o2", "alice");
    let bad_cite = NewProposal::new(
        batch.clone(),
        CharacterId::new("alice"),
        content("x"),
        vec![foreign],
    );
    assert_eq!(
        repo.insert_proposal(bad_cite),
        Err(MemoryError::UnknownSource)
    );

    // owner not knowledge-visible → UnauthorizedOwner
    let unauth = NewProposal::new(batch, CharacterId::new("bob"), content("x"), vec![source]);
    assert_eq!(
        repo.insert_proposal(unauth),
        Err(MemoryError::UnauthorizedOwner {
            owner: CharacterId::new("bob"),
        })
    );
}

#[test]
fn insert_proposal_rejects_empty_body_as_unstorable() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let source = src("s1", "o1", "alice");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["alice"]))
        .unwrap();
    let empty = NewProposal::new(
        batch,
        CharacterId::new("alice"),
        content("   "),
        vec![source],
    );
    assert_eq!(repo.insert_proposal(empty), Err(MemoryError::Unstorable));
}

// ---- External gate decision + atomic promotion (M2 / G1) ----------------

fn seed_pending(repo: &mut InMemoryCharacterMemoryRepository) -> (SourceRef, CharacterId) {
    let source = src("s1", "o1", "alice");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["alice"]))
        .unwrap();
    let owner = CharacterId::new("alice");
    let proposal = NewProposal::new(
        batch,
        owner.clone(),
        content("alice trusts the traveler"),
        vec![source.clone()],
    );
    repo.insert_proposal(proposal).unwrap();
    (source, owner)
}

#[test]
fn accepted_gate_decision_promotes_and_links_memory() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, owner) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&owner).unwrap()[0].id.clone();

    let outcome = repo
        .apply_gate_decision(&proposal_id, GateDecision::Accepted)
        .unwrap();
    let GateOutcome::Promoted(result) = outcome else {
        panic!("expected promotion");
    };
    let memory_id = result.memory.clone();

    // the full promotion result flows through the gate: exactly one Written (Fix 2)
    assert_eq!(result.notifications.len(), 1);
    assert!(matches!(
        result.notifications[0],
        MemoryNotification::Written { .. }
    ));

    // proposal status structurally carries the produced MemoryId (G1)
    let proposal = repo.proposals_for(&owner).unwrap()[0].clone();
    assert_eq!(
        proposal.status,
        ProposalStatus::Accepted {
            memory: memory_id.clone(),
        }
    );

    // the memory exists, is Active, owned by alice, via upstream visibility
    let memory = repo.memory(&memory_id).unwrap();
    assert_eq!(memory.status, MemoryStatus::Active);
    assert_eq!(memory.owner, owner);
    assert_eq!(memory.write_authority, WriteAuthority::Lazy);
    assert_eq!(
        memory.recipient_authority,
        RecipientAuthority::UpstreamKnowledgeVisibility
    );

    // exactly one Created event
    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();
    let created = events
        .iter()
        .filter(|e| matches!(e, MemoryChangeEvent::Created { .. }))
        .count();
    assert_eq!(created, 1);
}

#[test]
fn promote_is_idempotent_and_replays_result() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, owner) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&owner).unwrap()[0].id.clone();

    let first = repo.promote_proposal(&proposal_id).unwrap();
    let again = repo.promote_proposal(&proposal_id).unwrap();
    assert_eq!(first.memory, again.memory);

    // no duplicate Created event
    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();
    let created = events
        .iter()
        .filter(|e| matches!(e, MemoryChangeEvent::Created { .. }))
        .count();
    assert_eq!(created, 1, "retry did not create a second memory");
    assert_eq!(repo.memories_for(&owner).unwrap().len(), 1);
}

#[test]
fn accepted_gate_replay_yields_no_new_memory_or_notification() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, owner) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&owner).unwrap()[0].id.clone();

    let first = repo
        .apply_gate_decision(&proposal_id, GateDecision::Accepted)
        .unwrap();
    let GateOutcome::Promoted(first) = first else {
        panic!("expected promotion");
    };

    // idempotent replay through the gate path returns the same result
    let again = repo
        .apply_gate_decision(&proposal_id, GateDecision::Accepted)
        .unwrap();
    let GateOutcome::Promoted(again) = again else {
        panic!("expected promotion replay");
    };
    assert_eq!(again.memory, first.memory);
    assert_eq!(again.notifications, first.notifications);
    assert_eq!(again.notifications.len(), 1, "no duplicate notification");

    // no second Memory, no duplicate Created event
    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();
    let created = events
        .iter()
        .filter(|e| matches!(e, MemoryChangeEvent::Created { .. }))
        .count();
    assert_eq!(created, 1);
    assert_eq!(repo.memories_for(&owner).unwrap().len(), 1);
}

#[test]
fn rejected_gate_decision_records_audit_without_memory() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, owner) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&owner).unwrap()[0].id.clone();

    let outcome = repo
        .apply_gate_decision(
            &proposal_id,
            GateDecision::Rejected(RejectionReason::LowValue),
        )
        .unwrap();
    assert_eq!(outcome, GateOutcome::Rejected(RejectionReason::LowValue));

    let proposal = repo.proposals_for(&owner).unwrap()[0].clone();
    assert_eq!(
        proposal.status,
        ProposalStatus::Rejected(RejectionReason::LowValue),
        "rejected proposal retained as audit record"
    );
    assert!(repo.memories_for(&owner).unwrap().is_empty());
}

#[test]
fn promote_after_reject_is_invalid_transition() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, owner) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&owner).unwrap()[0].id.clone();
    repo.reject_proposal(&proposal_id, RejectionReason::LowValue)
        .unwrap();
    assert_eq!(
        repo.promote_proposal(&proposal_id),
        Err(MemoryError::InvalidStatusTransition)
    );
}

// ---- Force write (§9 / G3 / M1) -----------------------------------------

fn force(owner: &str, body: &str, authority: WriteAuthority) -> ForceWrite {
    ForceWrite::new(CharacterId::new(owner), content(body), authority, vec![])
}

#[test]
fn force_write_creates_active_memory_with_user_authority() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("f1");
    let write = force("alice", "remember the vow", WriteAuthority::SlashCommand);

    let result = repo.force_write(write, key).unwrap();
    let memory = repo.memory(&result.memory).unwrap();
    assert_eq!(memory.status, MemoryStatus::Active);
    assert_eq!(memory.write_authority, WriteAuthority::SlashCommand);
    assert_eq!(
        memory.recipient_authority,
        RecipientAuthority::ExplicitUserForceWrite
    );
    assert_eq!(
        result.notifications,
        vec![MemoryNotification::Written {
            memory: result.memory.clone(),
            owner: CharacterId::new("alice"),
            source: WriteAuthority::SlashCommand,
        }]
    );
}

#[test]
fn force_write_is_idempotent_and_conflicts_on_divergent_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("f1");
    let write = force("alice", "same text", WriteAuthority::SlashCommand);

    let first = repo.force_write(write.clone(), key.clone()).unwrap();
    let replay = repo.force_write(write, key.clone()).unwrap();
    assert_eq!(first.memory, replay.memory, "retry replays the same memory");
    let count = repo.memories_for(&CharacterId::new("alice")).unwrap().len();
    assert_eq!(count, 1);

    // same key, different content → conflict
    let divergent = force("alice", "different text", WriteAuthority::SlashCommand);
    assert_eq!(
        repo.force_write(divergent, key),
        Err(MemoryError::IdempotencyConflict)
    );
}

#[test]
fn multi_target_force_write_yields_independent_memories() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let a = repo
        .force_write(
            force(
                "alice",
                "shared secret",
                WriteAuthority::ExplicitIntentConfirmed,
            ),
            ForceWriteIdempotencyKey::new("fa"),
        )
        .unwrap();
    let b = repo
        .force_write(
            force(
                "bob",
                "shared secret",
                WriteAuthority::ExplicitIntentConfirmed,
            ),
            ForceWriteIdempotencyKey::new("fb"),
        )
        .unwrap();
    assert_ne!(a.memory, b.memory);
    let owner_a = repo.memory(&a.memory).unwrap().owner;
    let owner_b = repo.memory(&b.memory).unwrap().owner;
    assert_eq!(owner_a, CharacterId::new("alice"));
    assert_eq!(owner_b, CharacterId::new("bob"));
}

#[test]
fn force_write_accepts_explicit_intent_confirmed() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let write = force(
        "alice",
        "confirmed vow",
        WriteAuthority::ExplicitIntentConfirmed,
    );
    let result = repo
        .force_write(write, ForceWriteIdempotencyKey::new("f-eic"))
        .unwrap();
    let memory = repo.memory(&result.memory).unwrap();
    assert_eq!(memory.status, MemoryStatus::Active);
    assert_eq!(
        memory.write_authority,
        WriteAuthority::ExplicitIntentConfirmed
    );
    assert_eq!(
        memory.recipient_authority,
        RecipientAuthority::ExplicitUserForceWrite
    );
}

#[test]
fn force_write_rejects_lazy_authority_without_mutation() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let write = force("alice", "should not persist", WriteAuthority::Lazy);
    let key = ForceWriteIdempotencyKey::new("f-lazy");

    assert_eq!(
        repo.force_write(write, key),
        Err(MemoryError::NonForceWriteAuthority)
    );
    // no mutation: no memory, no change event
    let alice = repo.memories_for(&CharacterId::new("alice")).unwrap();
    assert!(alice.is_empty());
    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();
    assert!(events.is_empty());
}

#[test]
fn authority_combinations_are_validated() {
    // legal: ordinary automatic path
    let auto = validate_authority_combo(
        WriteAuthority::Lazy,
        RecipientAuthority::UpstreamKnowledgeVisibility,
    );
    assert!(auto.is_ok());
    // legal: force-write tiers
    let slash = validate_authority_combo(
        WriteAuthority::SlashCommand,
        RecipientAuthority::ExplicitUserForceWrite,
    );
    assert!(slash.is_ok());
    let intent = validate_authority_combo(
        WriteAuthority::ExplicitIntentConfirmed,
        RecipientAuthority::ExplicitUserForceWrite,
    );
    assert!(intent.is_ok());

    // Lazy cannot use the force-write path
    let lazy_force = validate_authority_combo(
        WriteAuthority::Lazy,
        RecipientAuthority::ExplicitUserForceWrite,
    );
    assert_eq!(lazy_force, Err(MemoryError::NonForceWriteAuthority));

    // a force tier on the automatic path contradicts provenance
    let force_auto = validate_authority_combo(
        WriteAuthority::SlashCommand,
        RecipientAuthority::UpstreamKnowledgeVisibility,
    );
    assert_eq!(force_auto, Err(MemoryError::InvalidAuthorityCombination));
}

// ---- Revisions, rollback, immutable id, reusable label (DP2/CR-3) --------

fn force_memory(repo: &mut InMemoryCharacterMemoryRepository, owner: &str, body: &str) -> String {
    let key = ForceWriteIdempotencyKey::new(format!("k-{owner}-{body}"));
    let write = force(owner, body, WriteAuthority::SlashCommand);
    let result = repo.force_write(write, key).unwrap();
    result.memory.as_str().to_string()
}

#[test]
fn add_revision_appends_to_head_and_extends_lineage() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "rev1 body");
    let memory_id = first_mem_id(&repo, "alice");

    let rev2 = repo.add_revision(&memory_id, rev("rev2 body")).unwrap();

    // head moved to rev2; effective lineage has both, head terminal
    assert_eq!(repo.memory(&memory_id).unwrap().head, rev2);
    let lineage = repo.effective_revisions(&memory_id).unwrap();
    assert_eq!(lineage.len(), 2);
    assert_eq!(lineage[0].effective_label, Some(RevisionLabel(1)));
    assert_eq!(lineage[1].effective_label, Some(RevisionLabel(2)));
    assert_eq!(lineage[1].id, rev2, "head is the terminal revision");
}

#[test]
fn rollback_preserves_immutable_id_and_reuses_label() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");
    let rev2 = repo.add_revision(&memory_id, rev("v2")).unwrap();
    let rev3 = repo.add_revision(&memory_id, rev("v3")).unwrap();

    // rollback to rev2
    repo.rollback_to(&memory_id, &rev2).unwrap();

    // head is rev2; effective lineage excludes the superseded rev3
    assert_eq!(repo.memory(&memory_id).unwrap().head, rev2);
    let lineage = repo.effective_revisions(&memory_id).unwrap();
    assert_eq!(lineage.len(), 2);

    // the superseded revision keeps its immutable id, drops its effective label,
    // and gains a lightweight archive label
    let history = repo.revision_history(&memory_id).unwrap();
    let archived = history.iter().find(|r| r.id == rev3).unwrap();
    assert_eq!(archived.id, rev3, "immutable RevisionId is never re-keyed");
    assert_eq!(archived.effective_label, None);
    assert_eq!(archived.archive_label.as_deref(), Some("invalid_1_rev3"));

    // a rollback sync event names the now-current revision (CR-2)
    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();
    let synced = events.iter().any(|e| {
        matches!(
            e,
            MemoryChangeEvent::EffectiveRevisionChanged { current_revision, .. }
                if current_revision == &rev2
        )
    });
    assert!(synced);

    // the next update reuses effective label rev3 with a NEW immutable id
    let new_rev3 = repo.add_revision(&memory_id, rev("v3-again")).unwrap();
    assert_ne!(new_rev3, rev3, "reused label rev3 has a fresh RevisionId");
    let lineage = repo.effective_revisions(&memory_id).unwrap();
    let last = lineage.last().unwrap();
    assert_eq!(last.effective_label, Some(RevisionLabel(3)));
    assert_eq!(last.id, new_rev3);
}

#[test]
fn repeated_rollback_distinguishes_archive_labels() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");
    let rev2 = repo.add_revision(&memory_id, rev("v2")).unwrap();
    repo.add_revision(&memory_id, rev("v3")).unwrap();
    repo.rollback_to(&memory_id, &rev2).unwrap();
    // reuse rev3 then roll it back again
    repo.add_revision(&memory_id, rev("v3b")).unwrap();
    repo.rollback_to(&memory_id, &rev2).unwrap();

    let history = repo.revision_history(&memory_id).unwrap();
    let labels: Vec<String> = history
        .iter()
        .filter_map(|r| r.archive_label.clone())
        .collect();
    assert!(labels.contains(&"invalid_1_rev3".to_string()));
    assert!(labels.contains(&"invalid_2_rev3".to_string()));
}

#[test]
fn rollback_to_unknown_revision_is_invalid_target() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");
    let bogus = haremcore_core::RevisionId::new("nope");
    assert_eq!(
        repo.rollback_to(&memory_id, &bogus),
        Err(MemoryError::InvalidRollbackTarget { target: bogus })
    );
}

// ---- Status transitions --------------------------------------------------

#[test]
fn memory_status_transitions_are_guarded() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");

    repo.deprecate_memory(&memory_id).unwrap();
    let status = repo.memory(&memory_id).unwrap().status;
    assert_eq!(status, MemoryStatus::Deprecated);
    // deprecate again → invalid
    assert_eq!(
        repo.deprecate_memory(&memory_id),
        Err(MemoryError::InvalidStatusTransition)
    );

    repo.soft_delete_memory(&memory_id).unwrap();
    let status = repo.memory(&memory_id).unwrap().status;
    assert_eq!(status, MemoryStatus::SoftDeleted);

    repo.reactivate_memory(&memory_id).unwrap();
    let status = repo.memory(&memory_id).unwrap().status;
    assert_eq!(status, MemoryStatus::Active);

    // add_revision on a soft-deleted memory is invalid
    repo.soft_delete_memory(&memory_id).unwrap();
    assert_eq!(
        repo.add_revision(&memory_id, rev("x")),
        Err(MemoryError::InvalidStatusTransition)
    );
}

// ---- Isolation, owned reads, change log, serde ---------------------------

#[test]
fn memories_are_isolated_per_owner() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "a-secret");
    force_memory(&mut repo, "bob", "b-secret");
    let alice = CharacterId::new("alice");
    let bob = CharacterId::new("bob");
    assert_eq!(repo.memories_for(&alice).unwrap().len(), 1);
    assert_eq!(repo.memories_for(&bob).unwrap().len(), 1);
    let alice_only = repo.memories_for(&alice).unwrap();
    assert!(alice_only.iter().all(|m| m.owner == alice));
}

#[test]
fn reads_return_owned_snapshots() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");

    let snapshot = repo.memory(&memory_id).unwrap();
    // mutate the repo after taking the snapshot
    repo.deprecate_memory(&memory_id).unwrap();
    assert_eq!(snapshot.status, MemoryStatus::Active);
    let live = repo.memory(&memory_id).unwrap().status;
    assert_eq!(live, MemoryStatus::Deprecated);
}

#[test]
fn changes_since_cursor_is_monotonic_and_replayable() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");

    let (first, cursor) = repo.changes_since(ChangeCursor::start()).unwrap();
    assert_eq!(first.len(), 1, "one Created event so far");

    // no new events since the cursor
    let (none, cursor2) = repo.changes_since(cursor).unwrap();
    assert!(none.is_empty());
    assert_eq!(cursor, cursor2, "cursor is stable when nothing changed");

    // a new mutation is visible from the prior cursor
    let memory_id = first_mem_id(&repo, "alice");
    repo.deprecate_memory(&memory_id).unwrap();
    let (delta, _) = repo.changes_since(cursor).unwrap();
    assert_eq!(delta.len(), 1);
    assert!(matches!(delta[0], MemoryChangeEvent::Deprecated { .. }));
}

#[test]
fn content_body_is_preserved_verbatim() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let body = "Alice promised to meet Bob at the old bridge next spring.";
    force_memory(&mut repo, "alice", body);
    let memory_id = first_mem_id(&repo, "alice");
    let history = repo.revision_history(&memory_id).unwrap();
    assert_eq!(history[0].content.body, body);
    assert_eq!(history[0].content.schema_version, 1);
}

#[test]
fn records_round_trip_through_serde_json() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, "alice", "genesis");
    let memory_id = first_mem_id(&repo, "alice");

    let memory = repo.memory(&memory_id).unwrap();
    let json = serde_json::to_string(&memory).unwrap();
    let back: haremcore_core::MemoryRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(memory, back);

    let revision = repo.revision_history(&memory_id).unwrap()[0].clone();
    let json = serde_json::to_string(&revision).unwrap();
    let back: haremcore_core::Revision = serde_json::from_str(&json).unwrap();
    assert_eq!(revision, back);
}

#[test]
fn completed_turn_trigger_maps_to_source_ref() {
    let trigger = haremcore_core::CompletedTurnTrigger::new(
        SessionId::new("s1"),
        OutputAttemptId::new("o1"),
        CharacterId::new("alice"),
    );
    assert_eq!(trigger.source_ref(), src("s1", "o1", "alice"));
}
