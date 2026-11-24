//! Tests for tool_calls persistence in the SQLite transcript store.
//!
//! Verifies that tool call metadata written to the `turns` table is correctly
//! read back, and that the v19→v20 schema migration works on real databases.

use dio_core::memory::SourceType;
use dio_core::session::CharacterId;
use dio_core::transcript::{NewTurn, ToolCallMeta, TranscriptStore};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use rusqlite::Connection;

fn character() -> CharacterId {
    CharacterId::new("char_00000101")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn tool_call_meta(
    name: &str,
    args: serde_json::Value,
    result: &str,
    success: bool,
) -> ToolCallMeta {
    ToolCallMeta {
        name: name.to_owned(),
        arguments: args,
        result: result.to_owned(),
        success,
    }
}

#[test]
fn tool_calls_round_trip_through_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    // Write a turn with tool calls
    let calls = vec![
        tool_call_meta(
            "recall_memories",
            serde_json::json!({"query": "那把刀"}),
            "无相关记忆",
            true,
        ),
        tool_call_meta("perceive_nearby", serde_json::json!({}), "附近无人", true),
    ];

    let turn = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        character(),
        SourceType::CharacterMessage,
        "我看看四周。",
    )
    .unwrap()
    .with_tool_calls(calls.clone());

    let turn_id = repo.append_turn(turn).unwrap();

    // Read back and verify
    let record = repo.turn(&turn_id).unwrap();
    assert_eq!(record.tool_calls.len(), 2);
    assert_eq!(record.tool_calls[0].name, "recall_memories");
    assert_eq!(record.tool_calls[0].arguments["query"], "那把刀");
    assert_eq!(record.tool_calls[0].result, "无相关记忆");
    assert!(record.tool_calls[0].success);
    assert_eq!(record.tool_calls[1].name, "perceive_nearby");
    assert!(record.tool_calls[1].success);
}

#[test]
fn empty_tool_calls_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    // A turn with no tool calls
    let turn = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        user(),
        SourceType::UserMessage,
        "你好",
    )
    .unwrap();

    let turn_id = repo.append_turn(turn).unwrap();

    let record = repo.turn(&turn_id).unwrap();
    assert!(record.tool_calls.is_empty());
}

#[test]
fn tool_calls_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let turn_id = {
        let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        let calls = vec![tool_call_meta(
            "get_own_state",
            serde_json::json!({"target_id": "char_00000101"}),
            "正常",
            true,
        )];
        let turn = NewTurn::new(
            dio_core::session::SessionId::new("s1"),
            character(),
            SourceType::CharacterMessage,
            "我查看自己的状态。",
        )
        .unwrap()
        .with_tool_calls(calls);
        repo.append_turn(turn).unwrap()
    };

    // Reopen and verify persistence
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let record = repo.turn(&turn_id).unwrap();
    assert_eq!(record.tool_calls.len(), 1);
    assert_eq!(record.tool_calls[0].name, "get_own_state");
}

#[test]
fn recent_turns_carry_tool_calls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    // First turn with tool calls
    let calls1 = vec![tool_call_meta("a", serde_json::json!({}), "ok1", true)];
    let turn1 = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        character(),
        SourceType::CharacterMessage,
        "第一次",
    )
    .unwrap()
    .with_tool_calls(calls1);
    repo.append_turn(turn1).unwrap();

    // Second turn with different tool calls
    let calls2 = vec![
        tool_call_meta("b", serde_json::json!({"x": 1}), "ok2", true),
        tool_call_meta("c", serde_json::json!({}), "fail", false),
    ];
    let turn2 = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        character(),
        SourceType::CharacterMessage,
        "第二次",
    )
    .unwrap()
    .with_tool_calls(calls2);
    repo.append_turn(turn2).unwrap();

    // Read recent turns and verify both have correct tool_calls
    let turns = repo
        .recent_turns(&dio_core::session::SessionId::new("s1"), 10)
        .unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].tool_calls.len(), 1);
    assert_eq!(turns[0].tool_calls[0].name, "a");
    assert_eq!(turns[1].tool_calls.len(), 2);
    assert_eq!(turns[1].tool_calls[0].name, "b");
    assert_eq!(turns[1].tool_calls[1].name, "c");
    assert!(!turns[1].tool_calls[1].success);
}

#[test]
fn failed_tool_call_records_success_false() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let calls = vec![tool_call_meta(
        "set_own_state",
        serde_json::json!({"health": "dead"}),
        "角色不存在",
        false,
    )];
    let turn = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        character(),
        SourceType::CharacterMessage,
        "我试图设置状态。",
    )
    .unwrap()
    .with_tool_calls(calls);

    let turn_id = repo.append_turn(turn).unwrap();
    let record = repo.turn(&turn_id).unwrap();
    assert_eq!(record.tool_calls.len(), 1);
    assert!(!record.tool_calls[0].success);
    assert_eq!(record.tool_calls[0].result, "角色不存在");
}

#[test]
fn v19_to_v20_migration_adds_tool_calls_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    // Create a v19 database by opening current and downgrading
    {
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        // Insert a turn before downgrading
        let mut repo = repo;
        let turn = NewTurn::new(
            dio_core::session::SessionId::new("s1"),
            character(),
            SourceType::CharacterMessage,
            "迁移前的回合",
        )
        .unwrap();
        let turn_id = repo.append_turn(turn).unwrap();

        // Manually set version to 19 and drop the column to simulate pre-v20
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("BEGIN").unwrap();
        conn.execute_batch("ALTER TABLE turns DROP COLUMN tool_calls")
            .unwrap();
        conn.execute_batch("COMMIT").unwrap();
        conn.pragma_update(None, "user_version", 19).unwrap();
        drop(conn);

        // Reopen — should migrate to v20
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        // v19 → current: the migration chain applies v20 (tool_calls), v21
        // (retrieval_attributions), v22 (similarity) and v23 (the story-ruler
        // tables) in one pass.
        //
        // Asserted against `SCHEMA_VERSION` rather than a literal, for the
        // reason the v13 guard was written that way: a literal here is only ever
        // satisfied by editing this test when the schema moves on, and the
        // ordering claim — "everything after v20 lands too" — is what the test
        // is actually about.
        assert_eq!(version, SCHEMA_VERSION);
        const _: () = assert!(
            SCHEMA_VERSION > 20,
            "this test only means something while later stages exist to apply"
        );

        // The pre-existing turn should read back with empty tool_calls
        let record = repo.turn(&turn_id).unwrap();
        assert!(record.tool_calls.is_empty());
        assert_eq!(record.body, "迁移前的回合");
    }

    // New turns should accept tool_calls after migration
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let calls = vec![tool_call_meta("x", serde_json::json!({}), "ok", true)];
    let turn = NewTurn::new(
        dio_core::session::SessionId::new("s1"),
        character(),
        SourceType::CharacterMessage,
        "迁移后的回合",
    )
    .unwrap()
    .with_tool_calls(calls);
    let turn_id = repo.append_turn(turn).unwrap();
    let record = repo.turn(&turn_id).unwrap();
    assert_eq!(record.tool_calls.len(), 1);
}
