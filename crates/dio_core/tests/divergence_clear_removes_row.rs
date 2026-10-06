//! ⭐ 清零必须物理删行，否则 restore 会读回旧 streak。
//!
//! 修复前 `clear_field` 只做 `counts.remove()`（内存 HashMap），
//! 而 `persist` 只写活条目——旧行留在 `divergence_counters` 表里。
//! 下次 `restore` 又读回旧 streak，"清零"名存实亡。
//!
//! 这个文件验证：
//! 1. `clear_field` 返回需要物理删除的键
//! 2. 物理删除后 restore 读回 0
//! 3. 删除后重新观察从 1 开始

use dio_core::divergence::{DivergenceConfig, DivergenceCounter, DivergenceField};
use dio_core::session::CharacterId;

fn character(id: &str) -> CharacterId {
    CharacterId::new(id)
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

/// `clear_field` 必须返回被清除的键，让调用方可以物理删除 DB 行。
#[test]
fn clear_field_returns_the_cleared_key() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    counter.observe(&painter, "relationship_state", true);
    assert_eq!(counter.get(&painter, "relationship_state"), 1);

    let (ch, key) = counter.clear_field(&painter, "relationship_state");
    assert_eq!(ch, painter);
    assert_eq!(key, "relationship_state");
    assert_eq!(counter.get(&painter, "relationship_state"), 0);
}

/// 模拟"内存清零 + persist 只写活条目"的旧行为，验证缺陷存在。
/// 这个测试复刻了旧代码的行为：clear_field 只清内存，不删 DB 行。
#[test]
fn memory_only_clear_resurrects_the_old_streak() {
    // 模拟 DB 表
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // 旧代码：observe 5 次，persist 写入 DB
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..5 {
        counter.observe(&painter, "core_personality", true);
    }
    // persist 写入 DB
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&5)
    );

    // 旧代码：clear_field 只清内存，不删 DB 行
    counter.clear_field(&painter, "core_personality");
    assert_eq!(counter.get(&painter, "core_personality"), 0);

    // persist 只写活条目（此时 core_personality 不在 entries 里）
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // ⭐ 缺陷：DB 行还在，restore 读回 5
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&5),
        "⭐ 这就是缺陷：内存清了，DB 行还在，restore 读回 5"
    );
}

/// 物理删除后 restore 必须读回 0。
#[test]
fn physical_delete_survives_restore() {
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // observe 5 次，persist 写入 DB
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..5 {
        counter.observe(&painter, "core_personality", true);
    }
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&5)
    );

    // ⭐ 修复后：clear_field 返回键，调用方物理删除 DB 行
    let (ch, key) = counter.clear_field(&painter, "core_personality");
    db.remove(&(ch, key));

    // persist 只写活条目
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // ⭐ 物理删除后 restore 必须是 0
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        None,
        "⭐ 物理删行后 restore 必须是 0"
    );
}

/// 删除后重新观察必须从 1 开始，不是从旧 streak 续上。
#[test]
fn delete_then_reobserve_restarts_from_one() {
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // observe 5 次，persist 写入 DB
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..5 {
        counter.observe(&painter, "core_personality", true);
    }
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // 物理删除
    let (ch, key) = counter.clear_field(&painter, "core_personality");
    db.remove(&(ch, key));

    // 角色修改该字段后，下一轮 observe 一次
    counter.observe(&painter, "core_personality", true);
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&1),
        "⭐ 从 1 重新开始，不是从 6"
    );
}

/// `clear_field` 对 `EmotionalState` 和 `RelationshipState` 也返回正确的键。
#[test]
fn clear_field_returns_correct_keys_for_all_field_types() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // 测试所有 6 个观测字段
    let fields = [
        ("core_personality", DivergenceField::CorePersonality),
        ("core_principles", DivergenceField::CorePrinciples),
        ("role_anchors", DivergenceField::RoleAnchors),
        ("long_term_goals", DivergenceField::LongTermGoals),
        ("relationship_state", DivergenceField::RelationshipState),
        ("emotional_state", DivergenceField::EmotionalState),
    ];

    for (key, _field) in &fields {
        counter.observe(&painter, key, true);
        assert_eq!(counter.get(&painter, key), 1);

        let (ch, returned_key) = counter.clear_field(&painter, key);
        assert_eq!(ch, painter);
        assert_eq!(&returned_key, key);
        assert_eq!(counter.get(&painter, key), 0);
    }
}
