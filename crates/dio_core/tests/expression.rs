//! Standard expression parsing and card-image fallback tests.

use dio_core::expression::{
    emotional_state_image_ref, expression_image_ref, parse_emotional_state, EmotionImageMap,
    StandardExpression, STANDARD_EXPRESSION_LABELS,
};

#[test]
fn all_28_standard_labels_parse_and_have_chinese_names() {
    assert_eq!(STANDARD_EXPRESSION_LABELS.len(), 28);
    assert_eq!(StandardExpression::ALL.len(), 28);

    for (expression, expected_label) in StandardExpression::ALL
        .into_iter()
        .zip(STANDARD_EXPRESSION_LABELS)
    {
        assert_eq!(expression.as_str(), expected_label);
        assert_eq!(StandardExpression::parse_label(expected_label), Some(expression));
        assert_eq!(parse_emotional_state(expected_label), expression);
        assert!(!expression.chinese_name().is_empty());
    }
}

#[test]
fn ascii_and_chinese_colons_keep_only_the_standard_label_for_images() {
    assert_eq!(
        parse_emotional_state("joy: 终于又见到你了"),
        StandardExpression::Joy
    );
    assert_eq!(
        parse_emotional_state("relief：还好赶上了"),
        StandardExpression::Relief
    );
    assert_eq!(
        parse_emotional_state("  anger  ：  补充里：还有冒号"),
        StandardExpression::Anger
    );
    assert_eq!(
        parse_emotional_state("neutral: calm, but watchful"),
        StandardExpression::Neutral
    );
}

#[test]
fn unknown_blank_and_unparseable_text_fall_back_to_neutral() {
    for state in [
        "",
        "   ",
        "隐忍",
        "joyful",
        "joyful: 自由文本仍由运行时原样保存",
        ": joy",
        "：",
        "not-an-expression: anything",
    ] {
        assert_eq!(
            parse_emotional_state(state),
            StandardExpression::Neutral,
            "state must select neutral: {state:?}"
        );
    }
}

#[test]
fn image_lookup_uses_specific_then_neutral_then_none() {
    let mut refs = EmotionImageMap::new();
    refs.insert("neutral".into(), "assets/neutral.png".into());
    refs.insert("joy".into(), "assets/joy.png".into());

    assert_eq!(
        expression_image_ref(StandardExpression::Joy, &refs),
        Some("assets/joy.png")
    );
    assert_eq!(
        expression_image_ref(StandardExpression::Sadness, &refs),
        Some("assets/neutral.png")
    );
    assert_eq!(
        emotional_state_image_ref("unknown free text", &refs),
        Some("assets/neutral.png")
    );

    refs.remove("joy");
    assert_eq!(
        expression_image_ref(StandardExpression::Joy, &refs),
        Some("assets/neutral.png")
    );

    refs.remove("neutral");
    assert_eq!(expression_image_ref(StandardExpression::Joy, &refs), None);
    assert_eq!(emotional_state_image_ref("", &refs), None);
}

#[test]
fn blank_image_references_are_unconfigured_and_unknown_keys_are_not_selected() {
    let mut refs = EmotionImageMap::new();
    refs.insert("joy".into(), "  ".into());
    refs.insert("neutral".into(), "assets/neutral.png".into());
    refs.insert("joyful".into(), "assets/not-a-standard-label.png".into());

    assert_eq!(
        expression_image_ref(StandardExpression::Joy, &refs),
        Some("assets/neutral.png")
    );

    refs.insert("neutral".into(), String::new());
    assert_eq!(expression_image_ref(StandardExpression::Joy, &refs), None);
}
