//! B6a integration tests — deterministic, in-memory Character Memory domain.
//!
//! Covers batch/proposal intake and G2 authorization, the external gate decision
//! (M2), atomic promotion (G1) and force-write results (G3), layered idempotency
//! with collision detection (M1), non-destructive revisions with immutable ids
//! and reusable labels + move-head rollback (DP2/CR-3), the retrieval-sync change
//! log (§10/CR-2), owned reads (CR-1), and serde round-trips (B6b prep).
//!
//! B6aR: target ownership is a [`CharacterMemoryScope`] (`{ session, character }`)
//! rather than a bare `CharacterId`. The bottom section adds Session-scoped
//! isolation, scope-carrying change events, scope-participating idempotency, and
//! source-vs-target separation tests.

use std::collections::{BTreeMap, BTreeSet};

use dio_core::{
    validate_authority_combo, BatchIdempotencyKey, ChangeCursor, CharacterId,
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    GateDecision, GateOutcome, InMemoryCharacterMemoryRepository, MemoryChangeEvent, MemoryContent,
    MemoryError, MemoryNotification, MemoryStatus, NewProposal, NewRevision, OutputAttemptId,
    ProposalStatus, RecipientAuthority, RecorderBatchInput, RejectionReason, RevisionLabel,
    SessionId, SourceRef, WriteAuthority,
};

/// The default target Session fact space for scope-agnostic legacy tests.
const DEFAULT_SESSION: &str = "t1";

fn src(session: &str, attempt: &str, speaker: &str) -> SourceRef {
    SourceRef::new(
        SessionId::new(session),
        OutputAttemptId::new(attempt),
        CharacterId::new(speaker),
    )
}

/// A target ownership scope for `character` inside `session`.
fn scope_of(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character))
}

/// A target scope for `character` inside the default Session.
fn sc(character: &str) -> CharacterMemoryScope {
    scope_of(DEFAULT_SESSION, character)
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

/// The id of `scope`'s first (single) Memory, for concise assertions.
fn first_mem_id(
    repo: &InMemoryCharacterMemoryRepository,
    scope: &CharacterMemoryScope,
) -> dio_core::MemoryId {
    let all = repo.memories_for(scope).unwrap();
    all[0].id.clone()
}

fn force(scope: CharacterMemoryScope, body: &str, authority: WriteAuthority) -> ForceWrite {
    ForceWrite::new(scope, content(body), authority, vec![])
}

/// The owning scope of a change event, whichever variant it is (B6aR).
fn event_scope(event: &MemoryChangeEvent) -> Option<&CharacterMemoryScope> {
    match event {
        MemoryChangeEvent::Created { scope, .. } => Some(scope),
        MemoryChangeEvent::RevisionAdded { scope, .. } => Some(scope),
        MemoryChangeEvent::EffectiveRevisionChanged { scope, .. } => Some(scope),
        MemoryChangeEvent::Deprecated { scope, .. } => Some(scope),
        MemoryChangeEvent::SoftDeleted { scope, .. } => Some(scope),
        MemoryChangeEvent::Reactivated { scope, .. } => Some(scope),
        _ => None,
    }
}

// ---- Batch idempotency & collision (M1) ---------------------------------

#[test]
fn record_batch_is_idempotent_on_identical_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let input = batch_input("k1", src("s1", "o1", "char_00000101"), &["char_00000101"]);

    let first = repo.record_batch(input.clone()).unwrap();
    let second = repo.record_batch(input).unwrap();
    assert_eq!(first, second);
}

#[test]
fn record_batch_conflict_on_divergent_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let input = batch_input("k1", src("s1", "o1", "char_00000101"), &["char_00000101"]);
    repo.record_batch(input).unwrap();

    // same key, different visibility set
    let divergent = batch_input(
        "k1",
        src("s1", "o1", "char_00000101"),
        &["char_00000101", "char_00000102"],
    );
    assert_eq!(
        repo.record_batch(divergent),
        Err(MemoryError::IdempotencyConflict)
    );
}

// ---- Proposal intake & G2 authorization ---------------------------------

#[test]
fn insert_proposal_rejects_unknown_and_unauthorized_sources() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let source = src("s1", "o1", "char_00000101");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["char_00000101"]))
        .unwrap();

    // zero cites → UnknownSource
    let none = NewProposal::new(batch.clone(), sc("char_00000101"), content("x"), vec![]);
    assert_eq!(repo.insert_proposal(none), Err(MemoryError::UnknownSource));

    // cite not in batch → UnknownSource
    let foreign = src("s1", "o2", "char_00000101");
    let bad_cite = NewProposal::new(
        batch.clone(),
        sc("char_00000101"),
        content("x"),
        vec![foreign],
    );
    assert_eq!(
        repo.insert_proposal(bad_cite),
        Err(MemoryError::UnknownSource)
    );

    // owner not knowledge-visible → UnauthorizedOwner (character-level, R2)
    let unauth = NewProposal::new(batch, sc("char_00000102"), content("x"), vec![source]);
    assert_eq!(
        repo.insert_proposal(unauth),
        Err(MemoryError::UnauthorizedOwner {
            owner: CharacterId::new("char_00000102"),
        })
    );
}

#[test]
fn insert_proposal_rejects_empty_body_as_unstorable() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let source = src("s1", "o1", "char_00000101");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["char_00000101"]))
        .unwrap();
    let empty = NewProposal::new(batch, sc("char_00000101"), content("   "), vec![source]);
    assert_eq!(repo.insert_proposal(empty), Err(MemoryError::Unstorable));
}

// ---- External gate decision + atomic promotion (M2 / G1) ----------------

fn seed_pending(repo: &mut InMemoryCharacterMemoryRepository) -> (SourceRef, CharacterMemoryScope) {
    let source = src("s1", "o1", "char_00000101");
    let batch = repo
        .record_batch(batch_input("k1", source.clone(), &["char_00000101"]))
        .unwrap();
    let scope = sc("char_00000101");
    let proposal = NewProposal::new(
        batch,
        scope.clone(),
        content("alice trusts the traveler"),
        vec![source.clone()],
    );
    repo.insert_proposal(proposal).unwrap();
    (source, scope)
}

#[test]
fn accepted_gate_decision_promotes_and_links_memory() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, scope) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&scope).unwrap()[0].id.clone();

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
    let proposal = repo.proposals_for(&scope).unwrap()[0].clone();
    assert_eq!(
        proposal.status,
        ProposalStatus::Accepted {
            memory: memory_id.clone(),
        }
    );

    // the memory exists, is Active, owned by the scope, via upstream visibility
    let memory = repo.memory(&memory_id).unwrap();
    assert_eq!(memory.status, MemoryStatus::Active);
    assert_eq!(memory.scope, scope);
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
    let (_src, scope) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&scope).unwrap()[0].id.clone();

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
    assert_eq!(repo.memories_for(&scope).unwrap().len(), 1);
}

#[test]
fn accepted_gate_replay_yields_no_new_memory_or_notification() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, scope) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&scope).unwrap()[0].id.clone();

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
    assert_eq!(repo.memories_for(&scope).unwrap().len(), 1);
}

#[test]
fn rejected_gate_decision_records_audit_without_memory() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, scope) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&scope).unwrap()[0].id.clone();

    let outcome = repo
        .apply_gate_decision(
            &proposal_id,
            GateDecision::Rejected(RejectionReason::LowValue),
        )
        .unwrap();
    assert_eq!(outcome, GateOutcome::Rejected(RejectionReason::LowValue));

    let proposal = repo.proposals_for(&scope).unwrap()[0].clone();
    assert_eq!(
        proposal.status,
        ProposalStatus::Rejected(RejectionReason::LowValue),
        "rejected proposal retained as audit record"
    );
    assert!(repo.memories_for(&scope).unwrap().is_empty());
}

#[test]
fn promote_after_reject_is_invalid_transition() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let (_src, scope) = seed_pending(&mut repo);
    let proposal_id = repo.proposals_for(&scope).unwrap()[0].id.clone();
    repo.reject_proposal(&proposal_id, RejectionReason::LowValue)
        .unwrap();
    assert_eq!(
        repo.promote_proposal(&proposal_id),
        Err(MemoryError::InvalidStatusTransition)
    );
}

// ---- Force write (§9 / G3 / M1) -----------------------------------------

#[test]
fn force_write_creates_active_memory_with_user_authority() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("f1");
    let write = force(
        sc("char_00000101"),
        "remember the vow",
        WriteAuthority::SlashCommand,
    );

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
            scope: sc("char_00000101"),
            source: WriteAuthority::SlashCommand,
        }]
    );
}

#[test]
fn force_write_is_idempotent_and_conflicts_on_divergent_request() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("f1");
    let write = force(
        sc("char_00000101"),
        "same text",
        WriteAuthority::SlashCommand,
    );

    let first = repo.force_write(write.clone(), key.clone()).unwrap();
    let replay = repo.force_write(write, key.clone()).unwrap();
    assert_eq!(first.memory, replay.memory, "retry replays the same memory");
    let count = repo.memories_for(&sc("char_00000101")).unwrap().len();
    assert_eq!(count, 1);

    // same key, different content → conflict
    let divergent = force(
        sc("char_00000101"),
        "different text",
        WriteAuthority::SlashCommand,
    );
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
                sc("char_00000101"),
                "shared secret",
                WriteAuthority::ExplicitIntentConfirmed,
            ),
            ForceWriteIdempotencyKey::new("fa"),
        )
        .unwrap();
    let b = repo
        .force_write(
            force(
                sc("char_00000102"),
                "shared secret",
                WriteAuthority::ExplicitIntentConfirmed,
            ),
            ForceWriteIdempotencyKey::new("fb"),
        )
        .unwrap();
    assert_ne!(a.memory, b.memory);
    let scope_a = repo.memory(&a.memory).unwrap().scope;
    let scope_b = repo.memory(&b.memory).unwrap().scope;
    assert_eq!(scope_a, sc("char_00000101"));
    assert_eq!(scope_b, sc("char_00000102"));
}

#[test]
fn force_write_accepts_explicit_intent_confirmed() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let write = force(
        sc("char_00000101"),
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
    let write = force(
        sc("char_00000101"),
        "should not persist",
        WriteAuthority::Lazy,
    );
    let key = ForceWriteIdempotencyKey::new("f-lazy");

    assert_eq!(
        repo.force_write(write, key),
        Err(MemoryError::NonForceWriteAuthority)
    );
    // no mutation: no memory, no change event
    let alice = repo.memories_for(&sc("char_00000101")).unwrap();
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

fn force_memory(
    repo: &mut InMemoryCharacterMemoryRepository,
    scope: &CharacterMemoryScope,
    body: &str,
) -> String {
    let key = ForceWriteIdempotencyKey::new(format!(
        "k-{}-{}-{}",
        scope.session().as_str(),
        scope.character().as_str(),
        body
    ));
    let write = force(scope.clone(), body, WriteAuthority::SlashCommand);
    let result = repo.force_write(write, key).unwrap();
    result.memory.as_str().to_string()
}

#[test]
fn add_revision_appends_to_head_and_extends_lineage() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, &sc("char_00000101"), "rev1 body");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));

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
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));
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
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));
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
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));
    let bogus = dio_core::RevisionId::new("nope");
    assert_eq!(
        repo.rollback_to(&memory_id, &bogus),
        Err(MemoryError::InvalidRollbackTarget { target: bogus })
    );
}

// ---- Status transitions --------------------------------------------------

#[test]
fn memory_status_transitions_are_guarded() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));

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

// ---- Owned reads, change log, serde --------------------------------------

#[test]
fn reads_return_owned_snapshots() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));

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
    force_memory(&mut repo, &sc("char_00000101"), "genesis");

    let (first, cursor) = repo.changes_since(ChangeCursor::start()).unwrap();
    assert_eq!(first.len(), 1, "one Created event so far");

    // no new events since the cursor
    let (none, cursor2) = repo.changes_since(cursor).unwrap();
    assert!(none.is_empty());
    assert_eq!(cursor, cursor2, "cursor is stable when nothing changed");

    // a new mutation is visible from the prior cursor
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));
    repo.deprecate_memory(&memory_id).unwrap();
    let (delta, _) = repo.changes_since(cursor).unwrap();
    assert_eq!(delta.len(), 1);
    assert!(matches!(delta[0], MemoryChangeEvent::Deprecated { .. }));
}

#[test]
fn content_body_is_preserved_verbatim() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let body = "Alice promised to meet Bob at the old bridge next spring.";
    force_memory(&mut repo, &sc("char_00000101"), body);
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));
    let history = repo.revision_history(&memory_id).unwrap();
    assert_eq!(history[0].content.body, body);
    assert_eq!(history[0].content.schema_version, 1);
}

#[test]
fn records_round_trip_through_serde_json() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, &sc("char_00000101"), "genesis");
    let memory_id = first_mem_id(&repo, &sc("char_00000101"));

    let memory = repo.memory(&memory_id).unwrap();
    let json = serde_json::to_string(&memory).unwrap();
    let back: dio_core::MemoryRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(memory, back);

    let revision = repo.revision_history(&memory_id).unwrap()[0].clone();
    let json = serde_json::to_string(&revision).unwrap();
    let back: dio_core::Revision = serde_json::from_str(&json).unwrap();
    assert_eq!(revision, back);
}

#[test]
fn completed_turn_trigger_maps_to_source_ref() {
    let trigger = dio_core::CompletedTurnTrigger::new(
        SessionId::new("s1"),
        OutputAttemptId::new("o1"),
        CharacterId::new("char_00000101"),
    );
    assert_eq!(trigger.source_ref(), src("s1", "o1", "char_00000101"));
}

// =========================================================================
// B6aR — Session-scoped Character Memory ownership
// =========================================================================

#[test]
fn same_character_in_different_sessions_is_isolated() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let a = scope_of("sessA", "char_00000101");
    let b = scope_of("sessB", "char_00000101");
    force_memory(&mut repo, &a, "secret in A");
    force_memory(&mut repo, &b, "secret in B");

    let in_a = repo.memories_for(&a).unwrap();
    let in_b = repo.memories_for(&b).unwrap();
    assert_eq!(in_a.len(), 1);
    assert_eq!(in_b.len(), 1);
    assert_ne!(in_a[0].id, in_b[0].id, "distinct memories per Session");
    assert!(in_a.iter().all(|m| m.scope == a));
    assert!(in_b.iter().all(|m| m.scope == b));
}

#[test]
fn different_characters_in_same_session_are_isolated() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let alice = scope_of("sessA", "char_00000101");
    let bob = scope_of("sessA", "char_00000102");
    force_memory(&mut repo, &alice, "alice fact");
    force_memory(&mut repo, &bob, "bob fact");
    assert_eq!(repo.memories_for(&alice).unwrap().len(), 1);
    assert_eq!(repo.memories_for(&bob).unwrap().len(), 1);
    assert!(repo
        .memories_for(&alice)
        .unwrap()
        .iter()
        .all(|m| m.scope == alice));
}

#[test]
fn new_session_scope_inherits_no_memory() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    force_memory(&mut repo, &scope_of("sessA", "char_00000101"), "only in A");
    let fresh = scope_of("sessNEW", "char_00000101");
    assert!(
        repo.memories_for(&fresh).unwrap().is_empty(),
        "a new Session inherits no Memory"
    );
    assert!(repo.proposals_for(&fresh).unwrap().is_empty());
}

#[test]
fn force_write_affects_only_its_explicit_scope() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let target = scope_of("sessA", "char_00000101");
    let other = scope_of("sessB", "char_00000101");
    repo.force_write(
        force(target.clone(), "vow", WriteAuthority::SlashCommand),
        ForceWriteIdempotencyKey::new("f-scope"),
    )
    .unwrap();
    assert_eq!(repo.memories_for(&target).unwrap().len(), 1);
    assert!(
        repo.memories_for(&other).unwrap().is_empty(),
        "the same character in another Session is untouched"
    );
}

#[test]
fn proposal_promotion_preserves_scope() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let source = src("sX", "oX", "char_00000101");
    let batch = repo
        .record_batch(batch_input("kb", source.clone(), &["char_00000101"]))
        .unwrap();
    let target = scope_of("target-session", "char_00000101");
    repo.insert_proposal(NewProposal::new(
        batch,
        target.clone(),
        content("fact"),
        vec![source],
    ))
    .unwrap();
    let pid = repo.proposals_for(&target).unwrap()[0].id.clone();

    let GateOutcome::Promoted(result) = repo
        .apply_gate_decision(&pid, GateDecision::Accepted)
        .unwrap()
    else {
        panic!("expected promotion");
    };

    // proposal record and produced memory carry the same target scope
    assert_eq!(repo.proposals_for(&target).unwrap()[0].scope, target);
    assert_eq!(repo.memory(&result.memory).unwrap().scope, target);
}

#[test]
fn all_change_event_variants_carry_repository_derived_scope() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let scope = scope_of("sessE", "char_00000101");

    // Created
    let id = repo
        .force_write(
            force(scope.clone(), "v1", WriteAuthority::SlashCommand),
            ForceWriteIdempotencyKey::new("f-ev"),
        )
        .unwrap()
        .memory;
    // RevisionAdded (x2)
    let rev2 = repo.add_revision(&id, rev("v2")).unwrap();
    repo.add_revision(&id, rev("v3")).unwrap();
    // EffectiveRevisionChanged
    repo.rollback_to(&id, &rev2).unwrap();
    // Deprecated → SoftDeleted → Reactivated
    repo.deprecate_memory(&id).unwrap();
    repo.soft_delete_memory(&id).unwrap();
    repo.reactivate_memory(&id).unwrap();

    let (events, _) = repo.changes_since(ChangeCursor::start()).unwrap();

    // every emitted event carries exactly the owning Memory's scope
    for event in &events {
        assert_eq!(
            event_scope(event),
            Some(&scope),
            "event does not carry the owning scope: {event:?}"
        );
    }

    // all six variants were exercised and are scope-bearing
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::Created { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::RevisionAdded { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::EffectiveRevisionChanged { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::Deprecated { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::SoftDeleted { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, MemoryChangeEvent::Reactivated { .. })));
}

#[test]
fn notifications_carry_scope() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let scope = scope_of("sessN", "char_00000101");
    let result = repo
        .force_write(
            force(scope.clone(), "noted", WriteAuthority::SlashCommand),
            ForceWriteIdempotencyKey::new("f-note"),
        )
        .unwrap();
    assert_eq!(
        result.notifications,
        vec![MemoryNotification::Written {
            memory: result.memory.clone(),
            scope,
            source: WriteAuthority::SlashCommand,
        }]
    );
}

#[test]
fn same_idempotency_key_with_different_session_conflicts() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("dup");
    repo.force_write(
        force(
            scope_of("sessA", "char_00000101"),
            "x",
            WriteAuthority::SlashCommand,
        ),
        key.clone(),
    )
    .unwrap();
    // same key, same character, DIFFERENT Session → divergent request → conflict
    let conflict = repo.force_write(
        force(
            scope_of("sessB", "char_00000101"),
            "x",
            WriteAuthority::SlashCommand,
        ),
        key,
    );
    assert_eq!(conflict, Err(MemoryError::IdempotencyConflict));
}

#[test]
fn same_idempotency_key_with_different_character_conflicts() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let key = ForceWriteIdempotencyKey::new("dup");
    repo.force_write(
        force(
            scope_of("sessA", "char_00000101"),
            "x",
            WriteAuthority::SlashCommand,
        ),
        key.clone(),
    )
    .unwrap();
    // same key, same Session, DIFFERENT character → divergent request → conflict
    let conflict = repo.force_write(
        force(
            scope_of("sessA", "char_00000102"),
            "x",
            WriteAuthority::SlashCommand,
        ),
        key,
    );
    assert_eq!(conflict, Err(MemoryError::IdempotencyConflict));
}

#[test]
fn same_text_distinct_keys_and_scopes_create_independent_memories() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let a = repo
        .force_write(
            force(
                scope_of("sessA", "char_00000101"),
                "same body",
                WriteAuthority::SlashCommand,
            ),
            ForceWriteIdempotencyKey::new("ka"),
        )
        .unwrap();
    let b = repo
        .force_write(
            force(
                scope_of("sessB", "char_00000101"),
                "same body",
                WriteAuthority::SlashCommand,
            ),
            ForceWriteIdempotencyKey::new("kb"),
        )
        .unwrap();
    assert_ne!(a.memory, b.memory);
    assert_eq!(
        repo.memories_for(&scope_of("sessA", "char_00000101"))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        repo.memories_for(&scope_of("sessB", "char_00000101"))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn source_ref_session_does_not_override_target_scope() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    // source material is produced in Session A
    let source = src("sessionA", "att1", "char_00000101");
    let batch = repo
        .record_batch(batch_input("kb", source.clone(), &["char_00000101"]))
        .unwrap();
    // but the target fact space is Session B
    let target = scope_of("sessionB", "char_00000101");
    repo.insert_proposal(NewProposal::new(
        batch,
        target.clone(),
        content("a cross-session fact"),
        vec![source.clone()],
    ))
    .unwrap();
    let pid = repo.proposals_for(&target).unwrap()[0].id.clone();
    let GateOutcome::Promoted(result) = repo
        .apply_gate_decision(&pid, GateDecision::Accepted)
        .unwrap()
    else {
        panic!("expected promotion");
    };

    let memory = repo.memory(&result.memory).unwrap();
    // ownership follows the explicit target scope, NOT SourceRef.session
    assert_eq!(memory.scope, target);
    assert_eq!(memory.scope.session(), &SessionId::new("sessionB"));
    // source provenance is retained separately
    assert!(memory.sources.contains(&source));
    // and it is not visible under the source Session's scope
    assert!(repo
        .memories_for(&scope_of("sessionA", "char_00000101"))
        .unwrap()
        .is_empty());
}

#[test]
fn memory_serializes_with_nested_scope_shape() {
    let mut repo = InMemoryCharacterMemoryRepository::new();
    let scope = scope_of("sess-json", "char_00000101");
    let result = repo
        .force_write(
            force(scope.clone(), "j", WriteAuthority::SlashCommand),
            ForceWriteIdempotencyKey::new("f-json"),
        )
        .unwrap();
    let memory = repo.memory(&result.memory).unwrap();

    let value = serde_json::to_value(&memory).unwrap();
    // nested scope shape: { "scope": { "session": ..., "character": ... } }
    assert_eq!(value["scope"]["session"], serde_json::json!("sess-json"));
    assert_eq!(
        value["scope"]["character"],
        serde_json::json!("char_00000101")
    );
    assert!(
        value.get("owner").is_none(),
        "no flat CharacterId-only owner field remains"
    );

    // round-trips through the nested shape
    let back: dio_core::MemoryRecord = serde_json::from_value(value).unwrap();
    assert_eq!(memory, back);
}

#[test]
fn old_character_id_only_json_fails_deserialization() {
    // Pre-B6aR MemoryRecord JSON carried a flat `owner` and no `scope`. It must
    // FAIL rather than receive a fabricated Session (no compatibility shim).
    let old = r#"{
        "id": "m1",
        "owner": "char_00000101",
        "status": "Active",
        "head": "r1",
        "write_authority": "Lazy",
        "recipient_authority": "UpstreamKnowledgeVisibility",
        "origin": { "Promoted": "p1" },
        "sources": []
    }"#;
    let parsed: Result<dio_core::MemoryRecord, _> = serde_json::from_str(old);
    assert!(
        parsed.is_err(),
        "legacy CharacterId-only JSON must fail (missing required scope)"
    );
}
