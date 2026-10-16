//! Debt-2 phase 1: the cold-start lifecycle runtime is a *fact*, not a
//! recomputation.
//!
//! # What was missing
//!
//! The lifecycle state — how many rounds a character has been through, and
//! whether its cold start is still in force — lived only inside the kernel's
//! in-memory binding. Nothing wrote it, so a restart answered "0 turns, still
//! active" for a character that had been playing for an hour: a character whose
//! `AfterTurns(3)` cold start had expired came back from the dead with a fresh
//! one, and the Composer started handing out initialization material again.
//!
//! # What these tests pin
//!
//! The kernel side only: the counter, the threshold, and the rule that a round a
//! character did not speak in is not a round it went through. Persistence and
//! the v13 migration are `dio_store`'s tests, and the wiring that writes at the
//! end of a round is `dio_app`'s. What is asserted here is the part that has no
//! database in it and therefore cannot be asserted anywhere else: that the
//! binding's own record of "is cold start still in force" is the one the
//! projection reads, and that it moves only for the reasons it is allowed to.

use dio_core::character_card::{ColdStart, ExpiryPolicy};
use dio_core::session::position::CharacterPosition;
use dio_core::session::{
    CharacterId, ColdStartFacts, LifecycleMode, ManualRuntime, SequentialIds, SessionKernel,
};

fn cid(s: &str) -> CharacterId {
    CharacterId::new(s)
}

fn pos() -> CharacterPosition {
    CharacterPosition::new("realm", "zone", "scene")
}

/// A cold-start section with a renderable body, so `active` is the only reason it
/// could ever be omitted. A `ColdStart` with no text would be omitted anyway and
/// these tests would pass for the wrong reason.
fn cold_start(policy: ExpiryPolicy) -> ColdStart {
    ColdStart {
        enabled: true,
        relationship_premise: Some("他欠你一条命，但还没有说出口。".to_string()),
        first_meeting_context: Some("雨夜，灯只亮着一盏。".to_string()),
        initial_scene_hint: None,
        initial_user_assumption: None,
        opening_behavior_guidance: None,
        expiry_policy: policy,
    }
}

/// The `enabled` flag a card with this section carries.
fn enabled(policy: ExpiryPolicy) -> bool {
    cold_start(policy).enabled
}

// ---------------------------------------------------------------------------
// Initialization
// ---------------------------------------------------------------------------

#[test]
fn a_card_without_a_cold_start_section_starts_inactive() {
    // A card that declares no cold start has nothing to be active *about*. The
    // bind path says so explicitly rather than leaving the default to decide,
    // so a silent card cannot inherit an activation nobody asked for.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::Manual, pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), false).unwrap();

    assert!(
        !k.cold_start_is_active(&c).unwrap(),
        "no cold-start section means nothing is in force"
    );
}

#[test]
fn an_enabled_card_starts_active_at_zero_turns() {
    let policy = ExpiryPolicy::AfterTurns(3);
    let mode = LifecycleMode::from_expiry_policy(&policy);
    assert!(matches!(mode, LifecycleMode::AfterTurns(3)));

    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), mode, pos()).unwrap();
    k.initialize_cold_start(c.clone(), enabled(policy)).unwrap();

    assert!(k.cold_start_is_active(&c).unwrap());
    assert_eq!(k.cold_start_rounds(&c).unwrap(), 0);
    assert!(
        matches!(
            k.cold_start_facts(&c).unwrap(),
            ColdStartFacts::AfterTurns { .. }
        ),
        "an active binding still reports its mode's facts, not a bare flag"
    );
}

#[test]
fn a_disabled_card_starts_inactive_even_with_a_threshold() {
    // `enabled = false` with `AfterTurns(5)` is a legal card: the author wrote
    // the policy, and then switched the feature off. The threshold must not
    // switch it back on at round five.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(5), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), false).unwrap();

    assert!(!k.cold_start_is_active(&c).unwrap());
    for _ in 0..9 {
        k.record_cold_start_round(&c).unwrap();
    }
    assert!(
        !k.cold_start_is_active(&c).unwrap(),
        "a disabled cold start is never reactivated by counting"
    );
    assert_eq!(k.cold_start_rounds(&c).unwrap(), 9);
}

#[test]
fn initializing_again_starts_the_clock_over_rather_than_adding_to_it() {
    // Initialization is a *declaration*, not an increment. If it accumulated,
    // a caller that re-declared a card would advance the clock of a character
    // that had not spoken — and an `AfterTurns` cold start would expire sooner
    // the more often the process was launched. Re-declaring resets; restoring
    // (`restore_cold_start_runtime`) is the path that preserves.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(5), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();
    k.record_cold_start_round(&c).unwrap();
    k.record_cold_start_round(&c).unwrap();
    assert_eq!(k.cold_start_rounds(&c).unwrap(), 2);
    k.initialize_cold_start(c.clone(), true).unwrap();
    assert_eq!(
        k.cold_start_rounds(&c).unwrap(),
        0,
        "a re-declaration is a fresh start, not a third round"
    );
}

// ---------------------------------------------------------------------------
// Counting
// ---------------------------------------------------------------------------

#[test]
fn each_round_a_character_speaks_advances_only_that_character() {
    // The whole point of per-character counting. A character that sat out a
    // round has not lived through it, and expiring its cold start because
    // *somebody else* talked would retire initialization material the character
    // has not had a chance to use.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    k.start().unwrap();
    let painter = cid("char_00000101");
    let healer = cid("char_00000102");
    for c in [painter.clone(), healer.clone()] {
        k.bind_character(c.clone(), LifecycleMode::AfterTurns(4), pos())
            .unwrap();
        k.initialize_cold_start(c, true).unwrap();
    }

    // Round 1: only the painter speaks.
    k.record_cold_start_round(&painter).unwrap();
    assert_eq!(k.cold_start_rounds(&painter).unwrap(), 1);
    assert_eq!(
        k.cold_start_rounds(&healer).unwrap(),
        0,
        "a character that said nothing this round is unchanged"
    );
    assert!(k.cold_start_is_active(&healer).unwrap());

    // Rounds 2-4: the painter reaches its threshold of 4.
    for _ in 0..3 {
        k.record_cold_start_round(&painter).unwrap();
    }
    assert!(!k.cold_start_is_active(&painter).unwrap());
    assert!(
        k.cold_start_is_active(&healer).unwrap(),
        "the healer has lived through one round and is not near its own \\
         threshold of 4 — the painter's fourth round is not the healer's"
    );
    for _ in 0..4 {
        k.record_cold_start_round(&healer).unwrap();
    }
    assert!(
        !k.cold_start_is_active(&healer).unwrap(),
        "four counted rounds reach the healer's own threshold of 4"
    );
    assert_eq!(k.cold_start_rounds(&healer).unwrap(), 4);
}

#[test]
fn the_threshold_flips_active_and_does_not_come_back() {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(2), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();

    k.record_cold_start_round(&c).unwrap();
    assert!(
        k.cold_start_is_active(&c).unwrap(),
        "1 of 2 turns is still active"
    );
    k.record_cold_start_round(&c).unwrap();
    assert!(
        !k.cold_start_is_active(&c).unwrap(),
        "the second turn reaches the threshold and retires it"
    );
    // Counting past the threshold must not resurrect it.
    for _ in 0..5 {
        k.record_cold_start_round(&c).unwrap();
    }
    assert!(!k.cold_start_is_active(&c).unwrap());
    assert_eq!(k.cold_start_rounds(&c).unwrap(), 7);
}

#[test]
fn a_retired_binding_reports_retired_rather_than_recomputing_the_threshold() {
    // The reader must not be able to reconstruct a live cold start out of a
    // turn count. After retirement the binding says `Retired`, so no evaluator
    // downstream is left holding the inputs that would have included it.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(1), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();
    k.record_cold_start_round(&c).unwrap();

    assert_eq!(k.cold_start_facts(&c).unwrap(), ColdStartFacts::Retired);
}

#[test]
fn a_manual_binding_keeps_reporting_its_manual_state() {
    // `Manual` is its own lifecycle: nothing counts it out, and the manual state
    // is the honest fact. The persisted `active` flag must not be allowed to
    // become a second, contradictory source of truth for this mode.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::Manual, pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();

    assert_eq!(
        k.cold_start_facts(&c).unwrap(),
        ColdStartFacts::Manual {
            state: ManualRuntime::Active
        }
    );
    for _ in 0..50 {
        k.record_cold_start_round(&c).unwrap();
    }
    assert_eq!(
        k.cold_start_facts(&c).unwrap(),
        ColdStartFacts::Manual {
            state: ManualRuntime::Active
        },
        "a manual cold start is not retired by arithmetic"
    );
    k.retire_manual(&c).unwrap();
    assert_eq!(
        k.cold_start_facts(&c).unwrap(),
        ColdStartFacts::Manual {
            state: ManualRuntime::Retired
        }
    );
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

#[test]
fn a_restored_runtime_comes_back_exactly_as_it_was_written() {
    // This is the restart path. A session that had run three rounds of an
    // `AfterTurns(10)` cold start must come back at three, not zero — otherwise
    // every restart hands the character its introduction again.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(10), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();
    // A real round advances the session clock too (the chat loop's
    // `record_turn_for`), so the two counters are advanced together here — the
    // point of the test is that they come back together.
    for _ in 0..3 {
        k.record_cold_start_round(&c).unwrap();
        k.record_turn_for(&c).unwrap();
    }

    let (turns, active) = k.cold_start_runtime(&c).unwrap();
    assert_eq!(turns, 3);
    assert!(active);

    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted
        .bind_character(c.clone(), LifecycleMode::AfterTurns(10), pos())
        .unwrap();
    restarted
        .restore_cold_start_runtime(&c, turns, active)
        .unwrap();

    assert_eq!(restarted.cold_start_rounds(&c).unwrap(), 3);
    assert!(restarted.cold_start_is_active(&c).unwrap());
    assert_eq!(
        restarted.cold_start_runtime(&c).unwrap(),
        (3, true),
        "the pair is what a restart hands back verbatim, and nothing \\
         recomputed it from the session clock"
    );
    assert!(
        matches!(
            restarted.cold_start_facts(&c).unwrap(),
            ColdStartFacts::AfterTurns { .. }
        ),
        "a live binding still reports its mode's facts rather than a bare flag"
    );
}

#[test]
fn a_restored_retirement_survives_as_a_retirement() {
    // The failure this exists to prevent, stated as a test: a session whose
    // cold start expired at round 2 of an `AfterTurns(2)` policy, restarted.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(2), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();
    k.record_cold_start_round(&c).unwrap();
    k.record_cold_start_round(&c).unwrap();
    let (turns, active) = k.cold_start_runtime(&c).unwrap();

    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted
        .bind_character(c.clone(), LifecycleMode::AfterTurns(2), pos())
        .unwrap();
    restarted
        .restore_cold_start_runtime(&c, turns, active)
        .unwrap();
    assert_eq!(
        restarted.cold_start_facts(&c).unwrap(),
        ColdStartFacts::Retired
    );
    assert!(
        !restarted.cold_start_is_active(&c).unwrap(),
        "a retired cold start must not come back as an active one"
    );
}

#[test]
fn a_character_that_never_spoke_restores_at_zero_and_stays_active() {
    // Restart must not turn "no row yet" into "expired". A character bound to a
    // session that has produced no round for it yet is exactly where it started.
    let mut ids = SequentialIds::new();
    let mut restarted = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    restarted
        .bind_character(c.clone(), LifecycleMode::AfterTurns(3), pos())
        .unwrap();
    restarted.restore_cold_start_runtime(&c, 0, true).unwrap();
    assert_eq!(restarted.cold_start_rounds(&c).unwrap(), 0);
    assert!(restarted.cold_start_is_active(&c).unwrap());
}

// ---------------------------------------------------------------------------
// Branching
// ---------------------------------------------------------------------------

#[test]
fn a_branch_inherits_the_counter_and_the_retirement() {
    // A branch is a deep copy of the branch point, so a branch taken after a
    // character retired its cold start must not hand it a fresh one — the
    // branch is a different story, not a different author.
    let mut ids = SequentialIds::new();
    let mut parent = SessionKernel::new("parent", &mut ids);
    let retired_char = cid("char_00000101");
    let live_char = cid("char_00000102");
    for c in [retired_char.clone(), live_char.clone()] {
        parent
            .bind_character(c.clone(), LifecycleMode::AfterTurns(2), pos())
            .unwrap();
        parent.initialize_cold_start(c, true).unwrap();
    }
    parent.record_cold_start_round(&retired_char).unwrap();
    parent.record_cold_start_round(&retired_char).unwrap();
    parent.record_cold_start_round(&live_char).unwrap();

    let snapshot = parent.snapshot();
    let branch = SessionKernel::branch(&parent, snapshot, Some("第二章".into()), &mut ids).unwrap();

    assert_eq!(branch.cold_start_rounds(&retired_char).unwrap(), 2);
    assert!(
        !branch.cold_start_is_active(&retired_char).unwrap(),
        "the branch inherits the retirement, it does not restart the clock"
    );
    assert_eq!(branch.cold_start_rounds(&live_char).unwrap(), 1);
    assert!(branch.cold_start_is_active(&live_char).unwrap());
}

#[test]
fn a_branch_keeps_counting_from_the_branch_point() {
    let mut ids = SequentialIds::new();
    let mut parent = SessionKernel::new("parent", &mut ids);
    let c = cid("char_00000101");
    parent
        .bind_character(c.clone(), LifecycleMode::AfterTurns(3), pos())
        .unwrap();
    parent.initialize_cold_start(c.clone(), true).unwrap();
    parent.record_cold_start_round(&c).unwrap();

    let snapshot = parent.snapshot();
    let mut branch = SessionKernel::branch(&parent, snapshot, None, &mut ids).unwrap();
    branch.record_cold_start_round(&c).unwrap();
    branch.record_cold_start_round(&c).unwrap();

    assert_eq!(branch.cold_start_rounds(&c).unwrap(), 3);
    assert!(!branch.cold_start_is_active(&c).unwrap());
    // The parent is untouched: a branch is a copy, not a cursor.
    assert_eq!(parent.cold_start_rounds(&c).unwrap(), 1);
    assert!(parent.cold_start_is_active(&c).unwrap());
}

#[test]
fn a_snapshot_taken_before_a_restore_still_round_trips_through_json() {
    // Bindings are serialized into a snapshot, so the new fields must not break
    // a snapshot written and read back. A `#[serde(default)]` miss here would
    // silently zero every counter on every branch.
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s", &mut ids);
    let c = cid("char_00000101");
    k.bind_character(c.clone(), LifecycleMode::AfterTurns(4), pos())
        .unwrap();
    k.initialize_cold_start(c.clone(), true).unwrap();
    k.record_cold_start_round(&c).unwrap();

    let json = serde_json::to_string(&k.snapshot()).expect("snapshot serializes");
    let back: dio_core::SessionSnapshot = serde_json::from_str(&json).expect("snapshot reads");
    let binding = &back.bindings[0];
    assert_eq!(binding.cold_start_rounds, 1);
    assert!(binding.cold_start_active);
}
