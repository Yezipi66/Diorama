//! B4 integration tests: CharacterCard -> CharacterScope projection, the
//! cold-start Composer slot (65 / HeadP2 / Low), rendered output, typed
//! diagnostics on `Unresolved`, and backward compatibility of the legacy
//! `"cold_start_projection": {}` fixture form.
//!
//! NO Provider / Runtime / Memory engine, NO real compression, NO diagnostic
//! presentation is tested here (out of B4 scope).

use haremcore_core::character_card::{CharacterCard, CharacterCore, ColdStart, ExpiryPolicy};
use haremcore_core::composer::{annotation_table, ordered, ordered_lines};
use haremcore_core::projection::{
    project_character, ColdStartContext, DiagnosticSubject, ManualOverride, RelationshipStage,
    UnresolvedReason,
};
use haremcore_core::render::rendered;
use haremcore_core::scope::{CharacterScope, ColdStartSource};
use haremcore_core::RuntimeInput;

const COLD_START: &str = include_str!("fixtures/composer_with_cold_start.json");
const EMPTY: &str = include_str!("fixtures/composer_with_empty_placeholders.json");
const CARD_ENABLED: &str = include_str!("fixtures/character_card_cold_start_enabled.json");

const GOLDEN_ANNOTATION: &str = include_str!("golden/composer_cold_start.annotation.txt");
const GOLDEN_ORDERED: &str = include_str!("golden/composer_cold_start.ordered.txt");
const GOLDEN_RENDERED: &str = include_str!("golden/rendered_cold_start.json");

fn parse_ri(src: &str) -> RuntimeInput {
    serde_json::from_str(src).expect("fixture must parse")
}

fn parse_card(src: &str) -> CharacterCard {
    serde_json::from_str(src).expect("fixture must parse")
}

fn pos(paths: &[String], target: &str) -> usize {
    paths.iter().position(|p| p == target).unwrap()
}

fn active_ctx() -> ColdStartContext {
    ColdStartContext {
        turns_elapsed: 0,
        has_relationship_memory: false,
        has_recent_context: false,
        relationship_stage: RelationshipStage::Initial,
        manual_override: ManualOverride::Inactive,
    }
}

// ---------------------------------------------------------------------------
// Composer slot / axis mapping + rendering (DP3)
// ---------------------------------------------------------------------------

#[test]
fn cold_start_annotation_matches_golden() {
    let ri = parse_ri(COLD_START);
    let table = annotation_table(&ri).expect("no conflict").join("\n");
    assert_eq!(table.trim(), GOLDEN_ANNOTATION.trim());
}

#[test]
fn cold_start_ordered_matches_golden() {
    let ri = parse_ri(COLD_START);
    let list = ordered_lines(&ri).expect("no conflict").join("\n");
    assert_eq!(list.trim(), GOLDEN_ORDERED.trim());
}

#[test]
fn cold_start_rendered_matches_golden() {
    let ri = parse_ri(COLD_START);
    let out = rendered(&ri).expect("no conflict");
    let pretty = serde_json::to_string_pretty(&out).expect("serialize");
    assert_eq!(pretty.trim(), GOLDEN_RENDERED.trim());
}

#[test]
fn cold_start_slot_and_axes_are_static() {
    let ri = parse_ri(COLD_START);
    let nodes = ordered(&ri).expect("no conflict");
    let cs = nodes
        .iter()
        .find(|n| n.path == "character.cold_start")
        .expect("cold_start node present");
    assert_eq!(cs.sort_key.slot, 65);
    assert_eq!(cs.priority, haremcore_core::Priority::HeadP2);
    assert_eq!(cs.compressibility, haremcore_core::Compressibility::Low);
}

#[test]
fn cold_start_sits_between_core_and_memory() {
    let ri = parse_ri(COLD_START);
    let paths: Vec<String> = ordered(&ri)
        .expect("no conflict")
        .into_iter()
        .map(|n| n.path)
        .collect();
    let core = pos(&paths, "character.character_core");
    let cold = pos(&paths, "character.cold_start");
    let mem = pos(&paths, "character.character_memory_candidates[0]");
    let user = pos(&paths, "user.current_user_input");
    assert!(core < cold, "core must precede cold_start");
    assert!(cold < mem, "cold_start must precede memory");
    assert!(
        cold < user,
        "cold_start must precede current_user_input (below the tail)"
    );
}

// ---------------------------------------------------------------------------
// Backward compatibility: legacy `"cold_start_projection": {}` (addendum §8.1)
// ---------------------------------------------------------------------------

#[test]
fn legacy_empty_projection_deserializes_to_defaults() {
    let json = r#"{
        "character_id": "char_x",
        "name": "X",
        "character_core": {
            "node": { "summary": "X, someone." },
            "priority": "HeadP2",
            "compressibility": "Low"
        },
        "cold_start_projection": {}
    }"#;
    let scope: CharacterScope = serde_json::from_str(json).expect("legacy `{}` must parse");
    let cs = scope
        .cold_start_projection
        .expect("legacy `{}` deserializes as Some, not None");
    assert_eq!(cs.source, ColdStartSource::CharacterCard);
    assert!(cs.materials.is_empty());
}

#[test]
fn legacy_empty_projection_is_skipped_by_composer() {
    // The existing empty-placeholders fixture carries `cold_start_projection: {}`.
    // It must still be skipped (no golden churn, no empty cold-start node).
    let ri = parse_ri(EMPTY);
    let has_cold = ordered(&ri)
        .expect("no conflict")
        .iter()
        .any(|n| n.path == "character.cold_start");
    assert!(!has_cold, "empty cold-start projection must be skipped");
}

// ---------------------------------------------------------------------------
// End-to-end projection: card -> scope -> Composer
// ---------------------------------------------------------------------------

/// Assemble a RuntimeInput by taking a base fixture and replacing its character
/// scope with a freshly projected one.
fn assemble(base: &str, scope: CharacterScope) -> RuntimeInput {
    let mut ri = parse_ri(base);
    ri.character = scope;
    ri
}

#[test]
fn projected_card_flows_into_composer_with_cold_start() {
    let card = parse_card(CARD_ENABLED);
    let out = project_character(&card, &active_ctx());
    assert!(out.diagnostics.is_empty());
    assert!(out.scope.cold_start_projection.is_some());

    let expected_text = "You are a returning regular she quietly favors.\n\
                         A rainy evening, the shop nearly empty.\n\
                         Steam rising from a fresh pot.\n\
                         The user has visited a few times before.\n\
                         Greet with familiar warmth, not exposition.";

    let ri = assemble(EMPTY, out.scope);
    let nodes = ordered(&ri).expect("no conflict");
    let cs = nodes
        .iter()
        .find(|n| n.path == "character.cold_start")
        .expect("cold_start present after projection");
    assert_eq!(cs.sort_key.slot, 65);
    assert_eq!(cs.text, expected_text);

    // And it renders as its own segment in order.
    let out_rendered = rendered(&ri).expect("no conflict");
    let seg = out_rendered
        .segments
        .iter()
        .find(|s| s.label == "character.cold_start")
        .expect("cold_start segment present");
    assert_eq!(seg.text, expected_text);
}

#[test]
fn projected_card_omits_cold_start_when_continuous() {
    let card = parse_card(CARD_ENABLED);
    let ctx = ColdStartContext {
        turns_elapsed: 0,
        has_relationship_memory: true,
        has_recent_context: false,
        relationship_stage: RelationshipStage::Continuous,
        manual_override: ManualOverride::Inactive,
    };
    let out = project_character(&card, &ctx);
    assert!(out.scope.cold_start_projection.is_none());
    assert!(out.diagnostics.is_empty());

    let ri = assemble(EMPTY, out.scope);
    let has_cold = ordered(&ri)
        .expect("no conflict")
        .iter()
        .any(|n| n.path == "character.cold_start");
    assert!(!has_cold);
}

#[test]
fn unresolved_policy_propagates_diagnostic_without_blocking() {
    // A Custom expiry policy has no evaluator in B4 -> Unresolved -> diagnostic,
    // cold start skipped, but the rest of the scope still projects and composes.
    let card = CharacterCard {
        schema_version: "v0".to_string(),
        character_id: "char_custom".to_string(),
        core: CharacterCore {
            name: "Vpx".to_string(),
            species: "android".to_string(),
            core_identity: "An archivist unit.".to_string(),
            core_personality: Vec::new(),
            core_principles: Vec::new(),
            role_anchors: Vec::new(),
        },
        cold_start: Some(ColdStart {
            enabled: true,
            relationship_premise: Some("Old acquaintance.".to_string()),
            first_meeting_context: None,
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: ExpiryPolicy::Custom {
                kind: "after_scene".to_string(),
                params: None,
            },
        }),
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    };

    let out = project_character(&card, &active_ctx());
    assert!(out.scope.cold_start_projection.is_none());
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].subject, DiagnosticSubject::ColdStart);
    assert_eq!(
        out.diagnostics[0].reason,
        UnresolvedReason::UnsupportedPolicy
    );

    // The rest of the scope composes fine (conversation continues).
    let ri = assemble(EMPTY, out.scope);
    let paths: Vec<String> = ordered(&ri)
        .expect("no conflict")
        .into_iter()
        .map(|n| n.path)
        .collect();
    assert!(paths.iter().any(|p| p == "character.character_core"));
    assert!(paths.iter().any(|p| p == "user.current_user_input"));
    assert!(!paths.iter().any(|p| p == "character.cold_start"));
}
