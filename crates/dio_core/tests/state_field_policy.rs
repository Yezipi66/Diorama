//! Debt-2 phase 2: every state field is a classified, card-projected field.
//!
//! # What this file locks
//!
//! Phase 2 makes [`CharacterState`] a *real projection* of the character card
//! rather than a bag of three world facts. That is only safe if two things are
//! true at once, and they are independent:
//!
//! 1. **The field exists in the state** — the seven `core` fields plus
//!    `emotional_state` are projected from the card, so a divergence question
//!    ("has this character moved away from what it was authored to be?") has two
//!    sides to compare.
//! 2. **The field is classified** — existing in the state does *not* mean
//!    another character may read it. `name` is in the state and is still
//!    self-only; `cold_start` is not in the state at all and is still a real
//!    field with a real read policy.
//!
//! Collapsing those two dimensions is how the previous tool surface ended up
//! handing a stranger's personality to anyone who asked ten times, so the
//! classification is a type here and this file asserts the whole table.

use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::scope::{
    CharacterState, StateField, StateFieldKind, StateReadPolicy, DIRECTED_BY_OWNER,
};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const PAINTER: &str = "char_00000101";

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: CharacterId::new(PAINTER),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string(), "克制".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: Some(dio_core::character_card::ColdStart {
            enabled: true,
            relationship_premise: Some("你们已经相识".to_string()),
            first_meeting_context: None,
            initial_user_assumption: None,
            expiry_policy: dio_core::character_card::ExpiryPolicy::Manual,
        }),
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

fn body_state() -> CharacterState {
    CharacterState::new(
        HealthStatus::Injured,
        Some(CharacterPosition::new("长安", "酒馆", "大厅")),
    )
}

// ---------------------------------------------------------------------------
// The roster is total
// ---------------------------------------------------------------------------

/// Every field the plan's table names is in the roster. A field that exists on
/// the struct but not in the roster would be readable by anyone who found it,
/// because nothing would say otherwise.
#[test]
fn the_roster_names_every_state_field() {
    let keys: Vec<&str> = StateField::ROSTER.iter().map(|f| f.as_key()).collect();
    for expected in [
        "name",
        "species",
        "core_identity",
        "personality",
        "principles",
        "role_anchors",
        "long_term_goals",
        "health",
        "position",
        "relationships",
        "emotional_state",
        "cold_start",
        "following",
        "residence",
        "manifest",
    ] {
        assert!(
            keys.contains(&expected),
            "{expected} is unclassified: {keys:?}"
        );
    }
    assert_eq!(
        keys.len(),
        StateField::ROSTER.len(),
        "roster has duplicates"
    );
}

/// A storage key is what a policy is looked up by, so it must be stable and it
/// must round-trip.
#[test]
fn field_keys_round_trip() {
    for field in StateField::ROSTER {
        assert_eq!(StateField::from_key(field.as_key()), Some(field));
    }
    assert_eq!(StateField::from_key("nope"), None);
    assert_eq!(StateField::from_key(""), None);
}

// ---------------------------------------------------------------------------
// The classification table itself
// ---------------------------------------------------------------------------

/// The read policy of every field, asserted one row at a time.
///
/// This is the table the plan specifies. It is written out longhand on purpose:
/// a compact loop over the enum could not tell you *which* row is wrong, and
/// this table is the thing a future edit has to argue with.
#[test]
fn every_field_has_the_read_policy_the_plan_gives_it() {
    let expected = [
        // identity facts: the owner knows them; a stranger learns the species
        // by looking and never learns the name from the state.
        (StateField::Name, StateReadPolicy::SelfOnly),
        (StateField::Species, StateReadPolicy::Observable),
        // interior positioning: nobody else reads it, ever.
        (StateField::CoreIdentity, StateReadPolicy::SelfOnly),
        (StateField::Personality, StateReadPolicy::SelfOnly),
        (StateField::Principles, StateReadPolicy::SelfOnly),
        (StateField::RoleAnchors, StateReadPolicy::SelfOnly),
        (StateField::LongTermGoals, StateReadPolicy::SelfOnly),
        // body: the two facts a person in the room can actually take in.
        (StateField::Health, StateReadPolicy::Observable),
        (StateField::Position, StateReadPolicy::Observable),
        // subjective state: the owner's own, and nobody else's business.
        (StateField::Relationships, StateReadPolicy::SelfOnly),
        (StateField::EmotionalState, StateReadPolicy::SelfOnly),
        // initialization material belongs to the Composer, gated on the
        // lifecycle, and is not a state read at all.
        (StateField::ColdStart, StateReadPolicy::ComposerOnly),
        // bonds: only the two parties of the bond know about it.
        (StateField::Following, StateReadPolicy::PartiesOnly),
        (StateField::Residence, StateReadPolicy::PartiesOnly),
        (StateField::Manifest, StateReadPolicy::PartiesOnly),
    ];
    assert_eq!(expected.len(), StateField::ROSTER.len());
    for (field, policy) in expected {
        assert_eq!(field.read_policy(), policy, "{} policy", field.as_key());
    }
}

/// The convenience predicates must agree with `read_policy`, because those are
/// what call sites actually branch on. A predicate that disagreed with the
/// policy would be a second, quieter rule.
#[test]
fn the_predicates_agree_with_the_policy() {
    for field in StateField::ROSTER {
        let policy = field.read_policy();
        assert_eq!(
            field.is_self_readable(),
            policy != StateReadPolicy::ComposerOnly
        );
        assert_eq!(field.is_observable(), policy == StateReadPolicy::Observable);
        assert_eq!(
            field.is_composer_only(),
            policy == StateReadPolicy::ComposerOnly
        );
    }
}

/// The five categories group the fields; the read policy is a separate
/// dimension. A category must never be used as a shortcut for a policy — that
/// is exactly the mistake this phase exists to prevent, so the test names a
/// counter-example: two fields in the *same* category with *different* policies.
#[test]
fn category_and_policy_are_independent_dimensions() {
    assert_eq!(StateField::Name.kind(), StateField::Species.kind());
    assert_ne!(
        StateField::Name.read_policy(),
        StateField::Species.read_policy(),
        "identity facts split by policy: knowing a species is not knowing a name"
    );
    for field in StateField::ROSTER {
        assert!(matches!(
            field.kind(),
            StateFieldKind::Identity
                | StateFieldKind::Interior
                | StateFieldKind::Body
                | StateFieldKind::Subjective
                | StateFieldKind::Initialization
                | StateFieldKind::Bond
        ));
    }
    assert_eq!(StateField::ColdStart.kind(), StateFieldKind::Initialization);
    assert_eq!(StateField::Health.kind(), StateFieldKind::Body);
    assert_eq!(
        StateField::EmotionalState.kind(),
        StateFieldKind::Subjective
    );
}

/// Convenience sets are derived, not hand-maintained: a roster entry that says
/// "observable" must appear in the observable set without anybody remembering
/// to add it twice.
#[test]
fn the_derived_sets_match_the_roster() {
    let derived: Vec<&str> = DIRECTED_BY_OWNER.iter().map(|f| f.as_key()).collect();
    for field in StateField::ROSTER {
        let in_set = derived.contains(&field.as_key());
        assert_eq!(
            in_set,
            field.is_self_readable(),
            "{} disagrees between the set and the policy",
            field.as_key()
        );
    }
    // And the shape people actually reach for: exactly two observable body
    // facts plus the species.
    let observable: Vec<&str> = StateField::ROSTER
        .iter()
        .filter(|f| f.is_observable())
        .map(|f| f.as_key())
        .collect();
    assert_eq!(observable, vec!["species", "health", "position"]);
}

// ---------------------------------------------------------------------------
// The projection
// ---------------------------------------------------------------------------

/// All seven `core` fields land in the state, with the card's own values. A
/// state that carries three of them is what made the divergence counter a
/// yes/no question about relationships and nothing else.
///
/// Through the two paths that actually run, not one projection call. The
/// fields split: `name`, `species` and `core_identity` are re-projected from
/// the card every round, while the four evolvable fields are seeded once and
/// then owned by the state model — a per-round copy of the card is what made
/// their counters unable to fire. A fixture built from the old single call
/// would keep passing for a shape the product no longer has.
#[test]
fn the_state_carries_all_seven_core_fields() {
    let mut state = body_state();
    state.apply_card_identity(&card());
    // The four the card seeds once and the state model then owns. They are
    // not projected every round: a per-round copy of the card is exactly what
    // made their divergence counters unable to fire. Filling them here, the
    // way the bind path does, is what the fixture has to look like — built from
    // the old single projection it went on passing for a shape the product no
    // longer has.
    for field in dio_core::scope::EvolvedField::ROSTER {
        field.apply(&mut state, field.value_in_card(&card()));
    }

    assert_eq!(state.name.as_deref(), Some("画师"));
    assert_eq!(state.species.as_deref(), Some("human"));
    assert_eq!(state.core_identity.as_deref(), Some("沉默的画师"));
    assert_eq!(state.personality, vec!["寡言", "克制"]);
    assert_eq!(state.principles, vec!["不欠人情"]);
    assert_eq!(state.role_anchors, vec!["画师"]);
    assert_eq!(state.long_term_goals, vec!["把画完成"]);

    // And the projection does not drag them back to the card, which is the
    // property that makes them evolvable rather than a copy.
    dio_core::scope::EvolvedField::RoleAnchors.apply(&mut state, vec!["游侠".to_string()]);
    state.apply_card_identity(&card());
    assert_eq!(
        state.role_anchors,
        vec!["游侠"],
        "the next round put the card's role back: the field is a copy, and its \
         counter can never fire"
    );
}

/// The projection is one-way and narrow: it fills the card's fields and touches
/// nothing else. Health, position, relationships and the emotional state have
/// their own writers, and a projection that overwrote them would make the
/// character forget it was hurt every time a card was read.
#[test]
fn the_projection_never_overwrites_a_live_field() {
    let mut state = body_state();
    state.set_emotional_state(Some("隐忍".to_string()));
    state.set_relationship(dio_core::scope::DirectedRelationship::new(
        CharacterId::new(PAINTER),
        CharacterId::new("char_00000102"),
        "并肩同行",
    ));

    state.apply_card_projection(&card());

    assert_eq!(state.health, HealthStatus::Injured, "health survived");
    assert!(state.position.is_some(), "position survived");
    assert_eq!(state.emotional_state.as_deref(), Some("隐忍"));
    assert_eq!(state.relationships.len(), 1, "the owner's own row survived");
}

/// The evolved card wins.
///
/// A card that has been revised at runtime is a different version, and a state
/// projected from the *authored* file would compare the character against a
/// baseline it has already moved past. The projection takes whatever card it is
/// handed, so the caller reads the current head and the state follows.
#[test]
fn the_projection_follows_the_card_it_is_handed() {
    let mut evolved = card();
    evolved.core.core_personality = vec!["沉静".to_string(), "温和".to_string()];
    evolved.core.long_term_goals = vec!["找到失散的师兄".to_string()];

    let mut state = body_state();
    state.apply_card_projection(&evolved);

    assert_eq!(state.personality, vec!["沉静", "温和"]);
    assert_eq!(state.long_term_goals, vec!["找到失散的师兄"]);
}

/// A default state projects cleanly: an empty card field becomes an empty
/// projection, never a synthesized value. `character_state_round_trips_through_json`
/// in the app suite depends on this staying true.
#[test]
fn a_default_state_is_projectable_and_stays_default_where_the_card_is_empty() {
    let mut sparse = card();
    sparse.core.core_personality = Vec::new();
    sparse.core.long_term_goals = Vec::new();

    let mut state = CharacterState::default();
    state.apply_card_projection(&sparse);

    assert!(state.personality.is_empty());
    assert!(state.long_term_goals.is_empty());
    assert_eq!(state.name.as_deref(), Some("画师"));
    assert_eq!(
        state.health,
        HealthStatus::Normal,
        "the default is unchanged"
    );
}

/// The cold-start body is not a state field. It stays on the card and is gated
/// by the lifecycle, so nothing here may copy it in — a second copy of that
/// text is a second truth that can disagree with the card.
#[test]
fn the_projection_never_copies_the_cold_start_body() {
    let mut state = body_state();
    state.apply_card_projection(&card());
    let json = serde_json::to_value(&state).expect("state serializes");
    let text = serde_json::to_string(&json).expect("json text");
    assert!(
        !text.contains("你们已经相识"),
        "cold-start material entered the state: {text}"
    );
}

/// The serialized shape stays backward compatible: a state written before this
/// phase has no card fields, and it must still parse — to empty ones, not to an
/// error and not to invented values.
#[test]
fn a_legacy_state_still_deserializes() {
    let legacy = serde_json::json!({
        "health": "Injured",
        "position": { "realm": "长安", "zone": "酒馆", "scene": "大厅", "detail": "" }
    });
    let state: CharacterState =
        serde_json::from_value(legacy).expect("a pre-phase-2 state must parse");
    assert_eq!(state.health, HealthStatus::Injured);
    assert_eq!(state.name, None);
    assert!(state.personality.is_empty());
    assert_eq!(state.emotional_state, None);
}
