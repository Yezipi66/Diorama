//! The sliding window, end to end: transcript → window → Composer → render.
//!
//! `window.rs`'s own unit tests prove the arithmetic. What they cannot prove is
//! the part that actually breaks a run: that a history the window built is
//! *accepted* by B3a. The Composer fails fast when a node's axes disagree with
//! its static table (`ComposeError::AnnotationConflict`), so a window that
//! annotated `recent_context` with anything other than the table's row would
//! compile, pass every unit test, and then kill the pipeline on the first turn
//! that had any history at all.
//!
//! That is why `RECENT_CONTEXT_PRIORITY` / `RECENT_CONTEXT_COMPRESSIBILITY` are
//! restated constants rather than a reach into the Composer's private table:
//! the duplication is deliberate, and *this file is the thing that keeps the two
//! copies honest*. If the static table ever moves, these tests fail.

use dio_core::composer::ordered;
use dio_core::memory::SourceType;
use dio_core::render::rendered;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{InMemoryTranscript, NewTurn, TranscriptStore};
use dio_core::window::{windowed_history, ConversationWindow, WindowedHistory};
use dio_core::{RuntimeInput, TurnSpeaker};

const MINIMAL: &str = include_str!("fixtures/composer_minimal_single_character.json");

const SESSION: &str = "s1";

fn parse() -> RuntimeInput {
    serde_json::from_str(MINIMAL).expect("fixture must parse")
}

/// A session of `n` alternating turns, user first, bodies `t0..tn`.
fn stocked(n: u64) -> InMemoryTranscript {
    let mut store = InMemoryTranscript::new();
    for i in 0..n {
        let (speaker, kind) = if i % 2 == 0 {
            (CharacterId::new("user_00000001"), SourceType::UserMessage)
        } else {
            (
                CharacterId::new("char_00000002"),
                SourceType::CharacterMessage,
            )
        };
        let turn = NewTurn::new(SessionId::new(SESSION), speaker, kind, format!("t{i}"))
            .expect("valid turn");
        store.append_turn(turn).expect("append");
    }
    store
}

fn window_of(n: u64, max_turns: usize) -> WindowedHistory {
    windowed_history(
        &stocked(n),
        &SessionId::new(SESSION),
        ConversationWindow::new(max_turns),
    )
    .expect("read")
}

/// Install a windowed history as the fixture's conversation history.
fn install(ri: &mut RuntimeInput, kept: &WindowedHistory) {
    let conv = ri
        .conversation
        .as_mut()
        .expect("minimal fixture has a conversation scope");
    conv.recent_context = kept.recent_context();
}

#[test]
fn a_windowed_history_composes_without_an_annotation_conflict() {
    let mut ri = parse();
    install(&mut ri, &window_of(50, 10));

    let nodes = ordered(&ri).expect("window-built axes must match the static table");
    let turns: Vec<_> = nodes.iter().filter(|n| n.sort_key.slot == 110).collect();
    assert_eq!(turns.len(), 10, "the window's size decides how many nodes");
}

#[test]
fn only_the_newest_turns_reach_the_prompt_and_they_reach_it_verbatim() {
    let mut ri = parse();
    install(&mut ri, &window_of(50, 10));

    let nodes = ordered(&ri).expect("no conflict");
    let texts: Vec<&str> = nodes
        .iter()
        .filter(|n| n.sort_key.slot == 110)
        .map(|n| n.text.as_str())
        .collect();

    assert_eq!(texts.first(), Some(&"t40"));
    assert_eq!(texts.last(), Some(&"t49"));
    assert!(
        !texts.contains(&"t39"),
        "t39 fell outside the window and must not reappear"
    );
    // Verbatim: no "User:" prefix, no elision marker, no summary line.
    assert!(texts.iter().all(|t| t.starts_with('t')));
}

#[test]
fn dropped_history_leaves_no_trace_in_the_prompt() {
    // `more_before` is engine bookkeeping, not fiction. It must be observable to
    // the caller and invisible to the character — a rendered "earlier messages
    // omitted" line would be the engine talking inside the roleplay.
    //
    // Stated as a *difference* rather than as a scan for suspicious wording: a
    // substring search can only catch the phrasings I thought to list, and it
    // false-positives on ordinary prose (the fixture's own user line contains an
    // ellipsis). Comparing against the same input with no history at all pins
    // the real property — the window may add exactly its turns and nothing else,
    // whatever words it might have chosen.
    let kept = window_of(50, 10);
    assert!(kept.more_before, "the caller can see the loss");

    let mut with_history = parse();
    install(&mut with_history, &kept);
    let with_history = rendered(&with_history).expect("renders");

    let mut without = parse();
    install(&mut without, &window_of(0, 10));
    let without = rendered(&without).expect("renders");

    let baseline: Vec<&str> = without.segments.iter().map(|s| s.label.as_str()).collect();
    let added: Vec<&str> = with_history
        .segments
        .iter()
        .map(|s| s.label.as_str())
        .filter(|l| !baseline.contains(l))
        .collect();
    let owned: Vec<String> = (0..kept.len())
        .map(|i| format!("conversation.recent_context[{i}]"))
        .collect();
    let expected: Vec<&str> = owned.iter().map(String::as_str).collect();
    assert_eq!(
        added, expected,
        "history may add exactly its own turns — any extra segment is the \
         engine narrating its own trimming"
    );

    // And each added segment is the turn itself, with nothing appended to it.
    for (seg, turn) in with_history
        .segments
        .iter()
        .filter(|s| s.label.starts_with("conversation.recent_context["))
        .zip(&kept.turns)
    {
        assert_eq!(seg.text, turn.text, "turn text carried verbatim, unmarked");
    }
}

#[test]
fn speaker_attribution_survives_the_window() {
    let mut ri = parse();
    let kept = window_of(50, 10);

    // t40 is even → user; t41 odd → character.
    assert_eq!(
        kept.turns[0].speaker,
        TurnSpeaker::User {
            id: CharacterId::new("user_00000001"),
        }
    );
    assert_eq!(
        kept.turns[1].speaker,
        TurnSpeaker::Character {
            id: CharacterId::new("char_00000002"),
        }
    );

    install(&mut ri, &kept);
    let nodes = ordered(&ri).expect("no conflict");
    let speakers: Vec<_> = nodes
        .iter()
        .filter(|n| n.sort_key.slot == 110)
        .map(|n| n.speaker.clone())
        .collect();
    assert_eq!(
        speakers[0],
        Some(TurnSpeaker::User {
            id: CharacterId::new("user_00000001"),
        }),
        "an adapter still knows which side spoke"
    );
}

#[test]
fn an_empty_session_composes_as_a_turn_with_no_history() {
    let mut ri = parse();
    install(&mut ri, &window_of(0, 10));

    let nodes = ordered(&ri).expect("no history is not an error");
    assert!(
        !nodes.iter().any(|n| n.sort_key.slot == 110),
        "empty history contributes no nodes at all (JI-8)"
    );
    // The rest of the prompt is unaffected: the user's own line still lands.
    assert!(nodes.iter().any(|n| n.sort_key.slot == 150));
}

#[test]
fn a_zero_window_still_yields_a_usable_prompt() {
    // The control arm: history off, everything else intact.
    let mut ri = parse();
    install(&mut ri, &window_of(50, 0));

    let nodes = ordered(&ri).expect("a zero window is legal");
    assert!(!nodes.iter().any(|n| n.sort_key.slot == 110));
    assert!(
        nodes.iter().any(|n| n.sort_key.slot == 150),
        "current_user_input is never what the window drops"
    );
}

#[test]
fn growing_the_window_only_adds_older_turns_and_never_reorders() {
    let small: Vec<String> = window_of(50, 3)
        .turns
        .iter()
        .map(|t| t.text.clone())
        .collect();
    let large: Vec<String> = window_of(50, 8)
        .turns
        .iter()
        .map(|t| t.text.clone())
        .collect();

    assert_eq!(
        &large[large.len() - small.len()..],
        small.as_slice(),
        "a bigger window is a strict prefix-extension of a smaller one"
    );
}
