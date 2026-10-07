//! Clearing must physically delete the row, otherwise restore reads back the old streak.
//!
//! Before the fix, `clear_field` only did `counts.remove()` (in-memory HashMap),
//! while `persist` only writes live entries — the old row stayed in the `divergence_counters` table.
//! The next `restore` would read back the old streak, making "clearing" exist in name only.
//!
//! This file verifies:
//! 1. `clear_field` returns the key that needs physical deletion
//! 2. After physical deletion, restore reads back 0
//! 3. After deletion, re-observation starts from 1

use dio_core::divergence::{DivergenceConfig, DivergenceCounter, DivergenceField};
use dio_core::session::CharacterId;

fn character(id: &str) -> CharacterId {
    CharacterId::new(id)
}

fn config(threshold: u32) -> DivergenceConfig {
    DivergenceConfig::new(threshold).expect("a positive threshold is required")
}

/// `clear_field` must return the cleared key so the caller can physically delete the DB row.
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

/// Simulates the old "in-memory clear + persist only writes live entries" behavior to verify the defect exists.
/// This test replicates the old code's behavior: clear_field only clears memory, does not delete DB rows.
#[test]
fn memory_only_clear_resurrects_the_old_streak() {
    // Simulate DB table
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // Old code: observe 5 times, persist writes to DB
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..5 {
        counter.observe(&painter, "core_personality", true);
    }
    // persist writes to DB
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&5)
    );

    // Old code: clear_field only clears memory, does not delete DB rows
    counter.clear_field(&painter, "core_personality");
    assert_eq!(counter.get(&painter, "core_personality"), 0);

    // persist only writes live entries (core_personality is not in entries at this point)
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // Defect: DB row still exists, restore reads back 5
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        Some(&5),
        "⭐ 这就是缺陷：内存清了，DB 行还在，restore 读回 5"
    );
}

/// After physical deletion, restore must read back 0.
#[test]
fn physical_delete_survives_restore() {
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // observe 5 times, persist writes to DB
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

    // After fix: clear_field returns key, caller physically deletes DB row
    let (ch, key) = counter.clear_field(&painter, "core_personality");
    db.remove(&(ch, key));

    // persist only writes live entries
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // After physical deletion, restore must be 0
    assert_eq!(
        db.get(&(painter.clone(), "core_personality".to_string())),
        None,
        "⭐ 物理删行后 restore 必须是 0"
    );
}

/// After deletion, re-observation must start from 1, not continue from the old streak.
#[test]
fn delete_then_reobserve_restarts_from_one() {
    let mut db: std::collections::HashMap<(CharacterId, String), u32> =
        std::collections::HashMap::new();

    let painter = character("char_00000101");

    // observe 5 times, persist writes to DB
    let mut counter = DivergenceCounter::new(config(50));
    for _ in 0..5 {
        counter.observe(&painter, "core_personality", true);
    }
    for (ch, field, count) in counter.entries() {
        db.insert((ch.clone(), field.to_string()), count);
    }

    // Physical deletion
    let (ch, key) = counter.clear_field(&painter, "core_personality");
    db.remove(&(ch, key));

    // After the character modifies this field, observe once in the next round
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

/// `clear_field` also returns correct keys for `EmotionalState` and `RelationshipState`.
#[test]
fn clear_field_returns_correct_keys_for_all_field_types() {
    let mut counter = DivergenceCounter::new(config(50));
    let painter = character("char_00000101");

    // Test all 6 observed fields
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
