//! B3b integration tests: RuntimeInput -> provider-neutral RenderedInput
//! (A2 Step 5 no-op + Step 6 identity render).
//!
//! B3b consumes the B3a ordered node list only: 1 RenderNode -> 1 segment, order
//! preserved, current_user_input its own verbatim segment. NO real compression,
//! NO provider adapter, NO prompt blob. Golden uses JSON pretty serialization so
//! leading/trailing spaces in current_user_input survive round-tripping.

use haremcore_core::composer::ordered;
use haremcore_core::render::{rendered, rendered_from_ordered};
use haremcore_core::{RenderedInput, RuntimeInput};

const MINIMAL: &str = include_str!("fixtures/composer_minimal_single_character.json");
const EMPTY: &str = include_str!("fixtures/composer_with_empty_placeholders.json");

const GOLDEN_MINIMAL: &str = include_str!("golden/rendered_minimal.json");
const GOLDEN_EMPTY: &str = include_str!("golden/rendered_empty.json");

fn parse(src: &str) -> RuntimeInput {
    serde_json::from_str(src).expect("fixture must parse")
}

fn pretty(ri: &RuntimeInput) -> String {
    let out = rendered(ri).expect("no ordering conflict");
    serde_json::to_string_pretty(&out).expect("serialize")
}

#[test]
fn minimal_rendered_matches_golden() {
    let ri = parse(MINIMAL);
    assert_eq!(pretty(&ri).trim(), GOLDEN_MINIMAL.trim());
}

#[test]
fn empty_rendered_matches_golden() {
    let ri = parse(EMPTY);
    assert_eq!(pretty(&ri).trim(), GOLDEN_EMPTY.trim());
}

#[test]
fn current_user_input_segment_text_is_verbatim() {
    // Identity passthrough: Chinese, punctuation, and leading/trailing spaces are
    // preserved byte-for-byte — no trim, no normalization, no rewrite.
    let verbatim = "  你今天……还好吗？  ";
    let ri = parse(MINIMAL);
    let out = rendered(&ri).expect("no conflict");
    let seg = out
        .segments
        .iter()
        .find(|s| s.label == "user.current_user_input")
        .expect("current_user_input segment present");
    assert_eq!(seg.text, verbatim);
}

#[test]
fn current_user_input_is_own_segment() {
    // It must be a standalone segment, never merged into another blob.
    let ri = parse(MINIMAL);
    let out = rendered(&ri).expect("no conflict");
    let count = out
        .segments
        .iter()
        .filter(|s| s.label == "user.current_user_input")
        .count();
    assert_eq!(count, 1);
    let seg = out
        .segments
        .iter()
        .find(|s| s.label == "user.current_user_input")
        .unwrap();
    // Its text is exactly the user input, not concatenated with neighbours.
    assert_eq!(seg.text, ri.user.current_user_input.text);
}

#[test]
fn segment_order_matches_ordered_nodes() {
    // Segment order must equal the B3a ordered node order exactly.
    let ri = parse(MINIMAL);
    let node_paths: Vec<String> = ordered(&ri)
        .expect("no conflict")
        .into_iter()
        .map(|n| n.path)
        .collect();
    let seg_labels: Vec<String> = rendered(&ri)
        .expect("no conflict")
        .segments
        .into_iter()
        .map(|s| s.label)
        .collect();
    assert_eq!(seg_labels, node_paths);
}

#[test]
fn labels_equal_render_node_paths() {
    // Every segment.label is sourced from a RenderNode.path.
    let ri = parse(MINIMAL);
    let nodes = ordered(&ri).expect("no conflict");
    let out = rendered_from_ordered(&nodes);
    for (seg, node) in out.segments.iter().zip(nodes.iter()) {
        assert_eq!(seg.label, node.path);
        assert_eq!(seg.text, node.text);
    }
    assert_eq!(out.segments.len(), nodes.len());
}

#[test]
fn rendering_is_deterministic() {
    let ri = parse(MINIMAL);
    assert_eq!(rendered(&ri).unwrap(), rendered(&ri).unwrap());
}

#[test]
fn rendered_input_roundtrips() {
    let ri = parse(MINIMAL);
    let out = rendered(&ri).expect("no conflict");
    let serialized = serde_json::to_string(&out).expect("serialize");
    let reparsed: RenderedInput = serde_json::from_str(&serialized).expect("reparse");
    assert_eq!(out, reparsed);
}
