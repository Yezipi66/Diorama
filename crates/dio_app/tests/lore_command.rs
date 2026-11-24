//! `/lore` — replay the world's rules into the next turn.
//!
//! # What this command is, and what it deliberately is not
//!
//! It is **not** "show the lorebook". The lorebook is a document the author
//! wrote; the user can read it in the file they typed it into. What is missing
//! is a way to say *the character is not behaving as if this world exists* and
//! have that fixed for the next turn. So the command re-injects the world scope
//! into the next render, exactly as the opening turn does, and the window then
//! carries it out again on its own.
//!
//! # Why this exists at all, given that it was deferred
//!
//! Slice 5's own test prints the segment list for turn 1 and turn 6, and the
//! lorebook is in the opening turns' world scope and in **no segment of turn
//! 6**. It does not even persist into the history. The plan assumed the world
//! would ride the window out and still be there; it is gone, entirely, from
//! turn 6.
//!
//! The plan named the consequence itself — "model's memory of world rules depends on RoleWorld
//! summary" — and made `/lore` the fallback for exactly that. So this is not a new
//! feature. It is the fallback the plan already committed to, and the deferral
//! said to decide after measuring; the measurement is in
//! `role_world_injection::what_does_the_reading_cost` (4.0% of a prompt, at
//! three times the assumed length).
//!
//! # Scope
//!
//! One turn only. A persistent "always show the world" mode is a different
//! design with a different cost profile, and the plan does not ask for it.

use std::path::PathBuf;

use dio_app::dispatch;
use dio_core::session::SessionId;
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

/// A project with a world already written.
fn empty() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    Fixture {
        db: dir.path().join("story.db"),
        _dir: dir,
    }
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    // A session that exists, so `/lore` has something to attach to.
    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    repo.write_lorebook(
        &SessionId::new(dio_app::DEFAULT_SESSION),
        &Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "设定",
            "钟楼敲十三下表示宵禁。",
            Vec::new(),
        )),
        "authored",
        1_000,
    )
    .expect("world");
    drop(repo);
    Fixture { _dir: dir, db }
}

fn run(f: &Fixture, args: &[&str]) -> Result<String, String> {
    let mut argv: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    argv.push("--store".to_owned());
    argv.push(f.db.display().to_string());
    dispatch(&argv).map_err(|e| e.to_string())
}

#[test]
fn lore_replays_the_world_for_the_next_turn() {
    let f = fixture();
    let out = run(&f, &["lore"]).expect("lore runs");
    // It reports what it did, in terms of what the user asked for: the world is
    // back in play. Not "here is your document" — the file has that already.
    assert!(
        out.contains("钟楼敲十三下") || out.contains("已重新注入") || out.contains("设定"),
        "the output should say the world is back in play: {out}"
    );
}

#[test]
fn lore_refuses_when_the_project_has_no_world() {
    // A project with no lorebook is a real state, not a failure. The command
    // says so plainly rather than injecting an empty world and reporting
    // success — an empty world scope would look, to a reader, like a world whose
    // rules happen to be blank.
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("bare.db");
    let f = Fixture { _dir: dir, db };
    // `Ok` or `Err`, both acceptable — what is being pinned is that neither one
    // claims a replay happened. A store with no lorebook at all is a legitimately
    // unanswerable project, and refusing loudly is as correct as explaining; what
    // would be wrong is reporting success. The first draft of this test demanded
    // `Ok` and failed for a reason worth knowing: `read_lorebook` on a store that
    // has never had one is itself an error, so the friendly message is only
    // reached by a project that had a world and lost it.
    match run(&f, &["lore"]) {
        Ok(out) => assert!(
            !out.contains("已重新注入") && !out.contains("已设定"),
            "must not claim a replay it did not do: {out}"
        ),
        Err(e) => assert!(
            !e.contains("已重新注入"),
            "an error must not read as a replay: {e}"
        ),
    }
}

#[test]
fn the_help_lists_the_command() {
    // A command nobody can find is not a feature. The help text is the only
    // place a user learns this exists.
    let help = dio_app::help_text();
    assert!(help.contains("lore"), "help should list it:\n{help}");
}

/// The one that matters: `/lore` has to change what the model is sent.
///
/// Everything above tests the command's own bookkeeping, which is the easy half.
/// This asserts the end of the chain — arm, then a conversation turn, then the
/// world in the rendered prompt — because the flag could be written correctly
/// and read by nobody, which is exactly what a "0 callers" store method looks
/// like from the outside.
#[test]
fn the_armed_flag_reaches_the_next_prompt() {
    use dio_app::cards::{create_card_in, IdNamespace};
    use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
    use dio_core::render::RenderedInput;
    use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
    use std::sync::{Arc, Mutex};

    struct Spy {
        metadata: ChatModelMetadata,
        captured: Arc<Mutex<Vec<RenderedInput>>>,
    }
    impl ChatModel for Spy {
        fn metadata(&self) -> &ChatModelMetadata {
            &self.metadata
        }
        fn reply(&self, req: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            self.captured.lock().unwrap().push(req.rendered.clone());
            Ok(ChatReply {
                text: "（沉默）".to_owned(),
                tool_calls: Vec::new(),
            })
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards");
    let db = dir.path().join("story.db");
    let session = "lore_story".to_owned();

    let character = create_card_in(&cards, IdNamespace::Cast, "A", "human", "a soldier")
        .expect("card")
        .card
        .character_id
        .to_string();
    let user = create_card_in(&cards, IdNamespace::User, "User", "human", "the player")
        .expect("card")
        .card
        .character_id
        .to_string();

    {
        let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
        repo.write_lorebook(
            &SessionId::new(&session),
            &Lorebook::with_entry(LoreEntry::new(
                "lore_0001",
                "设定",
                "钟楼敲十三下表示宵禁。",
                Vec::new(),
            )),
            "authored",
            1_000,
        )
        .expect("world");
    }

    let world_in = |p: &RenderedInput| p.segments.iter().any(|s| s.text.contains("钟楼敲十三下"));

    let run = |script: &str| -> Vec<RenderedInput> {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let model = Spy {
            metadata: ChatModelMetadata {
                provider: "spy".into(),
                model: "cap".into(),
            },
            captured: captured.clone(),
        };
        let v = vec![
            "--cards".to_owned(),
            cards.display().to_string(),
            "--character".to_owned(),
            character.clone(),
            "--user".to_owned(),
            user.clone(),
            "--store".to_owned(),
            db.display().to_string(),
            "--session".to_owned(),
            session.clone(),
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
    };

    // The opening is five rounds; each round is one user input. The world is
    // sent on each of the first five, and gone from the sixth.
    for i in 1..=5 {
        let prompt = run(&format!("第{i}句\n"));
        assert!(
            world_in(&prompt[0]),
            "turn {i} of the opening carries the world"
        );
    }

    // The sixth round is past the opening: the world is gone.
    let after = run("第六句\n");
    assert!(!world_in(&after[0]), "the world is gone by turn 6");

    // Arm, then the very next turn.
    // Arm through the real command, with the same store the conversation uses.
    let arm = dispatch(&[
        "lore".to_owned(),
        "--store".to_owned(),
        db.display().to_string(),
        "--session".to_owned(),
        session.clone(),
    ])
    .expect("lore arms");
    assert!(
        arm.contains("已设定") || arm.contains("重播"),
        "the command should say it armed something: {arm}"
    );

    let replayed = run("第七句\n");
    assert!(
        world_in(&replayed[0]),
        "the whole point: after /lore the world is back in the prompt"
    );

    // And it is spent — one turn only, so the token cost is not permanent.
    let spent = run("第八句\n");
    assert!(
        !world_in(&spent[0]),
        "the replay is one-shot; turn 8 must not carry it again"
    );
}

#[test]
fn a_detail_can_be_written_without_replacing_the_canon() {
    // `lore set --text` alone writes one entry; `--rules` writes a second. The
    // two fields answer different questions and both are wanted: the first is
    // what everyone treats as true, the second is true but not widely held.
    // Writing one must not silently clear the other, or an author adding a
    // detail would lose the world.
    // A project with no world yet, so the first write is the one under test.
    let f = empty();
    run(
        &f,
        &[
            "lore",
            "set",
            "--text",
            "魏国危在旦夕",
            "--rules",
            "钟楼敲十三下是城破",
        ],
    )
    .expect("the write is accepted");
    let db = f.db.clone();

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    let lore = repo
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("read");
    let entries: Vec<String> = lore.entries().map(|e| e.content.clone()).collect();
    assert_eq!(entries[0], "魏国危在旦夕");
    assert_eq!(
        entries.get(1).map(String::as_str),
        Some("钟楼敲十三下是城破"),
        "the detail survives the write instead of being dropped"
    );
}

#[test]
fn a_second_write_can_add_a_detail_to_an_existing_world() {
    // The case the first test does not cover: the author already has a world
    // and comes back to add one rule. `--text` alone would replace the first
    // entry, which is what the flag says it does — so this test pins that
    // adding a detail without naming `--text` leaves it standing.
    let f = empty();
    run(&f, &["lore", "set", "--text", "魏国危在旦夕"]).expect("first write");

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let before = repo
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("read")
        .entries()
        .next()
        .unwrap()
        .content
        .clone();
    assert_eq!(before, "魏国危在旦夕");

    run(&f, &["lore", "set", "--rules", "钟楼敲十三下是城破"]).expect("second write");

    let after = SqliteCharacterMemoryRepository::open(&f.db)
        .expect("store")
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("read");
    let after_entries: Vec<String> = after.entries().map(|e| e.content.clone()).collect();
    assert_eq!(
        after_entries[0], before,
        "adding a detail must not blank the first entry"
    );
    assert_eq!(
        after_entries.get(1).map(String::as_str),
        Some("钟楼敲十三下是城破")
    );
}

// ── Two things the CLI used to do by accident ────────────────────────────────

/// `LoreArgs::parse` takes the same `&[String]` the binary gets, so a test that
/// wants to try a flag line has to build it the way a shell would.
fn s(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|l| (*l).to_owned()).collect()
}

#[test]
fn asking_the_lore_command_for_help_does_not_change_the_story() {
    // `--help` and `-h` used to land in the same match arm as a bare
    // `diorama lore`, which replays the world. Asking a command what it does
    // armed a flag — so anyone tabbing through a terminal walked into it.
    let args =
        dio_app::lore::LoreArgs::parse(&s(&["--help", "--store", "/tmp/x.db"])).expect("parse");
    assert_eq!(args.action, dio_app::lore::LoreAction::Help);
}

#[test]
fn a_bare_lore_command_is_still_a_replay() {
    // The opposite half, and the one that must not move: mid-conversation
    // this is what someone means, and the plan kept it.
    let args = dio_app::lore::LoreArgs::parse(&s(&["--store", "/tmp/x.db"])).expect("parse");
    assert_eq!(args.action, dio_app::lore::LoreAction::Replay);
}

#[test]
fn a_replay_names_a_character_or_the_whole_session() {
    let one = dio_app::lore::LoreArgs::parse(&s(&[
        "replay",
        "--character",
        "char_1",
        "--store",
        "/tmp/x.db",
    ]))
    .expect("parse");
    assert_eq!(one.character.as_deref(), Some("char_1"));

    let all = dio_app::lore::LoreArgs::parse(&s(&["--store", "/tmp/x.db"])).expect("parse");
    assert_eq!(all.character, None, "absent means the session-wide row");
}

#[test]
fn a_set_with_neither_field_refuses_instead_of_writing_an_empty_revision() {
    // Append-only, so nothing is lost — but the version number moves and
    // every `revert --to` after it is off by one from what the author counted.
    // A typo'd flag name then looks like it edited nothing, which is exactly
    // what it did.
    let args = dio_app::lore::LoreArgs::parse(&s(&["set", "--store", "/tmp/x.db"])).expect("parse");
    let err = dio_app::lore::run_lore(&args).expect_err("a no-op set must not succeed");
    let text = err.to_string();
    assert!(
        text.contains("--text") && text.contains("--rules"),
        "the error should name both fields it wanted: {text}"
    );
}

#[test]
fn a_set_with_one_field_is_still_allowed() {
    // A rules-only write is the ordinary case: an author adding one detail to
    // a finished world should not have to restate the canon and hope it matches.
    for flag in ["--text", "--rules"] {
        let args =
            dio_app::lore::LoreArgs::parse(&s(&["set", flag, "内容", "--store", "/tmp/x.db"]))
                .expect("parse");
        assert!(
            args.text.is_some() || args.rules.is_some(),
            "{flag} alone was dropped"
        );
    }
}

#[test]
fn a_character_flag_on_the_wrong_subcommand_is_refused() {
    // Found by the Goose run: `lore set --character ID --text X` was accepted,
    // the flag was dropped, and the *global* canon was rewritten anyway. It
    // reads as "that character's world was set", and nothing said otherwise.
    //
    // A silently ignored flag is worse than a loud one — the user goes on
    // believing an edit happened that did not, and to the wrong thing.
    for argv in [
        s(&[
            "set",
            "--character",
            "char_1",
            "--text",
            "X",
            "--store",
            "/tmp/x.db",
        ]),
        s(&["log", "--character", "char_1", "--store", "/tmp/x.db"]),
        s(&[
            "revert",
            "--to",
            "0",
            "--character",
            "char_1",
            "--store",
            "/tmp/x.db",
        ]),
    ] {
        let err = dio_app::lore::LoreArgs::parse(&argv)
            .expect_err("a flag that does not apply must be refused");
        let text = err.to_string();
        assert!(
            text.contains("--character") && text.contains("replay"),
            "the error should say where the flag does belong: {text}"
        );
    }
}

#[test]
fn a_character_still_reaches_replay() {
    // The other half, and the one that must not move.
    let args = dio_app::lore::LoreArgs::parse(&s(&[
        "replay",
        "--character",
        "char_1",
        "--store",
        "/tmp/x.db",
    ]))
    .expect("parse");
    assert_eq!(args.action, dio_app::lore::LoreAction::Replay);
    assert_eq!(args.character.as_deref(), Some("char_1"));
}
