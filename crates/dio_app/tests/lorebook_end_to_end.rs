//! Slice 2, end to end: the world's rules reach the model the prompt is built
//! for, once, and only once.
//!
//! # Why this file exists when `lorebook_injection.rs` already tests the rule
//!
//! Because that file tests a function. This one tests the wiring — that
//! `chat.rs` actually calls it, with the right history, at the right point —
//! and wiring is the half that produces no error when it is missing. A rule
//! that is correct and never invoked still compiles, still passes its own
//! tests, and leaves every conversation with no world in it.
//!
//! The spy model is what makes the difference visible: it captures the
//! `ChatRequest` the runtime actually assembled, so "the lorebook is in the
//! prompt" is an observation rather than an inference from a call site.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::render::RenderedInput;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

struct SpyChatModel {
    metadata: ChatModelMetadata,
    /// Every request the runtime assembled, in order.
    captured: Arc<Mutex<Vec<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.captured.lock().unwrap().push(request.rendered.clone());
        Ok(ChatReply {
            text: "（点了点头）".to_owned(),
            tool_calls: Vec::new(),
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    character: String,
    user: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("story.db");

    let character = create_card_in(&cards, IdNamespace::Cast, "A", "human", "a soldier")
        .expect("character")
        .card
        .character_id
        .to_string();
    let user = create_card_in(&cards, IdNamespace::User, "User", "human", "the player")
        .expect("user")
        .card
        .character_id
        .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        character,
        user,
    }
}

fn write_world(f: &Fixture, canon: &str) {
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store opens");
    repo.write_lorebook(
        &dio_core::session::SessionId::new("story_00000001"),
        &Lorebook::with_entry(LoreEntry::new("lore_0001", "设定", canon, Vec::new())),
        "as authored",
        1_000,
    )
    .expect("the world is written");
}

fn args(f: &Fixture) -> ChatArgs {
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.character.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    ChatArgs::parse(&v).expect("arguments parse")
}

/// Run `script` through the real loop; return every prompt the model saw.
fn prompts_for(f: &Fixture, script: &str) -> Vec<RenderedInput> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &args(f),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    let out = captured.lock().unwrap().clone();
    out
}

fn world_texts(input: &RenderedInput) -> Vec<&str> {
    input
        .segments
        .iter()
        .filter(|s| s.label.starts_with("world."))
        .map(|s| s.text.as_str())
        .collect()
}

#[test]
fn the_first_turns_prompt_carries_the_worlds_rules() {
    let f = fixture();
    write_world(&f, "魏国危在旦夕，蜀汉正在北伐。");

    let prompts = prompts_for(&f, "现在是哪一年？\n");
    assert_eq!(prompts.len(), 1, "one user line is one turn");
    let world = world_texts(&prompts[0]);
    assert!(
        world.iter().any(|t| t.contains("魏国危在旦夕")),
        "the model was never told the world's rules — captured: {world:?}"
    );
}

#[test]
fn the_opening_turns_carry_the_world_and_the_sixth_does_not() {
    let f = fixture();
    write_world(&f, "魏国危在旦夕，蜀汉正在北伐。");

    // Six turns in one session. The opening window is five of them; the world
    // is re-sent on each, because it is still on screen and still cheap. The
    // sixth is past it, and the sliding window carries the rules out on its own.
    let prompts = prompts_for(&f, "第一句\n第二句\n第三句\n第四句\n第五句\n第六句\n");
    assert_eq!(prompts.len(), 6, "six user lines are six turns");

    for (i, p) in prompts.iter().enumerate().take(5) {
        assert!(
            !world_texts(p).is_empty(),
            "turn {} is inside the opening window and carries the world",
            i + 1
        );
    }
    assert!(
        world_texts(&prompts[5]).is_empty(),
        "turn 6 is past the opening — the sliding window carries the world out, \
         not a fresh copy every turn"
    );
}

#[test]
fn a_project_with_no_world_runs_exactly_as_before() {
    let f = fixture();
    // No `write_world`: the story has no lorebook at all.

    let prompts = prompts_for(&f, "你好\n");
    assert_eq!(prompts.len(), 1);
    assert!(
        world_texts(&prompts[0]).is_empty(),
        "an unwritten world contributes nothing, and does not fail the turn"
    );
}

#[test]
fn a_resumed_session_reads_the_window_not_a_counter() {
    let f = fixture();
    write_world(&f, "钟楼敲十三下表示宵禁。");

    // The failure this pins down: a turn counter that lives in the process
    // reads zero on a fresh run, so a resumed session looks like a first turn.
    // Reading the decision off the window — read from the store every turn —
    // cannot forget the turns that already happened.
    let first = prompts_for(&f, "第一句\n");
    assert!(
        !world_texts(&first[0]).is_empty(),
        "the session opens with the world"
    );

    // A second process against the same store is a resumed session. The window
    // holds one turn, which is inside the opening — so the world is sent again,
    // because the window says the session is still opening, not because a
    // counter reset and re-armed.
    let second = prompts_for(&f, "接着说\n");
    assert_eq!(second.len(), 1);
    assert!(
        !world_texts(&second[0]).is_empty(),
        "a resumed session inside the opening window is still opening — the \
         window read from the store decides, and it holds one turn"
    );
}
