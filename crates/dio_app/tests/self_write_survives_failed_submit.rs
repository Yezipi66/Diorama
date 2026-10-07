//! backstop clearing must be bound to successful submission.
//!
//! Before the fix, `record_write` in `chat.rs` was outside the `if let Some(writer)` block
//! and executed unconditionally, so all three paths — "no write model configured", "no queue", "submit failed"
//! would clear an entire SELF_WRITE_ROUNDS cycle (default 50 user rounds) for nothing — the character thinks
//! it has already reviewed itself, but actually nothing happened.
//!
//! This file tests the real clearing semantics of `SelfWriteCounter`. Call site verification
//! is in the real run probe.

use dio_app::self_write_counter::SelfWriteCounter;
use dio_core::session::CharacterId;

fn id(n: &str) -> CharacterId {
    CharacterId::new(n)
}

/// Feed a character until it is just due.
fn due_after(silence_rounds: usize) -> (SelfWriteCounter, CharacterId) {
    let mut c = SelfWriteCounter::with_threshold(silence_rounds);
    let a = id("char_00000113");
    for _ in 0..silence_rounds {
        c.observe_round([a.clone()]);
    }
    assert!(c.is_due(&a), "喂满阈值后必须到期");
    (c, a)
}

/// When submission fails, the caller does not call record_write, and the character must remain due.
///
/// After the fix, `record_write` is only called in the branch where `queue.submit` returns `Ok`;
/// the Err branch stops here. This test simulates that side.
#[test]
fn a_failed_submission_leaves_the_character_still_due() {
    let (c, a) = due_after(2);

    // Submission failed: caller does nothing (after fix, record_write is in the Ok branch)
    // c.record_write(&a);

    assert!(
        c.is_due(&a),
        "⭐ 提交未发生时计数器必须保持 due，否则角色白等一整个阈值（默认 50 轮）"
    );
    assert_eq!(c.silent_rounds(&a), 2, "沉默轮数不该被失败路径改动");
}

/// After successful submission, must clear exactly once, and not reschedule again.
#[test]
fn a_successful_submission_silences_exactly_once() {
    let (mut c, a) = due_after(2);

    c.record_write(&a); // queue.submit returned Ok

    assert_eq!(c.silent_rounds(&a), 0);
    assert!(!c.is_due(&a), "成功提交后不该再到期");

    // Feed another round: should not immediately become due again (the meaning of clearing rather than threshold-1)
    c.observe_round([a.clone()]);
    assert!(
        !c.is_due(&a),
        "清零后一轮不该重新到期，否则是同一趟兜底跑两次"
    );
}

/// After failing several rounds then succeeding, should converge — no clearing side effects during failure.
#[test]
fn failures_then_success_converge() {
    let mut c = SelfWriteCounter::with_threshold(2);
    let a = id("char_00000113");

    for _ in 0..2 {
        c.observe_round([a.clone()]);
    }
    assert!(c.is_due(&a));

    // Three consecutive "failures": each time no clearing
    for _ in 0..3 {
        assert!(c.is_due(&a), "失败期间必须一直是 due");
    }

    // Config fixed → successful submission
    c.record_write(&a);
    assert!(!c.is_due(&a));
}

/// Failure must not affect other characters — someone else's memory is not your substitute.
#[test]
fn one_characters_failure_does_not_silence_another() {
    let mut c = SelfWriteCounter::with_threshold(2);
    let talker = id("char_00000113");
    let quiet = id("char_00000116");

    for _ in 0..2 {
        c.observe_round([talker.clone(), quiet.clone()]);
    }
    assert!(c.is_due(&talker) && c.is_due(&quiet));

    // talker successfully submits and clears
    c.record_write(&talker);

    assert!(!c.is_due(&talker));
    assert!(
        c.is_due(&quiet),
        "⭐ 另一个角色仍应 due：别人的记忆不是它的替代品"
    );
}
