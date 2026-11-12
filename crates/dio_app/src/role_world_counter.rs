//! Slice 4b: the round counter that decides when a role-world is due.
//!
//! # The rule this exists to enforce
//!
//! **The counter is cleared only after the queue has confirmed the submit.**
//! A failed submit leaves it armed, and the next turn tries again.
//!
//! This is deliberately the opposite of what `divergence.rs` does one file over,
//! which persists a cleared streak *before* submitting and accepts losing an
//! interval if the submit fails (`divergence.rs:207`). The two are not
//! inconsistent, because they are answering different questions about what a
//! lost interval costs:
//!
//! - A lost divergence evaluation costs one more look at a field, and the next
//!   interval will ask again anyway.
//! - A lost role-world costs the character a *position* — and a role-world is
//!   rendered into every subsequent prompt, so a character holding a stale one
//!   keeps performing against it while nothing indicates anything is wrong.
//!
//! Worth stating plainly because it is the more surprising half of this
//! design: a counter that retries every turn until a submit lands is a
//! deliberate choice, and the "re-fires every round" behaviour that
//! `divergence.rs` explicitly avoids is the accepted cost here. The mitigation
//! is that a failed submit is rare and the payload is already assembled, so a
//! retry is a write, not a re-generation.
//!
//! # Where the count is kept
//!
//! The existing `divergence_counters` table, keyed `(session, character,
//! field)` with `field` pinned to [`FIELD`]. A new table would be a third
//! place a per-character integer lives, and this one is the same shape for the
//! same reason: a per-character, per-session round count that must survive a
//! restart.

use std::collections::BTreeMap;

use dio_core::session::CharacterId;

/// Rounds before the first reading, and between later ones.
///
/// The first is five because that is when the lorebook stops being injected
/// (`lorebook_inject`'s opening window): the opening rounds tell the character
/// how the world runs, and the fifth is where it is expected to have worked out
/// its own reading of them. Forming it earlier would ask a position of a
/// character that has only just been told the rules; forming it later would
/// leave the injection window and the reading window disjoint, so the character
/// spends rounds it was taught the rules without a position of its own.
///
/// Later intervals are longer because a position changes slowly, and re-asking
/// every five rounds would spend a write-llm pass on a reading that has not
/// moved.
pub const FIRST_INTERVAL: u32 = 5;
/// Rounds between later readings.
pub const RECUR_INTERVAL: u32 = 50;

/// Which interval a character is currently in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    /// No reading has ever been formed. [`FIRST_INTERVAL`] rounds to the first.
    BeforeFirst,
    /// A reading exists. [`RECUR_INTERVAL`] rounds to the next.
    BetweenReadings,
}

impl Interval {
    /// The number of rounds that ends this interval.
    #[must_use]
    pub const fn rounds(self) -> u32 {
        match self {
            Self::BeforeFirst => FIRST_INTERVAL,
            Self::BetweenReadings => RECUR_INTERVAL,
        }
    }
}

/// Per-character round counts toward the next reading.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleWorldCounter {
    counts: BTreeMap<CharacterId, u32>,
}

impl RoleWorldCounter {
    /// Count one completed turn for `character`.
    ///
    /// Called once per turn **per speaking character**, not once per
    /// conversation. A character who has not been in the room has not lived
    /// through a round, and counting turns they were absent from would make
    /// their position churn on a story they were not in.
    pub fn observe(&mut self, character: &CharacterId) -> u32 {
        let count = self.counts.entry(character.clone()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    /// How many rounds `character` has accumulated.
    #[must_use]
    pub fn count(&self, character: &CharacterId) -> u32 {
        self.counts.get(character).copied().unwrap_or_default()
    }

    /// Whether `character` has reached the end of `interval`.
    #[must_use]
    pub fn is_due(&self, character: &CharacterId, interval: Interval) -> bool {
        self.count(character) >= interval.rounds()
    }

    /// Clear `character`'s count.
    ///
    /// Named for what has to have happened first, because the call site is the
    /// only place that can know: **the queue confirmed the submit.** Calling
    /// this on a failed submit loses the position, which is the one outcome the
    /// whole design is built to avoid.
    pub fn clear_after_submit(&mut self, character: &CharacterId) {
        self.counts.insert(character.clone(), 0);
    }

    /// Every character with a non-zero count, for persisting.
    pub fn entries(&self) -> impl Iterator<Item = (&CharacterId, u32)> + '_ {
        self.counts
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(id, count)| (id, *count))
    }

    /// Restore a count for one character.
    pub fn restore(&mut self, character: &CharacterId, count: u32) {
        self.counts.insert(character.clone(), count);
    }
}

/// Re-exported rather than declared here.
///
/// The trait lives in `dio_lorebook` because its SQLite implementation lives
/// in `dio_store`, which cannot depend on this crate. Declaring it here would
/// have produced a trait the store is unable to name, and therefore unable to
/// implement — a design that compiles until something tries to use it.
pub use dio_lorebook::roleworld::RoleWorldCounterStore;

/// The `field` value role-world round counts are stored under.
pub use dio_lorebook::roleworld::COUNTER_FIELD as FIELD;

#[cfg(test)]
mod tests {
    use super::*;

    fn who(id: &str) -> CharacterId {
        CharacterId::new(id)
    }

    #[test]
    fn the_first_reading_comes_at_five_rounds_and_later_ones_at_fifty() {
        let mut c = RoleWorldCounter::default();
        let a = who("char_00000001");
        for round in 0..FIRST_INTERVAL {
            assert!(
                !c.is_due(&a, Interval::BeforeFirst),
                "round {round} of {FIRST_INTERVAL} must not be due yet"
            );
            c.observe(&a);
        }
        assert!(
            c.is_due(&a, Interval::BeforeFirst),
            "the fifth round is the first"
        );

        c.clear_after_submit(&a);
        for round in 0..RECUR_INTERVAL {
            assert!(
                !c.is_due(&a, Interval::BetweenReadings),
                "round {round} of {RECUR_INTERVAL} must not be due yet"
            );
            c.observe(&a);
        }
        assert!(
            c.is_due(&a, Interval::BetweenReadings),
            "the 50th round is the next"
        );
    }

    #[test]
    fn a_failed_submit_leaves_the_counter_armed() {
        // The rule this file exists for. Simulated as the caller sees it: the
        // submit is attempted, fails, and `clear_after_submit` is *not* reached.
        // The next turn must therefore still be due.
        let mut c = RoleWorldCounter::default();
        let a = who("char_00000001");
        for _ in 0..FIRST_INTERVAL {
            c.observe(&a);
        }
        assert!(c.is_due(&a, Interval::BeforeFirst));

        // The submit failed. No clear.
        c.observe(&a);
        assert!(
            c.is_due(&a, Interval::BeforeFirst),
            "a failed submit must not consume the reading — the position would be lost"
        );
        // And it stays due across as many retries as it takes.
        for _ in 0..5 {
            c.observe(&a);
            assert!(c.is_due(&a, Interval::BeforeFirst));
        }
    }

    #[test]
    fn a_confirmed_submit_ends_the_interval() {
        let mut c = RoleWorldCounter::default();
        let a = who("char_00000001");
        for _ in 0..FIRST_INTERVAL {
            c.observe(&a);
        }
        c.clear_after_submit(&a);
        assert!(!c.is_due(&a, Interval::BeforeFirst), "the interval ended");
        assert_eq!(c.count(&a), 0);
    }

    #[test]
    fn one_character_being_due_does_not_arm_another() {
        // The failure this prevents: a shared count across the cast, so one
        // chatty character pushes a silent one over the threshold. Each
        // character is living a different amount of this story.
        let mut c = RoleWorldCounter::default();
        let talker = who("char_00000001");
        let listener = who("char_00000002");
        for _ in 0..FIRST_INTERVAL {
            c.observe(&talker);
        }
        assert!(c.is_due(&talker, Interval::BeforeFirst));
        assert_eq!(c.count(&listener), 0);
        assert!(!c.is_due(&listener, Interval::BeforeFirst));
    }

    #[test]
    fn a_count_survives_a_restart() {
        let a = who("char_00000001");
        let mut c = RoleWorldCounter::default();
        for _ in 0..FIRST_INTERVAL {
            c.observe(&a);
        }
        // Persist, drop the process, restore.
        let saved: Vec<_> = c.entries().map(|(id, n)| (id.clone(), n)).collect();
        let mut restored = RoleWorldCounter::default();
        for (id, n) in saved {
            restored.restore(&id, n);
        }
        assert!(
            restored.is_due(&a, Interval::BeforeFirst),
            "a streak that began before the restart is still counting after it"
        );
    }

    #[test]
    fn a_zero_count_is_not_persisted() {
        // Writing zeros for the whole cast on every turn would be a write per
        // character per turn to record nothing.
        let mut c = RoleWorldCounter::default();
        let a = who("char_00000001");
        for _ in 0..FIRST_INTERVAL {
            c.observe(&a);
        }
        c.clear_after_submit(&a);
        assert_eq!(
            c.entries().count(),
            0,
            "a cleared counter has nothing to store"
        );
    }
}
