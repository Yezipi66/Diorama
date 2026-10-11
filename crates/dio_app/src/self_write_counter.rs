//! How long a character may go without writing anything down, and what happens
//! to the count when it does (M2).
//!
//! # The count is a safety net, not the main path
//!
//! Before a character could write its own memory, the write LLM was the only
//! writer and the *only* schedule: every five user turns, a pass over the
//! transcript. That is now a **backstop** — a character that remembers
//! something in the moment has already recorded it, and re-reading the
//! transcript to find out what happened is a worse version of a thing the
//! character already did better.
//!
//! So the counter moved from "how often do we re-read" to "how long may this
//! character go silent", and the trigger moved with it: the backstop fires at
//! [`SELF_WRITE_ROUNDS`] **user rounds** for one character, not on a global
//! five-round cadence. The unit matters as much as the number — a global
//! counter is reset by *anybody* writing, so in a four-character scene a
//! character who never speaks would be backstopped by a neighbour's memory,
//! and the character who needed it most would be the one nobody checks.
//!
//! # Why a write zeroes the count
//!
//! The Owner was explicit: "after each character write, just clear the Write_llm counter to zero".
//! And it is right on the merits as well. The count answers "how long has this
//! character gone without recording anything?" — a question about *silence*,
//! not about elapsed time. A character that wrote three times in the last ten
//! rounds has not gone silent, so charging it the previous fifty rounds of
//! somebody else's activity would fire a backstop against a character that is
//! demonstrably keeping up. The count is per character for the same reason the
//! threshold is: silence is a per-character fact.

use std::collections::HashMap;

use dio_core::session::CharacterId;

/// How many user rounds a character may go without writing anything down
/// before the backstop extraction is scheduled for it.
///
/// Fifty, chosen for the same reason the divergence threshold moved from
/// fifty to ten: most sessions are shorter than fifty user rounds, so a
/// backstop that can only fire past the end of a session is not a backstop, it
/// is a branch that never runs. Fifty rounds is reachable in a long session
/// while still being far enough out that an ordinary character who writes
/// occasionally never sees it.
///
/// It is a **user round**, not a character reply, for the reason the divergence
/// threshold's unit was stated rather than inferred: a round is one exchange of
/// the story however many characters spoke in it, and a counter that answers
/// "how many things did this character say" is a different question.
pub const SELF_WRITE_ROUNDS: usize = 50;

/// Per-character silence counters, and the backstop schedule they drive.
///
/// Deliberately not the divergence counter. `DivergenceCounter` answers "how
/// far is this character from its own card", it is persisted, and it has a
/// cooldown that a field must clear before it can be asked again — none of
/// which applies here. This answers "how long since this character wrote a
/// memory", is per-session in-memory state, and has no cooldown: writing is
/// always allowed and always zeroes it, so there is nothing to hold back.
#[derive(Debug, Clone)]
pub struct SelfWriteCounter {
    /// Silent user rounds per character.
    silent: HashMap<CharacterId, usize>,
    /// Rounds before the backstop fires. Configuration end to end, so a user
    /// who wants the old cadence can type it.
    threshold: usize,
}

impl SelfWriteCounter {
    /// A counter with the default threshold.
    pub fn new() -> Self {
        Self::with_threshold(SELF_WRITE_ROUNDS)
    }

    /// A counter with a caller-chosen threshold.
    ///
    /// Zero is rejected rather than clamped: a zero threshold is not a
    /// threshold, it is a backstop on every single round, and silently
    /// substituting a default for a number the caller chose is how a knob
    /// becomes decorative. The message says what the problem is.
    pub fn with_threshold(threshold: usize) -> Self {
        assert!(
            threshold > 0,
            "the self-write backstop threshold must be positive: zero would \
             schedule an extraction on every round, which is the main path this \
             backstop was moved out of the way for"
        );
        Self {
            silent: HashMap::new(),
            threshold,
        }
    }

    /// The configured threshold, in user rounds.
    pub const fn threshold(&self) -> usize {
        self.threshold
    }

    /// Count one user round for every character who took part in it.
    ///
    /// Takes the *set* rather than one character because a round is the unit
    /// and every participant owes the same round. A character who did not speak
    /// is not advanced: a silent character has not gone silent, they have not
    /// been there.
    pub fn observe_round(&mut self, participants: impl IntoIterator<Item = CharacterId>) {
        for character in participants {
            *self.silent.entry(character).or_insert(0) += 1;
        }
    }

    /// How many rounds `character` has gone without writing anything down.
    pub fn silent_rounds(&self, character: &CharacterId) -> usize {
        self.silent.get(character).copied().unwrap_or(0)
    }

    /// Whether `character` has gone long enough to need the backstop.
    pub fn is_due(&self, character: &CharacterId) -> bool {
        self.silent_rounds(character) >= self.threshold
    }

    /// Whether anybody is due, and who.
    pub fn due(&self) -> Vec<CharacterId> {
        self.silent
            .iter()
            .filter(|(_, count)| **count >= self.threshold)
            .map(|(character, _)| character.clone())
            .collect()
    }

    /// Record that `character` wrote a memory, which answers the question this
    /// counter asks.
    ///
    /// Resets to zero rather than subtracting the threshold. The threshold
    /// crossing schedules a backstop pass, and that pass advances a *different*
    /// watermark; the silence the counter measures has genuinely ended, so
    /// leaving the count at `threshold - 1` would fire again one round later on
    /// a character that has demonstrably just written something.
    pub fn record_write(&mut self, character: &CharacterId) {
        self.silent.insert(character.clone(), 0);
    }
}

impl Default for SelfWriteCounter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: &str) -> CharacterId {
        CharacterId::new(n)
    }

    // ---- the threshold ---------------------------------------------------

    #[test]
    fn the_default_threshold_is_fifty_user_rounds() {
        assert_eq!(SelfWriteCounter::new().threshold(), 50);
    }

    #[test]
    fn a_fifty_round_silence_is_due_and_forty_nine_is_not() {
        let mut c = SelfWriteCounter::new();
        let painter = id("char_00000101");
        for _ in 0..49 {
            c.observe_round([painter.clone()]);
        }
        assert!(!c.is_due(&painter), "49 rounds is not yet 50");
        c.observe_round([painter.clone()]);
        assert!(c.is_due(&painter), "the fiftieth round is due");
    }

    // ---- M2: a write zeroes the count ------------------------------------

    /// The rule the Owner stated: every write clears the count.
    #[test]
    fn a_write_resets_the_count_to_zero_not_to_just_under_the_threshold() {
        let mut c = SelfWriteCounter::new();
        let painter = id("char_00000101");
        for _ in 0..50 {
            c.observe_round([painter.clone()]);
        }
        assert!(c.is_due(&painter));

        c.record_write(&painter);

        assert_eq!(
            c.silent_rounds(&painter),
            0,
            "the character wrote, so it has not gone silent"
        );
        assert!(!c.is_due(&painter));
    }

    /// And the consequence that makes "zero" the right answer rather than
    /// "threshold minus one": a character that writes and then says nothing for
    /// another full fifty rounds is due again. Stopping at `threshold - 1`
    /// would fire the very next round, which is the same backstop twice.
    #[test]
    fn after_a_write_the_next_backstop_is_a_full_threshold_away() {
        let mut c = SelfWriteCounter::new();
        let painter = id("char_00000101");
        for _ in 0..50 {
            c.observe_round([painter.clone()]);
        }
        c.record_write(&painter);
        for _ in 0..49 {
            c.observe_round([painter.clone()]);
        }
        assert!(!c.is_due(&painter), "49 rounds since the write is not 50");
        c.observe_round([painter.clone()]);
        assert!(c.is_due(&painter));
    }

    // ---- per character ---------------------------------------------------

    /// Why the counter is per character rather than global. In a four-
    /// character scene a global count is reset by *anybody* writing, so a
    /// character who has gone quiet is rescued by a neighbour's memory — and
    /// the one who needed the backstop is the one nobody checks.
    #[test]
    fn one_character_writing_does_not_reset_another_characters_count() {
        let mut c = SelfWriteCounter::new();
        let talker = id("char_00000101");
        let quiet = id("char_00000102");
        for _ in 0..50 {
            c.observe_round([talker.clone(), quiet.clone()]);
        }

        c.record_write(&talker);

        assert_eq!(c.silent_rounds(&talker), 0);
        assert!(
            c.is_due(&quiet),
            "the quiet character is still owed a backstop: another character's \
             memory is not a substitute for their own"
        );
    }

    #[test]
    fn a_character_who_did_not_speak_is_not_advanced() {
        let mut c = SelfWriteCounter::new();
        let talker = id("char_00000101");
        let absent = id("char_00000102");
        for _ in 0..50 {
            c.observe_round([talker.clone()]);
        }
        assert_eq!(
            c.silent_rounds(&absent),
            0,
            "a character who was not in the round has not gone silent"
        );
    }

    #[test]
    fn due_lists_exactly_the_characters_that_owe_a_pass() {
        let mut c = SelfWriteCounter::new();
        let a = id("char_00000101");
        let b = id("char_00000102");
        for _ in 0..50 {
            c.observe_round([a.clone()]);
        }
        assert_eq!(c.due(), vec![a.clone()]);
        c.observe_round([b.clone()]);
        assert_eq!(c.due(), vec![a.clone()], "b has one round, not fifty");
    }

    // ---- configuration ---------------------------------------------------

    #[test]
    fn a_custom_threshold_is_honoured_end_to_end() {
        let mut c = SelfWriteCounter::with_threshold(3);
        let painter = id("char_00000101");
        for _ in 0..3 {
            c.observe_round([painter.clone()]);
        }
        assert!(c.is_due(&painter));
    }

    /// A zero threshold is the main path this backstop was moved out of the
    /// way for, so it is refused rather than quietly replaced with a default.
    #[test]
    #[should_panic(expected = "must be positive")]
    fn a_zero_threshold_is_refused_rather_than_clamped() {
        let _ = SelfWriteCounter::with_threshold(0);
    }
}
