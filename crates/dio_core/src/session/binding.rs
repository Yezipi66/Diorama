//! Per-`(Session, Character)` binding: the sole owner of a character's turn
//! count, frozen lifecycle mode, manual state, position in the world,
//! relationship depth, directed relationship records, and metadata-only attempt
//! ledger.

use serde::{Deserialize, Serialize};

use super::ids::CharacterId;
use super::instance::CardInstance;
use super::lifecycle::{LifecycleMode, ManualRuntime};
use super::output::AttemptRecord;
use super::position::{CharacterPosition, HealthStatus};
use crate::scope::DirectedRelationship;

/// The honest cold-start facts B5a owns for one binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartFacts {
    AfterTurns {
        completed_turns: u32,
    },
    Manual {
        state: ManualRuntime,
    },
    OnFirstRelationshipMemory {
        formed: bool,
    },
    /// debt-2 phase 1: this binding's cold start is **not in force**, and the
    /// persisted lifecycle is the fact — not a threshold a reader could
    /// recompute.
    ///
    /// It exists because "recompute `completed_turns >= n` at read time" is only
    /// correct while the counter and the mode live in the same process. They do
    /// not: the counter is persisted, and a reader handed a `AfterTurns(n)` count
    /// that does not reach `n` after a restart would include cold-start material
    /// for a character that had already left that phase. Once a binding retires,
    /// it reports the retirement and hands over no inputs at all.
    ///
    /// The cold-start *text* is not here. It stays on the card; this says only
    /// whether it is still in force.
    Retired,
}

/// One character's binding within a session.
///
/// Only `PartialEq` is derived, not `Eq`: the binding may carry a
/// [`CardInstance`], whose [`crate::character_card::CharacterCard`] is not `Eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterBinding {
    pub character: CharacterId,
    pub completed_turns: u32,
    pub mode: LifecycleMode,
    pub manual: Option<ManualRuntime>,
    pub relationship_memory_formed: Option<bool>,
    pub attempts: Vec<AttemptRecord>,
    pub position: CharacterPosition,
    pub health: HealthStatus,
    /// Compatibility counter only. It is a *reply tally*, kept because existing
    /// sessions record it; it is not a measure of affection.
    ///
    /// debt-2 phase 5 retired the last behaviour that read it as depth:
    /// `relation_depth_to_visibility_depth` used to turn "ten replies" into "you
    /// may see this character's personality", which made a count stand in for a
    /// relationship the character never expressed. That mapping is deleted. The
    /// counter is kept only so an old session's stored value still deserializes
    /// and so the Director can report "who has spoken most often" — a
    /// scheduling fact, stated as such. What a character feels about whom is
    /// [`CharacterBinding::relationships`], written by that character's own
    /// Chat LLM.
    ///
    /// `interaction_count` is the field actually consumed; this one is a
    /// derived legacy bucket over it.
    pub relation_depth: u32,
    pub interaction_count: u32,
    /// This character's own directed relationship records, one row per target.
    /// A row always names this binding's character as `owner_id`, so A → B and
    /// B → A are two rows in two bindings and can never be one value.
    #[serde(default)]
    pub relationships: Vec<DirectedRelationship>,
    /// debt-2 phase 1: how many rounds this character has been *counted* in —
    /// the lifecycle counter, persisted beside `cold_start_active`.
    ///
    /// Distinct from `completed_turns`, which is the session's own clock and is
    /// owned by the attempt lifecycle. This one is what the cold-start threshold
    /// is measured against, and it is written at the end of a round for the
    /// characters that spoke. Kept separate so restoring a cold start from the
    /// store cannot rewrite the session clock, and vice versa.
    #[serde(default)]
    pub cold_start_rounds: u32,
    /// debt-2 phase 1: whether this binding's cold start is still in force.
    ///
    /// `false` for a card with no cold-start section and for a card whose
    /// `enabled` is false, from bind time — an activation is never inferred from
    /// the mode alone. It flips to `false` when an `AfterTurns(n)` threshold is
    /// reached, and is otherwise only written by an explicit manual retire.
    #[serde(default = "cold_start_active_default")]
    pub cold_start_active: bool,
    /// debt-2 phase 2: the owner's own account of what it feels right now.
    ///
    /// The third subjective field, alongside `relationships`. It exists because
    /// the card schema has always declared `default_emotional_state` and
    /// nothing could ever record a current value against it: a baseline with no
    /// writer is a field the divergence counter had to declare `Undefined`
    /// forever. The writer is the character's own Chat LLM, through
    /// `set_own_emotional_state` — never the State LLM, never the Director, and
    /// never another character.
    ///
    /// `None` means "has not said", which is different from "has said nothing
    /// in particular": a blank value is normalized to `None` on write so a
    /// whitespace-only row cannot masquerade as a recorded emotion.
    #[serde(default)]
    pub emotional_state: Option<String>,
    /// The owner's own current value for each evolvable interior field.
    ///
    /// `None` means "this character has no current value here", which is a
    /// different fact from "has an empty one" and is the state every binding is
    /// in before [`crate::session::SessionKernel::initialize_evolved`] has run.
    /// The card supplies the baseline; after that these evolve on their own
    /// through the owner's Chat LLM, and a card revision re-bases the one field
    /// it changed.
    #[serde(default)]
    pub evolved: Option<EvolvedInterior>,
    /// This session's own snapshot of the character card, if one has been
    /// taken.
    ///
    /// `None` until the instance is initialized — a binding can exist before
    /// its first dialogue, and a snapshot taken before anything was said would
    /// claim a provenance the session never established. Decoupled from the
    /// global revision chain: the chain keeps the character's shared history,
    /// this keeps what *this* session is talking to.
    #[serde(default)]
    pub instance: Option<CardInstance>,
}

/// The three interior fields a character holds a current value for.
///
/// Grouped rather than three loose `Option<Vec<String>>`s so "has this
/// character been baselined at all" is one question with one answer, instead of
/// three fields that could be individually absent for no stated reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolvedInterior {
    /// Current personality, in the character's own terms.
    #[serde(default)]
    pub personality: Vec<String>,
    /// Current principles.
    #[serde(default)]
    pub principles: Vec<String>,
    /// Current long-term goals.
    #[serde(default)]
    pub long_term_goals: Vec<String>,
    /// Current role in this story.
    ///
    /// Seeded once from the card and then written by the state model, unlike
    /// `core_identity` which the card owns outright. A story can move a
    /// character out of their opening part; it cannot change what the author
    /// wrote the character to be.
    #[serde(default)]
    pub role_anchors: Vec<String>,
}

impl Default for EvolvedInterior {
    /// Every field empty, which is the honest starting point: a character that
    /// has not been baselined holds no value for anything, and pretending
    /// otherwise would make "no current value" indistinguishable from "an empty
    /// personality".
    fn default() -> Self {
        Self {
            personality: Vec::new(),
            principles: Vec::new(),
            long_term_goals: Vec::new(),
            role_anchors: Vec::new(),
        }
    }
}

impl EvolvedInterior {
    /// This field's values.
    #[must_use]
    pub fn get(&self, field: crate::scope::EvolvedField) -> &[String] {
        match field {
            crate::scope::EvolvedField::Personality => &self.personality,
            crate::scope::EvolvedField::Principles => &self.principles,
            crate::scope::EvolvedField::LongTermGoals => &self.long_term_goals,
            crate::scope::EvolvedField::RoleAnchors => &self.role_anchors,
        }
    }

    /// This interior with every value trimmed and every blank dropped.
    ///
    /// Applied on the way in from a store so a whitespace-only element cannot
    /// become a value the character is then compared against: a card baseline
    /// normalizes the same way, and a difference in normalization between the
    /// two sides is a difference that would read as drift.
    #[must_use]
    pub fn trimmed(&self) -> Self {
        let clean = |values: &[String]| -> Vec<String> {
            values
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        Self {
            personality: clean(&self.personality),
            principles: clean(&self.principles),
            long_term_goals: clean(&self.long_term_goals),
            role_anchors: clean(&self.role_anchors),
        }
    }

    /// The four lists in roster order, for a caller that stores them as
    /// columns.
    #[must_use]
    pub fn columns(&self) -> [Vec<String>; 4] {
        [
            self.personality.clone(),
            self.principles.clone(),
            self.long_term_goals.clone(),
            self.role_anchors.clone(),
        ]
    }

    /// Write one field, leaving the others alone.
    pub fn set(&mut self, field: crate::scope::EvolvedField, values: Vec<String>) {
        match field {
            crate::scope::EvolvedField::Personality => self.personality = values,
            crate::scope::EvolvedField::Principles => self.principles = values,
            crate::scope::EvolvedField::LongTermGoals => self.long_term_goals = values,
            crate::scope::EvolvedField::RoleAnchors => self.role_anchors = values,
        }
    }
}

/// The `#[serde(default)]` for [`CharacterBinding::cold_start_active`].
///
/// A snapshot written before this field existed deserializes with `true`, which
/// is the same choice the v13 column default makes: a build that never recorded
/// a lifecycle has no evidence of a retirement, and inventing one would retire
/// a cold start that was in force.
fn cold_start_active_default() -> bool {
    true
}

impl CharacterBinding {
    pub fn new(character: CharacterId, mode: LifecycleMode, position: CharacterPosition) -> Self {
        let manual = if mode.is_manual() {
            Some(ManualRuntime::Active)
        } else {
            None
        };
        Self {
            character,
            completed_turns: 0,
            mode,
            manual,
            relationship_memory_formed: None,
            attempts: Vec::new(),
            position,
            health: HealthStatus::Normal,
            relation_depth: 0,
            interaction_count: 0,
            relationships: Vec::new(),
            // debt-2 phase 1: **active by default**. `bind_character` takes a
            // mode, and choosing one is already a decision that this binding has
            // a cold-start lifecycle at all. The card-driven path narrows it —
            // a card with no cold-start section, or one whose `enabled` is
            // false, calls `initialize_cold_start` with `false` — so starting
            // from `true` costs nothing and keeps a mode-only binding honest
            // about the mode it was given.
            cold_start_rounds: 0,
            cold_start_active: true,
            emotional_state: None,
            evolved: None,
            instance: None,
        }
    }

    pub fn manual_is_consistent(&self) -> bool {
        self.manual.is_some() == self.mode.is_manual()
    }

    /// The lifecycle facts a reader gets, once the persisted `active` flag has
    /// had its say.
    ///
    /// debt-2 phase 1: a binding whose cold start is no longer in force
    /// reports [`ColdStartFacts::Retired`] and carries **nothing else**. Handing
    /// over a `AfterTurns` count to a reader that would re-derive the decision is
    /// how a retired cold start comes back after a restart; the persisted flag is
    /// the decision now, and it is not recomputed here.
    ///
    /// `Manual` keeps its own two-state fact and is deliberately *not* folded
    /// into `Retired`: nothing counts it out, and the manual state is the honest
    /// record of whether the user retired it. Collapsing the two would leave the
    /// flag and the manual state as two sources that could disagree.
    pub fn cold_start_facts(&self) -> ColdStartFacts {
        if !self.cold_start_active && !self.mode.is_manual() {
            return ColdStartFacts::Retired;
        }
        match self.mode {
            LifecycleMode::AfterTurns(_) => ColdStartFacts::AfterTurns {
                completed_turns: self.completed_turns,
            },
            LifecycleMode::Manual => ColdStartFacts::Manual {
                state: self.manual.unwrap_or(ManualRuntime::Active),
            },
            LifecycleMode::OnFirstRelationshipMemory => ColdStartFacts::OnFirstRelationshipMemory {
                formed: self.relationship_memory_formed.unwrap_or(false),
            },
        }
    }
}
