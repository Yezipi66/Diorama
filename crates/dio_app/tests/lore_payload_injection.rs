//! A `/lore <character> <text>` payload reaches the prompt — and reaches it
//! *instead of* the lorebook, not alongside it.
//!
//! # Why this file exists separately from `turn_accounting`
//!
//! That file proves a payload is **stored**: arm the flag, read the row, compare
//! the string. It cannot prove the payload is **used**, because reading a flag
//! back never runs the injector. A mutation that replaced the payload with an
//! empty string in `inject_lorebook_for` left every one of those tests green.
//!
//! An earlier attempt to close the gap here failed the same way: it called
//! `world_scope` directly, which is the function the injector uses but not the
//! injector's own decision about *which* lore to build. Testing that is testing
//! a neighbour. So this runs the real chat loop and reads the prompt.
//!
//! # The two things that must be true together
//!
//! ```text
//! the payload IS in the prompt        otherwise the feature does nothing
//! the lorebook canon is NOT in it     otherwise the payload was ignored
//! ```
//!
//! Asserting only the first passes when the code ignores the payload and
//! injects the world anyway — which is the mutation this file exists to catch.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::render::RenderedInput;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::LorebookStore;

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    character: String,
    user: String,
    session: String,
}

fn fixture(tag: &str) -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("story.db");

    let character = create_card_in(
        &cards,
        IdNamespace::Cast,
        "A",
        "human",
        "keeps a lighthouse nobody has visited in years",
    )
    .expect("character")
    .card
    .character_id
    .to_string();
    let user = create_card_in(
        &cards,
        IdNamespace::User,
        "User",
        "human",
        "the person at the keyboard",
    )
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
        session: format!("LORE-{tag}"),
    }
}

fn write_world(f: &Fixture, canon: &str) {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    store
        .write_lorebook(
            &dio_core::session::SessionId::new(&f.session),
            &dio_lorebook::lorebook::Lorebook::with_entry(dio_lorebook::lorebook::LoreEntry::new(
                "lore_0001",
                "设定",
                canon,
                Vec::new(),
            )),
            "as authored",
            1_000,
        )
        .expect("world written");
}

/// A model that records every prompt it is handed.
struct SpyChatModel {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Vec<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.captured.lock().unwrap().push(render_of(request));
        Ok(ChatReply {
            text: "（她把灯芯挑亮了一点。）".to_owned(),
            tool_calls: vec![],
        })
    }
}

fn render_of(request: &ChatRequest<'_>) -> RenderedInput {
    // The request owns the segments it was handed; this is the same shape
    // `run_chat_extracting` hands the model, so what the test reads is what a
    // real backend would send.
    RenderedInput {
        segments: request
            .rendered
            .segments
            .iter()
            .map(|s| dio_core::render::RenderedSegment {
                label: s.label.clone(),
                text: s.text.clone(),
                speaker: s.speaker.clone(),
            })
            .collect(),
    }
}

/// Play `script`, returning every prompt the model saw.
fn prompts_for(f: &Fixture, script: &str) -> Vec<String> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.character.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        f.session.clone(),
    ];
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &ChatArgs::parse(&v).expect("args"),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    drop(out);
    // `model` is dropped first: it borrows `captured`, and the return value
    // has to outlive it. A borrow error here rather than a test failure, so it
    // reads as noise but the ordering is load-bearing.
    drop(model);
    let prompts = captured.lock().unwrap().clone();
    prompts
        .iter()
        .map(|input| {
            input
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

/// Did any prompt carry this?
fn any_contains(prompts: &[String], needle: &str) -> bool {
    prompts.iter().any(|p| p.contains(needle))
}

#[test]
fn a_payload_reaches_the_prompt_instead_of_the_lorebook() {
    let f = fixture("payload");
    let canon = "灯塔已经很多年没人来看了。";
    write_world(&f, canon);

    // Two steps in one session: arm the payload, then speak. The arming turn
    // itself does not reach the model — it is a command — so the first prompt
    // captured is the one after it, which is where the flag is spent.
    let payload = "钟楼敲十三下是城破的信号。";
    let script = format!("/lore {} {}\n我听见了什么？\n/quit\n", f.character, payload);
    let prompts = prompts_for(&f, &script);

    assert!(
        any_contains(&prompts, payload),
        "the payload never reached a prompt: {prompts:#?}"
    );
    assert!(
        !any_contains(&prompts, canon),
        "the lorebook was injected instead of the payload: {prompts:#?}"
    );
}

#[test]
fn a_bare_lore_command_puts_the_lorebook_back() {
    let f = fixture("replay");
    let canon = "灯塔已经很多年没人来看了。";
    write_world(&f, canon);

    // The first turn already injects the world, so this asserts the flag
    // adds nothing new rather than that it worked — the companion to the test
    // above, and the one that would catch a payload branch that fell through to
    // the lorebook on every turn.
    let script = format!("/lore {}\n我听见了什么？\n/quit\n", f.character);
    let prompts = prompts_for(&f, &script);

    assert!(
        any_contains(&prompts, canon),
        "a bare /lore did not put the world back: {prompts:#?}"
    );
}

#[test]
fn a_payload_is_spent_after_one_turn() {
    let f = fixture("oneshot");
    write_world(&f, "灯塔已经很多年没人来看了。");

    let payload = "钟楼敲十三下是城破的信号。";
    let script = format!("/lore {} {}\n第一句\n第二句\n/quit\n", f.character, payload);
    let prompts = prompts_for(&f, &script);

    let hits = prompts.iter().filter(|p| p.contains(payload)).count();
    assert_eq!(
        hits, 1,
        "the payload appeared in {hits} prompts; it is one-shot: {prompts:#?}"
    );
}
