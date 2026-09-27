//! Debt-2 phase 6: the counter's arithmetic.
//!
//! # What the counter is and is not
//!
//! It is a **clock**, not a verdict. It answers one question — "how long has
//! this character's state sat away from this field's card baseline?" — and the
//! answer is a number of consecutive observations. Reaching a configurable
//! threshold says *a long-term evaluation is due*; it never says the card is
//! wrong, and nothing in this file can change a card.
//!
//! The rules that make it a clock rather than a score:
//!
//! - **Divergence increments, match resets.** Consecutively. One observation
//!   on the baseline erases the whole streak, because the question is "how long
//!   *continuously*", not "how often ever".
//! - **Per `(character, field)`.** Two characters diverging from the same
//!   baseline are two counters; two fields of one character are two counters.
//!   Neither can discharge the other's streak.
//! - **The threshold is a parameter.** It arrives from the caller, and a
//!   threshold of zero is rejected at construction rather than degenerating into
//!   "fire on every observation".
//! - **The counter is cleared by the trigger, and only for the field that
//!   triggered.** Clearing a character is a different operation from clearing
//!   one field, and mixing them up would silently reset unrelated streaks.
//!
//! What "diverges" *means* is in `divergence_fields.rs`; how a streak is
//! *stored* is in `dio_store`'s `v11_divergence_counters.rs`. This file is the
//! arithmetic in between, and it needs no database to be wrong in.

use dio_core::divergence::{
    DivergenceConfig, DivergenceCounter, DivergenceTrigger, DEFAULT_DIVERGENCE_THRESHOLD,
};
use dio_core::session::CharacterId;

fn painter() -> CharacterId {
    CharacterId::new("char_00000101")
}

fn healer() -> CharacterId {
    CharacterId::new("char_00000102")
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

// ---------------------------------------------------------------------------
// Threshold is configuration
// ---------------------------------------------------------------------------

/// The default is a default, not a constant: the counter reads its threshold
/// from the caller, and two different thresholds over the same streak produce
/// two different trigger points.
#[test]
fn the_threshold_arrives_from_the_caller_not_from_the_counter() {
    let mut impatient = DivergenceCounter::new(config(2));
    let mut patient = DivergenceCounter::new(config(50));
    for _ in 0..4 {
        impatient.observe(&painter(), "relationship_state", true);
        patient.observe(&painter(), "relationship_state", true);
    }
    // Four observations at threshold 2 reach the threshold twice, but only the
    // first is a *new* fact: the field never returned to its baseline, so
    // observations 3 and 4 are the same disagreement being counted again. The
    // interval is cleared at the trigger either way — the streak is the truth
    // about how long it lasted — but a held field does not re-fire until it is
    // observed back on its baseline, so one unresolved disagreement costs one
    // evaluation rather than one per interval for the rest of the session.
    assert_eq!(
        impatient.triggers(),
        vec![DivergenceTrigger {
            character: painter(),
            field: "relationship_state".to_string(),
            observations: 2,
        }],
        "threshold 2 fires once while the field stays divergent"
    );
    assert!(
        patient.triggers().is_empty(),
        "threshold 50 has not been reached in four observations"
    );
}

/// A zero threshold would fire on the very first observation and then fire
/// again on every one after it, which is not a threshold but a busy loop. It is
/// rejected instead, and the rejection names the setting so an operator reading
/// a launch failure is told which knob is wrong rather than handed `invalid
/// config`.
#[test]
fn a_zero_threshold_is_rejected_rather_than_firing_every_round() {
    let err = DivergenceConfig::new(0).expect_err("zero must be rejected");
    assert!(
        err.contains("divergence_threshold"),
        "the message must name the setting, got {err}"
    );
}

/// The shipped default is a named constant, asserted so a change to it is a
/// deliberate edit rather than drift.
///
/// ⭐ S1: ten, not fifty. Fifty user turns is longer than most sessions last, so
/// the evaluation the counter exists to schedule never happened inside the story
/// that needed it — the drift was noticed, counted, and then the session ended.
#[test]
fn the_shipped_default_threshold_is_ten_user_turns() {
    assert_eq!(DEFAULT_DIVERGENCE_THRESHOLD, 10);
    assert_eq!(DivergenceConfig::default().threshold(), 10);
    assert!(
        DivergenceConfig::new(DEFAULT_DIVERGENCE_THRESHOLD).is_ok(),
        "the default must itself be a valid threshold"
    );
}

/// ⭐ S1: what the number counts is stated here rather than left to the call
/// site, because the count is the thing that was wrong.
///
/// One observation is one **user turn** — one line the user typed, for which the
/// round produced output. It is not one character reply: a four-character scene
/// has four replies per turn, so a per-reply counter reaches the threshold
/// after two and a half turns of story, and the "how long has this been true?"
/// question it answers is a different one from the one asked.
#[test]
fn the_threshold_counts_user_turns_so_ten_turns_is_ten_observations() {
    let mut counter = DivergenceCounter::new(DivergenceConfig::default());
    let painter = painter();
    for turn in 1..=9u32 {
        counter.observe(&painter, "relationship_state", true);
        assert_eq!(
            counter.get(&painter, "relationship_state"),
            turn,
            "user turn {turn} counts once"
        );
    }
    counter.observe(&painter, "relationship_state", true);
    assert_eq!(
        counter.triggers().len(),
        1,
        "the tenth user turn is the one that reaches the shipped threshold"
    );
}

// ---------------------------------------------------------------------------
// Increment on divergence, reset on match
// ---------------------------------------------------------------------------

/// The core loop. Four divergent observations count four; a fifth, on the
/// baseline, resets the streak to zero and triggers nothing.
#[test]
fn divergence_accumulates_and_a_match_resets_the_streak() {
    let mut counter = DivergenceCounter::new(config(50));
    for expected in 1..=4u32 {
        counter.observe(&painter(), "relationship_state", true);
        assert_eq!(
            counter.get(&painter(), "relationship_state"),
            expected,
            "observation {expected} must count once"
        );
    }
    counter.observe(&painter(), "relationship_state", false);
    assert_eq!(
        counter.get(&painter(), "relationship_state"),
        0,
        "one observation back on the baseline erases the whole streak"
    );
    assert!(counter.triggers().is_empty(), "no field ever reached 50");
}

/// The reset is total, not subtractive. A streak of 49 followed by a match
/// leaves zero — not 48 — because the question is how long *continuously*.
#[test]
fn a_match_erases_the_streak_rather_than_decrementing_it() {
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..49 {
        counter.observe(&painter(), "relationship_state", true);
    }
    assert_eq!(counter.get(&painter(), "relationship_state"), 49);
    counter.observe(&painter(), "relationship_state", false);
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);
}

// ---------------------------------------------------------------------------
// The trigger, and the clear that follows it
// ---------------------------------------------------------------------------

/// Reaching the threshold fires exactly once, at the threshold observation —
/// and then the counter is cleared, so the *next* interval starts a fresh
/// streak instead of every subsequent observation firing again. A trigger that
/// re-fired on the same drift would be one job per round forever instead of one
/// job per interval.
#[test]
fn the_threshold_fires_once_and_clears_the_counter() {
    let mut counter = DivergenceCounter::new(config(3));
    for _ in 0..3 {
        counter.observe(&painter(), "relationship_state", true);
    }
    assert_eq!(counter.triggers().len(), 1);
    assert_eq!(
        counter.get(&painter(), "relationship_state"),
        0,
        "the interval the trigger covered is over; the next one starts at zero"
    );
    // The trigger is handed over, exactly once — a caller that drains and
    // submits must not be able to submit the same interval again.
    let first = counter.drain_triggers();
    assert_eq!(first.len(), 1);
    assert!(counter.triggers().is_empty());

    // Two more divergent observations are one short of a second trigger.
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "relationship_state", true);
    assert!(
        counter.triggers().is_empty(),
        "a cleared counter must not keep firing every round"
    );
    counter.observe(&painter(), "relationship_state", true);
    assert!(
        counter.triggers().is_empty(),
        "still divergent, so the hold from the first trigger is still in force: \
         reaching the threshold again restates a disagreement nobody resolved"
    );

    // The hold lifts when the field is seen back on its baseline. Only then is a
    // later divergence a new fact rather than a restatement, so only then does
    // the next interval earn its own evaluation.
    counter.observe(&painter(), "relationship_state", false);
    for _ in 0..3 {
        counter.observe(&painter(), "relationship_state", true);
    }
    assert_eq!(
        counter.triggers().len(),
        1,
        "after returning to baseline the next divergence is a new fact and fires"
    );
}

/// The trigger records how long the covered interval lasted, because an
/// evaluator running later has to be able to tell *which* field drifted and
/// *for how long*. A trigger carrying only a flag would make the evaluator
/// re-derive the evidence.
#[test]
fn a_trigger_carries_the_character_the_field_and_the_interval_length() {
    let mut counter = DivergenceCounter::new(config(3));
    for _ in 0..3 {
        counter.observe(&painter(), "relationship_state", true);
    }
    let trigger = &counter.triggers()[0];
    assert_eq!(trigger.character, painter());
    assert_eq!(trigger.field, "relationship_state");
    assert_eq!(trigger.observations, 3);
}

/// Draining the triggers hands them over exactly once, so a caller that
/// submits them to a queue cannot accidentally submit the same interval twice.
#[test]
fn draining_takes_the_triggers_and_leaves_the_counter_empty() {
    let mut counter = DivergenceCounter::new(config(1));
    counter.observe(&painter(), "relationship_state", true);
    let drained = counter.drain_triggers();
    assert_eq!(drained.len(), 1);
    assert!(counter.triggers().is_empty());
    assert_eq!(counter.drain_triggers().len(), 0, "draining twice is empty");
}

// ---------------------------------------------------------------------------
// Per character, per field
// ---------------------------------------------------------------------------

/// Two characters diverging from the same baseline are two independent
/// streaks. One reaching the threshold must not fire for the other.
#[test]
fn counters_are_per_character() {
    let mut counter = DivergenceCounter::new(config(2));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&healer(), "relationship_state", true);
    counter.observe(&painter(), "relationship_state", true);

    let fired: Vec<CharacterId> = counter
        .triggers()
        .iter()
        .map(|t| t.character.clone())
        .collect();
    assert_eq!(
        fired,
        vec![painter()],
        "only the character that reached 2 fires"
    );
    assert_eq!(counter.get(&healer(), "relationship_state"), 1);
}

/// Two fields of one character are two counters. This is the property that
/// makes "per field" mean something: divergence in one field cannot be
/// discharged by progress in another.
#[test]
fn counters_are_per_field() {
    let mut counter = DivergenceCounter::new(config(2));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "emotional_state", true);
    counter.observe(&painter(), "relationship_state", true);

    assert_eq!(counter.triggers().len(), 1);
    assert_eq!(counter.triggers()[0].field, "relationship_state");
    assert_eq!(
        counter.get(&painter(), "emotional_state"),
        1,
        "the other field's streak is untouched"
    );
}

/// Resetting one field leaves the others alone, and resetting one character
/// leaves the others alone. The two are deliberately different operations, and
/// a character-scoped clear standing in for a field-scoped one would silently
/// wipe an unrelated streak.
#[test]
fn clearing_one_field_or_one_character_leaves_the_rest_intact() {
    let mut counter = DivergenceCounter::new(config(50));
    counter.observe(&painter(), "relationship_state", true);
    counter.observe(&painter(), "emotional_state", true);
    counter.observe(&healer(), "relationship_state", true);

    counter.clear_field(&painter(), "relationship_state");
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);
    assert_eq!(counter.get(&painter(), "emotional_state"), 1);
    assert_eq!(counter.get(&healer(), "relationship_state"), 1);

    counter.clear_character(&healer());
    assert_eq!(counter.get(&healer(), "relationship_state"), 0);
    assert_eq!(
        counter.get(&painter(), "emotional_state"),
        1,
        "clearing one character must not touch another"
    );
}

// ---------------------------------------------------------------------------
// Config changes do not manufacture triggers
// ---------------------------------------------------------------------------

/// Adopting a smaller threshold keeps every streak and does *not* fire on the
/// spot. Firing is something an observation does, not something a config change
/// does — a threshold lowered by an operator should not manufacture a trigger
/// nobody observed. The already-running streak fires on the next observation if
/// it is past the new threshold.
#[test]
fn lowering_the_threshold_does_not_fire_retroactively() {
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..10 {
        counter.observe(&painter(), "relationship_state", true);
    }
    assert_eq!(counter.get(&painter(), "relationship_state"), 10);

    counter.set_config(config(5));
    assert!(
        counter.triggers().is_empty(),
        "a config change is not an observation"
    );
    assert_eq!(
        counter.get(&painter(), "relationship_state"),
        10,
        "the running streak survives the change"
    );

    counter.observe(&painter(), "relationship_state", true);
    assert_eq!(
        counter.triggers().len(),
        1,
        "and the next observation fires"
    );
}

/// A key that was never observed reads zero rather than erroring, so a caller
/// can ask about any `(character, field)` without having to know what has been
/// counted yet.
#[test]
fn an_unrecorded_key_reads_zero() {
    let counter = DivergenceCounter::new(config(50));
    assert_eq!(counter.get(&painter(), "relationship_state"), 0);
    assert_eq!(
        counter.get(&painter(), "a_field_that_was_never_observed"),
        0
    );
}
