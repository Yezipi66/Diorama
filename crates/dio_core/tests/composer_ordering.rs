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
        dio_core::Priority::Middle,
        dio_core::Compressibility::Low,
    ));
    let nodes = ordered(&ri).expect("no conflict");
    let state = nodes
        .iter()
        .find(|n| n.path == "character.character_state")
        .expect("the state renders");
    assert_eq!(state.sort_key.slot, 115);
    assert!(state.text.contains("受伤"), "{}", state.text);
    assert!(state.text.contains("r/z/s"), "{}", state.text);

    // The state sits after the conversation window and before memory: a body
    // fact the character must act on still outranks a remembered one, but a
    // state change no longer invalidates the history's prefix cache.
    let slots: Vec<u16> = nodes.iter().map(|n| n.sort_key.slot).collect();
    let core_at = slots.iter().position(|s| *s == 60).expect("core");
    let state_at = slots.iter().position(|s| *s == 115).expect("state");
    assert!(core_at < state_at, "{slots:?}");
    assert!(
        slots[..state_at].iter().all(|s| *s < 115)
            && slots[state_at + 1..].iter().all(|s| *s > 115),
        "{slots:?}"
    );
}

/// An all-default state lowers to nothing, so the region is skipped rather than
/// rendered as a bare "Health: 正常" heading for a character nobody has
/// reported on.
#[test]
fn an_all_default_character_state_is_skipped() {
    let mut ri = parse(MINIMAL);
    ri.character.character_state = Some(dio_core::axes::Annotated::new(
        dio_core::CharacterState::default(),
        dio_core::Priority::Middle,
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
        dio_core::Priority::Middle,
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

/// 工具清单在表上有一行，而且排在 `generation_policy`(170) 之后 —— 「清单
/// 压轴」以前只由 chat.rs 的拼接位置决定，现在是声明出来的。它不进
/// `axis_report`（那是 B1 冻结接口，golden 不许变），带错的轴是一个硬错误。
#[test]
fn the_tool_list_is_a_row_on_the_table_after_the_generation_policy() {
    let mut ri = parse(MINIMAL);
    ri.tools = Some(dio_core::axes::Annotated::new(
        dio_core::runtime_input::ToolInventory {
            text: "## 可用工具\n- **get_own_card**: 读取你自己的角色卡".to_owned(),
        },
        dio_core::Priority::Tail,
        dio_core::Compressibility::Forbidden,
    ));

    let lines = ordered_lines(&ri).expect("no conflict");
    let at = lines
        .iter()
        .position(|l| l.ends_with("tools.available"))
        .expect("the tool list has a row");
    let policy_at = lines
        .iter()
        .position(|l| l.ends_with("generation_policy"))
        .expect("the generation policy has a row");
    assert!(policy_at < at, "{lines:?}");
    assert_eq!(at, lines.len() - 1, "the list closes the prompt: {lines:?}");

    let table = annotation_table(&ri).expect("no conflict");
    assert_eq!(
        table.last().expect("a last row"),
        "tools.available | Tail | Forbidden"
    );

    assert!(
        !ri.axis_report()
            .iter()
            .any(|l| l.contains("tools.available")),
        "the frozen B1 report does not gain the tool row: {:?}",
        ri.axis_report()
    );

    ri.tools = Some(dio_core::axes::Annotated::new(
        dio_core::runtime_input::ToolInventory {
            text: "a list nobody may summarise".to_owned(),
        },
        dio_core::Priority::Middle,
        dio_core::Compressibility::Compressible,
    ));
    assert!(
        matches!(ordered(&ri), Err(ComposeError::AnnotationConflict { .. })),
        "a tool list carrying axes that are not the table's is a conflict, not a warning"
    );
}

/// 开口前自查（185）排在清单（180）之后，是表上的最后一行。它讲的不是「有
/// 哪些工具」，而是「你即将说出口的那句话」，所以要挨着生成位收尾。以前这
/// 一段由 app 层手工 append —— 位置没有地方声明，而清单进表后它被默默挤到
/// 了清单后面。
#[test]
fn the_self_check_closes_the_table_after_the_tool_list() {
    let mut ri = parse(MINIMAL);
    ri.tools = Some(dio_core::axes::Annotated::new(
        dio_core::runtime_input::ToolInventory {
            text: "## 可用工具\n- **get_own_card**: 读取你自己的角色卡".to_owned(),
        },
        dio_core::Priority::Tail,
        dio_core::Compressibility::Forbidden,
    ));
    ri.self_check = Some(dio_core::axes::Annotated::new(
        dio_core::runtime_input::PreSpeechSelfCheck {
            text: "在开口之前，先对照刚发生的事确认一下自己。".to_owned(),
        },
        dio_core::Priority::Tail,
        dio_core::Compressibility::Forbidden,
    ));

    let lines = ordered_lines(&ri).expect("no conflict");
    let tools_at = lines
        .iter()
        .position(|l| l.ends_with("tools.available"))
        .expect("the tool list has a row");
    let check_at = lines
        .iter()
        .position(|l| l.ends_with("character.pre_speech_self_check"))
        .expect("the self-check has a row");
    assert!(tools_at < check_at, "{lines:?}");
    assert_eq!(
        check_at,
        lines.len() - 1,
        "the ask about the utterance closes the prompt: {lines:?}"
    );

    let table = annotation_table(&ri).expect("no conflict");
    assert_eq!(
        table.last().expect("a last row"),
        "character.pre_speech_self_check | Tail | Forbidden"
    );
    assert!(
        !ri.axis_report()
            .iter()
            .any(|l| l.contains("pre_speech_self_check")),
        "the frozen B1 report does not gain the self-check row: {:?}",
        ri.axis_report()
    );

    //  自检只在同台有人时出现，缺席时它不能留下空行 —— 清单仍是最后一行。
    ri.self_check = None;
    let lines = ordered_lines(&ri).expect("no conflict");
    assert!(
        lines
            .last()
            .expect("a last line")
            .ends_with("tools.available"),
        "no company, no self-check: {lines:?}"
    );

    ri.self_check = Some(dio_core::axes::Annotated::new(
        dio_core::runtime_input::PreSpeechSelfCheck {
            text: "a sentence nobody may rewrite".to_owned(),
        },
        dio_core::Priority::Middle,
        dio_core::Compressibility::Summarizable,
    ));
    assert!(
        matches!(ordered(&ri), Err(ComposeError::AnnotationConflict { .. })),
        "a self-check carrying axes that are not the table's is a conflict"
    );
}
