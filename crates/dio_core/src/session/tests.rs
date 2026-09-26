//! Deterministic state-machine unit tests for the B5a session kernel.
//!
//! Style notes (so assertions stay stable under rustfmt without a config):
//! errors are pulled into a short `err` binding and checked with `matches!` /
//! `match`, never a struct-literal expected value; bindings go through the
//! short `bind` helper to keep method chains under `chain_width`.

use super::*;

fn cid(s: &str) -> CharacterId {
    CharacterId::new(s)
}

fn bind(k: &mut SessionKernel, c: &str, mode: LifecycleMode) {
    let pos = CharacterPosition::new("realm", "zone", "scene");
    k.bind_character(cid(c), mode, pos).unwrap();
}

/// A session already transitioned to `Active` with `alice` + `bob` bound under
/// `AfterTurns(1)`, plus a deterministic id source positioned after setup.
fn active_session() -> (SessionKernel, SequentialIds) {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("scene", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    bind(&mut k, "char_00000102", LifecycleMode::AfterTurns(1));
    k.start().unwrap();
    (k, ids)
}

fn complete_one(k: &mut SessionKernel, ids: &mut SequentialIds, owner: &str) {
    let id = k.begin_output(cid(owner), ids).unwrap();
    k.complete_output(&id).unwrap();
}

fn manual_reason(err: SessionError) -> ManualOpError {
    match err {
        SessionError::InvalidManualOperation { reason, .. } => reason,
        other => panic!("expected InvalidManualOperation, got {other:?}"),
    }
}

fn branch_reason(err: SessionError) -> InvalidBranchReason {
    match err {
        SessionError::InvalidBranchPoint { reason } => reason,
        other => panic!("expected InvalidBranchPoint, got {other:?}"),
    }
}

fn after_turns_count(facts: ColdStartFacts) -> Option<u32> {
    match facts {
        ColdStartFacts::AfterTurns { completed_turns } => Some(completed_turns),
        _ => None,
    }
}

fn manual_state(facts: ColdStartFacts) -> Option<ManualRuntime> {
    match facts {
        ColdStartFacts::Manual { state } => Some(state),
        _ => None,
    }
}

// ---- identity / binding ----------------------------------------------------

#[test]
fn new_session_starts_in_prewarm_with_generated_id() {
    let mut ids = SequentialIds::new();
    let k = SessionKernel::new("a", &mut ids);
    assert_eq!(k.phase(), SessionPhase::Prewarm);
    assert_eq!(k.id().as_str(), "S-1");
    assert!(k.provenance().is_none());
}

#[test]
fn distinct_sessions_get_distinct_ids_but_may_share_display_name() {
    let mut ids = SequentialIds::new();
    let a = SessionKernel::new("same name", &mut ids);
    let b = SessionKernel::new("same name", &mut ids);
    assert_ne!(a.id(), b.id());
    assert_eq!(a.display_name(), b.display_name());
}

#[test]
fn binding_twice_is_duplicate_binding() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    let pos = CharacterPosition::new("realm", "zone", "scene");
    let dup = k.bind_character(cid("char_00000101"), LifecycleMode::Manual, pos);
    assert!(matches!(dup, Err(SessionError::DuplicateBinding { .. })));
}

#[test]
fn operations_on_unbound_character_report_not_bound() {
    let mut ids = SequentialIds::new();
    let k = SessionKernel::new("a", &mut ids);
    let turns = k.completed_turns(&cid("char_00000105")).unwrap_err();
    assert!(matches!(turns, SessionError::CharacterNotBound { .. }));
    let facts = k.cold_start_facts(&cid("char_00000105")).unwrap_err();
    assert!(matches!(facts, SessionError::CharacterNotBound { .. }));
}

// ---- per-character turns ----------------------------------------------------

#[test]
fn per_character_turns_advance_independently_a_b_a() {
    let (mut k, mut ids) = active_session();
    complete_one(&mut k, &mut ids, "char_00000101");
    complete_one(&mut k, &mut ids, "char_00000102");
    complete_one(&mut k, &mut ids, "char_00000101");
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 2);
    assert_eq!(k.completed_turns(&cid("char_00000102")).unwrap(), 1);
}

#[test]
fn back_to_back_completions_without_user_input_each_advance_one() {
    let (mut k, mut ids) = active_session();
    complete_one(&mut k, &mut ids, "char_00000101");
    complete_one(&mut k, &mut ids, "char_00000101");
    complete_one(&mut k, &mut ids, "char_00000101");
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 3);
}

// ---- non-advancement --------------------------------------------------------

#[test]
fn failed_interrupted_stopped_do_not_advance_but_are_recorded() {
    let (mut k, mut ids) = active_session();

    let f = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.fail_output(&f, FailureReason::System).unwrap();
    let i = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.interrupt_output(&i).unwrap();
    let s = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.stop_output(&s).unwrap();

    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 0);
    let ledger = k.attempts(&cid("char_00000101")).unwrap();
    assert_eq!(ledger.len(), 3);
    assert_eq!(
        ledger[0].outcome,
        OutputOutcome::Failed(FailureReason::System)
    );
    assert_eq!(ledger[1].outcome, OutputOutcome::Interrupted);
    assert_eq!(ledger[2].outcome, OutputOutcome::UserStopped);
}

#[test]
fn system_failure_and_user_stop_are_distinct_reasons_with_zero_count() {
    let (mut k, mut ids) = active_session();
    let f = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.fail_output(&f, FailureReason::System).unwrap();
    let s = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.stop_output(&s).unwrap();
    let ledger = k.attempts(&cid("char_00000101")).unwrap();
    assert_ne!(ledger[0].outcome, ledger[1].outcome);
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 0);
}

// ---- output lifecycle -------------------------------------------------------

#[test]
fn complete_advances_and_returns_to_idle() {
    let (mut k, mut ids) = active_session();
    let id = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    assert!(matches!(k.output_state(), OutputState::Active { .. }));
    k.complete_output(&id).unwrap();
    assert_eq!(k.output_state(), &OutputState::Idle);
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 1);
    let ledger = k.attempts(&cid("char_00000101")).unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].outcome, OutputOutcome::Completed);
}

#[test]
fn begin_while_active_is_output_already_active() {
    let (mut k, mut ids) = active_session();
    let id = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    let err = k.begin_output(cid("char_00000102"), &mut ids).unwrap_err();
    match err {
        SessionError::OutputAlreadyActive { active_id } => assert_eq!(active_id, id),
        other => panic!("expected OutputAlreadyActive, got {other:?}"),
    }
}

#[test]
fn terminal_call_while_idle_is_no_active_output() {
    let (mut k, _ids) = active_session();
    let nope = OutputAttemptId::new("nope");
    let err = k.complete_output(&nope).unwrap_err();
    assert_eq!(err, SessionError::NoActiveOutput);
}

#[test]
fn wrong_id_is_mismatch_and_leaves_state_untouched() {
    let (mut k, mut ids) = active_session();
    let id = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    let wrong = OutputAttemptId::new("O-wrong");
    let err = k.complete_output(&wrong).unwrap_err();
    match err {
        SessionError::OutputIdMismatch { expected, provided } => {
            assert_eq!(expected, id);
            assert_eq!(provided, wrong);
        }
        other => panic!("expected OutputIdMismatch, got {other:?}"),
    }
    // No partial state: still active, no turn, empty ledger.
    assert!(matches!(k.output_state(), OutputState::Active { .. }));
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 0);
    assert!(k.attempts(&cid("char_00000101")).unwrap().is_empty());
}

#[test]
fn an_attempt_cannot_be_finalized_twice() {
    let (mut k, mut ids) = active_session();
    let id = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.complete_output(&id).unwrap();
    // Second finalize sees Idle.
    let err = k.complete_output(&id).unwrap_err();
    assert_eq!(err, SessionError::NoActiveOutput);
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 1);
    assert_eq!(k.attempts(&cid("char_00000101")).unwrap().len(), 1);
}

#[test]
fn continue_after_failure_mints_new_id_and_keeps_prior_record() {
    let (mut k, mut ids) = active_session();
    let first = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.fail_output(&first, FailureReason::System).unwrap();
    let second = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    assert_ne!(first, second);
    k.complete_output(&second).unwrap();
    let ledger = k.attempts(&cid("char_00000101")).unwrap();
    assert_eq!(ledger.len(), 2);
    assert_eq!(ledger[0].id, first);
    assert_eq!(
        ledger[0].outcome,
        OutputOutcome::Failed(FailureReason::System)
    );
    assert_eq!(ledger[1].id, second);
    assert_eq!(ledger[1].outcome, OutputOutcome::Completed);
}

// ---- phase ------------------------------------------------------------------

#[test]
fn begin_output_in_prewarm_is_invalid_phase() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    let err = k.begin_output(cid("char_00000101"), &mut ids).unwrap_err();
    match err {
        SessionError::InvalidPhase { expected, actual } => {
            assert_eq!(expected, SessionPhase::Active);
            assert_eq!(actual, SessionPhase::Prewarm);
        }
        other => panic!("expected InvalidPhase, got {other:?}"),
    }
}

#[test]
fn start_transitions_prewarm_to_active_without_advancing_turns() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    k.start().unwrap();
    assert_eq!(k.phase(), SessionPhase::Active);
    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 0);
}

#[test]
fn active_to_prewarm_is_unsupported() {
    let (mut k, _ids) = active_session();
    let err = k.start().unwrap_err();
    match err {
        SessionError::InvalidPhase { expected, actual } => {
            assert_eq!(expected, SessionPhase::Prewarm);
            assert_eq!(actual, SessionPhase::Active);
        }
        other => panic!("expected InvalidPhase, got {other:?}"),
    }
}

// ---- cold-start facts -------------------------------------------------------

#[test]
fn after_turns_facts_report_exact_turns() {
    let (mut k, mut ids) = active_session();
    complete_one(&mut k, &mut ids, "char_00000101");
    let facts = k.cold_start_facts(&cid("char_00000101")).unwrap();
    assert_eq!(after_turns_count(facts), Some(1));
}

#[test]
fn after_turns_zero_is_valid_and_fact_level_immediately_expired() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(0));
    // fact reports 0 completed turns; B5b/B4 treats >= n (0) as expired.
    let facts = k.cold_start_facts(&cid("char_00000101")).unwrap();
    assert_eq!(after_turns_count(facts), Some(0));
}

#[test]
fn manual_facts_report_state() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    let active = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(active), Some(ManualRuntime::Active));
    k.retire_manual(&cid("char_00000104")).unwrap();
    let retired = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(retired), Some(ManualRuntime::Retired));
}

#[test]
fn unsupported_producers_report_unknown_never_false() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(
        &mut k,
        "char_00000107",
        LifecycleMode::OnFirstRelationshipMemory,
    );
    bind(&mut k, "char_00000109", LifecycleMode::OnLeaveInitialState);
    bind(&mut k, "char_00000108", LifecycleMode::Custom);
    let mem = k.cold_start_facts(&cid("char_00000107")).unwrap();
    let leave = k.cold_start_facts(&cid("char_00000109")).unwrap();
    let custom = k.cold_start_facts(&cid("char_00000108")).unwrap();
    assert_eq!(
        mem,
        ColdStartFacts::OnFirstRelationshipMemory { formed: false }
    );
    assert_eq!(leave, ColdStartFacts::OnLeaveInitialStateUnknown);
    assert_eq!(custom, ColdStartFacts::CustomUnsupported);
}

// ---- manual operations ------------------------------------------------------

#[test]
fn retire_then_reactivate_preserves_turns_mode_and_phase() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    k.start().unwrap();
    // advance a turn to prove reactivation does not reset it
    let id = k.begin_output(cid("char_00000104"), &mut ids).unwrap();
    k.complete_output(&id).unwrap();

    k.retire_manual(&cid("char_00000104")).unwrap();
    k.reactivate_manual(&cid("char_00000104")).unwrap();

    assert_eq!(k.completed_turns(&cid("char_00000104")).unwrap(), 1);
    assert_eq!(k.phase(), SessionPhase::Active);
    let facts = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(facts), Some(ManualRuntime::Active));
}

#[test]
fn retiring_an_already_retired_binding_is_typed_error() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    k.retire_manual(&cid("char_00000104")).unwrap();
    let err = k.retire_manual(&cid("char_00000104")).unwrap_err();
    assert_eq!(manual_reason(err), ManualOpError::AlreadyRetired);
}

#[test]
fn reactivating_an_active_binding_is_typed_error() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("a", &mut ids);
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    let err = k.reactivate_manual(&cid("char_00000104")).unwrap_err();
    assert_eq!(manual_reason(err), ManualOpError::AlreadyActive);
}

#[test]
fn manual_ops_on_non_manual_mode_are_rejected() {
    let (mut k, _ids) = active_session();
    let retire = k.retire_manual(&cid("char_00000101")).unwrap_err();
    assert_eq!(manual_reason(retire), ManualOpError::NotManualMode);
    let react = k.reactivate_manual(&cid("char_00000101")).unwrap_err();
    assert_eq!(manual_reason(react), ManualOpError::NotManualMode);
}

// ---- recording --------------------------------------------------------------

#[test]
fn continuous_recording_cursor_start_and_stop() {
    let (mut k, _ids) = active_session();
    assert_eq!(k.recording(), &ContinuousRecordingState::Inactive);
    k.start_continuous_recording(ChapterNodeId::new("ch-1"));
    assert!(k.recording().is_active());
    assert_eq!(k.recording().target().unwrap().as_str(), "ch-1");
    k.stop_continuous_recording();
    assert_eq!(k.recording(), &ContinuousRecordingState::Inactive);
}

// ---- branch -----------------------------------------------------------------

#[test]
fn branch_inherits_point_state_and_diverges() {
    let (mut parent, mut ids) = active_session();
    complete_one(&mut parent, &mut ids, "char_00000101");
    parent.start_continuous_recording(ChapterNodeId::new("ch-1"));

    let snap = parent.snapshot();
    let label = Some("after-alice".to_string());
    let mut child = SessionKernel::branch(&parent, snap, label, &mut ids).unwrap();

    // Inherited state.
    assert_ne!(child.id(), parent.id());
    assert_eq!(child.provenance().unwrap().parent, *parent.id());
    assert_eq!(child.completed_turns(&cid("char_00000101")).unwrap(), 1);
    assert_eq!(child.phase(), SessionPhase::Active);
    assert!(child.recording().is_active());
    assert_eq!(child.output_state(), &OutputState::Idle);

    // Divergence: mutate parent further, child unaffected and vice versa.
    complete_one(&mut parent, &mut ids, "char_00000101");
    complete_one(&mut child, &mut ids, "char_00000102");
    assert_eq!(parent.completed_turns(&cid("char_00000101")).unwrap(), 2);
    assert_eq!(child.completed_turns(&cid("char_00000101")).unwrap(), 1);
    assert_eq!(parent.completed_turns(&cid("char_00000102")).unwrap(), 0);
    assert_eq!(child.completed_turns(&cid("char_00000102")).unwrap(), 1);
}

#[test]
fn branch_preserves_the_attempt_ledger_that_explains_turns() {
    let (mut parent, mut ids) = active_session();
    let id = parent.begin_output(cid("char_00000101"), &mut ids).unwrap();
    parent.complete_output(&id).unwrap();

    let snap = parent.snapshot();
    let child = SessionKernel::branch(&parent, snap, None, &mut ids).unwrap();

    let ledger = child.attempts(&cid("char_00000101")).unwrap();
    assert_eq!(child.completed_turns(&cid("char_00000101")).unwrap(), 1);
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].id, id);
    assert_eq!(ledger[0].owner, cid("char_00000101"));
    assert_eq!(ledger[0].outcome, OutputOutcome::Completed);
}

#[test]
fn branch_from_foreign_snapshot_is_parent_mismatch() {
    let (parent, mut ids) = active_session();
    let mut other_ids = SequentialIds::with_prefix("X-");
    let other = SessionKernel::new("other", &mut other_ids);
    let foreign = other.snapshot();
    let err = SessionKernel::branch(&parent, foreign, None, &mut ids).unwrap_err();
    assert_eq!(branch_reason(err), InvalidBranchReason::ParentMismatch);
}

#[test]
fn branch_rejects_self_inconsistent_manual_snapshot() {
    let (parent, mut ids) = active_session();
    let mut snap = parent.snapshot();
    // Fabricate an impossible binding: AfterTurns mode carrying a manual state.
    snap.bindings.push(CharacterBinding {
        character: cid("char_00000106"),
        completed_turns: 0,
        mode: LifecycleMode::AfterTurns(1),
        manual: Some(ManualRuntime::Active),
        relationship_memory_formed: None,
        attempts: Vec::new(),
        position: CharacterPosition::new("realm", "zone", "scene"),
        health: HealthStatus::Normal,
        relation_depth: 0,
        interaction_count: 0,
        relationships: Vec::new(),
        cold_start_turns: 0,
        cold_start_active: true,
        emotional_state: None,
        evolved: None,
    });
    let err = SessionKernel::branch(&parent, snap, None, &mut ids).unwrap_err();
    match branch_reason(err) {
        InvalidBranchReason::ManualModeInconsistent { .. } => {}
        other => panic!("expected ManualModeInconsistent, got {other:?}"),
    }
}

#[test]
fn branch_rejects_ledger_with_unknown_owner() {
    let (parent, mut ids) = active_session();
    let mut snap = parent.snapshot();
    // Attach a record whose owner has no binding in the snapshot.
    if let Some(first) = snap.bindings.first_mut() {
        first.attempts.push(AttemptRecord {
            id: OutputAttemptId::new("ghost-attempt"),
            owner: cid("char_00000105"),
            outcome: OutputOutcome::Completed,
        });
    }
    let err = SessionKernel::branch(&parent, snap, None, &mut ids).unwrap_err();
    match branch_reason(err) {
        InvalidBranchReason::UnknownAttemptOwner { .. } => {}
        other => panic!("expected UnknownAttemptOwner, got {other:?}"),
    }
}

// ---- narrator boundary (structural) ----------------------------------------

#[test]
fn narrator_cannot_own_an_output_no_binding_exists() {
    // There is no narrator CharacterId constructor. Since the spec landed an
    // integrator cannot even fabricate a narrator-shaped id -- `__narrator__`
    // is rejected outright -- so the closest they can get is a well-formed id
    // that was never bound, which is what this asserts.
    let (mut k, mut ids) = active_session();
    let err = k.begin_output(cid("char_0000010A"), &mut ids).unwrap_err();
    assert!(matches!(err, SessionError::CharacterNotBound { .. }));
}

// ---- reply tally / legacy depth bucket -------------------------------------

/// The reply tally and the legacy depth bucket still advance, because an old
/// session's stored value must round-trip and the Director schedules on the
/// tally.
///
/// ⚠ debt-2 phase 5: this is deliberately a test of *bookkeeping only*. It is
/// not a relationship and it decides nothing. The behaviour this test used to
/// guard — "the 20th reply means full card visibility" — is gone, along with
/// `relation_depth_to_visibility_depth`; what a character feels about whom now
/// comes from `set_relationship`, written by that character's own Chat LLM.
#[test]
fn the_reply_tally_advances_and_buckets_into_a_legacy_depth() {
    let (mut k, _ids) = active_session();
    let c = cid("char_00000101");
    assert_eq!(k.relation_depth(&c).unwrap(), 0);
    assert_eq!(k.reply_tally(&c).unwrap(), 0);

    for _ in 0..9 {
        k.record_interaction_for(&c).unwrap();
    }
    assert_eq!(k.relation_depth(&c).unwrap(), 0);

    k.record_interaction_for(&c).unwrap();
    assert_eq!(k.relation_depth(&c).unwrap(), 1);

    for _ in 10..20 {
        k.record_interaction_for(&c).unwrap();
    }
    assert_eq!(k.relation_depth(&c).unwrap(), 2);

    // The bucket is capped; the tally is not.
    for _ in 20..45 {
        k.record_interaction_for(&c).unwrap();
    }
    assert_eq!(k.relation_depth(&c).unwrap(), 2);
    assert_eq!(k.reply_tally(&c).unwrap(), 45);
    assert_eq!(k.binding(&c).unwrap().interaction_count, 45);
    // And none of that produced a relationship the character never expressed.
    assert!(k.character_state(&c).unwrap().relationships.is_empty());
}
