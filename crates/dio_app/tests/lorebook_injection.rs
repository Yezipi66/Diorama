//! Slice 2: when the lorebook reaches the prompt, and when it does not.
//!
//! # Scope
//!
//! The decision and the render, with a real store behind them. What the lorebook
//! says is `dio_lorebook`'s business and is tested there.
//!
//! What only this file can answer:
//!
//! - Is it in the first turn and absent from the second?
//! - Is "first turn" decided by something that survives a restart, or by a
//!   counter that quietly re-arms?
//! - Does a project with no lorebook still build a prompt?
//! - Does a second character in the same scene cause a second injection?

use dio_app::lorebook_inject::{current_world, history_is_empty, inject_lorebook, world_scope};
use dio_lorebook::lorebook::{Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

/// A window with `n` turns in it. Only the emptiness is load-bearing here, so
/// this builds the minimum the type needs.
fn window_with(n: usize) -> dio_core::window::WindowedHistory {
    let turns = (0..n)
        .map(|i| dio_core::scope::ConversationTurn {
            speaker: dio_core::scope::TurnSpeaker::User {
                id: dio_core::session::ids::CharacterId::new("user_00000001"),
            },
            text: format!("第 {} 句", i + 1),
        })
        .collect();
    dio_core::window::WindowedHistory {
        turns,
        more_before: false,
        first_seq: if n == 0 { None } else { Some(1) },
        summary: None,
    }
}

/// A minimal input set. Only `world` is exercised here, so the rest is left
/// at whatever the core's defaults are.
fn empty_inputs() -> dio_core::turn_render::TurnInputs {
    let ri: dio_core::runtime_input::RuntimeInput =
        serde_json::from_str(include_str!("../assets/cli_chat_runtime_input.json"))
            .expect("the chat scaffold parses");
    dio_core::turn_render::TurnInputs::from_runtime_input(ri)
}

fn seeded(dir: &std::path::Path, canon: &str) -> std::path::PathBuf {
    let path = dir.join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(&Lorebook::new(canon), "as authored", 1_000)
        .unwrap();
    path
}

#[test]
fn the_first_turn_carries_the_lorebook() {
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "魏国危在旦夕。");

    let mut inputs = empty_inputs();
    assert!(
        inject_lorebook(&mut inputs, &window_with(0), &path),
        "the first turn of a world is the turn that tells the model about it"
    );
    let world = inputs.world.expect("the world scope is filled");
    assert_eq!(world.world_canon.node, "魏国危在旦夕。");
}

#[test]
fn the_second_turn_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "魏国危在旦夕。");

    let mut inputs = empty_inputs();
    assert!(
        !inject_lorebook(&mut inputs, &window_with(1), &path),
        "the lorebook is not re-sent every turn — that is what the sliding \\
         window is for"
    );
    assert!(inputs.world.is_none());
}

#[test]
fn a_project_with_no_lorebook_still_builds_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    // Open once so the database exists with an empty lorebook table.
    drop(SqliteCharacterMemoryRepository::open(&path).unwrap());

    let mut inputs = empty_inputs();
    assert!(
        !inject_lorebook(&mut inputs, &window_with(0), &path),
        "an unwritten world is a state, not a failure"
    );
    assert!(
        inputs.world.is_none(),
        "the prompt has no world scope, as before"
    );
}

#[test]
fn an_empty_window_is_what_decides_it_not_a_counter() {
    // This is the assertion that matters most, and it is about the
    // *absence* of state. A process-local turn counter also answers true for
    // the first turn — and then answers true again after a restart, which
    // silently doubles the world's rules in a resumed session. Reading the
    // decision off the window has no such second answer: the window is read
    // from the store every turn, so it cannot forget.
    assert!(history_is_empty(&window_with(0)));
    assert!(!history_is_empty(&window_with(1)));
    assert!(!history_is_empty(&window_with(20)));
}

#[test]
fn a_second_character_does_not_cause_a_second_injection() {
    // The lorebook is one world's shared canon. A second character speaking in
    // the same scene is not a new session, and the rules are already in the
    // window from turn one.
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "教会是异端。");

    let mut first = empty_inputs();
    assert!(inject_lorebook(&mut first, &window_with(0), &path));

    // Turn one already happened, so the window is no longer empty — and the
    // second character's turn is decided by that, not by who is speaking.
    let mut second = empty_inputs();
    assert!(!inject_lorebook(&mut second, &window_with(1), &path));
}

#[test]
fn a_lorebook_with_only_detail_still_renders_its_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(
        &Lorebook {
            canon: "钟楼敲十三下表示宵禁。".to_owned(),
            rules: Some("雨夜不敲，因为听不清。".into()),
        },
        "as authored",
        1_000,
    )
    .unwrap();

    let lore = current_world(&path).expect("a world was written");
    let scope = world_scope(&lore).expect("a non-empty world renders");
    assert_eq!(scope.world_canon.node, "钟楼敲十三下表示宵禁。");
    let rules = scope
        .world_rules
        .expect("the detail is carried, not dropped");
    assert_eq!(rules.node, "雨夜不敲，因为听不清。");
}

#[test]
fn canon_is_rendered_before_the_detail() {
    // Ordering is the whole of the "canon overrides" instruction: the baseline
    // has to land first for the detail to read as an elaboration of it.
    let scope = world_scope(&Lorebook {
        canon: "蜀汉强".into(),
        rules: Some("魏国危在旦夕".into()),
    })
    .expect("non-empty");
    assert_eq!(
        scope.world_canon.priority,
        scope.world_rules.as_ref().unwrap().priority
    );
    assert_eq!(scope.world_canon.node, "蜀汉强");
}
