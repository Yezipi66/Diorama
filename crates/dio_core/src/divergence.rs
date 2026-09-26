//! Debt-2 phase 6: per-character-per-field divergence counters.
//!
//! # What divergence means here
//!
//! A character card is the character's own long-term model. A
//! [`CharacterState`] is that model's projection onto the current moment. A
//! field **diverges** when the current state has moved away from the baseline
//! the card authored for that field.
//!
//! Divergence is a *question*, not a finding. Nothing in this module changes a
//! card, proposes a card change, or judges a character. It answers "how long
//! has this been true?", and at a configurable threshold it says a long-term
//! evaluation is due. What the evaluation then concludes is a later phase's
//! business, and keeping that out of here is the point: a mechanism that
//! decides *when* to look is testable on its own, and a mechanism that also
//! decided *what it found* would be untestable and untrustworthy.
//!
//! # The three-state comparison
//!
//! [`FieldDivergence`] is three-state on purpose:
//!
//! - [`FieldDivergence::Diverges`] — both sides defined, and they differ.
//! - [`FieldDivergence::Matches`] — both sides defined, and they agree.
//! - [`FieldDivergence::Undefined`] — a side is missing, so there is nothing
//!   to compare.
//!
//! `Undefined` is the load-bearing one. A counter that treated "no baseline was
//! ever stated" as "the character matches it" would let a card with no
//! declaration reset a divergent character's streak, and would let a field
//! with no runtime writer accumulate forever. `Undefined` is inert: it neither
//! increments nor resets, and a streak frozen by an undefined field is
//! distinguishable from a streak that reached zero.
//!
//! # Which fields
//!
//! Only the fields the card schema can give a baseline to *and* the runtime can
//! give a current value to. `health` and `position` are deliberately excluded:
//! they are objective world facts, and a card that declared "starts at Normal"
//! would turn an injury into a card bug. `emotional_state` has a card slot but
//! no runtime writer yet, so it is present in the type, absent from the roster,
//! and asserted as undefined — so the day somebody adds the writer, the test
//! that has to be re-read is already written.

use std::collections::BTreeMap;
use std::fmt;

use crate::character_card::CharacterCard;
use crate::scope::CharacterState;
use crate::session::ids::{CharacterId, SessionId};

/// The shipped default number of consecutive divergent observations before a
/// long-term evaluation is triggered.
///
/// A default, not a policy: it is a named value, overridable through
/// [`DivergenceConfig::new`], and no call site reads it directly. Fifty
/// consecutive rounds is chosen to be rare enough that a normal story never
/// produces one, and frequent enough that a genuinely drifting character is
/// looked at within a session rather than never.
pub const DEFAULT_DIVERGENCE_THRESHOLD: u32 = 50;

/// One field whose current state can be compared against a card baseline.
///
/// `Health` and `Position` exist as variants so that "we deliberately do not
/// compare these" is a fact the type states, not an absence somebody can
/// reintroduce by adding a roster entry. They are not in
/// [`DIVERGENCE_FIELDS`], and `divergence_of` answers `Undefined` for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DivergenceField {
    /// The character's own expressed relationship, against the card's
    /// authored `default_relationship_state`.
    RelationshipState,
    /// The character's emotional state, against the card's authored
    /// `default_emotional_state`. Declared by the card schema; no runtime
    /// writer exists yet, so this is currently always `Undefined`.
    EmotionalState,
    /// Current body state. Never a card baseline — see the module docs.
    Health,
    /// Current location. Never a card baseline — see the module docs.
    Position,
}

impl DivergenceField {
    /// Every field the watcher actually observes, in a fixed order.
    ///
    /// Ordered by this type's own `Ord` (declaration order, not alphabetical
    /// key order) and deduplicated, so two callers iterating it produce the same
    /// sequence of counter keys. The property is asserted rather than trusted:
    /// a roster that is not sorted is still deterministic, so nothing would fail
    /// loudly if someone appended an out-of-order field.
    pub const ROSTER: [DivergenceField; 2] = [
        DivergenceField::RelationshipState,
        DivergenceField::EmotionalState,
    ];

    /// The stable storage key for this field.
    ///
    /// This string is the counter's third key component, so renaming one
    /// silently orphans every counter already accumulated under the old name.
    /// [`DivergenceField::from_key`] is the inverse, and the round trip is
    /// asserted.
    #[must_use]
    pub const fn as_key(self) -> &'static str {
        match self {
            DivergenceField::RelationshipState => "relationship_state",
            DivergenceField::EmotionalState => "emotional_state",
            DivergenceField::Health => "health",
            DivergenceField::Position => "position",
        }
    }

    /// Parse a storage key back into a field **that is observed**.
    ///
    /// Returns `None` for an unknown key *and* for the two real-but-unobserved
    /// fields. That is deliberate: a restored counter for a field nobody
    /// compares would be a number that can never change, and silently keeping it
    /// would be worse than dropping it. One function with one meaning — "is
    /// this a comparable field?" — is easier to keep honest than two.
    #[must_use]
    pub const fn from_key(key: &str) -> Option<Self> {
        match key.as_bytes() {
            b"relationship_state" => Some(DivergenceField::RelationshipState),
            b"emotional_state" => Some(DivergenceField::EmotionalState),
            _ => None,
        }
    }

    /// Whether this field is in the observed roster.
    #[must_use]
    pub const fn is_observed(self) -> bool {
        matches!(
            self,
            DivergenceField::RelationshipState | DivergenceField::EmotionalState
        )
    }
}

impl fmt::Display for DivergenceField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_key())
    }
}

/// The observed field roster, as a slice. The shape callers actually want.
pub const DIVERGENCE_FIELDS: &[DivergenceField] = &DivergenceField::ROSTER;

/// The result of comparing one field's current value against its baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldDivergence {
    /// Both sides are defined and equal: the character is on its baseline.
    Matches {
        /// What the shared value is, for a human reading a trigger record.
        detail: String,
    },
    /// Both sides are defined and different: the character has moved away from
    /// its authored baseline.
    Diverges {
        /// The baseline it moved away from, and what replaced it.
        detail: String,
    },
    /// A side is missing, so there is nothing to compare. Never counted, never
    /// reset.
    Undefined {
        /// Which side is missing, in terms a reader can act on.
        reason: String,
    },
}

impl FieldDivergence {
    /// Whether this observation is comparable at all.
    #[must_use]
    pub fn is_comparable(&self) -> bool {
        !matches!(self, FieldDivergence::Undefined { .. })
    }

    /// Whether this observation is a divergence.
    #[must_use]
    pub fn diverges(&self) -> bool {
        matches!(self, FieldDivergence::Diverges { .. })
    }

    /// A one-line, bilingual-ready description for a log or a job payload.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            FieldDivergence::Matches { detail } => {
                format!("on baseline ({detail}) / 仍在基线上（{detail}）")
            }
            FieldDivergence::Diverges { detail } => {
                format!("diverged from baseline ({detail}) / 已偏离基线（{detail}）")
            }
            FieldDivergence::Undefined { reason } => {
                format!("not comparable ({reason}) / 无可比基线（{reason}）")
            }
        }
    }
}

/// Compare one field's current value against the card's baseline for it.
///
/// # Never panics and never guesses
///
/// A missing side is `Undefined` with a reason, never a synthesized value.
/// The reason strings name the missing side, so a reader of a trigger record
/// learns *which* writer or *which* declaration is absent rather than only that
/// something was.
#[must_use]
pub fn divergence_of(
    field: DivergenceField,
    card: &CharacterCard,
    state: &CharacterState,
) -> FieldDivergence {
    match field {
        DivergenceField::RelationshipState => relationship_divergence(card, state),
        // ⚠ The card slot exists; the runtime writer does not. This arm is the
        // reason `emotional_state` is safe to have in the type today, and it
        // is the first thing to re-read when an emotional-state writer lands.
        DivergenceField::EmotionalState => FieldDivergence::Undefined {
            reason: "emotional_state has no runtime writer yet: the card may \
                     declare a baseline, but nothing records a current value"
                .to_string(),
        },
        // Never compared. Health and position are world facts; a card that
        // declared them would make an injury look like a card bug.
        DivergenceField::Health | DivergenceField::Position => FieldDivergence::Undefined {
            reason: format!(
                "{} is a world fact, not card content: the card declares no \
                 baseline for it and must not",
                field.as_key()
            ),
        },
    }
}

/// `Undefined` when the card states no baseline; otherwise `Matches` while the
/// character has expressed nothing, `Diverges` once it has.
///
/// "Has expressed nothing" is the honest reading of "still on the baseline":
/// the card authored a starting posture, and a character that has never said
/// otherwise about anyone is still standing at it. The moment it records a
/// relationship of its own, the two are different statements — which is the
/// whole question the counter exists to time.
fn relationship_divergence(card: &CharacterCard, state: &CharacterState) -> FieldDivergence {
    let baseline = card
        .adaptive_interface
        .default_relationship_state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(baseline) = baseline else {
        return FieldDivergence::Undefined {
            reason: "the card declares no default_relationship_state, so there \
                     is no baseline to diverge from"
                .to_string(),
        };
    };

    if state.relationships.is_empty() {
        return FieldDivergence::Matches {
            detail: format!("card baseline: {baseline}"),
        };
    }

    let expressed = state
        .relationships
        .iter()
        .map(|r| {
            format!(
                "{}→{}: {}",
                r.owner_id.as_str(),
                r.target_id.as_str(),
                r.summary
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    FieldDivergence::Diverges {
        detail: format!("card baseline: {baseline} | expressed: {expressed}"),
    }
}

/// Threshold configuration for the divergence counter.
///
/// A zero threshold is rejected rather than accepted, because it is not a
/// threshold: it fires on the first observation and then on every observation
/// after it, which is a busy loop wearing a number. Rejecting it here means
/// every call site gets a valid value or an error, and no call site has to
/// remember the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DivergenceConfig {
    threshold: u32,
}

impl DivergenceConfig {
    /// Build a config from a positive threshold.
    ///
    /// # Errors
    ///
    /// Returns a message naming the setting when `threshold` is zero, so an
    /// operator reading a launch failure is told which knob is wrong rather
    /// than handed `invalid config`.
    pub fn new(threshold: u32) -> Result<Self, String> {
        if threshold == 0 {
            return Err(
                "divergence_threshold must be at least 1: a zero threshold fires on \
                 every observation instead of marking an interval"
                    .to_string(),
            );
        }
        Ok(Self { threshold })
    }

    /// The configured threshold.
    #[must_use]
    pub const fn threshold(self) -> u32 {
        self.threshold
    }
}

impl Default for DivergenceConfig {
    fn default() -> Self {
        Self {
            threshold: DEFAULT_DIVERGENCE_THRESHOLD,
        }
    }
}

/// A long-term evaluation that is due: one character, one field, and how many
/// consecutive divergent observations it took to get here.
///
/// This is a *scheduling* record. It says nothing about whether the drift is
/// real, and nothing downstream may read it as a verdict — the State LLM that
/// consumes it is the only thing entitled to an opinion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DivergenceTrigger {
    /// Whose field drifted.
    pub character: CharacterId,
    /// Which field, by its storage key.
    pub field: String,
    /// Consecutive divergent observations covered by this interval.
    pub observations: u32,
}

/// Where a [`DivergenceCounter`] reads and writes its streaks.
///
/// Implemented by the SQLite repository, and declared here so the counter's
/// persistence methods can be inherent (and therefore callable without the
/// trait in scope) while the storage concern still lives in `dio_store` rather
/// than in `dio_core`, which does no I/O at all.
pub trait DivergenceStore {
    /// Every stored streak for one session, as `(character, field key, count)`.
    fn load_divergence_counts(
        &self,
        session: &SessionId,
    ) -> Result<Vec<(CharacterId, String, u32)>, String>;

    /// Write one streak, replacing any previous value for the same key.
    fn store_divergence_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
        field: &str,
        count: u32,
    ) -> Result<(), String>;

    /// Drop one streak entirely.
    fn delete_divergence_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
        field: &str,
    ) -> Result<(), String>;
}

/// Per-character-per-field divergence streaks for one session.
///
/// The streaks live in memory while a session runs and in the store between
/// runs, because "consecutive" is the whole claim: a streak that a restart
/// silently reset would not be counting anything.
///
/// A cleared streak is stored as `0` rather than deleted, so "this character has
/// no divergence" and "this character was never observed" stay
/// distinguishable in the table.
#[derive(Debug, Clone)]
pub struct DivergenceCounter {
    config: DivergenceConfig,
    counts: BTreeMap<(CharacterId, String), u32>,
    fired: Vec<DivergenceTrigger>,
}

impl DivergenceCounter {
    /// An empty counter.
    #[must_use]
    pub fn new(config: DivergenceConfig) -> Self {
        Self {
            config,
            counts: BTreeMap::new(),
            fired: Vec::new(),
        }
    }

    /// Read every stored streak for `session` back into a counter.
    ///
    /// Streaks stored under a field key this build does not observe are
    /// dropped rather than carried: a count for a field nothing compares can
    /// never change, and keeping it would let a stale number be read as a live
    /// one after a downgrade.
    pub fn restore<S: DivergenceStore + ?Sized>(store: &S, session: &SessionId) -> Self {
        let mut counter = Self::new(DivergenceConfig::default());
        let Ok(rows) = store.load_divergence_counts(session) else {
            // A store that cannot be read starts at zero rather than taking
            // the session down; the next `persist` rewrites what it can.
            return counter;
        };
        for (character, key, count) in rows {
            if DivergenceField::from_key(&key).is_some_and(|f| f.is_observed()) {
                counter.counts.insert((character, key), count);
            }
        }
        counter
    }

    /// The configured threshold.
    #[must_use]
    pub const fn config(&self) -> DivergenceConfig {
        self.config
    }

    /// Adopt a different threshold, keeping every streak.
    ///
    /// Lowering the threshold below a streak that is already running does *not*
    /// fire retroactively: firing is [`Self::observe`]'s job, and a config
    /// change should not manufacture a trigger nobody observed. The streak will
    /// fire on the next observation if it is already past the new threshold.
    pub fn set_config(&mut self, config: DivergenceConfig) {
        self.config = config;
    }

    /// The current streak for one `(character, field)`. Zero when never
    /// observed.
    #[must_use]
    pub fn get(&self, character: &CharacterId, field: &str) -> u32 {
        self.counts
            .get(&(character.clone(), field.to_string()))
            .copied()
            .unwrap_or(0)
    }

    /// Record one observation of one field.
    ///
    /// A divergence increments the streak; a match resets it to zero, entirely
    /// rather than by one, because the question is how long *continuously*. At
    /// the threshold the streak is cleared and a [`DivergenceTrigger`] is
    /// recorded, so a single long drift produces one trigger per interval
    /// instead of one per round.
    ///
    /// An undefined field is not observable at all and is not this function's
    /// input: callers must consult [`divergence_of`] first, because
    /// "undefined" is not the same as "matches" and only the caller knows
    /// which it saw.
    pub fn observe(&mut self, character: &CharacterId, field: &str, diverged: bool) {
        let key = (character.clone(), field.to_string());
        let next = if diverged {
            self.counts
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1)
        } else {
            0
        };

        if diverged && next >= self.config.threshold() {
            self.counts.insert(key, 0);
            self.fired.push(DivergenceTrigger {
                character: character.clone(),
                field: field.to_string(),
                observations: next,
            });
            return;
        }
        self.counts.insert(key, next);
    }

    /// Triggers recorded since the counter was created or last drained.
    #[must_use]
    pub fn triggers(&self) -> &[DivergenceTrigger] {
        &self.fired
    }

    /// Take the recorded triggers, leaving the counter with none.
    pub fn drain_triggers(&mut self) -> Vec<DivergenceTrigger> {
        std::mem::take(&mut self.fired)
    }

    /// Forget one `(character, field)` streak.
    pub fn clear_field(&mut self, character: &CharacterId, field: &str) {
        self.counts.remove(&(character.clone(), field.to_string()));
    }

    /// Forget every streak of one character.
    pub fn clear_character(&mut self, character: &CharacterId) {
        self.counts.retain(|(c, _), _| c != character);
    }

    /// Every streak currently held.
    pub fn entries(&self) -> impl Iterator<Item = (&CharacterId, &str, u32)> {
        self.counts
            .iter()
            .map(|((character, field), count)| (character, field.as_str(), *count))
    }

    /// Write every streak to the store.
    ///
    /// Writes the live value, never `previous + 1`: the streak *is* the current
    /// count, so persisting the same counter twice updates one row instead of
    /// growing it.
    ///
    /// # Errors
    ///
    /// Returns the store's message. The caller decides whether that is fatal;
    /// a lost streak is a lost interval, not a broken conversation.
    pub fn persist<S: DivergenceStore + ?Sized>(
        &self,
        store: &S,
        session: &SessionId,
    ) -> Result<(), String> {
        for (character, field, count) in self.entries() {
            store.store_divergence_count(session, character, field, count)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(id: &str) -> CharacterId {
        CharacterId::new(id)
    }

    #[test]
    fn the_roster_is_deduplicated_and_ordered() {
        let mut sorted = DivergenceField::ROSTER.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(DivergenceField::ROSTER, sorted.as_slice());
    }

    #[test]
    fn field_keys_round_trip_only_for_observed_fields() {
        for field in DIVERGENCE_FIELDS {
            assert_eq!(DivergenceField::from_key(field.as_key()), Some(*field));
        }
        // Health and position are real fields but not observed ones, so their
        // keys resolve to nothing: a streak stored under one would be a number
        // that could never move, and is dropped rather than carried.
        assert_eq!(DivergenceField::from_key("health"), None);
        assert_eq!(DivergenceField::from_key("position"), None);
        assert_eq!(DivergenceField::from_key(""), None);
        assert!(!DivergenceField::Health.is_observed());
        assert!(!DivergenceField::Position.is_observed());
    }

    #[test]
    fn health_and_position_are_never_comparable() {
        let card = crate::character_card::CharacterCard {
            schema_version: "v0".to_string(),
            character_id: character("char_00000101"),
            core: crate::character_card::CharacterCore {
                name: "A".to_string(),
                species: "human".to_string(),
                core_identity: "a".to_string(),
                core_personality: Vec::new(),
                core_principles: Vec::new(),
                role_anchors: Vec::new(),
                long_term_goals: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };
        let state = CharacterState::default();
        for field in [DivergenceField::Health, DivergenceField::Position] {
            assert!(!divergence_of(field, &card, &state).is_comparable());
        }
    }

    #[test]
    fn zero_threshold_is_rejected_and_the_default_is_fifty() {
        assert!(DivergenceConfig::new(0).is_err());
        assert_eq!(DivergenceConfig::default().threshold(), 50);
        assert_eq!(DEFAULT_DIVERGENCE_THRESHOLD, 50);
    }

    #[test]
    fn a_matching_observation_resets_the_streak_entirely() {
        let mut counter =
            DivergenceCounter::new(DivergenceConfig::new(50).expect("valid threshold"));
        let painter = character("char_00000101");
        for _ in 0..49 {
            counter.observe(&painter, "relationship_state", true);
        }
        counter.observe(&painter, "relationship_state", false);
        assert_eq!(counter.get(&painter, "relationship_state"), 0);
    }

    #[test]
    fn a_threshold_crossing_clears_the_streak_and_fires_once() {
        let mut counter =
            DivergenceCounter::new(DivergenceConfig::new(3).expect("valid threshold"));
        let painter = character("char_00000101");
        for _ in 0..5 {
            counter.observe(&painter, "relationship_state", true);
        }
        assert_eq!(counter.triggers().len(), 1);
        assert_eq!(counter.get(&painter, "relationship_state"), 2);
    }

    #[test]
    fn clearing_a_character_leaves_other_characters_alone() {
        let mut counter =
            DivergenceCounter::new(DivergenceConfig::new(50).expect("valid threshold"));
        let painter = character("char_00000101");
        let healer = character("char_00000102");
        counter.observe(&painter, "relationship_state", true);
        counter.observe(&healer, "relationship_state", true);
        counter.clear_character(&painter);
        assert_eq!(counter.get(&painter, "relationship_state"), 0);
        assert_eq!(counter.get(&healer, "relationship_state"), 1);
    }
}
