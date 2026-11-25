//! Conversation history is a **list of turns**, not one flattened blob.
//!
//! The blob form (`recent_context: Annotated<String>`) made three things
//! impossible, and each of them is pinned by a test here:
//!
//! - a provider adapter could not emit real message boundaries, because there
//!   were none to emit — one node in, one segment out, no speakers;
//! - recorded user text shared a message with the system contract, which is an
//!   injection surface;
//! - compression had nothing to select on, even though `Compressibility` was
//!   already attached to this node.
//!
//! What is deliberately NOT tested here: any mapping from a turn to a concrete
//! provider role. That belongs to the provider adapter, not to B3a/B3b — the
//! Composer stays provider-neutral, and these tests only prove the *attribution
//! survives* far enough for an adapter to use it.

use dio_core::axes::{Annotated, Compressibility, Priority};
use dio_core::composer::{ordered, ComposeError};
use dio_core::render::rendered;
use dio_core::session::ids::CharacterId;
use dio_core::{ConversationTurn, RuntimeInput, TurnSpeaker};

const MINIMAL: &str = include_str!("fixtures/composer_minimal_single_character.json");

fn parse() -> RuntimeInput {
    serde_json::from_str(MINIMAL).expect("fixture must parse")
}

fn turn(speaker: TurnSpeaker, text: &str) -> ConversationTurn {
    ConversationTurn {
        speaker,
        text: text.to_owned(),
        scene: String::new(),
        scene_opened_by: String::new(),
        cluster_id: String::new(),
    }
}

fn character(id: &str) -> TurnSpeaker {
    TurnSpeaker::Character {
        id: CharacterId::new(id),
    }
}

/// Replace the fixture's history wholesale, keeping the axes the static table
/// requires so these tests exercise turn handling rather than annotation.
fn with_turns(ri: &mut RuntimeInput, turns: Vec<ConversationTurn>) {
    let conv = ri
        .conversation
        .as_mut()
        .expect("minimal fixture has a conversation scope");
    conv.recent_context = Some(Annotated::new(
        turns,
        Priority::Low,
        Compressibility::Compressible,
    ));
}

#[test]
fn each_turn_becomes_its_own_node_in_recorded_order() {
    let ri = parse();
    let nodes = ordered(&ri).expect("no conflict");

    let turns: Vec<_> = nodes.iter().filter(|n| n.sort_key.slot == 110).collect();
    assert_eq!(turns.len(), 2, "fixture records two turns");

    // sub_index preserves recorded order and never collides with slot 120.
    assert_eq!(turns[0].sort_key.sub_index, 0);
    assert_eq!(turns[1].sort_key.sub_index, 1);
    assert_eq!(turns[0].path, "conversation.recent_context[0]");
    assert_eq!(turns[1].path, "conversation.recent_context[1]");
}

#[test]
fn turn_text_is_carried_verbatim_with_no_speaker_prefix() {
    let mut ri = parse();
    with_turns(
        &mut ri,
        vec![turn(
            character("char_00000111"),
            "  spaced  and unprefixed  ",
        )],
    );
    let nodes = ordered(&ri).expect("no conflict");
    let node = nodes
        .iter()
        .find(|n| n.sort_key.slot == 110)
        .expect("one turn node");

    // B3a formats nothing: no trim, no "Aya: " prefix. Attribution rides
    // alongside the text so a provider adapter can express it whichever way
    // that provider actually supports.
    assert_eq!(node.text, "  spaced  and unprefixed  ");
    assert_eq!(node.speaker, Some(character("char_00000111")));
}

#[test]
fn speakers_survive_into_rendered_segments() {
    let ri = parse();
    let out = rendered(&ri).expect("no conflict");

    let speakers: Vec<_> = out
        .segments
        .iter()
        .filter(|s| s.label.starts_with("conversation.recent_context"))
        .map(|s| s.speaker.clone())
        .collect();

    assert_eq!(
        speakers,
        vec![
            Some(TurnSpeaker::User {
                id: CharacterId::new("user_00000001"),
            }),
            Some(character("char_00000001")),
        ],
        "a multi-character scene must stay attributable end to end"
    );
}

#[test]
fn only_conversation_turns_carry_a_speaker() {
    let ri = parse();
    let out = rendered(&ri).expect("no conflict");

    for segment in &out.segments {
        if segment.label.starts_with("conversation.recent_context") {
            assert!(
                segment.speaker.is_some(),
                "{} lost its speaker",
                segment.label
            );
        } else {
            // A system contract or a world fact has no speaker, and inventing
            // one would be the fabrication JI-8 forbids.
            assert!(
                segment.speaker.is_none(),
                "{} must not invent a speaker",
                segment.label
            );
        }
    }
}

#[test]
fn absent_speakers_stay_absent_from_the_wire_form() {
    let ri = parse();
    let out = rendered(&ri).expect("no conflict");
    let json = serde_json::to_string(&out).expect("serialize");

    // `skip_serializing_if` keeps every pre-existing segment byte-identical to
    // what it serialized to before turns existed, so this addition cannot
    // silently disturb an unrelated golden.
    assert_eq!(json.matches("\"speaker\"").count(), 2);
}

#[test]
fn an_empty_history_contributes_no_node_at_all() {
    let mut ri = parse();
    with_turns(&mut ri, Vec::new());
    let nodes = ordered(&ri).expect("no conflict");

    // Empty is empty — never one node holding an empty string (JI-8).
    assert!(nodes.iter().all(|n| n.sort_key.slot != 110));
}

#[test]
fn a_long_history_never_collides_with_the_next_slot() {
    let mut ri = parse();
    with_turns(
        &mut ri,
        (0..64)
            .map(|i| {
                turn(
                    TurnSpeaker::User {
                        id: CharacterId::new("user_00000001"),
                    },
                    &format!("turn {i}"),
                )
            })
            .collect(),
    );
    let nodes = ordered(&ri).expect("no conflict");

    let turns: Vec<_> = nodes.iter().filter(|n| n.sort_key.slot == 110).collect();
    assert_eq!(turns.len(), 64);
    // `conversation_cue` (slot 120) still sorts after every turn: sub_index is
    // a separate field, not folded into `slot`.
    let cue = nodes
        .iter()
        .position(|n| n.sort_key.slot == 120)
        .expect("fixture has a cue");
    let last_turn = nodes
        .iter()
        .rposition(|n| n.sort_key.slot == 110)
        .expect("turns present");
    assert!(last_turn < cue);
}

#[test]
fn a_conflicting_annotation_is_reported_against_the_offending_turn() {
    let mut ri = parse();
    {
        let conv = ri.conversation.as_mut().expect("conversation scope");
        conv.recent_context = Some(Annotated::new(
            vec![turn(
                TurnSpeaker::User {
                    id: CharacterId::new("user_00000001"),
                },
                "hi",
            )],
            Priority::HeadP0,
            Compressibility::Forbidden,
        ));
    }

    match ordered(&ri) {
        Err(ComposeError::AnnotationConflict { path, expected, .. }) => {
            // The path names an individual turn, so a diagnostic stays
            // actionable in a long history.
            assert_eq!(path, "conversation.recent_context[0]");
            assert_eq!(expected, (Priority::Low, Compressibility::Compressible));
        }
        other => panic!("expected an annotation conflict, got {other:?}"),
    }
}

#[test]
fn history_survives_a_json_round_trip() {
    let mut ri = parse();
    with_turns(
        &mut ri,
        vec![
            turn(
                TurnSpeaker::User {
                    id: CharacterId::new("user_00000001"),
                },
                "it rained",
            ),
            turn(character("char_00000001"), "tch."),
        ],
    );

    let json = serde_json::to_string(&ri).expect("serialize");
    let back: RuntimeInput = serde_json::from_str(&json).expect("reparse");
    assert_eq!(ri, back);

    // The tagged form is what a stored transcript will look like on disk.
    assert!(json.contains(r#""kind":"user","id":"user_00000001""#));
    assert!(json.contains(r#""kind":"character","id":"char_00000001""#));
}
