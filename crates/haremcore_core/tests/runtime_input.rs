//! B1 integration tests: parse the RuntimeInput Scope skeleton from fixtures,
//! verify roundtrip stability, golden the annotated-node metadata, and prove
//! reserved scopes deserialize as present-but-empty placeholders (never faked).
//!
//! NO U-shape ordering / Composer rendering is tested here (that is B3).

use haremcore_core::axes::{Compressibility, Priority};
use haremcore_core::scope::CurrentUserInput;
use haremcore_core::RuntimeInput;

const MINIMAL: &str = include_str!("fixtures/minimal_runtime_input.json");
const PLACEHOLDERS: &str = include_str!("fixtures/runtime_input_with_empty_placeholders.json");
const GOLDEN_AXES: &str = include_str!("golden/minimal_axis_report.txt");

fn parse(src: &str) -> RuntimeInput {
    serde_json::from_str(src).expect("fixture must parse")
}

fn roundtrip(src: &str) {
    let ri = parse(src);
    let serialized = serde_json::to_string(&ri).expect("serialize");
    let reparsed: RuntimeInput = serde_json::from_str(&serialized).expect("reparse");
    assert_eq!(ri, reparsed);
}

#[test]
fn minimal_fixture_parses() {
    let ri = parse(MINIMAL);
    assert_eq!(ri.character.character_id, "char_0001");
    assert_eq!(ri.character.name, "Aya");
    assert_eq!(
        ri.user.current_user_input.text,
        "What do I usually like to drink?"
    );
    assert!(ri.world.is_some());
    assert_eq!(ri.character.character_memory_candidates.len(), 1);
    // absent optionals stay None — never faked
    assert!(ri.scene.is_none());
    assert!(ri.runtime.is_none());
    assert!(ri.character.character_state.is_none());
    assert!(ri.character.perception.is_none());
}

#[test]
fn minimal_roundtrips() {
    roundtrip(MINIMAL);
}

#[test]
fn minimal_axis_report_matches_golden() {
    let ri = parse(MINIMAL);
    let report = ri.axis_report().join("\n");
    assert_eq!(report.trim(), GOLDEN_AXES.trim());
}

#[test]
fn placeholders_are_reserved_not_faked() {
    let ri = parse(PLACEHOLDERS);
    // reserved scopes are present but empty — not fabricated content
    assert!(ri.scene.is_some());
    assert!(ri.runtime.is_some());
    assert!(ri.character.perception.is_some());
    // character_state present but its node is an empty placeholder
    assert!(ri.character.character_state.is_some());
    // minimal doc: no world / conversation / memory candidates invented
    assert!(ri.world.is_none());
    assert!(ri.conversation.is_none());
    assert!(ri.character.character_memory_candidates.is_empty());
}

#[test]
fn placeholders_roundtrip() {
    roundtrip(PLACEHOLDERS);
}

#[test]
fn current_user_input_axes_are_fixed_at_type_level() {
    let cui = CurrentUserInput::new("hi");
    assert_eq!(cui.compressibility(), Compressibility::Forbidden);
    assert_eq!(cui.priority(), Priority::Tail);
}
