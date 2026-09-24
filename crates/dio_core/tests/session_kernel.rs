//! B5a integration tests: cross-crate public API, a card-driven binding flow,
//! and serde round-trips for the snapshot/ledger contracts.

use dio_core::{
    AttemptRecord, ChapterNodeId, CharacterBinding, CharacterCard, CharacterId, ColdStartFacts,
    FailureReason, LifecycleMode, ManualRuntime, OutputAttemptId, OutputOutcome, OutputState,
    SequentialIds, SessionError, SessionKernel, SessionPhase, SessionSnapshot,
};

const CARD_ENABLED: &str = include_str!("fixtures/character_card_cold_start_enabled.json");

fn cid(s: &str) -> CharacterId {
    CharacterId::new(s)
}

fn bind(k: &mut SessionKernel, c: &str, mode: LifecycleMode) {
    let pos = dio_core::session::position::CharacterPosition::new("realm", "zone", "scene");
    k.bind_character(cid(c), mode, pos).unwrap();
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

#[test]
fn end_to_end_binding_turn_and_cold_start_facts() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("chapter 1", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    k.start().unwrap();

    let a = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.complete_output(&a).unwrap();

    assert_eq!(k.completed_turns(&cid("char_00000101")).unwrap(), 1);
    let facts = k.cold_start_facts(&cid("char_00000101")).unwrap();
    assert_eq!(after_turns_count(facts), Some(1));
    assert_eq!(k.output_state(), &OutputState::Idle);
}

#[test]
fn character_id_is_derived_from_the_card_key() {
    let card: CharacterCard = serde_json::from_str(CARD_ENABLED).expect("fixture must parse");
    let id = CharacterId::from_card(&card);
    assert_eq!(id, card.character_id);

    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let pos = dio_core::session::position::CharacterPosition::new("realm", "zone", "scene");
    let r = k.bind_character(id.clone(), LifecycleMode::AfterTurns(1), pos);
    assert!(r.is_ok());
    assert!(k.is_bound(&id));
}

#[test]
fn failed_output_preserves_ledger_without_advancing_turn() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    bind(&mut k, "char_00000102", LifecycleMode::AfterTurns(2));
    k.start().unwrap();

    let first = k.begin_output(cid("char_00000102"), &mut ids).unwrap();
    k.fail_output(&first, FailureReason::System).unwrap();
    let second = k.begin_output(cid("char_00000102"), &mut ids).unwrap();
    k.complete_output(&second).unwrap();

    assert_eq!(k.completed_turns(&cid("char_00000102")).unwrap(), 1);
    let ledger = k.attempts(&cid("char_00000102")).unwrap();
    assert_eq!(ledger.len(), 2);
    assert_ne!(ledger[0].id, ledger[1].id);
}

#[test]
fn manual_retire_reactivate_via_public_api() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    let a = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(a), Some(ManualRuntime::Active));
    k.retire_manual(&cid("char_00000104")).unwrap();
    let r = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(r), Some(ManualRuntime::Retired));
    k.reactivate_manual(&cid("char_00000104")).unwrap();
    let a2 = k.cold_start_facts(&cid("char_00000104")).unwrap();
    assert_eq!(manual_state(a2), Some(ManualRuntime::Active));
}

#[test]
fn branch_via_public_api_inherits_and_diverges() {
    let mut ids = SequentialIds::new();
    let mut parent = SessionKernel::new("s", &mut ids);
    bind(&mut parent, "char_00000101", LifecycleMode::AfterTurns(3));
    parent.start().unwrap();
    let a = parent.begin_output(cid("char_00000101"), &mut ids).unwrap();
    parent.complete_output(&a).unwrap();

    let snap = parent.snapshot();
    let child = SessionKernel::branch(&parent, snap, Some("pt".into()), &mut ids).unwrap();
    assert_ne!(child.id(), parent.id());
    assert_eq!(child.completed_turns(&cid("char_00000101")).unwrap(), 1);
    assert_eq!(child.provenance().unwrap().parent, *parent.id());
}

#[test]
fn snapshot_round_trips_through_json() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    bind(&mut k, "char_00000101", LifecycleMode::AfterTurns(1));
    bind(&mut k, "char_00000104", LifecycleMode::Manual);
    k.start().unwrap();
    let a = k.begin_output(cid("char_00000101"), &mut ids).unwrap();
    k.complete_output(&a).unwrap();
    k.start_continuous_recording(ChapterNodeId::new("ch-1"));

    let snap = k.snapshot();
    let json = serde_json::to_string(&snap).expect("serialize");
    let back: SessionSnapshot = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(snap, back);
    assert_eq!(back.phase, SessionPhase::Active);
    assert!(back.recording.is_active());
    assert_eq!(back.recording.target().unwrap().as_str(), "ch-1");
}

#[test]
fn attempt_record_round_trips_through_json() {
    let record = AttemptRecord {
        id: OutputAttemptId::new("O-1"),
        owner: cid("char_00000101"),
        outcome: OutputOutcome::Failed(FailureReason::System),
    };
    let json = serde_json::to_string(&record).expect("serialize");
    let back: AttemptRecord = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(record, back);
}

#[test]
fn character_binding_round_trips_through_json() {
    let binding = CharacterBinding::new(
        cid("char_00000101"),
        LifecycleMode::Manual,
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene"),
    );
    let json = serde_json::to_string(&binding).expect("serialize");
    let back: CharacterBinding = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(binding, back);
    assert_eq!(back.manual, Some(ManualRuntime::Active));
}

#[test]
fn unbound_character_is_typed_error_across_the_api() {
    let mut ids = SequentialIds::new();
    let k = SessionKernel::new("s", &mut ids);
    let err = k.attempts(&cid("char_00000105")).unwrap_err();
    assert!(matches!(err, SessionError::CharacterNotBound { .. }));
}
