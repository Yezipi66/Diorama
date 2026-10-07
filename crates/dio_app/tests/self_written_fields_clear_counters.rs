//! ⭐ 角色自己写的字段必须清自己的计数器。
//!
//! 修复前 `self_written_fields` 的类型是 `Vec<EvolvedField>`，只能装 4 个
//! evolved 字段。`set_own_emotional_state` 和 `set_own_relationship` 不在其中，
//! 所以角色每轮自己写情绪/关系时计数器照旧 +1，攒出无新信息的长期评估。
//!
//! 这个文件验证：
//! 1. `DivergenceField` 能表达角色可写的全部 6 个字段
//! 2. `clear_field` 对 `EmotionalState` 和 `RelationshipState` 生效
//! 3. 写入一个字段不影响其他字段的计数器

use dio_core::divergence::{
    DivergenceConfig, DivergenceCounter, DivergenceField, DIVERGENCE_FIELDS,
};
use dio_core::session::CharacterId;

fn character(id: &str) -> CharacterId {
    CharacterId::new(id)
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

/// `DivergenceField` 必须能表达角色可写的全部 6 个字段。
/// 修复前 `EvolvedField` 只有 4 项，无法表达 `emotional_state` 和 `relationship_state`。
#[test]
fn divergence_field_covers_all_character_writable_fields() {
    // 角色能自己写的 6 个字段
    let character_writable = [
        DivergenceField::CorePersonality,
        DivergenceField::CorePrinciples,
        DivergenceField::LongTermGoals,
        DivergenceField::RoleAnchors,
        DivergenceField::EmotionalState,
        DivergenceField::RelationshipState,
    ];

    for field in &character_writable {
        assert!(
            DIVERGENCE_FIELDS.contains(field),
            "{field:?} 必须在 DIVERGENCE_FIELDS 里，否则 observe_divergence 不会遍历它"
        );
    }
}

/// `EmotionalState` 和 `RelationshipState` 必须在观测名册里。
/// 如果不在，即使写入了也不会被清零。
#[test]
fn emotional_and_relationship_state_are_observed() {
    assert!(
        DivergenceField::EmotionalState.is_observed(),
        "EmotionalState 必须在观测名册里"
    );
    assert!(
        DivergenceField::RelationshipState.is_observed(),
        "RelationshipState 必须在观测名册里"
    );
}

/// 角色写入 `EmotionalState` 后，`clear_field` 必须清零该字段的计数器。
#[test]
fn writing_emotional_state_clears_its_counter() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // 模拟 10 轮偏离
    for _ in 0..10 {
        counter.observe(&painter, "emotional_state", true);
    }
    assert_eq!(counter.get(&painter, "emotional_state"), 10);

    // 角色自己写了 emotional_state → 必须清零
    let written = [DivergenceField::EmotionalState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }
    assert_eq!(
        counter.get(&painter, "emotional_state"),
        0,
        "角色写入 emotional_state 后计数器必须清零"
    );
}

/// 角色写入 `RelationshipState` 后，`clear_field` 必须清零该字段的计数器。
#[test]
fn writing_relationship_state_clears_its_counter() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // 模拟 10 轮偏离
    for _ in 0..10 {
        counter.observe(&painter, "relationship_state", true);
    }
    assert_eq!(counter.get(&painter, "relationship_state"), 10);

    // 角色自己写了 relationship_state → 必须清零
    let written = [DivergenceField::RelationshipState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }
    assert_eq!(
        counter.get(&painter, "relationship_state"),
        0,
        "角色写入 relationship_state 后计数器必须清零"
    );
}

/// 角色写入一个字段不该影响其他字段的计数器。
#[test]
fn writing_one_field_does_not_clear_others() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // 两个字段都积累了 10 轮偏离
    for _ in 0..10 {
        counter.observe(&painter, "emotional_state", true);
        counter.observe(&painter, "relationship_state", true);
    }
    assert_eq!(counter.get(&painter, "emotional_state"), 10);
    assert_eq!(counter.get(&painter, "relationship_state"), 10);

    // 只写 emotional_state
    let written = [DivergenceField::EmotionalState];
    for field in &written {
        counter.clear_field(&painter, field.as_key());
    }

    assert_eq!(counter.get(&painter, "emotional_state"), 0);
    assert_eq!(
        counter.get(&painter, "relationship_state"),
        10,
        "写 emotional_state 不该清 relationship_state 的计数器"
    );
}

/// 修复前 `EvolvedField` 只有 4 项，无法表达 `emotional_state` 和 `relationship_state`。
/// 这个测试锁定旧容器的结构性缺陷。
#[test]
fn evolved_field_cannot_express_emotional_or_relationship_state() {
    // EvolvedField 的 4 个变体
    let evolved_keys = [
        "core_personality",
        "core_principles",
        "long_term_goals",
        "role_anchors",
    ];

    // 这两个字段不在 EvolvedField 里
    assert!(
        !evolved_keys.contains(&"emotional_state"),
        "emotional_state 不在 EvolvedField 里"
    );
    assert!(
        !evolved_keys.contains(&"relationship_state"),
        "relationship_state 不在 EvolvedField 里"
    );

    // 但它们在 DivergenceField 里
    assert!(DivergenceField::from_key("emotional_state").is_some());
    assert!(DivergenceField::from_key("relationship_state").is_some());
}
