//! Scope node types — B1 skeleton (extended in B2).
//!
//! These model the *content* nodes of the RuntimeInput Scope tree. B1 implements
//! only the MVP-minimal nodes and leaves reserved scopes as explicit
//! placeholders (JI-8: reserved, never faked). B2 added the cold-start projection
//! slot on [`CharacterScope`]; B4 gives it content via [`ColdStartProjection`].
//! No behavior lives here — the Composer ([`crate::composer`]) consumes these.

use serde::{Deserialize, Serialize};

use crate::axes::{Annotated, Compressibility, Compressible, Priority};
use crate::session::ids::CharacterId;
use crate::session::position::{CharacterPosition, HealthStatus};

// ---------------------------------------------------------------------------
// System Scope (Meta, non-fiction) — P0 stable head anchor. All four subnodes
// are required in MVP. See docs/active/SYSTEM_SCOPE_SPEC.md (A1).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemScope {
    pub handshake_protocol: Annotated<String>,
    pub rp_system_contract: Annotated<String>,
    pub response_policy: Annotated<String>,
    pub output_format_contract: Annotated<String>,
}

// ---------------------------------------------------------------------------
// World Scope (fiction, world scale) — MVP minimal.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldScope {
    pub world_canon: Annotated<String>,
    #[serde(default)]
    pub world_rules: Option<Annotated<String>>,
}

// ---------------------------------------------------------------------------
// Character Scope (fiction, character scale) — B1 minimal skeleton only.
// Full Character Card schema (Core / Cold Start / Adaptive Interface /
// Extensions) is B2. B1 only reserves slots.
// ---------------------------------------------------------------------------

/// Minimal character core for B1. B2 will replace with the full immutable core
/// from CHARACTER_CARD_SPEC. Here it is only a summary string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterCoreMinimal {
    pub summary: String,
}

impl Compressible for CharacterCoreMinimal {}

/// One directed, subjective relationship record: **owner → target**.
///
/// # Why direction is in the type
///
/// A's feeling toward B and B's feeling toward A are two different facts, not
/// one value read twice. Modelling them as a single row keyed by the pair would
/// make "A dislikes B" and "B dislikes A" the same statement, and no amount of
/// care at the call site would recover the difference. So the owner is part of
/// the record and lives in the *owner's own* [`CharacterState`]; the reverse
/// direction is a separate record in a separate state.
///
/// `target` is a [`CharacterId`], not a "user" flag: the first version may only
/// ever populate character-to-character rows, but the structure does not
/// hard-code that, so a character-to-user relationship needs no migration.
///
/// `summary` is the owner's own account, in its own words. It is deliberately
/// free text: an enum here would smuggle in a fixed emotional vocabulary that
/// the State LLM is not allowed to write (§4.5) and that no card schema
/// declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectedRelationship {
    /// Who holds this feeling. Always the character whose state owns the row.
    pub owner_id: CharacterId,
    /// Who the feeling is about.
    pub target_id: CharacterId,
    /// The owner's own description of the relationship right now.
    pub summary: String,
}

impl DirectedRelationship {
    /// A record owned by `owner`, pointing at `target`.
    #[must_use]
    pub fn new(owner: CharacterId, target: CharacterId, summary: impl Into<String>) -> Self {
        Self {
            owner_id: owner,
            target_id: target,
            summary: summary.into(),
        }
    }
}

/// Who may read a state field, and through which path.
///
/// # Belonging and readability are two different questions
///
/// A field being *in* the state says nothing about who may read it. `name` is
/// in the state and no other character ever learns it from there; `species` is
/// in the state and anybody in the room can see it. Collapsing those two
/// questions is how the retired `get_character_public` handed a stranger's
/// personality to anyone who asked often enough, so the answer is a type and
/// every read path is expected to branch on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateReadPolicy {
    /// Readable by the owner through `get_own_state`, and by nobody else.
    SelfOnly,
    /// Readable by another character through `observe_target`, degrading with
    /// distance — and by the owner, like everything else.
    Observable,
    /// Not a state read at all: assembled by the Composer, under whatever gate
    /// the field carries. Cold start is the only one.
    ComposerOnly,
    /// 当事双方才知道：状态的主人，以及这段关系的另一方。
    ///
    /// 追随、寄宿、现身是**两个人之间**的事：追随者与被追随的玩家知道「在
    /// 追随」，寄宿者与宿主知道「在寄宿、有没有现身」。第三个角色可以看见有人
    /// 一直走在玩家身边这个物理事实（位置本身仍是 `Observable`），但永远读不到
    /// 这个标签 —— `observe_target`、`perceive_nearby`、导演与状态提示词里都
    /// 没有它。对另一方是谁的判断需要关系数据，所以是
    /// `Perspective::can_read_with_counterpart` 的事，不是这张静态表的事。
    PartiesOnly,
}

/// The category a state field belongs to.
///
/// This is an authoring grouping, not an access rule. The access rule is
/// [`StateReadPolicy`], and the two deliberately disagree: `name` and `species`
/// are both [`StateFieldKind::Identity`] and have different policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateFieldKind {
    /// Who the character is: `name`, `species`.
    Identity,
    /// Where the character stands inside itself: identity text, personality,
    /// principles, role anchors, long-term goals.
    Interior,
    /// The body as it is right now: `health`, `position`.
    Body,
    /// What the character privately feels: relationships, emotional state.
    Subjective,
    /// Material that exists to open a story, not to describe a character.
    Initialization,
    /// 与另一个人之间的随身关系：追随、寄宿、现身。
    Bond,
}

/// One field of a character's state, and who may read it.
///
/// [`StateField::ROSTER`] is the whole vocabulary. A field that exists on
/// [`CharacterState`] but is absent from the roster is a field with no policy,
/// which is the same as a field with no gate — so the roster is asserted total
/// against the struct in `tests/state_field_policy.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateField {
    /// The character's own name. In the state; self-reported or already known.
    Name,
    /// The character's species. A physical fact, readable on sight.
    Species,
    /// The core identity text.
    CoreIdentity,
    /// The core personality, as the card lists it.
    Personality,
    /// The core principles.
    Principles,
    /// The role anchors.
    RoleAnchors,
    /// The long-term goals.
    LongTermGoals,
    /// Current body state.
    Health,
    /// Current location.
    Position,
    /// The owner's own directed relationships.
    Relationships,
    /// The owner's own emotional state.
    EmotionalState,
    /// The cold-start body. Never stored here; classified so the policy is
    /// stated rather than assumed.
    ColdStart,
    /// 正在追随哪个玩家（以及「可自行离开」开关）。存在 `CompanionState`，
    /// 不在这个结构里 —— 与 `ColdStart` 一样，分类是为了把规则写明。
    Following,
    /// 寄宿在哪个玩家身上。
    Residence,
    /// 寄宿者是否现身（以及「可自行现身」开关）。
    Manifest,
}

impl StateField {
    /// Every state field, in a fixed order. Declaration order, so two callers
    /// iterating it produce the same sequence.
    pub const ROSTER: [StateField; 15] = [
        StateField::Name,
        StateField::Species,
        StateField::CoreIdentity,
        StateField::Personality,
        StateField::Principles,
        StateField::RoleAnchors,
        StateField::LongTermGoals,
        StateField::Health,
        StateField::Position,
        StateField::Relationships,
        StateField::EmotionalState,
        StateField::ColdStart,
        StateField::Following,
        StateField::Residence,
        StateField::Manifest,
    ];

    /// The stable storage key for this field.
    #[must_use]
    pub const fn as_key(self) -> &'static str {
        match self {
            StateField::Name => "name",
            StateField::Species => "species",
            StateField::CoreIdentity => "core_identity",
            StateField::Personality => "personality",
            StateField::Principles => "principles",
            StateField::RoleAnchors => "role_anchors",
            StateField::LongTermGoals => "long_term_goals",
            StateField::Health => "health",
            StateField::Position => "position",
            StateField::Relationships => "relationships",
            StateField::EmotionalState => "emotional_state",
            StateField::ColdStart => "cold_start",
            StateField::Following => "following",
            StateField::Residence => "residence",
            StateField::Manifest => "manifest",
        }
    }

    /// Parse a storage key back into a field.
    #[must_use]
    pub const fn from_key(key: &str) -> Option<Self> {
        match key.as_bytes() {
            b"name" => Some(StateField::Name),
            b"species" => Some(StateField::Species),
            b"core_identity" => Some(StateField::CoreIdentity),
            b"personality" => Some(StateField::Personality),
            b"principles" => Some(StateField::Principles),
            b"role_anchors" => Some(StateField::RoleAnchors),
            b"long_term_goals" => Some(StateField::LongTermGoals),
            b"health" => Some(StateField::Health),
            b"position" => Some(StateField::Position),
            b"relationships" => Some(StateField::Relationships),
            b"emotional_state" => Some(StateField::EmotionalState),
            b"cold_start" => Some(StateField::ColdStart),
            b"following" => Some(StateField::Following),
            b"residence" => Some(StateField::Residence),
            b"manifest" => Some(StateField::Manifest),
            _ => None,
        }
    }

    /// Which category this field belongs to.
    #[must_use]
    pub const fn kind(self) -> StateFieldKind {
        match self {
            StateField::Name | StateField::Species => StateFieldKind::Identity,
            StateField::CoreIdentity
            | StateField::Personality
            | StateField::Principles
            | StateField::RoleAnchors
            | StateField::LongTermGoals => StateFieldKind::Interior,
            StateField::Health | StateField::Position => StateFieldKind::Body,
            StateField::Relationships | StateField::EmotionalState => StateFieldKind::Subjective,
            StateField::ColdStart => StateFieldKind::Initialization,
            StateField::Following | StateField::Residence | StateField::Manifest => {
                StateFieldKind::Bond
            }
        }
    }

    /// Who may read this field.
    #[must_use]
    pub const fn read_policy(self) -> StateReadPolicy {
        match self {
            // A name is not a physical fact. It comes from being introduced.
            StateField::Name
            | StateField::CoreIdentity
            | StateField::Personality
            | StateField::Principles
            | StateField::RoleAnchors
            | StateField::LongTermGoals
            | StateField::Relationships
            | StateField::EmotionalState => StateReadPolicy::SelfOnly,
            StateField::Species | StateField::Health | StateField::Position => {
                StateReadPolicy::Observable
            }
            StateField::ColdStart => StateReadPolicy::ComposerOnly,
            StateField::Following | StateField::Residence | StateField::Manifest => {
                StateReadPolicy::PartiesOnly
            }
        }
    }

    /// Whether the owner may read this through `get_own_state`.
    #[must_use]
    pub const fn is_self_readable(self) -> bool {
        !matches!(self.read_policy(), StateReadPolicy::ComposerOnly)
    }

    /// Whether another character may read this through `observe_target`.
    #[must_use]
    pub const fn is_observable(self) -> bool {
        matches!(self.read_policy(), StateReadPolicy::Observable)
    }

    /// 是否只有当事双方能读（追随 / 寄宿 / 现身）。
    #[must_use]
    pub const fn is_parties_only(self) -> bool {
        matches!(self.read_policy(), StateReadPolicy::PartiesOnly)
    }

    /// Whether this field is the Composer's alone.
    #[must_use]
    pub const fn is_composer_only(self) -> bool {
        matches!(self.read_policy(), StateReadPolicy::ComposerOnly)
    }
}

/// The fields the owner may read through `get_own_state`: the roster minus the
/// Composer-only ones.
///
/// Derived rather than written out, and the derivation is asserted against
/// [`StateField::read_policy`], so a new roster entry cannot be readable by
/// accident.
pub const DIRECTED_BY_OWNER: &[StateField] = &[
    StateField::Name,
    StateField::Species,
    StateField::CoreIdentity,
    StateField::Personality,
    StateField::Principles,
    StateField::RoleAnchors,
    StateField::LongTermGoals,
    StateField::Health,
    StateField::Position,
    StateField::Relationships,
    StateField::EmotionalState,
    StateField::Following,
    StateField::Residence,
    StateField::Manifest,
];

/// A character's **current** state in the story being told.
///
/// # Card and state are two different things
///
/// A [`crate::character_card::CharacterCard`] is the character's own long-term
/// model: authored, slow-moving, and never derived from what just happened. This
/// struct is that model's projection onto the current moment — fast-moving, and
/// never written back into the card. Only one direction of travel exists, and
/// this type has no method that produces a card.
///
/// # A real projection, not three world facts
///
/// Debt-2 phase 2 added the seven `core` fields. Before it, the state held
/// `health`, `position` and `relationships`, so the divergence counter could
/// only ask "has this character expressed a feeling of its own?" about one
/// field and could not ask about the character at all. Now the identity and
/// interior fields are projected from the card by
/// [`CharacterState::apply_card_projection`], and the question "has this
/// character moved away from what it was authored to be?" has two sides to
/// compare.
///
/// # Every field has a source and a policy
///
/// * `health`, `position` — the session kernel and the `character_states` table.
/// * `name`, `species`, `core_identity`, `personality`, `principles`,
///   `role_anchors`, `long_term_goals` — the card, projected.
/// * `relationships`, `emotional_state` — the character's own Chat LLM.
///
/// Nothing is here without a writer behind it, and nothing here is readable by
/// anyone the [`StateReadPolicy`] does not name. The cold-start body is *not* a
/// field here: it stays on the card and reaches the character through the
/// lifecycle-gated [`ColdStartProjection`], because a second copy of that text
/// is a second truth that can disagree with the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterState {
    /// Current body state. D0: observable by anyone, and never card content.
    #[serde(default)]
    pub health: HealthStatus,
    /// Where the character is right now, if known.
    #[serde(default)]
    pub position: Option<CharacterPosition>,
    /// This character's own directed relationships, one row per target.
    #[serde(default)]
    pub relationships: Vec<DirectedRelationship>,
    /// The character's own name, projected from the card.
    #[serde(default)]
    pub name: Option<String>,
    /// The character's species. Observable, unlike the name.
    #[serde(default)]
    pub species: Option<String>,
    /// The core identity text, projected from the card.
    #[serde(default)]
    pub core_identity: Option<String>,
    /// The core personality list, projected from the card.
    #[serde(default)]
    pub personality: Vec<String>,
    /// The core principles, projected from the card.
    #[serde(default)]
    pub principles: Vec<String>,
    /// The role anchors, projected from the card.
    #[serde(default)]
    pub role_anchors: Vec<String>,
    /// The long-term goals, projected from the card.
    #[serde(default)]
    pub long_term_goals: Vec<String>,
    /// The owner's own account of what it feels right now, in its own words.
    ///
    /// Free text for the same reason [`DirectedRelationship::summary`] is: an
    /// enum here would smuggle in a fixed emotional vocabulary that the card
    /// schema does not declare. Written only through the owner's own
    /// `set_own_emotional_state` tool.
    #[serde(default)]
    pub emotional_state: Option<String>,
}

impl Default for CharacterState {
    /// A healthy character at an unknown place, feeling nothing yet, with no
    /// card projected into it.
    ///
    /// This is what `{}` deserializes to, so the legacy fixture form of a
    /// present-but-empty state node keeps parsing — and keeps rendering as
    /// nothing, exactly as the old placeholder did. The card fields default to
    /// *absent* rather than empty strings: "not projected yet" and "projected
    /// as blank" are different facts, and only the first one is true of a state
    /// nobody has read a card into.
    fn default() -> Self {
        Self {
            health: HealthStatus::Normal,
            position: None,
            relationships: Vec::new(),
            name: None,
            species: None,
            core_identity: None,
            personality: Vec::new(),
            principles: Vec::new(),
            role_anchors: Vec::new(),
            long_term_goals: Vec::new(),
            emotional_state: None,
        }
    }
}

/// One interior field the character may hold a *current* value for, as opposed
/// to one only the card can fill in.
///
/// # Why this roster exists
///
/// `name`, `species`, `core_identity` and `role_anchors` are read from the card
/// every time and never copied anywhere else, so comparing them against the
/// card is a real comparison of a real (if stable) value. Personality, principles
/// and long-term goals are different: a character can *become* a different
/// person without any of this being a card edit, and until something other than
/// the card could write them, the only honest comparison available was a copy
/// against its own source.
///
/// So these three are a named roster rather than a convention: a fourth
/// evolvable field added to a card without being added here would be a field
/// with a baseline and no way to record a current value, which is the dead
/// counter all over again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvolvedField {
    /// `core.core_personality`.
    Personality,
    /// `core.core_principles`.
    Principles,
    /// `core.long_term_goals`.
    LongTermGoals,
    /// `core.role_anchors` — the role this character plays in this story.
    ///
    /// Added after review, and it was the other half of a dead counter: it sat
    /// in the divergence roster while being re-projected from the card on every
    /// round, so state and baseline were the same value by construction.
    ///
    /// It belongs here and `core_identity` does not. Across the card corpus this
    /// field names the part the character plays (`鬼差`, `画师`, `捕快`) and a
    /// story can move a character out of it; `core_identity` carries the
    /// office and its history (`京城的捕快，破案无数但得罪了权贵`), which the
    /// author owns. So this one is the model's to write and the identity is not.
    RoleAnchors,
}

impl EvolvedField {
    /// Every evolvable field, in card-field order.
    pub const ROSTER: [EvolvedField; 4] = [
        EvolvedField::Personality,
        EvolvedField::Principles,
        EvolvedField::LongTermGoals,
        EvolvedField::RoleAnchors,
    ];

    /// The divergence counter's key for this field.
    ///
    /// The same string [`crate::divergence::DivergenceField::as_key`] spells, so
    /// a write here and a clear there are obviously the same row.
    #[must_use]
    pub const fn as_key(self) -> &'static str {
        match self {
            EvolvedField::Personality => "core_personality",
            EvolvedField::Principles => "core_principles",
            EvolvedField::LongTermGoals => "long_term_goals",
            EvolvedField::RoleAnchors => "role_anchors",
        }
    }

    /// The card field path this field's baseline is read from.
    #[must_use]
    pub const fn card_path(self) -> &'static str {
        match self {
            EvolvedField::Personality => "core.core_personality",
            EvolvedField::Principles => "core.core_principles",
            EvolvedField::LongTermGoals => "core.long_term_goals",
            EvolvedField::RoleAnchors => "core.role_anchors",
        }
    }

    /// The evolvable field a card path names, or `None` for a field that is not
    /// one of these three.
    ///
    /// This is how a card revision finds out which state field to re-base, so it
    /// is deliberately total over [`CARD_FIELD_PATHS`](crate::card_field) rather
    /// than over the roster: the caller has a path from a diff, and a path that
    /// is not evolvable is an ordinary answer.
    #[must_use]
    pub fn from_card_path(path: &str) -> Option<Self> {
        Self::ROSTER.into_iter().find(|f| f.card_path() == path)
    }

    /// The evolvable field a divergence key names.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ROSTER.into_iter().find(|f| f.as_key() == key)
    }

    /// The card's declared value for this field, as the state would hold it at
    /// bind time.
    #[must_use]
    pub fn value_in_card(self, card: &crate::character_card::CharacterCard) -> Vec<String> {
        match self {
            EvolvedField::Personality => card.core.core_personality.clone(),
            EvolvedField::Principles => card.core.core_principles.clone(),
            EvolvedField::LongTermGoals => card.core.long_term_goals.clone(),
            EvolvedField::RoleAnchors => card.core.role_anchors.clone(),
        }
    }

    /// Write this field's value into a state, leaving every other field alone.
    pub fn apply(self, state: &mut CharacterState, values: Vec<String>) {
        match self {
            EvolvedField::Personality => state.personality = values,
            EvolvedField::Principles => state.principles = values,
            EvolvedField::LongTermGoals => state.long_term_goals = values,
            EvolvedField::RoleAnchors => state.role_anchors = values,
        }
    }

    /// This field's value in a state.
    #[must_use]
    pub fn value_in_state(self, state: &CharacterState) -> &[String] {
        match self {
            EvolvedField::Personality => &state.personality,
            EvolvedField::Principles => &state.principles,
            EvolvedField::LongTermGoals => &state.long_term_goals,
            EvolvedField::RoleAnchors => &state.role_anchors,
        }
    }
}

impl CharacterState {
    /// A state with a health and, optionally, a position.
    #[must_use]
    pub fn new(health: HealthStatus, position: Option<CharacterPosition>) -> Self {
        Self {
            health,
            position,
            ..Self::default()
        }
    }

    /// Project a card's identity and interior fields into this state.
    ///
    /// # Which card
    ///
    /// Whatever card the caller is holding. That is the whole contract: a card
    /// revised at runtime is a different version, and a state projected from the
    /// authored file would compare the character against a baseline it has
    /// already moved past. Callers that can see the revision chain read its
    /// head first ([`crate::card_revision::current_card`]) and hand *that* in.
    ///
    /// # One-way and narrow
    ///
    /// Only the seven card-derived fields are touched. `health`, `position`,
    /// `relationships` and `emotional_state` have their own writers, and a
    /// projection that overwrote them would make a character forget it was hurt
    /// every time its card was read.
    ///
    /// An empty card field projects as empty, never as a synthesized value: a
    /// blank list is a real (if odd) authored value, and inventing one would be
    /// a baseline the card never stated.
    pub fn apply_card_projection(&mut self, card: &crate::character_card::CharacterCard) {
        self.name = Some(card.core.name.clone());
        self.species = Some(card.core.species.clone());
        self.core_identity = Some(card.core.core_identity.clone());
        self.personality = card.core.core_personality.clone();
        self.principles = card.core.core_principles.clone();
        // `role_anchors` used to be here, which made it a copy of the card
        // and its divergence counter unable to fire. It is an
        // [`EvolvedField`] now: seeded once, then written by the state model.
        self.long_term_goals = card.core.long_term_goals.clone();
    }

    /// Project the four fields only the card can fill in.
    ///
    /// # Why this is not `apply_card_projection`
    ///
    /// `name`, `species`, `core_identity` and `role_anchors` have exactly one
    /// writer — the card. Reading them from the card on every projection cannot
    /// hide a divergence, because there is no second value for it to disagree
    /// with. The three [`EvolvedField`]s are the opposite case and are
    /// deliberately **not** touched here: a character that has become more
    /// talkative must still read as more talkative after the next round, and a
    /// per-round copy of the card is exactly what made the divergence counters
    /// mathematically incapable of firing.
    ///
    /// An empty card field projects as empty, never as a synthesized value: a
    /// blank list is a real (if odd) authored value, and inventing one would be
    /// a baseline the card never stated.
    pub fn apply_card_identity(&mut self, card: &crate::character_card::CharacterCard) {
        self.name = Some(card.core.name.clone());
        self.species = Some(card.core.species.clone());
        self.core_identity = Some(card.core.core_identity.clone());
        // `role_anchors` used to be here, which made it a copy of the card
        // and its divergence counter unable to fire. It is an
        // [`EvolvedField`] now: seeded once, then written by the state model.
        //
        // #45 现场（苏晚接了鬼差的差事）的补种：卡上**后来**补写的原则与
        // 锚点，要能到达一个「从未被写过」的状态。空 ≠ 写过 —— 补空不覆写
        // 演进，也不触碰分歧计数（空字段的计数器本来就没法开火）；写过
        // （哪怕被模型清掉）就不动，那是状态模型的领地。
        if self.principles.is_empty() && !card.core.core_principles.is_empty() {
            self.principles = card.core.core_principles.clone();
        }
        if self.role_anchors.is_empty() && !card.core.role_anchors.is_empty() {
            self.role_anchors = card.core.role_anchors.clone();
        }
    }

    /// A state with this card's identity and interior fields already projected.
    ///
    /// This is the **bind-time baseline** constructor, and it is the only place
    /// the three [`EvolvedField`]s are filled from a card. Calling it again
    /// later is not a refresh: use [`CharacterState::apply_card_identity`] for
    /// the card-only fields and write the evolved fields through whoever owns
    /// them.
    #[must_use]
    pub fn projected_from_card(card: &crate::character_card::CharacterCard) -> Self {
        let mut state = Self::default();
        state.apply_card_projection(card);
        state
    }

    /// Record (or replace) the owner's own emotional state.
    ///
    /// A blank value clears it rather than storing an empty feeling: "the
    /// character feels nothing it can put into words" is a real state, and it is
    /// represented by `None` so a reader can tell it from a whitespace-only row.
    pub fn set_emotional_state(&mut self, emotional_state: Option<String>) {
        self.emotional_state = emotional_state
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }

    /// The owner's own record about `target`, if there is one.
    ///
    /// Lookup is by [`DirectedRelationship::target_id`]: it can only ever return
    /// a row this character owns, so there is no path from here to another
    /// character's opinion of the caller.
    #[must_use]
    pub fn relationship_toward(&self, target: &CharacterId) -> Option<&DirectedRelationship> {
        self.relationships.iter().find(|r| &r.target_id == target)
    }

    /// Record (or replace) the owner's own relationship toward `target`.
    ///
    /// Replacing rather than appending is what keeps the direction single: there
    /// is at most one row per (owner, target) pair, so re-reading a feeling can
    /// never accumulate duplicates.
    pub fn set_relationship(&mut self, relationship: DirectedRelationship) {
        match self
            .relationships
            .iter_mut()
            .find(|r| r.target_id == relationship.target_id)
        {
            Some(existing) => *existing = relationship,
            None => self.relationships.push(relationship),
        }
    }
}

impl Compressible for CharacterState {}

/// Placeholder for this character's filtered perception view, projected from the
/// Runtime/Broadcast machinery. NOT implemented in B1 (JI-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerceptionPlaceholder {}

/// Where a cold-start projection originated (DP1).
///
/// A first-class axis so cold start is never silently locked to a single source:
/// MVP only ever produces [`ColdStartSource::CharacterCard`], but the enum
/// reserves room for future User- or Session-authored cold start. `#[non_exhaustive]`
/// keeps that growth non-breaking; [`ColdStartSource::CharacterCard`] is the
/// default so the legacy `{}` form (see [`ColdStartProjection`]) still deserializes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartSource {
    /// Projected from `CharacterCard.cold_start`. MVP's only source.
    #[default]
    CharacterCard,
    // Future: User, Session, ...
}

/// A single piece of cold-start material (DP1).
///
/// B4 only produces and renders [`ColdStartMaterial::Text`]. The enum is
/// `#[non_exhaustive]` and deliberately multi-material-shaped (a `Vec` of these
/// lives on [`ColdStartProjection`]) so future multimodal material (image refs,
/// etc.) can be added without changing call sites or locking cold start to plain
/// text. Consumers that cannot render a variant MUST skip it, never fake support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ColdStartMaterial {
    /// Rendered as verbatim text.
    Text(String),
    // Future: ImageRef(String), ...
}

/// Projection slot for cold-start material (B4).
///
/// This is a *projection slot* on the runtime `CharacterScope`, NOT authoring
/// content — its source is [`crate::character_card::ColdStart`], projected by the
/// Runtime/Composer ([`crate::projection`]), never by the card schema. Field
/// contract:
/// - **source**: recorded via [`ColdStartSource`]; MVP is always `CharacterCard`;
/// - **materials**: ordered [`ColdStartMaterial`]; MVP holds a single `Text`;
/// - **lifecycle**: filled only while the runtime judges the character is in cold
///   start; retires once the relationship becomes continuous;
/// - **producer**: [`crate::projection::project_character`] — the card schema
///   never fills it;
/// - **consumer**: the Composer (include / omit / place decision).
///
/// `#[non_exhaustive]` forces construction through the [`ColdStartProjection::from_text`]
/// / [`ColdStartProjection::card_text`] constructors from outside this crate.
///
/// **Backward compatibility (DP addendum §8.1):** both fields are `#[serde(default)]`,
/// so the legacy fixture form `"cold_start_projection": {}` still deserializes —
/// to `{ source: CharacterCard, materials: [] }`. Because the materials are empty,
/// the Composer skips it exactly as it skipped the old empty placeholder (JI-8):
/// no golden churn, an empty cold-start node never enters ordering/rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ColdStartProjection {
    /// Where this projection came from. Defaults to `CharacterCard`.
    #[serde(default)]
    pub source: ColdStartSource,
    /// Ordered cold-start materials. Defaults to empty (legacy `{}` compat).
    #[serde(default)]
    pub materials: Vec<ColdStartMaterial>,
}

impl ColdStartProjection {
    /// Build a projection from a single text body and an explicit source.
    ///
    /// The Composer still gates emptiness at flatten time: passing empty text
    /// yields materials that lower to an empty string, which the Composer skips —
    /// an empty cold-start `RenderNode` can never enter ordering/rendering.
    #[must_use]
    pub fn from_text(source: ColdStartSource, text: impl Into<String>) -> Self {
        Self {
            source,
            materials: vec![ColdStartMaterial::Text(text.into())],
        }
    }

    /// Convenience for the MVP source (`CharacterCard`) plus a single text body.
    #[must_use]
    pub fn card_text(text: impl Into<String>) -> Self {
        Self::from_text(ColdStartSource::CharacterCard, text)
    }
}

impl Compressible for ColdStartProjection {}

/// A single memory candidate projected from the Memory subsystem (Character
/// scale). The Memory machinery itself is NOT in B1; this is only the projection
/// slot. Candidate content is summarizable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub text: String,
}

impl Compressible for MemoryCandidate {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterScope {
    /// Typed for the same reason as the card's: a runtime input arrives as
    /// JSON, so the field's type is the only thing standing between a foreign
    /// spelling and a scope that silently fails to match anything.
    pub character_id: CharacterId,
    pub name: String,
    /// The character's long-term model — its own author-written card, projected.
    ///
    /// `None` means *this prompt does not carry the card at all*, which is the
    /// normal case for a dialogue: the card belongs to the character, so the
    /// character reads it when it asks (`get_own_card`) rather than being handed
    /// it every turn. A `Some` whose `summary` is empty is skipped at flatten
    /// time exactly as any other empty node is.
    #[serde(default)]
    pub character_core: Option<Annotated<CharacterCoreMinimal>>,
    /// This character's current state. Distinct from `character_core`, which is
    /// the long-term model: the two are composed side by side and never merged.
    /// Defaults to `None`; a `Some` of an all-default [`CharacterState`] carries
    /// no content and is skipped at flatten time exactly as the old
    /// present-but-empty placeholder was.
    #[serde(default)]
    pub character_state: Option<Annotated<CharacterState>>,
    #[serde(default)]
    pub perception: Option<PerceptionPlaceholder>,
    #[serde(default)]
    pub character_memory_candidates: Vec<Annotated<MemoryCandidate>>,
    /// Cold-start projection slot, filled by [`crate::projection`] (B4). Defaults
    /// to `None`. See [`ColdStartProjection`].
    #[serde(default)]
    pub cold_start_projection: Option<ColdStartProjection>,
    /// feat/worldview slice 5: what this character has worked out about how
    /// the world runs. Slot 75.
    ///
    /// A separate field rather than a column on `CharacterState`, and a separate
    /// slot rather than a line inside that state, because the two are different
    /// kinds of claim: everything in `CharacterState` is a fact an observer in
    /// the room would agree on, and a reading is not. Two people can read the
    /// same rule and conclude opposite things, and both are behaving correctly.
    ///
    /// `None` means **no reading has been formed**, which is not the same as an
    /// empty one — the distinction `role_worlds` storage already preserves, and
    /// the composer turns a `None` into no node at all.
    #[serde(default)]
    pub role_world: Option<Annotated<String>>,
}

// ---------------------------------------------------------------------------
// Conversation Scope — MVP minimal.
// ---------------------------------------------------------------------------

/// Who spoke in one recorded conversation turn.
///
/// `Character` carries the speaker's id rather than collapsing to a single
/// "assistant" identity, because a Diorama scene can have several characters on
/// stage at once: a flat transcript would make "who said this" unrecoverable
/// for both the provider adapter and (later) the Director.
///
/// The id is a plain `String` — the same shape `CharacterScope::character_id`
/// already uses — so this B1 skeleton type stays free of any session-layer
/// dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnSpeaker {
    /// The human, identified so the user's own id survives the trip into
    /// `ConversationTurn` and can be matched back to a session participant.
    User {
        /// The user's id.
        id: CharacterId,
    },
    /// A character, identified so multi-character history stays attributable.
    Character {
        /// The speaking character's id.
        id: CharacterId,
    },
}

/// One recorded conversation turn.
///
/// Deliberately minimal: a speaker and the text they produced. No timestamp and
/// no id — B5a session output already records **no** message text, timestamp or
/// byte count, and duplicating those here would create a second, competing
/// history of the same turns.
///
/// `text` is verbatim. Nothing in B3a/B3b prefixes a speaker name onto it:
/// attribution travels beside the text in [`TurnSpeaker`], so a provider adapter
/// can express it as a message role, a `name` field, or an inline prefix
/// according to what that provider actually supports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationTurn {
    /// Who spoke.
    pub speaker: TurnSpeaker,
    /// What they said, verbatim.
    pub text: String,
    /// Where it was said, `realm/zone/scene` — empty when nobody recorded a
    /// place for the speaker at that moment.
    ///
    /// It rides beside `text` rather than inside it because `text` is verbatim:
    /// prefixing a place onto what somebody said would make the transcript a
    /// paraphrase, and every later reader (the model included) would treat the
    /// prefix as part of the line.
    ///
    /// Empty is not "here": the same convention as `turns.scene_id`, where an
    /// unplaced speaker gets no place at all. A reader must not fill the gap
    /// with the current scene — that is exactly the substitution this field
    /// exists to stop.
    ///
    /// It does **not** decide visibility. That judgement runs before a turn
    /// reaches this struct, against the scene stored on the record; by the time
    /// a turn is here it has already been decided. This is the evidence shown to
    /// the model, not the test applied to it.
    #[serde(default)]
    pub scene: String,
    /// 这条消息所属的簇是**因为什么**开出来的：`start` / `cast` / `scene` /
    /// `both`。
    ///
    /// 空串 = 不知道（老数据、或调用方没查）。不知道就不猜：提示里不会因此
    /// 编出一行换场说明。
    #[serde(default)]
    pub scene_opened_by: String,
    /// 这条消息所属簇的 id（`C-{since_seq}`）。
    ///
    /// 提示只按它判「相邻两条是不是同一段」；空串同样是不知道。`scene` 与
    /// `scene_opened_by` 都能相同而簇不同的情形（连续两个 `cast` 簇），只有
    /// id 能分辨。
    #[serde(default)]
    pub cluster_id: String,
}

/// Conversation Scope — MVP minimal.
///
/// `recent_context` is a **list of turns**, not one flattened blob. The blob
/// form made three things impossible: a provider adapter could not emit real
/// message boundaries (so provider-side prefix caching never hit), recorded
/// user text sat inside the same message as the system contract (an injection
/// surface), and compression had nothing to select on even though the
/// `Compressibility` axis was already attached to this node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationScope {
    /// Recent turns, oldest first.
    #[serde(default)]
    pub recent_context: Option<Annotated<Vec<ConversationTurn>>>,
    #[serde(default)]
    pub conversation_cue: Option<Annotated<String>>,
}

// ---------------------------------------------------------------------------
// User Scope — the only human anchor.
// ---------------------------------------------------------------------------

/// Current user input — verbatim, non-compressible, independent slot (JI-2).
///
/// Deliberately a distinct newtype: it is NOT wrapped in
/// [`crate::axes::Annotated`], and it deliberately does **not** implement
/// [`Compressible`]. Its axes are fixed at the type level:
/// `Priority::Tail` and `Compressibility::Forbidden`. This makes "current user
/// input can never be compressed" a structural, compile-time guarantee rather
/// than a runtime convention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentUserInput {
    /// Verbatim user text. Never summarized/rewritten before the Composer.
    pub text: String,
}

impl CurrentUserInput {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// Fixed at the type level: always `Forbidden` (JI-2).
    #[must_use]
    pub const fn compressibility(&self) -> Compressibility {
        Compressibility::Forbidden
    }

    /// Second-tier priority, rendered at the tail (JI-2).
    #[must_use]
    pub const fn priority(&self) -> Priority {
        Priority::Tail
    }
}

// NOTE: `CurrentUserInput` intentionally does NOT `impl Compressible`.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserScope {
    pub current_user_input: CurrentUserInput,
    #[serde(default)]
    pub user_persona: Option<Annotated<String>>,
}
