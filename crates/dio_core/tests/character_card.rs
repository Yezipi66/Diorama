//! B2 integration tests: parse the Character Card authoring asset from fixtures,
//! verify roundtrip stability, golden the normalized structural snapshot, and
//! prove empty sections deserialize as present-but-empty (never faked).
//!
//! NO projection into CharacterScope, NO cold-start include/omit, NO Composer
//! rendering is tested here (that is B3).

use dio_core::character_card::{ColdStart, ExpiryPolicy, StateOwnership};
use dio_core::CharacterCard;

const ENABLED: &str = include_str!("fixtures/character_card_cold_start_enabled.json");
const DISABLED: &str = include_str!("fixtures/character_card_cold_start_disabled.json");
const EMPTY: &str = include_str!("fixtures/character_card_empty_extensions_or_adaptive.json");

const GOLDEN_ENABLED: &str =
    include_str!("golden/character_card_cold_start_enabled.normalized.txt");
const GOLDEN_DISABLED: &str =
    include_str!("golden/character_card_cold_start_disabled.normalized.txt");
const GOLDEN_EMPTY: &str =
    include_str!("golden/character_card_empty_extensions_or_adaptive.normalized.txt");

fn parse(src: &str) -> CharacterCard {
    serde_json::from_str(src).expect("fixture must parse")
}

fn roundtrip(src: &str) {
    let card = parse(src);
    let serialized = serde_json::to_string(&card).expect("serialize");
    let reparsed: CharacterCard = serde_json::from_str(&serialized).expect("reparse");
    assert_eq!(card, reparsed);
}

fn golden(src: &str, expected: &str) {
    let card = parse(src);
    let report = card.normalized_lines().join("\n");
    assert_eq!(report.trim(), expected.trim());
}

#[test]
fn enabled_fixture_parses() {
    let card = parse(ENABLED);
    assert_eq!(card.schema_version, "v2");
    assert_eq!(card.character_id.as_str(), "char_00000001");
    assert_eq!(card.core.name, "Aya");
    let cs = card.cold_start.expect("cold_start present");
    assert!(cs.enabled);
    assert_eq!(cs.expiry_policy, ExpiryPolicy::AfterTurns(5));
    assert_eq!(
        card.adaptive_interface.state_ownership,
        StateOwnership::External
    );
}

#[test]
fn disabled_fixture_keeps_required_expiry_policy() {
    // enabled=false does NOT waive the expiry requirement.
    let card = parse(DISABLED);
    let cs: ColdStart = card.cold_start.expect("cold_start section present");
    assert!(!cs.enabled);
    assert_eq!(cs.expiry_policy, ExpiryPolicy::Manual);
    assert_eq!(
        card.adaptive_interface.state_ownership,
        StateOwnership::ExternalRuntimeState
    );
}

#[test]
fn empty_fixture_reserves_without_faking() {
    // Absent sections stay empty — never fabricated.
    let card = parse(EMPTY);
    assert!(card.cold_start.is_none());
    assert!(card.core.core_personality.is_empty());
    assert!(card.core.core_principles.is_empty());
    assert!(card.core.role_anchors.is_empty());
    let ai = &card.adaptive_interface;
    assert!(ai.dynamic_field_declarations.is_empty());
    assert!(ai.default_relationship_state.is_none());
    assert!(ai.default_emotional_state.is_none());
    // default ownership is off-card, never in-card
    assert_eq!(ai.state_ownership, StateOwnership::External);
    let ext = &card.extensions;
    assert!(ext.rule_hooks.is_empty());
    assert!(ext.profile_image_ref.is_none());
    assert!(ext.tts_profile_ref.is_none());
    assert!(ext.custom_modules.is_empty());
    assert!(ext.import_source_card.is_none());
    assert!(ext.expression_refs.is_empty());
}

#[test]
fn expression_extensions_roundtrip_without_losing_the_import_source() {
    let source = serde_json::json!({
        "extensions": {
            "import_source_card": {
                "spec": "chara_card_v3",
                "data": { "name": "Aya", "future_field": [1, 2, 3] }
            },
            "expression_refs": {
                "neutral": "assets/aya/neutral.png",
                "joy": "assets/aya/shared-positive.png",
                "amusement": "assets/aya/shared-positive.png"
            }
        }
    });
    let mut card = parse(ENABLED);
    card.extensions.import_source_card = source["extensions"]["import_source_card"].clone().into();
    card.extensions.expression_refs =
        serde_json::from_value(source["extensions"]["expression_refs"].clone())
            .expect("expression refs");

    let serialized = serde_json::to_value(&card).expect("serialize");
    assert_eq!(
        serialized["extensions"]["import_source_card"],
        source["extensions"]["import_source_card"]
    );
    assert_eq!(
        serialized["extensions"]["expression_refs"],
        source["extensions"]["expression_refs"]
    );
    let reparsed: CharacterCard = serde_json::from_value(serialized).expect("reparse");
    assert_eq!(reparsed, card);
}

#[test]
fn enabled_roundtrips() {
    roundtrip(ENABLED);
}

#[test]
fn disabled_roundtrips() {
    roundtrip(DISABLED);
}

#[test]
fn empty_roundtrips() {
    roundtrip(EMPTY);
}

#[test]
fn enabled_matches_golden() {
    golden(ENABLED, GOLDEN_ENABLED);
}

#[test]
fn disabled_matches_golden() {
    golden(DISABLED, GOLDEN_DISABLED);
}

#[test]
fn empty_matches_golden() {
    golden(EMPTY, GOLDEN_EMPTY);
}

#[test]
fn a_card_with_a_foreign_id_fails_to_parse() {
    // The whole point of typing the field: this card is rejected at parse
    // time, not admitted and discovered later. `CH-SUWAN` is the dialect this
    // project used before the id spec landed, so it is exactly the spelling a
    // stale card in the wild would carry.
    let card = ENABLED.replace("char_00000001", "CH-SUWAN");
    let parsed = serde_json::from_str::<CharacterCard>(&card);
    assert!(
        parsed.is_err(),
        "a card carrying a pre-spec id must not deserialize"
    );
}

#[test]
fn a_card_id_is_normalised_while_parsing() {
    let card = ENABLED.replace("char_00000001", "CHAR_0000000a");
    let parsed: CharacterCard =
        serde_json::from_str(&card).expect("case is the one difference the spec absorbs");
    assert_eq!(parsed.character_id.as_str(), "char_0000000A");
}
