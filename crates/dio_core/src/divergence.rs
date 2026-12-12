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
//! Every field the card schema can give a baseline to *and* the runtime can
//! give a current value to: the five evolvable `core` fields plus the two
//! adaptive-interface defaults. Debt-2 phase 2 is what made the roster that
//! size — before it, `CharacterState` carried three world facts, so six of these
//! fields had no current value to compare and `emotional_state` had no writer at
//! all.
//!
//! `health`, `position` and the cold-start lifecycle counters are deliberately
//! excluded: they are objective world facts and session bookkeeping, not card
//! evolution. A card that declared "starts at Normal" would turn an injury into
//! a card bug, and a card that declared "cold start ends after 3 turns" would
//! turn a lifecycle into a personality.
//!
//! # Real comparison, not a presence check
//!
//! Phase 6 compared `relationship_state` with "has the character expressed
//! anything at all?", which made the counter time the *existence* of a row
//! rather than the distance between two values. The comparison here is the
//! question the mechanism was always described as asking: **does the value the
//! state holds today, normalized, still equal the value the card declared?**
//! Two sides, one answer, and `Undefined` is back to meaning what it means —
//! a side is missing.

use std::collections::BTreeMap;
use std::fmt;

use crate::character_card::CharacterCard;
use crate::scope::CharacterState;
use crate::session::ids::{CharacterId, SessionId};

/// The shipped default number of consecutive divergent observations before a
/// long-term evaluation is triggered.
///
/// A default, not a policy: it is a named value, overridable through
/// [`DivergenceConfig::new`], and no call site reads it directly.
///
/// # Why ten, and what one observation is
///
/// **S1.** The unit is one **user turn** — one line the user typed, for which
/// the round produced output — not one character reply. A four-character scene
/// answers a single turn with four replies, so a per-reply counter reaches any
/// threshold a quarter as fast and answers a different question: not "how long
/// has this character been off its card?" but "how many times has it said
/// something?". The user turn is the unit a reader of a trigger record means by
/// "how long".
///
/// Fifty was the old value and it was larger than most sessions. A character
/// could drift for a whole story, the counter could climb past thirty, and the
/// evaluation the counter exists to schedule would never run — the drift was
/// noticed, counted, and then the user logged off. Ten is inside a session: long
/// enough that ordinary fluctuation in a free-text field does not trip it, short
/// enough that a session in which it matters actually reaches it.
///
/// The interval is still measured in *consecutive* observations, and the hold
/// added for D-2 still applies: reaching ten asks the question once, and the
/// field must be seen back on its baseline before it can be asked again.
pub const DEFAULT_DIVERGENCE_THRESHOLD: u32 = 10;

/// One field whose current state can be compared against a card baseline.
///
/// `Health`, `Position` and `ColdStart` exist as variants so that "we
/// deliberately do not compare these" is a fact the type states, not an absence
/// somebody can reintroduce by adding a roster entry. They are not in
/// [`DIVERGENCE_FIELDS`], and `divergence_of` answers `Undefined` for all three.
///
/// Declaration order is the roster order: the observed variants come
/// first, in the order [`DIVERGENCE_FIELDS`] spells them, and the
/// unobserved ones after. `ROSTER` is derived from that ordering and the
/// property is asserted, because a roster that merely happened to be sorted
/// would fail silently the day somebody appended an out-of-order field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DivergenceField {
    /// `core.core_identity`, against the same field in the current card version.
    CoreIdentity,
    /// `core.core_personality`.
    CorePersonality,
    /// `core.core_principles`.
    CorePrinciples,
    /// `core.role_anchors`.
    RoleAnchors,
    /// `core.long_term_goals`.
    LongTermGoals,
    /// The character's own expressed relationships, against the card's authored
    /// `default_relationship_state`.
    RelationshipState,
    /// The character's own emotional state, against the card's authored
    /// `default_emotional_state`.
    EmotionalState,
    /// Current body state. Never a card baseline — see the module docs.
    Health,
    /// Current location. Never a card baseline — see the module docs.
    Position,
    /// The cold-start lifecycle counters. Session bookkeeping, never character
    /// evolution — see the module docs.
    ColdStart,
}

impl DivergenceField {
    /// Every field the watcher actually observes, in a fixed order.
    ///
    /// Ordered by this type's own `Ord` (declaration order, not alphabetical
    /// key order) and deduplicated, so two callers iterating it produce the same
    /// sequence of counter keys. The property is asserted rather than trusted:
    /// a roster that is not sorted is still deterministic, so nothing would fail
    /// loudly if someone appended an out-of-order field.
    // This is the observed roster, and `ROSTER.len()` is the count of
    // fields a counter actually tracks. `CoreIdentity` used to sit here with
    // `is_observed` excluding it — which left it in every loop that iterates
    // the roster, so each round still allocated its key and `persist` still
    // wrote a `count=0` row for a field nothing compares. The filter and the
    // roster have to be the same list, or the exclusion is only half a change:
    // a row in the database saying "core_identity: being counted, zero times"
    // is read back by anything auditing the table as the opposite of the truth.
    //
    // A field belongs here when [`Self::is_observed`] admits it. Adding one to
    // `is_observed` without adding it here is the same bug wearing a different
    // hat, and `the_roster_is_exactly_the_observed_fields` below fails if so.
    pub const ROSTER: [DivergenceField; 6] = [
        DivergenceField::CorePersonality,
        DivergenceField::CorePrinciples,
        DivergenceField::RoleAnchors,
        DivergenceField::LongTermGoals,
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
            DivergenceField::CoreIdentity => "core_identity",
            DivergenceField::CorePersonality => "core_personality",
            DivergenceField::CorePrinciples => "core_principles",
            DivergenceField::RoleAnchors => "role_anchors",
            DivergenceField::LongTermGoals => "long_term_goals",
            DivergenceField::RelationshipState => "relationship_state",
            DivergenceField::EmotionalState => "emotional_state",
            DivergenceField::Health => "health",
            DivergenceField::Position => "position",
            DivergenceField::ColdStart => "cold_start",
        }
    }

    /// Parse a storage key back into a field **that is observed**.
    ///
    /// Returns `None` for an unknown key *and* for the three real-but-unobserved
    /// fields. That is deliberate: a restored counter for a field nobody
    /// compares would be a number that can never change, and silently keeping it
    /// would be worse than dropping it. One function with one meaning — "is
    /// this a comparable field?" — is easier to keep honest than two.
    #[must_use]
    pub const fn from_key(key: &str) -> Option<Self> {
        match key.as_bytes() {
            b"core_identity" => Some(DivergenceField::CoreIdentity),
            b"core_personality" => Some(DivergenceField::CorePersonality),
            b"core_principles" => Some(DivergenceField::CorePrinciples),
            b"role_anchors" => Some(DivergenceField::RoleAnchors),
            b"long_term_goals" => Some(DivergenceField::LongTermGoals),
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
            // `CoreIdentity` used to be here and was a counter that could
            // not fire: the state value was re-projected from the card on every
            // round, so the two sides were the same value by construction.
            //
            // Unlike `RoleAnchors`, it is not given a non-card writer. Across the
            // card corpus this field holds the office and its history — `京城
            // 的捕快，破案无数但得罪了权贵` — which is the author's statement
            // about who the character is, and a story does not get to rewrite
            // it. So it is honestly unobserved: the editor changes it, and the
            // next comparison against the new baseline counts from zero, which
            // is what a card revision is.
            DivergenceField::CorePersonality
                | DivergenceField::CorePrinciples
                | DivergenceField::RoleAnchors
                | DivergenceField::LongTermGoals
                | DivergenceField::RelationshipState
                | DivergenceField::EmotionalState
        )
    }
}

impl fmt::Display for DivergenceField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_key())
    }
}

/// The observed field roster, as a slice. The shape callers actually want.
/// Every declared variant, observed or not. Tests iterate this to check the
/// roster against [`DivergenceField::is_observed`]; production iterates
/// [`DIVERGENCE_FIELDS`].
#[cfg(test)]
pub const ALL_DIVERGENCE_FIELDS: &[DivergenceField] = &[
    DivergenceField::CoreIdentity,
    DivergenceField::CorePersonality,
    DivergenceField::CorePrinciples,
    DivergenceField::RoleAnchors,
    DivergenceField::LongTermGoals,
    DivergenceField::RelationshipState,
    DivergenceField::EmotionalState,
    DivergenceField::Health,
    DivergenceField::Position,
    DivergenceField::ColdStart,
];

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
/// A missing side is `Undefined` with a reason, never a synthesized value. The
/// reason strings name the missing side, so a reader of a trigger record learns
/// *which* writer or *which* declaration is absent rather than only that
/// something was.
///
/// # Normalization
///
/// Both sides are trimmed, and a list is normalized element-wise: blank elements
/// are dropped and the rest joined with `"; "`, the same separator
/// [`crate::card_field`] uses to render a list field. Whitespace is not drift.
/// Order *is*: a card's ordered list of principles and the same principles
/// shuffled are two different statements, so the comparison does not sort.
#[must_use]
pub fn divergence_of(
    field: DivergenceField,
    card: &CharacterCard,
    state: &CharacterState,
) -> FieldDivergence {
    match field {
        DivergenceField::CoreIdentity
        | DivergenceField::CorePersonality
        | DivergenceField::CorePrinciples
        | DivergenceField::RoleAnchors
        | DivergenceField::LongTermGoals
        | DivergenceField::RelationshipState
        | DivergenceField::EmotionalState => compare_values(field, card, state),
        // Never compared. Health and position are world facts and the cold-start
        // counters are session bookkeeping; a card that declared them would make
        // an injury or a lifecycle look like a card bug.
        DivergenceField::Health | DivergenceField::Position | DivergenceField::ColdStart => {
            FieldDivergence::Undefined {
                reason: format!(
                    "{} is not card content: the card declares no baseline for it and \
                     must not — world facts and lifecycle counters are not character \
                     evolution",
                    field.as_key()
                ),
            }
        }
    }
}

/// The real comparison: normalized current value against normalized baseline.
fn compare_values(
    field: DivergenceField,
    card: &CharacterCard,
    state: &CharacterState,
) -> FieldDivergence {
    let Some(baseline) = normalized_baseline(field, card) else {
        return FieldDivergence::Undefined {
            reason: format!(
                "the card declares no baseline for {}, so there is nothing to diverge \
                 from",
                field.as_key()
            ),
        };
    };
    let Some(current) = normalized_current(field, state) else {
        return match unexpressed(field) {
            // The card authored a starting *posture*, and a character that has
            // said nothing of its own is still standing at it. That is a real
            // match, not a missing value: there is no second statement to
            // disagree with the first.
            Unexpressed::StillOnBaseline => FieldDivergence::Matches {
                detail: format!("card baseline: {baseline}"),
            },
            // The card's value is a *projection* of a field the state is
            // supposed to carry, so its absence means nothing projected it —
            // which is a missing side, not a posture.
            Unexpressed::MissingSide => FieldDivergence::Undefined {
                reason: format!(
                    "the state records no current value for {}: nothing has projected \
                     or written it, so there is nothing to compare",
                    field.as_key()
                ),
            },
        };
    };

    if baseline == current {
        FieldDivergence::Matches {
            detail: format!("card baseline: {baseline}"),
        }
    } else {
        FieldDivergence::Diverges {
            detail: format!("card baseline: {baseline} | current: {current}"),
        }
    }
}

/// What an absent current value means for one field.
enum Unexpressed {
    /// The field is a starting posture the character can decline to depart
    /// from, and it has not: `Matches`.
    StillOnBaseline,
    /// The field is a projection that nothing has filled in: `Undefined`.
    MissingSide,
}

/// Whether an absent current value is a character standing on its baseline or a
/// side that is missing.
///
/// The split is per-field, not global. The two adaptive-interface fields
/// declare a *posture* ("starts out distant from everyone", "starts calm"), and
/// the state's value for them only exists once the character has expressed
/// something — so before that, the posture is still the honest reading, and
/// phase 6 relied on exactly that. The five `core` fields are a projection of
/// the card's own content: if the state has none, the projection simply has not
/// run, and calling that a match would let an unread state zero a streak.
fn unexpressed(field: DivergenceField) -> Unexpressed {
    match field {
        DivergenceField::RelationshipState | DivergenceField::EmotionalState => {
            Unexpressed::StillOnBaseline
        }
        _ => Unexpressed::MissingSide,
    }
}

/// The card's declared baseline for `field`, normalized, or `None` when the
/// card states nothing usable.
///
/// A blank declaration is no declaration: `Some("   ")` used to be a value a
/// field could "match", which made a character that had moved read as matching
/// nothing.
fn normalized_baseline(field: DivergenceField, card: &CharacterCard) -> Option<String> {
    let raw = match field {
        DivergenceField::CoreIdentity => Some(card.core.core_identity.clone()),
        DivergenceField::CorePersonality => Some(card.core.core_personality.join("; ")),
        DivergenceField::CorePrinciples => Some(card.core.core_principles.join("; ")),
        DivergenceField::RoleAnchors => Some(card.core.role_anchors.join("; ")),
        DivergenceField::LongTermGoals => Some(card.core.long_term_goals.join("; ")),
        DivergenceField::RelationshipState => {
            card.adaptive_interface.default_relationship_state.clone()
        }
        DivergenceField::EmotionalState => card.adaptive_interface.default_emotional_state.clone(),
        // Never compared; the caller answered before reaching here.
        _ => None,
    }?;
    normalize(&raw)
}

/// The state's current value for `field`, normalized, or `None` when nothing has
/// written it.
fn normalized_current(field: DivergenceField, state: &CharacterState) -> Option<String> {
    let raw = match field {
        DivergenceField::CoreIdentity => state.core_identity.clone(),
        DivergenceField::CorePersonality => Some(state.personality.join("; ")),
        DivergenceField::CorePrinciples => Some(state.principles.join("; ")),
        DivergenceField::RoleAnchors => Some(state.role_anchors.join("; ")),
        DivergenceField::LongTermGoals => Some(state.long_term_goals.join("; ")),
        DivergenceField::EmotionalState => state.emotional_state.clone(),
        DivergenceField::RelationshipState => {
            if state.relationships.is_empty() {
                None
            } else {
                Some(
                    state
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
                        .join("; "),
                )
            }
        }
        _ => None,
    }?;
    normalize(&raw)
}

/// Trim, drop blank elements, and re-join a list with the canonical separator.
///
/// Applied to both sides so a comparison is about content, not about
/// whitespace. A list that normalizes to nothing is `None`, not the empty
/// string: "nobody wrote this" and "written as blank" are different facts, and
/// only the first is a missing side.
fn normalize(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("; "))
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
    /// The `(character, field)` whose last interval ended without the field
    /// ever returning to its baseline.
    ///
    /// What stops one unresolved disagreement from costing one long-term
    /// evaluation per interval. Clearing the streak at the threshold answers
    /// "how long has this been true?" honestly — but a field that is *still*
    /// true immediately starts a new interval, so the same question is asked
    /// again and again. Observed: 40 evaluations of one character in one
    /// session, all of them the same "is this card still right?" about a value
    /// that had not moved since the first.
    ///
    /// Lifted the moment the field matches its baseline again
    /// ([`Self::observe`] with `diverged == false`), so a character that
    /// genuinely changes and changes back is evaluated each time. That is the
    /// difference between a repeated observation of one fact and a new fact.
    ///
    /// In memory only, unlike `counts`. Persisting it would mean a schema
    /// change to the counts table for a hold that a restart costs one duplicated
    /// evaluation of — against forty in a single uninterrupted session, which is
    /// the case being fixed. The bound is one per restart, and a restart is also
    /// the one moment where re-asking is most defensible, because the model that
    /// would have answered the earlier question has no memory of it either.
    cooled: std::collections::BTreeSet<(CharacterId, String)>,
}

impl DivergenceCounter {
    /// An empty counter.
    #[must_use]
    pub fn new(config: DivergenceConfig) -> Self {
        Self {
            config,
            counts: BTreeMap::new(),
            fired: Vec::new(),
            cooled: std::collections::BTreeSet::new(),
        }
    }

    /// Read every stored streak for `session` back into a counter.
    ///
    /// Streaks stored under a field key this build does not observe are
    /// dropped rather than carried: a count for a field nothing compares can
    /// never change, and keeping it would let a stale number be read as a live
    /// one after a downgrade.
    /// `config` is a parameter, not something the caller remembers.
    ///
    /// It used to default to [`DivergenceConfig::default`] and the only
    /// production caller had to write `set_config` on the next line. That works
    /// exactly once, and the failure mode of forgetting is a threshold silently
    /// reset to 10 — which reads as "the streak never built up" rather than as
    /// a mistake, and so survives review. Making it an argument means there is
    /// no version of this call that can forget.
    pub fn restore<S: DivergenceStore + ?Sized>(
        store: &S,
        session: &SessionId,
        config: DivergenceConfig,
    ) -> Self {
        let mut counter = Self::new(config);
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
    ///
    /// # Why a field that has not resolved does not fire twice
    ///
    /// Clearing the streak at the threshold is right for the *count* — it is the
    /// truth about how long this interval lasted — but it means a field that
    /// stays divergent enters a new interval on the very next observation, and
    /// one that has been asked about forty times is forty evaluations of a
    /// question whose answer has not changed. So after firing, the field is held
    /// until it is **observed back on its baseline**, at which point the hold
    /// lifts and a later divergence is a new fact worth a new evaluation.
    ///
    /// The streak keeps counting either way, so a reader inspecting
    /// [`Self::get`] still sees the real number of consecutive divergent
    /// observations. Only the *firing* is held back, because the firing is what
    /// costs a model call and fills a queue.
    pub fn observe(&mut self, character: &CharacterId, field: &str, diverged: bool) {
        let key = (character.clone(), field.to_string());
        if !diverged {
            // Back on the baseline: the disagreement is settled, so the next one
            // is a new fact rather than a restatement of this one.
            self.cooled.remove(&key);
            self.counts.insert(key, 0);
            return;
        }

        let next = self
            .counts
            .get(&key)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);

        if next >= self.config.threshold() {
            self.counts.insert(key.clone(), 0);
            if self.cooled.insert(key) {
                self.fired.push(DivergenceTrigger {
                    character: character.clone(),
                    field: field.to_string(),
                    observations: next,
                });
            }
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
    ///
    /// The hold goes with it. A card revision re-bases the field it changed, and
    /// that is exactly the "this field is settled again" event the hold waits
    /// for — keeping it would mean a card edit could not re-arm the very counter
    /// whose rebase it caused.
    ///
    /// Returns the `(character, field)` key that was cleared, so the caller
    /// can physically delete the DB row. Without this, `persist` only writes
    /// live entries and the old row stays in `divergence_counters`, so `restore`
    /// reads the old streak back — "clearing" is only in memory.
    pub fn clear_field(&mut self, character: &CharacterId, field: &str) -> (CharacterId, String) {
        let key = (character.clone(), field.to_string());
        self.counts.remove(&key);
        self.cooled.remove(&key);
        key
    }

    /// Forget every streak of one character.
    pub fn clear_character(&mut self, character: &CharacterId) {
        self.counts.retain(|(c, _), _| c != character);
        self.cooled.retain(|(c, _)| c != character);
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

    /// The roster and `is_observed` must be the same list.
    ///
    /// Keeping them apart is how `CoreIdentity` ended up writing a `count=0`
    /// row every round: it was excluded from observation but still present in
    /// the roster, so every loop over the roster allocated its key and
    /// `persist` wrote it. Adding a field to `is_observed` without adding it to
    /// `ROSTER` (or the reverse) is the same bug in a new coat.
    #[test]
    fn the_roster_is_exactly_the_observed_fields() {
        let declared: Vec<DivergenceField> = DivergenceField::ROSTER.to_vec();
        let observed: Vec<DivergenceField> = ALL_DIVERGENCE_FIELDS
            .iter()
            .copied()
            .filter(|f| f.is_observed())
            .collect();
        assert_eq!(
            declared, observed,
            "ROSTER and is_observed disagree — a field is iterated but not \
             compared, or compared but not iterated"
        );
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
                gender: crate::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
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
    fn zero_threshold_is_rejected_and_the_default_is_ten() {
        assert!(DivergenceConfig::new(0).is_err());
        assert_eq!(DivergenceConfig::default().threshold(), 10);
        assert_eq!(DEFAULT_DIVERGENCE_THRESHOLD, 10);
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
