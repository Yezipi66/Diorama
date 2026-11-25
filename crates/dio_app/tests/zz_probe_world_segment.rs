//! Manual probe: where does the world text land in a turn's segments?
//!
//! `#[ignore]`d like `role_world_injection::what_does_the_reading_cost`: it is a
//! measurement, not an assertion, so it must never run as part of `cargo test`.
//!
//! # Why it exists
//!
//! When the lorebook's injection rule changed from "the opening turn" to "the
//! first five of the character's rounds" (`5924bc1`), an assertion in
//! `role_world_injection` kept claiming the opposite — it had been written
//! against the old rule and nothing made it fail until the two rules were
//! compared. Reading the code was not enough to settle it: the answer depends
//! on which scope the composer puts the world in on a given turn, and that is
//! easier to look at than to trace.
//!
//! This prints one prompt per turn across a single six-line conversation, so
//! the window's real boundary is visible: the world is in the **world scope**
//! on turns 1-5 and absent from the prompt entirely on turn 6. Run with:
//!
//! ```text
//! cargo test -p dio_app --test zz_probe_world_segment -- --ignored --nocapture
//! ```
//!
//! Note the trap this file was written through: the window counts **the
//! character's own rounds**, and one user line here is one character round. A
//! probe that starts a new conversation per line never reaches round six and
//! "confirms" a window thirteen rounds long.
//!
//! The name is `zz_probe_*` because it is a scratch tool, not a test suite —
//! rename or delete it once the window rule is no longer in flux.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::render::RenderedInput;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

struct Spy {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Vec<RenderedInput>>>,
}

impl ChatModel for Spy {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }
    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.captured.lock().unwrap().push(request.rendered.clone());
        Ok(ChatReply {
            text: "（点头）".to_owned(),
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
    session: String,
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
        session: "probe_session".to_owned(),
    }
}

/// Run `script` as user input and return every prompt the model was shown.
///
/// One session for the whole probe, so turn 2 is genuinely the second turn
/// rather than a fresh session's opening.
fn turns(f: &Fixture, script: &str) -> Vec<RenderedInput> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let model = Spy {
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
    .expect("conversation runs");
    drop(model);
    let prompts = captured.lock().unwrap().clone();
    prompts
}

#[test]
#[ignore = "a measurement, not an assertion — run with --ignored to see the segment list"]
fn where_the_world_lands() {
    let f = fixture();
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_lorebook(
        &dio_core::session::SessionId::new("story_00000001"),
        &Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "设定",
            "魏国危在旦夕。",
            Vec::new(),
        )),
        "as authored",
        1_000,
    )
    .expect("world");

    // One session, six lines. The window is measured in **the character's own
    // rounds** (`lorebook_inject::OPENING_WINDOW`), and one user line here is
    // one character round — so this single call is the only way to reach turn 6.
    //
    // Calling `turns` once per line instead (which an earlier draft of this
    // probe did) restarts the count at one user line per call and never gets
    // past round three, so every turn looks injected and the probe "confirms"
    // the window is thirteen rounds long. That mistake is exactly the class of
    // error this file exists to catch, so it is written down rather than fixed
    // quietly.
    let prompts = turns(&f, "第一句\n第二句\n第三句\n第四句\n第五句\n第六句\n");
    assert_eq!(prompts.len(), 6, "six user lines are six turns");

    for (i, prompt) in prompts.iter().enumerate() {
        let turn = i + 1;
        let car = prompt
            .segments
            .iter()
            .position(|s| s.text.contains("魏国危在旦夕"));
        let rounds_before = i; // the character has spoken `i` times by turn `turn`
        println!(
            "\n=== TURN {turn} ({rounds_before} prior character round(s)) — world {} ===",
            match car {
                Some(seg) => format!("in seg {seg}"),
                None => "absent".to_owned(),
            }
        );
        match car {
            Some(seg) => println!("--- seg {seg} ---\n{}", prompt.segments[seg].text),
            None => {
                // Absent from the world scope — but is it still in the prompt
                // via the conversation history? That is the difference between
                // "stops being re-sent" and "gone entirely", and only the first
                // is the design.
                let in_history = prompt
                    .segments
                    .iter()
                    .any(|s| s.text.contains("魏国危在旦夕"));
                println!("no scope segment carries it; anywhere in prompt: {in_history}");
            }
        }
    }
}
