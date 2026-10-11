//! Tests that the dead GATE_USER_TURNS / GATE_TOTAL_TURNS constants are gone
//! and that `is_due()` now always returns true.
//!
//! The old turn-count gate was redundant with the upstream `SelfWriteCounter`,
//! which already decides when a character owes an extraction pass. Every call
//! site of `extract_if_due` is gated by `self_write_counter.is_due(c)` before
//! it is reached, so `is_due()` no longer needs to re-check a turn threshold.

use dio_core::memory::extraction::arrears;
use dio_core::memory::provenance::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{InMemoryTranscript, NewTurn, TranscriptStore};

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

fn say(store: &mut InMemoryTranscript, speaker: CharacterId, kind: SourceType, body: &str) {
    let turn = NewTurn::new(SessionId::new("s1"), speaker, kind, body).unwrap();
    store.append_turn(turn).unwrap();
}

fn all_turns(store: &InMemoryTranscript) -> Vec<dio_core::transcript::TurnRecord> {
    store
        .recent_turns(&SessionId::new("s1"), usize::MAX)
        .unwrap()
}

/// Build a transcript with `n` user turns and `n` character turns (alternating).
fn exchange(n: usize) -> Vec<dio_core::transcript::TurnRecord> {
    let mut store = InMemoryTranscript::new();
    for i in 0..n {
        say(
            &mut store,
            user(),
            SourceType::UserMessage,
            &format!("第 {i} 句"),
        );
        say(&mut store, su_wan(), SourceType::CharacterMessage, "嗯。");
    }
    all_turns(&store)
}

#[test]
fn gate_follows_the_counter_not_a_turn_threshold() {
    // The old gate: 4 user turns → not due, 5 user turns → due.
    // The new behavior: is_due() always returns true, regardless of turn count.
    let four = arrears(&exchange(4), None);
    assert_eq!(four.user_turns, 4);
    assert!(
        four.is_due(),
        "is_due() must always return true — the gate is removed"
    );
    assert!(four.is_owed(), "four turns are still owed");

    let five = arrears(&exchange(5), None);
    assert_eq!(five.user_turns, 5);
    assert!(five.is_due());

    // Even a single turn is "due" now.
    let one = arrears(&exchange(1), None);
    assert_eq!(one.user_turns, 1);
    assert!(one.is_due());

    // Even an empty transcript returns true (the caller decides when to call).
    let empty = arrears(&[], None);
    assert!(empty.is_due());
}

#[test]
fn no_turn_count_constants_remain() {
    // This test verifies at the source level that GATE_USER_TURNS and
    // GATE_TOTAL_TURNS are not defined as constants in extraction.rs.
    // (They may appear in doc comments explaining the removal.)
    let source = include_str!("../src/memory/extraction.rs");
    assert!(
        !source.contains("pub const GATE_USER_TURNS"),
        "GATE_USER_TURNS must not be defined as a constant in extraction.rs"
    );
    assert!(
        !source.contains("pub const GATE_TOTAL_TURNS"),
        "GATE_TOTAL_TURNS must not be defined as a constant in extraction.rs"
    );
}
