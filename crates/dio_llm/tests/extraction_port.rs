//! The extraction port's contract, proved from outside the crate.
//!
//! The unit tests inside `dio_llm` check the pieces. This file checks the
//! promises a *caller* is entitled to rely on — because those promises are what
//! the next step (binding proposals to a batch and moving the watermark) will
//! be built on, and a promise that only holds inside the crate is not a promise.
//!
//! Everything here runs offline against [`StubWriteModel`]. Nothing here is a
//! quality claim about extraction; the stub restates turns rather than
//! understanding them. What is being proved is *shape*: that whatever comes back
//! is well-formed, in-range, and attributable.

use dio_core::memory::{CharacterMemoryScope, SourceType};
use dio_core::placeholder;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{TurnId, TurnRecord};

use dio_llm::{
    Extraction, ExtractionRequest, StubMode, StubWriteModel, WriteModel, WriteModelError,
    MAX_PROPOSALS,
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const CHAR: &str = "char_00000002";
const USER: &str = "user_00000001";

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("S1"), CharacterId::new(CHAR))
}

/// The cast the prompt shows the model.
fn names() -> dio_core::placeholder::CastNames {
    dio_core::placeholder::CastNames::of([
        (CharacterId::new("user_00000001"), "旅人"),
        (CharacterId::new("char_00000002"), "苏晚"),
    ])
}

fn turn(seq: u64, speaker: &str, body: &str) -> TurnRecord {
    TurnRecord {
        id: TurnId::new(format!("T-{seq}")),
        session: SessionId::new("S1"),
        speaker: CharacterId::new(speaker),
        kind: if speaker.starts_with("user_") {
            SourceType::UserMessage
        } else {
            SourceType::CharacterMessage
        },
        body: body.to_owned(),
        attempt: None,
        seq,
        superseded_by: String::new(),
        created_at: None,
        tool_calls: Vec::new(),
        scene_id: String::new(),
        user_round: 0,
        actor_round: 0,
    }
}

/// A short exchange with something durable in it.
fn segment() -> Vec<TurnRecord> {
    vec![
        turn(1, USER, "我怕打雷,一到雷雨天就睡不着。"),
        turn(2, CHAR, "那我陪着你。"),
        turn(3, USER, "家里还养了只猫,叫豆沙。"),
        turn(4, CHAR, "嗯。"),
    ]
}

fn extract(turns: &[&TurnRecord], known: &[&str]) -> Extraction {
    StubWriteModel::new()
        .extract(&ExtractionRequest {
            scope: &scope(),
            turns,
            known,
            card: None,
            marks: &[],
            names: &names(),
        })
        .expect("the healthy stub extracts")
}

// ---------------------------------------------------------------------------
// The promises
// ---------------------------------------------------------------------------

#[test]
fn every_citation_points_at_a_turn_the_model_was_actually_shown() {
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    let e = extract(&refs, &[]);

    assert!(!e.is_empty(), "premise: this segment yields something");
    for p in &e.proposals {
        assert!(!p.cites.is_empty(), "a memory with no evidence is unusable");
        for &c in &p.cites {
            assert!(c < refs.len(), "citation {c} is outside the segment");
        }
        let mut sorted = p.cites.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(p.cites, sorted, "citations are ascending and unique");
    }
}

#[test]
fn a_caller_can_turn_citations_back_into_the_turns_they_name() {
    // This is the whole reason the port speaks in indices instead of `TurnId`s:
    // the translation is one line for the caller, who is the one holding the
    // batch that says which sources are authorized. The model never sees an id
    // and so can never invent one.
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    let e = extract(&refs, &[]);

    for p in &e.proposals {
        let cited: Vec<&TurnId> = p.cites.iter().map(|&i| &refs[i].id).collect();
        assert!(!cited.is_empty());
        for id in cited {
            assert!(turns.iter().any(|t| &t.id == id));
        }
    }
}

#[test]
fn every_body_is_well_formed_and_names_only_people_who_were_there() {
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    let request = ExtractionRequest {
        scope: &scope(),
        turns: &refs,
        known: &[],
        card: None,
        marks: &[],
        names: &names(),
    };
    let cast = request.cast();
    let e = StubWriteModel::new().extract(&request).expect("healthy");

    for p in &e.proposals {
        let named = placeholder::participants(&p.body).expect("body parses as placeholder text");
        assert!(!named.is_empty(), "a memory about nobody is not a memory");
        for id in named {
            assert!(cast.contains(&id), "body names an absent identity: {id:?}");
        }
    }
}

#[test]
fn the_cast_includes_the_character_even_when_they_never_spoke() {
    // A memory can be about being talked *about*. If the scope's own character
    // were missing from the cast, the validator would reject exactly those.
    let only_user = turn(1, USER, "我怕打雷。");
    let refs = [&only_user];
    let request = ExtractionRequest {
        scope: &scope(),
        turns: &refs,
        known: &[],
        card: None,
        marks: &[],
        names: &names(),
    };
    let cast = request.cast();
    assert!(cast.contains(&CharacterId::new(USER)));
    assert!(cast.contains(&CharacterId::new(CHAR)));
}

#[test]
fn the_cast_of_a_segment_with_no_turns_is_still_the_character_alone() {
    let request = ExtractionRequest {
        scope: &scope(),
        turns: &[],
        known: &[],
        card: None,
        marks: &[],
        names: &names(),
    };
    assert_eq!(request.cast(), [CharacterId::new(CHAR)]);
}

#[test]
fn an_empty_extraction_is_a_finding_not_a_failure() {
    // Load-bearing for the watermark: if "nothing here" were an error, the
    // watermark could never advance past small talk and the same turns would be
    // re-read for ever.
    let a = turn(1, USER, "嗯。");
    let b = turn(2, CHAR, "哦。");
    let e = extract(&[&a, &b], &[]);
    assert!(e.is_empty());
    assert_eq!(e.len(), 0);
}

#[test]
fn what_is_already_recorded_is_not_proposed_a_second_time() {
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    let first = extract(&refs, &[]);

    let known: Vec<String> = first.proposals.iter().map(|p| p.body.clone()).collect();
    let known_refs: Vec<&str> = known.iter().map(String::as_str).collect();

    assert!(extract(&refs, &known_refs).is_empty());
}

#[test]
fn the_number_of_proposals_is_capped() {
    let turns: Vec<TurnRecord> = (0..MAX_PROPOSALS as u64 + 5)
        .map(|i| turn(i, USER, &format!("我怕打雷,第{i}次说了。")))
        .collect();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    assert_eq!(extract(&refs, &[]).len(), MAX_PROPOSALS);
}

#[test]
fn the_same_segment_always_extracts_the_same_thing() {
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    assert_eq!(extract(&refs, &[]), extract(&refs, &[]));
}

#[test]
fn a_backend_failure_is_an_error_the_caller_can_degrade_on() {
    // Not a panic and not a silent empty extraction. An empty extraction moves
    // the watermark; a failure must not, and the two must therefore never be
    // confusable.
    let turns = segment();
    let refs: Vec<&TurnRecord> = turns.iter().collect();
    let model = StubWriteModel::with_mode(StubMode::Transport);
    let e = model
        .extract(&ExtractionRequest {
            scope: &scope(),
            turns: &refs,
            known: &[],
            card: None,
            marks: &[],
            names: &names(),
        })
        .expect_err("the faulted stub fails");
    assert!(matches!(e, WriteModelError::Transport(_)));
}

#[test]
fn the_judging_call_is_unchanged_by_the_arrival_of_the_second_one() {
    // The regression that would matter most: today's write path still behaves
    // exactly as it did, because nothing calls `extract` yet.
    use dio_llm::{WriteJudgment, WriteRequest};

    let sc = scope();
    let j: WriteJudgment = StubWriteModel::new()
        .judge(&WriteRequest {
            scope: &sc,
            body: "{{user_00000001:旅人}}怕打雷。",
            known: &[],
        })
        .expect("healthy");
    assert!(j.is_record());
    assert_eq!(j.categories.as_slice(), ["恐惧"]);
}
