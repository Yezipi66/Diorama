//! The per-session card instance: storage-shaped facts, kernel rules.
//!
//! # Scope
//!
//! The instance is a snapshot, not a second revision chain. What this file
//! pins down is the contract the later bind/write paths will stand on:
//!
//! - The version tag is *derived*: equal content reads as the base version,
//!   moved or unrecorded content reads as detached. Nothing stores the label,
//!   so nothing can disagree with the content it describes.
//! - Initialization writes once, the way the evolved baseline does: a restart
//!   must not retake a snapshot under a conversation already in progress.
//! - Replacement touches the card portion only, reports exactly the changed
//!   field paths, and leaves the character's own runtime state alone.
//! - A binding serialized before the instance existed still deserializes.

use dio_core::card_revision::CardRevision;
use dio_core::character_card::{CharacterCard, CharacterCore, CARD_SCHEMA_VERSION};
use dio_core::scope::EvolvedField;
use dio_core::session::position::CharacterPosition;
use dio_core::session::{
    CharacterBinding, CharacterId, HealthStatus, LifecycleMode, SequentialIds, SessionError,
    SessionKernel,
};
use dio_core::{card_content_hash, CardInstance, InstanceTag};

const PAINTER: &str = "char_00000101";

fn cid() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn pos() -> CharacterPosition {
    CharacterPosition::new("长安", "酒馆", "大厅")
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: cid(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

fn bound() -> SessionKernel {
    let mut ids = SequentialIds::new();
    let mut k = SessionKernel::new("s1", &mut ids);
    k.bind_character(cid(), LifecycleMode::Manual, pos())
        .unwrap();
    k
}

// ---------------------------------------------------------------------------
// The derived tag
// ---------------------------------------------------------------------------

#[test]
fn content_equal_to_the_recorded_base_reads_as_that_version() {
    let instance = CardInstance::new(7, card());
    let recorded = CardRevision::baseline(cid(), card(), 0);
    assert_eq!(instance.content_hash, card_content_hash(&card()));
    assert_eq!(instance.tag(Some(&recorded)), InstanceTag::Version(7));
}

#[test]
fn content_moved_off_the_recorded_base_reads_as_detached() {
    let recorded = CardRevision::baseline(cid(), card(), 0);
    let mut moved = card();
    moved.core.core_personality = vec!["健谈".to_string()];
    let instance = CardInstance::new(0, moved);
    assert_eq!(instance.tag(Some(&recorded)), InstanceTag::Detached);
}

#[test]
fn a_base_with_no_recorded_revision_reads_as_detached() {
    // "None that the chain can vouch for" is the honest answer; a version
    // number for content nobody recorded would be the one lie the tag exists
    // to prevent.
    let instance = CardInstance::new(3, card());
    assert_eq!(instance.tag(None), InstanceTag::Detached);
}

// ---------------------------------------------------------------------------
// Kernel rules
// ---------------------------------------------------------------------------

#[test]
fn initialize_instance_writes_once() {
    let mut k = bound();
    assert!(k.instance(&cid()).unwrap().is_none());

    let first = CardInstance::new(0, card());
    assert!(k.initialize_instance(&cid(), first.clone()).unwrap());

    let mut other_card = card();
    other_card.core.name = "别人".to_string();
    let second = CardInstance::new(9, other_card);
    assert!(
        !k.initialize_instance(&cid(), second).unwrap(),
        "a second initialize must report that it wrote nothing"
    );
    assert_eq!(
        k.instance(&cid()).unwrap(),
        Some(&first),
        "the first snapshot is what the session keeps talking to"
    );
}

#[test]
fn instance_queries_on_an_unbound_character_error() {
    let mut k = bound();
    let stranger = CharacterId::new("char_00000999");
    assert!(matches!(
        k.instance(&stranger),
        Err(SessionError::CharacterNotBound { .. })
    ));
    assert!(matches!(
        k.initialize_instance(&stranger, CardInstance::new(0, card())),
        Err(SessionError::CharacterNotBound { .. })
    ));
    assert!(matches!(
        k.replace_instance_card(&stranger, card(), None),
        Err(SessionError::CharacterNotBound { .. })
    ));
}

#[test]
fn replace_reports_exactly_the_changed_field_paths() {
    let mut k = bound();
    k.initialize_instance(&cid(), CardInstance::new(0, card()))
        .unwrap();

    let mut edited = card();
    edited.core.core_personality = vec!["健谈".to_string()];
    edited.core.long_term_goals = vec!["离开长安".to_string()];
    let changed = k
        .replace_instance_card(&cid(), edited.clone(), None)
        .unwrap();
    assert_eq!(
        changed,
        vec!["core.core_personality", "core.long_term_goals"],
        "the paths are the diff's own, in card-field order"
    );
    let instance = k.instance(&cid()).unwrap().unwrap();
    assert_eq!(instance.card, edited);
    assert_eq!(instance.content_hash, card_content_hash(&edited));

    // Replacing with the same content changes nothing and says so.
    let changed = k.replace_instance_card(&cid(), edited, None).unwrap();
    assert!(changed.is_empty());
}

#[test]
fn replace_rebases_on_some_and_keeps_the_base_on_none() {
    let mut k = bound();
    k.initialize_instance(&cid(), CardInstance::new(2, card()))
        .unwrap();

    let mut edited = card();
    edited.core.core_principles = vec!["欠人情就还".to_string()];

    // None keeps the base: an edit that did not come from the chain cannot
    // claim a new provenance.
    k.replace_instance_card(&cid(), edited.clone(), None)
        .unwrap();
    assert_eq!(k.instance(&cid()).unwrap().unwrap().base_version, 2);

    // Some rebases onto the named version.
    k.replace_instance_card(&cid(), edited, Some(5)).unwrap();
    assert_eq!(k.instance(&cid()).unwrap().unwrap().base_version, 5);
}

#[test]
fn replace_leaves_the_evolved_interior_and_runtime_untouched() {
    let mut k = bound();
    k.initialize_evolved(&cid(), &card()).unwrap();
    k.set_evolved(&cid(), EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();
    k.set_emotional_state(&cid(), "平静").unwrap();
    k.set_health(&cid(), HealthStatus::Injured).unwrap();
    k.initialize_instance(&cid(), CardInstance::new(0, card()))
        .unwrap();
    let before = k.binding(&cid()).unwrap().clone();

    let mut edited = card();
    edited.core.core_personality = vec!["健谈".to_string()];
    edited.core.core_identity = "换了身份的画师".to_string();
    k.replace_instance_card(&cid(), edited, Some(1)).unwrap();

    let after = k.binding(&cid()).unwrap();
    assert_eq!(
        after.evolved, before.evolved,
        "the interior is the character's own"
    );
    assert_eq!(after.emotional_state, before.emotional_state);
    assert_eq!(after.health, before.health);
    assert_eq!(after.position, before.position);
    assert_eq!(after.completed_turns, before.completed_turns);
    assert_eq!(after.relationships, before.relationships);
    assert_eq!(after.attempts, before.attempts);
}

#[test]
fn replace_without_an_instance_is_an_error() {
    // Initializing is initialize_instance's job: a replacement cannot invent
    // the provenance a first snapshot must carry.
    let mut k = bound();
    assert!(matches!(
        k.replace_instance_card(&cid(), card(), Some(0)),
        Err(SessionError::CardInstanceMissing { .. })
    ));
    assert!(k.instance(&cid()).unwrap().is_none());
}

// ---------------------------------------------------------------------------
// Wire compatibility
// ---------------------------------------------------------------------------

#[test]
fn a_binding_json_without_an_instance_field_deserializes() {
    let binding = CharacterBinding::new(cid(), LifecycleMode::Manual, pos());
    let mut value = serde_json::to_value(&binding).expect("serialize");
    value
        .as_object_mut()
        .expect("binding is an object")
        .remove("instance");
    let back: CharacterBinding = serde_json::from_value(value).expect("old shape reads");
    assert_eq!(back.instance, None);
    assert_eq!(back, binding);
}
