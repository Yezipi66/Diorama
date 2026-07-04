//! B3a integration tests: RuntimeInput → effective annotation table +
//! deterministic U-shaped ordered node list (A2 Step 3 + Step 4).
//!
//! NO rendering, NO compression/budget/truncation, NO provider output is tested
//! here (that is B3b+). Effective annotation comes only from the static table;
//! a conflicting carried annotation must fail fast.

use haremcore_core::composer::{annotation_table, ordered, ordered_lines, ComposeError};
use haremcore_core::RuntimeInput;

const MINIMAL: &str = include_str!("fixtures/composer_minimal_single_character.json");
const EMPTY: &str = include_str!("fixtures/composer_with_empty_placeholders.json");

const GOLDEN_MIN_ANNOTATION: &str = include_str!("golden/composer_minimal.annotation.txt");
const GOLDEN_MIN_ORDERED: &str = include_str!("golden/composer_minimal.ordered.txt");
const GOLDEN_EMPTY_ANNOTATION: &str = include_str!("golden/composer_empty.annotation.txt");
const GOLDEN_EMPTY_ORDERED: &str = include_str!("golden/composer_empty.ordered.txt");

fn parse(src: &str) -> RuntimeInput {
    serde_json::from_str(src).expect("fixture must parse")
}

#[test]
fn minimal_fixture_parses_with_generation_policy() {
    let ri = parse(MINIMAL);
    let gp = ri.generation_policy.expect("generation_policy present");
    assert_eq!(gp.node.text, "Keep replies under 200 words; stay in-scene.");
}

#[test]
fn minimal_annotation_matches_golden() {
    let ri = parse(MINIMAL);
    let table = annotation_table(&ri).expect("no conflict").join("\n");
    assert_eq!(table.trim(), GOLDEN_MIN_ANNOTATION.trim());
}

#[test]
fn minimal_ordered_matches_golden() {
    let ri = parse(MINIMAL);
    let list = ordered_lines(&ri).expect("no conflict").join("\n");
    assert_eq!(list.trim(), GOLDEN_MIN_ORDERED.trim());
}

#[test]
fn empty_annotation_matches_golden() {
    let ri = parse(EMPTY);
    let table = annotation_table(&ri).expect("no conflict").join("\n");
    assert_eq!(table.trim(), GOLDEN_EMPTY_ANNOTATION.trim());
}

#[test]
fn empty_ordered_matches_golden() {
    let ri = parse(EMPTY);
    let list = ordered_lines(&ri).expect("no conflict").join("\n");
    assert_eq!(list.trim(), GOLDEN_EMPTY_ORDERED.trim());
}

#[test]
fn empty_and_reserved_placeholders_are_skipped() {
    // None optionals AND present-but-empty placeholders must not render (JI-8).
    let ri = parse(EMPTY);
    let paths: Vec<String> = ordered(&ri)
        .expect("no conflict")
        .into_iter()
        .map(|n| n.path)
        .collect();
    for reserved in [
        "character_state",
        "perception",
        "scene",
        "runtime",
        "cold_start",
        "memory_candidates",
    ] {
        assert!(
            !paths.iter().any(|p| p.contains(reserved)),
            "reserved/empty node '{reserved}' must be skipped, got {paths:?}"
        );
    }
    // ...but real content is still present and never dropped.
    assert!(paths.iter().any(|p| p == "character.character_core"));
    assert!(paths.iter().any(|p| p == "user.current_user_input"));
}

#[test]
fn current_user_input_is_included_at_tail() {
    // The U-shape tail must always carry current_user_input (never dropped).
    let ri = parse(MINIMAL);
    let nodes = ordered(&ri).expect("no conflict");
    let cui = nodes
        .iter()
        .find(|n| n.path == "user.current_user_input")
        .expect("current_user_input present");
    assert_eq!(cui.sort_key.slot, 150);
    assert_eq!(cui.priority, haremcore_core::Priority::Tail);
    assert_eq!(
        cui.compressibility,
        haremcore_core::Compressibility::Forbidden
    );
}

#[test]
fn current_user_input_text_is_copied_verbatim() {
    // Flatten-stage invariant (NOT a provider-render test): the text is copied
    // byte-for-byte — Chinese, punctuation and leading/trailing spaces preserved;
    // no trim, no whitespace normalization, no rewrite.
    let verbatim = "  你今天……还好吗？  ";
    let ri = parse(MINIMAL);
    let nodes = ordered(&ri).expect("no conflict");
    let cui = nodes
        .iter()
        .find(|n| n.path == "user.current_user_input")
        .expect("current_user_input present");
    assert_eq!(cui.text, verbatim);
    assert_eq!(ri.user.current_user_input.text, verbatim);
}

#[test]
fn ordering_is_deterministic() {
    let ri = parse(MINIMAL);
    assert_eq!(ordered(&ri).unwrap(), ordered(&ri).unwrap());
}

#[test]
fn conflicting_annotation_fails_fast() {
    // handshake_protocol carries HeadP1, but the static table demands HeadP0.
    // The Composer must NOT silently trust the input — it must fail fast.
    let conflicting = r#"{
        "system": {
            "handshake_protocol": { "node": "x", "priority": "HeadP1", "compressibility": "Forbidden" },
            "rp_system_contract": { "node": "x", "priority": "HeadP0", "compressibility": "Low" },
            "response_policy": { "node": "x", "priority": "HeadP1", "compressibility": "Low" },
            "output_format_contract": { "node": "x", "priority": "HeadP1", "compressibility": "Forbidden" }
        },
        "character": {
            "character_id": "c",
            "name": "n",
            "character_core": { "node": { "summary": "s" }, "priority": "HeadP2", "compressibility": "Low" }
        },
        "user": { "current_user_input": { "text": "hi" } }
    }"#;
    let ri = parse(conflicting);
    match ordered(&ri) {
        Err(ComposeError::AnnotationConflict { path, .. }) => {
            assert_eq!(path, "system.handshake_protocol");
        }
        other => panic!("expected AnnotationConflict, got {other:?}"),
    }
}
