//! ⭐ `force_next_selection` must not bypass the hard ceiling.
//!
//! Before the fix, `timing=now` set `force_next_selection = true`, which
//! caused `chat.rs` to skip `should_continue` entirely — including the
//! hard-cap check. The ceiling could be exceeded by one reply per forced
//! selection.
//!
//! After the fix, `within_hard_cap()` is checked independently of
//! `should_continue()`, so a forced selection still respects the ceiling.

use dio_app::multi_char::MultiCharDirector;
use dio_core::session::CharacterId;

fn id(n: &str) -> CharacterId {
    CharacterId::new(n)
}

/// After `hard_cap` consecutive responses, `within_hard_cap` must return
/// `false` — the ceiling is reached.
#[test]
fn within_hard_cap_false_at_ceiling() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    for _ in 0..8 {
        director.record_speech(&id("char_00000001"));
    }

    assert!(
        !director.within_hard_cap(),
        "⭐ After 8 speeches with hard_cap=8, within_hard_cap must be false"
    );
}

/// Below the ceiling, `within_hard_cap` must return `true`.
#[test]
fn within_hard_cap_true_below_ceiling() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(8);

    for _ in 0..7 {
        director.record_speech(&id("char_00000001"));
    }

    assert!(
        director.within_hard_cap(),
        "⭐ After 7 speeches with hard_cap=8, within_hard_cap must be true"
    );
}

/// `within_hard_cap` is independent of decay — it only checks the counter
/// against the ceiling, with no RNG involved.
#[test]
fn within_hard_cap_is_deterministic() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(4);

    // 3 speeches: below cap
    for _ in 0..3 {
        director.record_speech(&id("char_00000001"));
    }
    assert!(director.within_hard_cap());

    // 4th speech: at cap
    director.record_speech(&id("char_00000001"));
    assert!(!director.within_hard_cap());

    // 5th speech: above cap (shouldn't happen in practice, but the check
    // must still return false)
    director.record_speech(&id("char_00000001"));
    assert!(!director.within_hard_cap());
}

/// `record_user_input` resets the counter, so `within_hard_cap` returns
/// `true` again after the user speaks.
#[test]
fn within_hard_cap_resets_on_user_input() {
    let chars = vec![id("char_00000001"), id("char_00000002")];
    let mut director = MultiCharDirector::new(chars).with_hard_cap(2);

    director.record_speech(&id("char_00000001"));
    director.record_speech(&id("char_00000001"));
    assert!(!director.within_hard_cap());

    director.record_user_input();
    assert!(
        director.within_hard_cap(),
        "⭐ After user input, consecutive_responses must reset and within_hard_cap must be true"
    );
}
