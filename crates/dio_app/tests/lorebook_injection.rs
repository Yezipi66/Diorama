//! Slice 2: when the lorebook reaches the prompt, and when it does not.
//!
//! # Scope
//!
//! The decision and the render, with a real store behind them. What the lorebook
//! says is `dio_lorebook`'s business and is tested there.
//!
//! What only this file can answer:
//!
//! - Is it in the opening turns and absent from the sixth?
//! - Is "the opening" decided by something that survives a restart, or by a
//!   counter that quietly re-arms?
//! - Does a project with no lorebook still build a prompt?
//! - Does a second character in the same scene cause a second injection?

use dio_app::lorebook_inject::{
    current_world, inject_lorebook, inject_lorebook_for, should_inject_lorebook, world_scope,
};
use dio_lorebook::lorebook::{EnabledOverrideStore, LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

/// A window with `n` turns in it. Only the emptiness is load-bearing here, so
/// this builds the minimum the type needs.
fn character() -> dio_core::session::CharacterId {
    dio_core::session::ids::CharacterId::new("char_00000001")
}

/// A window with `n` completed rounds of [`character`].
fn window_with(n: usize) -> dio_core::window::WindowedHistory {
    let turns = (0..n)
        .map(|i| dio_core::scope::ConversationTurn {
            speaker: dio_core::scope::TurnSpeaker::Character { id: character() },
            text: format!("第 {} 句", i + 1),
            //  This file is about which lines the lorebook rides along with;
            //  nobody is placed, so no line carries a room.
            scene: String::new(),
            scene_opened_by: String::new(),
            cluster_id: String::new(),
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
/// 这个文件里的链与开关都属于同一个测试世界；世界 id 只是一个键。
fn world() -> dio_core::session::SessionId {
    dio_core::session::SessionId::new("story_00000001")
}

fn empty_inputs() -> dio_core::turn_render::TurnInputs {
    let ri: dio_core::runtime_input::RuntimeInput =
        serde_json::from_str(include_str!("../assets/cli_chat_runtime_input.json"))
            .expect("the chat scaffold parses");
    dio_core::turn_render::TurnInputs::from_runtime_input(ri)
}

fn seeded(dir: &std::path::Path, canon: &str) -> std::path::PathBuf {
    let path = dir.join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(
        &world(),
        &Lorebook::with_entry(LoreEntry::new("lore_0001", "设定", canon, Vec::new())),
        "as authored",
        1_000,
    )
    .unwrap();
    path
}

#[test]
fn the_first_turn_carries_the_lorebook() {
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "魏国危在旦夕。");

    let mut inputs = empty_inputs();
    assert!(
        inject_lorebook(&mut inputs, &window_with(0), &path, &world(), &character()),
        "the first turn of a world is the turn that tells the model about it"
    );
    let world = inputs.world.expect("the world scope is filled");
    assert!(
        world.world_canon.node.contains("魏国危在旦夕。"),
        "the world's rules reach the prompt: {}",
        world.world_canon.node
    );
}

#[test]
fn the_sixth_turn_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "魏国危在旦夕。");

    let mut inputs = empty_inputs();
    assert!(
        !inject_lorebook(&mut inputs, &window_with(5), &path, &world(), &character()),
        "the lorebook is not re-sent past the opening — that is what the \\
         sliding window is for"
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
        !inject_lorebook(&mut inputs, &window_with(0), &path, &world(), &character()),
        "an unwritten world is a state, not a failure"
    );
    assert!(
        inputs.world.is_none(),
        "the prompt has no world scope, as before"
    );
}

#[test]
fn a_window_under_five_turns_is_what_decides_it_not_a_counter() {
    // This is the assertion that matters most, and it is about the
    // *absence* of state. A process-local turn counter also answers true for
    // the first turn — and then answers true again after a restart, which
    // silently doubles the world's rules in a resumed session. Reading the
    // decision off the window has no such second answer: the window is read
    // from the store every turn, so it cannot forget.
    assert!(should_inject_lorebook(&window_with(0), &character()));
    assert!(should_inject_lorebook(&window_with(4), &character()));
    assert!(!should_inject_lorebook(&window_with(5), &character()));
    assert!(!should_inject_lorebook(&window_with(20), &character()));
}

#[test]
fn a_second_character_gets_their_own_opening() {
    // The opening belongs to the character, not to the session: a second
    // character has their own five rounds, and the world is told to them too —
    // the first character's five rounds say nothing about theirs.
    let dir = tempfile::tempdir().unwrap();
    let path = seeded(dir.path(), "教会是异端。");

    let mut first = empty_inputs();
    assert!(inject_lorebook(
        &mut first,
        &window_with(0),
        &path,
        &world(),
        &character()
    ));

    let other = dio_core::session::ids::CharacterId::new("char_00000002");
    let mut second = empty_inputs();
    assert!(
        inject_lorebook(&mut second, &window_with(5), &path, &world(), &other),
        "a different character's opening is their own"
    );
}

/// A two-chapter book with two entries, for the tests that need structure.
fn two_chapters() -> Lorebook {
    Lorebook {
        chapters: vec![
            dio_lorebook::lorebook::Chapter {
                id: "ch_geo".to_owned(),
                title: "地理".to_owned(),
                entries: vec![LoreEntry::new(
                    "e_1",
                    "钟楼",
                    "钟楼敲十三下表示宵禁。",
                    vec!["钟楼".to_owned()],
                )],
            },
            dio_lorebook::lorebook::Chapter {
                id: "ch_weather".to_owned(),
                title: "天气".to_owned(),
                entries: vec![LoreEntry::new(
                    "e_2",
                    "雨夜",
                    "雨夜不敲，因为听不清。",
                    vec!["雨夜".to_owned()],
                )],
            },
        ],
    }
}

#[test]
fn runtime_disabled_entries_are_excluded_from_opening_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let book = two_chapters();
    let mut previous = book.clone();
    previous.chapters[0].entries[0].content = "旧钟楼。".to_owned();
    let revisions = vec![
        repo.write_lorebook(&world(), &previous, "as authored", 1_000)
            .unwrap(),
        repo.write_lorebook(&world(), &book, "updated", 2_000)
            .unwrap(),
    ];
    repo.write_entry_enabled(&world(), "e_2", false).unwrap();
    let overrides = repo.load_entry_enabled(&world()).unwrap();

    for (rounds, replay) in [(0, None), (5, Some(None))] {
        let mut inputs = empty_inputs();
        assert!(inject_lorebook_for(
            &mut inputs,
            &window_with(rounds),
            &path,
            &world(),
            replay,
            &character(),
        ));
        let scope = inputs.world.unwrap();
        assert_eq!(scope.world_canon.node, "【钟楼】钟楼敲十三下表示宵禁。");
        assert_eq!(scope.world_rules.unwrap().node, "钟楼：钟楼");
        assert_eq!(current_world(&path, &world()).unwrap(), book);
        assert_eq!(repo.load_lore_revisions(&world()).unwrap(), revisions);
        assert_eq!(repo.load_entry_enabled(&world()).unwrap(), overrides);
    }
}

#[test]
fn all_runtime_entries_disabled_leave_no_world_in_opening_or_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(&world(), &two_chapters(), "as authored", 1_000)
        .unwrap();
    for id in ["e_1", "e_2"] {
        repo.write_entry_enabled(&world(), id, false).unwrap();
    }

    for (rounds, replay) in [(0, None), (5, Some(None))] {
        let mut inputs = empty_inputs();
        assert!(!inject_lorebook_for(
            &mut inputs,
            &window_with(rounds),
            &path,
            &world(),
            replay,
            &character(),
        ));
        assert!(inputs.world.is_none());
    }
}

#[test]
fn runtime_overrides_take_effect_next_injection_not_historical_enabled_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let mut book = two_chapters();
    book.set_enabled("e_1", false);
    book.set_enabled("e_2", false);
    let revision = repo
        .write_lorebook(&world(), &book, "historical flags", 1_000)
        .unwrap();
    assert!(repo.load_entry_enabled(&world()).unwrap().is_empty());

    for enabled in [None, Some(false), Some(true)] {
        if let Some(enabled) = enabled {
            repo.write_entry_enabled(&world(), "e_2", enabled).unwrap();
        }
        let overrides = repo.load_entry_enabled(&world()).unwrap();
        for (rounds, replay) in [(0, None), (5, Some(None))] {
            let mut inputs = empty_inputs();
            assert!(inject_lorebook_for(
                &mut inputs,
                &window_with(rounds),
                &path,
                &world(),
                replay,
                &character(),
            ));
            let scope = inputs.world.unwrap();
            let (canon, keys) = if enabled == Some(false) {
                ("【钟楼】钟楼敲十三下表示宵禁。", "钟楼：钟楼")
            } else {
                (
                    "【钟楼】钟楼敲十三下表示宵禁。\n【雨夜】雨夜不敲，因为听不清。",
                    "钟楼：钟楼\n雨夜：雨夜",
                )
            };
            assert_eq!(scope.world_canon.node, canon);
            assert_eq!(scope.world_rules.unwrap().node, keys);
            assert_eq!(current_world(&path, &world()).unwrap(), book);
            assert_eq!(
                repo.load_lore_revisions(&world()).unwrap(),
                vec![revision.clone()]
            );
            assert_eq!(repo.load_entry_enabled(&world()).unwrap(), overrides);
        }
    }
}

#[test]
fn explicit_replay_payload_bypasses_runtime_disabled_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    let book = two_chapters();
    let revision = repo
        .write_lorebook(&world(), &book, "as authored", 1_000)
        .unwrap();
    for id in ["e_1", "e_2", "*replay*"] {
        repo.write_entry_enabled(&world(), id, false).unwrap();
    }
    let overrides = repo.load_entry_enabled(&world()).unwrap();
    let payload = "这一次，城门已经打开。";

    for rounds in [0, 5] {
        let mut inputs = empty_inputs();
        assert!(inject_lorebook_for(
            &mut inputs,
            &window_with(rounds),
            &path,
            &world(),
            Some(Some(payload.to_owned())),
            &character(),
        ));
        let scope = inputs.world.unwrap();
        assert_eq!(scope.world_canon.node, payload);
        assert!(scope.world_rules.is_none());
        assert_eq!(current_world(&path, &world()).unwrap(), book);
        assert_eq!(
            repo.load_lore_revisions(&world()).unwrap(),
            vec![revision.clone()]
        );
        assert_eq!(repo.load_entry_enabled(&world()).unwrap(), overrides);
    }
}

#[test]
fn chapters_render_as_entries_in_order() {
    // The whole book reaches the prompt. Dropping all but two entries would make
    // the number of chapters a silent token budget the author cannot see.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(&world(), &two_chapters(), "as authored", 1_000)
        .unwrap();

    let lore = current_world(&path, &world()).expect("a world was written");
    let scope = world_scope(&lore).expect("a non-empty world renders");
    assert!(
        scope.world_canon.node.contains("钟楼敲十三下表示宵禁。"),
        "the first entry is in the canon: {}",
        scope.world_canon.node
    );
    assert!(
        scope.world_canon.node.contains("雨夜不敲，因为听不清。"),
        "the second chapter's entry is not dropped: {}",
        scope.world_canon.node
    );
}

#[test]
fn keys_render_into_the_detail_slot() {
    // `world_rules` exists for "detail that is true but not universally held",
    // and the trigger words are exactly that. An entry with no keys contributes
    // nothing, so a book without them does not get an empty second half.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    repo.write_lorebook(&world(), &two_chapters(), "as authored", 1_000)
        .unwrap();

    let lore = current_world(&path, &world()).expect("a world was written");
    let scope = world_scope(&lore).expect("a non-empty world renders");
    let rules = scope
        .world_rules
        .as_ref()
        .expect("the keys are carried, not dropped");
    assert!(rules.node.contains("钟楼"), "got: {}", rules.node);
    assert!(rules.node.contains("雨夜"), "got: {}", rules.node);
}

#[test]
fn a_book_with_no_keys_has_no_detail_slot() {
    // An empty `world_rules` would be read by the model as "there is detail, and
    // it says nothing". The common case — a book written with `lore set --text` —
    // has no keys, and this is what keeps it from looking half-empty.
    let scope = world_scope(&Lorebook::with_entry(LoreEntry::new(
        "lore_0001",
        "设定",
        "魏国危在旦夕。",
        Vec::new(),
    )))
    .expect("non-empty");
    assert!(scope.world_rules.is_none(), "no keys means no detail slot");
}

#[test]
fn entries_are_rendered_in_chapter_order() {
    // Ordering is what makes the book read as one world: the author's first
    // chapter is the first thing the model is told.
    let scope = world_scope(&two_chapters()).expect("non-empty");
    let canon = &scope.world_canon.node;
    let first = canon.find("钟楼").expect("the first entry is there");
    let second = canon.find("雨夜").expect("the second entry is there");
    assert!(
        first < second,
        "the chapters are rendered out of order: {canon}"
    );
}

#[test]
fn both_slots_carry_the_same_priority() {
    // The "the world's rules are not negotiable" instruction is carried by the
    // axis, not by the text: both halves have to land at the same priority for
    // the detail to read as part of the rules rather than as an aside.
    let scope = world_scope(&two_chapters()).expect("non-empty");
    assert_eq!(
        scope.world_canon.priority,
        scope.world_rules.as_ref().unwrap().priority
    );
}

#[test]
fn a_book_of_blank_entries_renders_nothing() {
    // `world_scope` refuses a book that says nothing, so "the payload was stored
    // and handed over" is not enough — it has to survive the same validation the
    // author's own world does.
    let mut blank = two_chapters();
    for e in blank.chapters.iter_mut().flat_map(|c| c.entries.iter_mut()) {
        e.content.clear();
    }
    assert!(
        world_scope(&blank).is_none(),
        "a blank book must not become a world"
    );
}
