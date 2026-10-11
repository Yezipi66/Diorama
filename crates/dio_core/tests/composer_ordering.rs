//! B3a integration tests: RuntimeInput → effective annotation table +
//! deterministic U-shaped ordered node list (A2 Step 3 + Step 4).
//!
//! NO rendering, NO compression/budget/truncation, NO provider output is tested
//! here (that is B3b+). Effective annotation comes only from the static table;
//! a conflicting carried annotation must fail fast.

use dio_core::composer::{annotation_table, ordered, ordered_lines, ComposeError};
use dio_core::RuntimeInput;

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

// ---------------------------------------------------------------------------
// Debt-2 phase 4: the two character regions are independent slots.
// ---------------------------------------------------------------------------

/// An absent long-term model is expressed as absence, not as an empty string.
/// The difference is not cosmetic: an empty summary reaching the model reads as
/// "this character has no identity", which is a different claim from "you have
/// not been told its identity yet".
#[test]
fn an_absent_character_core_produces_no_node() {
    let mut ri = parse(MINIMAL);
    ri.character.character_core = None;
    let nodes = ordered(&ri).expect("no conflict");
    assert!(
        !nodes.iter().any(|n| n.path == "character.character_core"),
        "a withheld card must not render an empty core node"
    );
    // Everything else is untouched: withholding the card is not a broken input.
    assert!(nodes.iter().any(|n| n.path == "user.current_user_input"));
}

#[test]
fn a_real_character_state_renders_its_own_slot() {
    let mut ri = parse(MINIMAL);
    ri.character.character_state = Some(dio_core::axes::Annotated::new(
        dio_core::CharacterState::new(
            dio_core::session::position::HealthStatus::Injured,
            Some(dio_core::session::position::CharacterPosition::new(
                "r", "z", "s",
            )),
        ),
        dio_core::Priority::HeadP2,
        dio_core::Compressibility::Low,
    ));
    let nodes = ordered(&ri).expect("no conflict");
    let state = nodes
        .iter()
        .find(|n| n.path == "character.character_state")
        .expect("the state renders");
    assert_eq!(state.sort_key.slot, 70);
    assert!(state.text.contains("受伤"), "{}", state.text);
    assert!(state.text.contains("r/z/s"), "{}", state.text);

    // The state sits between the long-term model and memory: a body fact the
    // character must act on outranks a remembered one.
    let slots: Vec<u16> = nodes.iter().map(|n| n.sort_key.slot).collect();
    let core_at = slots.iter().position(|s| *s == 60).expect("core");
    let state_at = slots.iter().position(|s| *s == 70).expect("state");
    assert!(core_at < state_at, "{slots:?}");
}

/// An all-default state lowers to nothing, so the region is skipped rather than
/// rendered as a bare "Health: 正常" heading for a character nobody has
/// reported on.
#[test]
fn an_all_default_character_state_is_skipped() {
    let mut ri = parse(MINIMAL);
    ri.character.character_state = Some(dio_core::axes::Annotated::new(
        dio_core::CharacterState::default(),
        dio_core::Priority::HeadP2,
        dio_core::Compressibility::Low,
    ));
    let paths: Vec<String> = ordered(&ri)
        .expect("no conflict")
        .into_iter()
        .map(|n| n.path)
        .collect();
    assert!(
        !paths.iter().any(|p| p == "character.character_state"),
        "an empty state must not enter ordering: {paths:?}"
    );
}

/// The state region is the owner's own record. It renders the reader's own
/// relationship rows and nothing else — no other character's state, and no
/// other character's opinion of the reader.
#[test]
fn the_state_region_renders_only_the_readers_own_rows() {
    let me = dio_core::CharacterId::new("char_00000101");
    let other = dio_core::CharacterId::new("char_00000102");
    let mut state =
        dio_core::CharacterState::new(dio_core::session::position::HealthStatus::Normal, None);
    state.set_relationship(dio_core::DirectedRelationship::new(
        me.clone(),
        other.clone(),
        "并肩同行",
    ));
    // An inbound row is not representable in this struct, and the renderer has
    // no second list to read one from.
    assert_eq!(state.relationships.len(), 1);
    assert_eq!(state.relationship_toward(&me), None);

    let mut ri = parse(MINIMAL);
    ri.character.character_state = Some(dio_core::axes::Annotated::new(
        state,
        dio_core::Priority::HeadP2,
        dio_core::Compressibility::Low,
    ));
    let nodes = ordered(&ri).expect("no conflict");
    let text = &nodes
        .iter()
        .find(|n| n.path == "character.character_state")
        .expect("state renders")
        .text;
    assert!(text.contains("并肩同行"), "{text}");
    assert_eq!(
        text.matches("char_00000102").count(),
        1,
        "only the owner's own row toward the target may appear: {text}"
    );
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
    assert_eq!(cui.priority, dio_core::Priority::Tail);
    assert_eq!(cui.compressibility, dio_core::Compressibility::Forbidden);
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
            "character_id": "char_00000103",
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
