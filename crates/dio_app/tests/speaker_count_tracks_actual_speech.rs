//! ⭐ hard_cap must count actual speech, not attempts.
//!
//! Before the fix, `record_speaker` ran right after selection (before the
//! model was called), so transport failures, silence, and `timing=now` all
//! consumed a `hard_cap` slot while `user_turn_count` stayed put. The two
//! counters diverged permanently on failure paths, and decay fired earliest
//! exactly when retry mattered most.
//!
//! After the fix, `advance_round_robin` advances the rotation pointer at
//! selection time, and `record_speech` increments `consecutive_responses`
//! only after the reply is persisted.

use dio_app::multi_char::MultiCharDirector;
use dio_core::session::CharacterId;
use rand::rngs::StdRng;
use rand::SeedableRng;

fn id(n: &str) -> CharacterId {
    CharacterId::new(n)
}

/// A failed attempt (selection without a successful reply) must not consume
/// a hard_cap slot. Only `advance_round_robin` is called — no `record_speech`.
#[test]
fn failed_attempt_does_not_consume_hard_cap() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    // Simulate 8 failed attempts: selection advances round-robin but no
    // reply lands, so consecutive_responses stays at 0.
    for _ in 0..8 {
        director.advance_round_robin();
    }

    assert_eq!(
        director.round_robin_index(),
        8,
        "round_robin_index must advance on every selection"
    );

    let mut rng = StdRng::seed_from_u64(42);
    assert!(
        director.should_continue(&mut rng),
        "⭐ consecutive_responses must be 0 after 8 failed attempts — hard_cap is not consumed"
    );
}

/// Only real speech (a persisted reply) consumes a hard_cap slot.
#[test]
fn only_real_speech_consumes_hard_cap() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    // 8 successful replies
    for _ in 0..8 {
        director.record_speech(&id("char_00000001"));
    }

    let mut rng = StdRng::seed_from_u64(42);
    assert!(
        !director.should_continue(&mut rng),
        "⭐ After 8 real speeches with hard_cap=8, should_continue must return false"
    );
}

/// `advance_round_robin` increments `round_robin_index` but NOT
/// `consecutive_responses`. The two counters are independent.
#[test]
fn round_robin_advances_on_selection_not_on_speech() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    // Selection advances round-robin
    director.advance_round_robin();
    assert_eq!(director.round_robin_index(), 1);

    let mut rng = StdRng::seed_from_u64(42);
    assert!(
        director.should_continue(&mut rng),
        "⭐ advance_round_robin alone must not consume a hard_cap slot"
    );

    // Speech advances consecutive_responses but NOT round-robin
    director.record_speech(&id("char_00000001"));
    assert_eq!(
        director.round_robin_index(),
        1,
        "record_speech must not touch round_robin_index"
    );
}

/// `record_user_input` resets `consecutive_responses` but preserves
/// `round_robin_index` — rotation continues across user turns.
#[test]
fn user_input_resets_consecutive_but_not_round_robin() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    // 3 real speeches
    for _ in 0..3 {
        director.record_speech(&id("char_00000001"));
    }
    // 2 selections (round-robin advances)
    director.advance_round_robin();
    director.advance_round_robin();

    assert_eq!(director.round_robin_index(), 2);

    // User speaks — consecutive resets, round-robin survives
    director.record_user_input();

    let mut rng = StdRng::seed_from_u64(42);
    assert!(
        director.should_continue(&mut rng),
        "⭐ After user input, consecutive_responses must be 0 and should_continue must be true"
    );
    assert_eq!(
        director.round_robin_index(),
        2,
        "⭐ round_robin_index must survive record_user_input — rotation continues across turns"
    );
}
