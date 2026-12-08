//! Tests for [`ChatSession`]: the driver, not the engine.
//!
//! The technique is the one every chat test in this crate already uses — a
//! scripted [`dio_llm::ChatModel`] and a temporary cast and store, driven
//! in-process, with the protocol bytes read out of a buffer. What is new here is
//! that half of those runs go through the *driver's* reader and writer instead of
//! `PipedLines` and a `Vec<u8>`, and the two are then compared line for line:
//! that comparison is the whole behavioural claim of this module.
//!
//! No test here opens a socket, sets an environment variable, or waits on a
//! provider.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;
use dio_core::CharacterCard;
use dio_llm::{
    ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, StubWriteModel,
};

use crate::bg_jobs::{BgJobRunner, QueueBackoff};
use crate::cards::{create_card_in, CardLibrary, IdNamespace};
use crate::chat::{run_chat_multi_char, run_chat_multi_char_announcing, MultiCharSpec, PipedLines};
use crate::store;
use crate::Settings;

use super::*;

/// How long a test is willing to wait for an event before calling the driver
/// dead. Generous, because the assertions that matter are about *ordering* and
/// *outcome*, not about latency; the one latency assertion measures `cancel()`,
/// which has its own, much shorter budget.
const WAIT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// The fixture: a cast, a store, and a scripted model
// ---------------------------------------------------------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    store: PathBuf,
    me: String,
    user: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let store = dir.path().join("memory.db");

    let me = create_card_in(
        &cards,
        IdNamespace::Cast,
        "GhostClerk",
        "human",
        "a ferryman's clerk",
    )
    .expect("cast card")
    .card
    .character_id
    .to_string();
    let user = create_card_in(
        &cards,
        IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        store,
        me,
        user,
    }
}

/// Wipe what a run leaves behind, so the reference run and the driven run start
/// on the same bytes: **the same argv, the same paths, an empty world**.
///
/// Sharing the paths rather than using two temporary directories is the point —
/// a path that appears in the protocol would otherwise make the two runs differ
/// for a reason that has nothing to do with the driver.
fn reset_store(f: &Fixture) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", f.store.display(), suffix));
    }
    let stem = f
        .store
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("memory")
        .to_owned();
    if let Some(parent) = f.store.parent() {
        let _ = std::fs::remove_dir_all(parent.join(format!("{stem}.jobs")));
    }
}

/// Settings as data. `state_settle_wait` is shortened for the same reason every
/// chat test shortens it: a millisecond of wall clock is not what is under test.
fn settings() -> Settings {
    Settings {
        state_settle_wait: Duration::from_millis(200),
        ..Settings::default()
    }
}

fn roster(f: &Fixture) -> Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)> {
    let library = CardLibrary::load_dir(&f.cards).expect("cards load");
    let id = CharacterId::try_new(&f.me).expect("cast id");
    let card = library.get(&id).expect("the card is on file").card.clone();
    vec![(
        id,
        card,
        CharacterPosition::new("冥界", "渡口", "石阶"),
        HealthStatus::Normal,
    )]
}

fn spec(f: &Fixture) -> String {
    format!("{}@冥界:渡口:石阶", f.me)
}

/// The request a host would build — and, through [`ChatSessionRequest::to_args`],
/// the `ChatArgs` the child's argv used to produce.
fn request(f: &Fixture) -> ChatSessionRequest {
    ChatSessionRequest {
        cards_dir: f.cards.display().to_string(),
        user: f.user.clone(),
        character: Some(f.me.clone()),
        characters: vec![spec(f)],
        store: Some(f.store.display().to_string()),
        session: SessionChoice::Existing("s1".to_owned()),
        window: None,
        dump: None,
        dump_chat: None,
        settings: settings(),
    }
}

/// A model that answers from a list, then keeps its silence.
struct Scripted {
    script: Mutex<VecDeque<String>>,
}

impl Scripted {
    fn new(script: &[&str]) -> Self {
        Self {
            script: Mutex::new(script.iter().map(|s| (*s).to_string()).collect()),
        }
    }
}

impl ChatModel for Scripted {
    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let mut script = self.script.lock().unwrap();
        Ok(ChatReply::new(
            script
                .pop_front()
                .unwrap_or_else(|| "（保持沉默）".to_owned()),
        ))
    }

    fn metadata(&self) -> &ChatModelMetadata {
        static META: OnceLock<ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| ChatModelMetadata {
            provider: "scripted".into(),
            model: "driver-e2e".into(),
        })
    }
}

/// A model that panics mid-reply, which is the shape of "the engine died" that
/// no exit code exists to report any more.
struct Panicking;

impl ChatModel for Panicking {
    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        panic!("the model reached into the conversation and threw up its hands")
    }

    fn metadata(&self) -> &ChatModelMetadata {
        static META: OnceLock<ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| ChatModelMetadata {
            provider: "panicking".into(),
            model: "boom".into(),
        })
    }
}

// ---------------------------------------------------------------------------
// Collecting a driven conversation
// ---------------------------------------------------------------------------

/// Read the stream until the terminal event, with a deadline.
///
/// The deadline is what makes "does not hang" a *tested* property instead of an
/// assumption: a driver that stalls fails here with the lines it did manage to
/// deliver, rather than running until CI gives up.
fn collect(stream: &mut ChatEventStream) -> (Vec<String>, ChatOutcome) {
    let deadline = Instant::now() + WAIT;
    let mut lines = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let event = stream.next_event_within(remaining).unwrap_or_else(|| {
            panic!(
                "the conversation went silent without reporting an outcome; lines so far: {lines:?}"
            )
        });
        match event {
            ChatEvent::Line(line) => lines.push(line),
            ChatEvent::Ended(outcome) => return (lines, outcome),
        }
    }
}

/// The same conversation, driven the way the CLI drives it: a pipe in, a buffer
/// out. This is the reference the driver is compared against — both the bytes
/// and the turn count the loop reports.
fn reference_run(f: &Fixture, script: &[&str]) -> (Vec<String>, usize) {
    reset_store(f);
    let args = request(f).to_args().expect("the request parses");
    let mut out: Vec<u8> = Vec::new();
    let turns = run_chat_multi_char(
        &args,
        &settings(),
        &mut PipedLines::new(std::io::Cursor::new(script.join("\n"))),
        &mut out,
        &Scripted::new(script),
        "stub://offline",
        // No write model: no queue, no lanes, nothing announcing on its own.
        // Every line in the buffer is then the loop's own doing, which is what
        // the comparison below claims.
        None::<StubWriteModel>,
        None,
        None,
        roster(f),
    )
    .expect("the piped conversation runs");
    let lines = String::from_utf8(out)
        .expect("the protocol is utf-8")
        .lines()
        .map(str::to_owned)
        .collect();
    (lines, turns)
}

/// Drive the same script through the driver's channel, handing over every line
/// before the engine has asked for any of them.
fn driven_lines(f: &Fixture, script: &[&str]) -> (Vec<String>, ChatOutcome) {
    // The world has to be as empty as it was for the reference run, or the two
    // differ for a reason that has nothing to do with the driver.
    reset_store(f);
    let (session, mut stream) = scripted_session(f, script);
    for line in script {
        session
            .send_line(line)
            .expect("the conversation takes a queued line");
    }
    collect(&mut stream)
}

fn scripted_session(f: &Fixture, script: &[&str]) -> (ChatSession, ChatEventStream) {
    let cards = f.cards.clone();
    let me = f.me.clone();
    let script: Vec<String> = script.iter().map(|s| (*s).to_string()).collect();
    ChatSession::start_with(request(f), move |args, settings, source, out, announcer| {
        let roster = {
            let library = CardLibrary::load_dir(&cards).expect("cards load");
            let id = CharacterId::try_new(&me).expect("cast id");
            let card = library.get(&id).expect("the card").card.clone();
            vec![(
                id,
                card,
                CharacterPosition::new("冥界", "渡口", "石阶"),
                HealthStatus::Normal,
            )]
        };
        let refs: Vec<&str> = script.iter().map(String::as_str).collect();
        let model = Scripted::new(&refs);
        run_chat_multi_char_announcing(
            args,
            settings,
            source,
            out,
            &model,
            "stub://offline",
            None::<StubWriteModel>,
            None,
            None,
            roster,
            announcer,
        )
    })
    .expect("the session starts")
}

// ---------------------------------------------------------------------------
// The argv is still the argv
// ---------------------------------------------------------------------------

#[test]
fn the_request_builds_the_args_the_child_argv_carried() {
    let f = fixture();
    let args = request(&f).to_args().expect("parses");
    assert_eq!(args.cards, f.cards.display().to_string());
    assert_eq!(args.character.to_string(), f.me);
    assert_eq!(args.user.to_string(), f.user);
    assert_eq!(args.session.as_deref(), Some("s1"));
    assert!(
        !args.new_story,
        "an existing session must not ask for a new one"
    );
    assert_eq!(
        args.store.as_deref(),
        Some(f.store.to_str().expect("utf-8 path"))
    );
    assert_eq!(args.characters.len(), 1, "the cast travels through");
    // The position suffix is parsed by `ChatArgs::parse`, not re-implemented
    // here — that is why the driver hands over the argv form at all. Comparing
    // the whole spec is what proves the round trip: id, position and health all
    // have to land where the child's argv put them.
    assert_eq!(
        args.characters[0],
        MultiCharSpec {
            character_id: CharacterId::try_new(&f.me).expect("cast id"),
            position: CharacterPosition::new("冥界", "渡口", "石阶"),
            health: HealthStatus::Normal,
        }
    );
}

#[test]
fn the_position_shapes_the_ui_sends_survive_the_argv_round_trip() {
    let f = fixture();

    // The UI builds `id@realm:zone:scene:detail`; the 4th field is the one the
    // fixture above leaves off, so it needs its own run through the parser.
    let detailed = {
        let mut r = request(&f);
        r.characters = vec![format!("{}@冥界:渡口:石阶:角落", f.me)];
        r.to_args().expect("four-field spec parses").characters[0]
            .position
            .clone()
    };
    assert_eq!(
        detailed,
        CharacterPosition::new("冥界", "渡口", "石阶").with_detail("角落")
    );

    // A bare id is not a missing position: it is the empty one, and the engine
    // reads "" differently from a field it never received.
    let bare = {
        let mut r = request(&f);
        r.characters = vec![f.me.clone()];
        r.to_args().expect("bare id parses").characters[0]
            .position
            .clone()
    };
    assert_eq!(bare, CharacterPosition::new("", "", ""));
}

#[test]
fn a_new_story_and_a_resumed_one_are_the_two_switches_they_used_to_be() {
    let f = fixture();
    let mut fresh = request(&f);
    fresh.session = SessionChoice::New;
    let argv = fresh.to_argv();
    assert!(argv.contains(&"--new".to_owned()), "{argv:?}");
    assert!(
        !argv.iter().any(|a| a == "--session"),
        "--new and --session are mutually exclusive in the CLI; the request keeps them apart"
    );
    assert!(fresh.to_args().expect("parses").new_story);

    let windowed = {
        let mut r = request(&f);
        r.window = Some(12);
        r.dump = Some("/tmp/out.dump".to_owned());
        r.to_argv()
    };
    assert!(windowed.contains(&"--window".to_owned()));
    assert!(windowed.contains(&"12".to_owned()));
    assert!(windowed.contains(&"--dump".to_owned()));
}

// ---------------------------------------------------------------------------
// Byte identity, in both directions
// ---------------------------------------------------------------------------

#[test]
fn a_driven_conversation_prints_the_lines_the_piped_one_printed() {
    let f = fixture();
    let script = ["你好", "/quit"];

    let (expected, recorded) = reference_run(&f, &script);
    let (actual, outcome) = driven_lines(&f, &script);

    assert_eq!(
        actual, expected,
        "the driver must not add, drop, reorder, or clean a single protocol line"
    );
    assert_eq!(
        outcome,
        ChatOutcome::Ended { recorded },
        "the loop's own turn count travels through, and a cancel-shaped outcome \
         here would be a lie (reference recorded {recorded})"
    );
    assert!(
        recorded > 0,
        "the reference run has to be a real conversation, not an empty one: {expected:?}"
    );

    // The comparison above is only worth something if it has teeth: the same
    // bytes, including the ones the protocol is known to carry badly (the
    // prompt prefixing the next line), and in the same order.
    assert!(
        expected.iter().any(|l| l.contains("@busy 1")),
        "the reference run really produced a round: {expected:?}"
    );
    assert!(
        expected.last().map(|l| l.ends_with("> ")).unwrap_or(false),
        "the trailing prompt is delivered as the last partial line, exactly as a \
         flushed stdout delivered it: {expected:?}"
    );
    assert_eq!(
        actual.last().expect("something to compare"),
        expected.last().expect("something to compare")
    );
}

#[test]
fn a_line_queued_on_the_channel_reads_like_the_same_line_on_stdin() {
    let f = fixture();
    let script = ["第一句", "第二句", "/quit"];

    let (expected, recorded) = reference_run(&f, &script);

    // Now delivered *while the engine is waiting at the prompt*, one at a time,
    // which is what a person typing does and a pipe never is.
    reset_store(&f);
    let (session, mut stream) = scripted_session(&f, &script);
    let mut actual = Vec::new();
    let mut next = script.iter();
    let outcome = loop {
        let event = stream
            .next_event_within(WAIT)
            .expect("the conversation produces, or it fails this test");
        match event {
            ChatEvent::Line(line) => {
                actual.push(line.clone());
                // `@busy 0` is written at the top of every iteration, before the
                // read: at that moment the engine is about to block for input.
                if line.contains("@busy 0") {
                    if let Some(line) = next.next() {
                        session.send_line(line).expect("the prompt is waiting");
                    }
                }
            }
            ChatEvent::Ended(outcome) => break outcome,
        }
    };

    assert_eq!(
        actual, expected,
        "where a turn comes from cannot be visible in what the conversation prints"
    );
    assert_eq!(outcome, ChatOutcome::Ended { recorded });
}

#[test]
fn a_text_with_newlines_arrives_as_that_many_turns() {
    // The old path wrote `writeln!(stdin, "{message}")`, so a message carrying a
    // newline *was* two turns. Nothing here gets to decide that quietly.
    let f = fixture();
    let script = ["第一", "第二", "/quit"];
    let (expected, recorded) = reference_run(&f, &script);

    reset_store(&f);
    let (session, mut stream) = scripted_session(&f, &script);
    session
        .send_line("第一\n第二\n")
        .expect("two turns in one call");
    session.send_line("/quit").expect("and a third");
    let (lines, outcome) = collect(&mut stream);
    assert_eq!(
        outcome,
        ChatOutcome::Ended { recorded },
        "one call, two turns: the same count the piped script produced"
    );
    assert_eq!(
        lines, expected,
        "and the same conversation, because a trailing newline must not invent an \
         empty third turn"
    );
    assert!(
        lines.iter().any(|l| l.contains("@busy 1")),
        "two rounds ran: {lines:?}"
    );
}

// ---------------------------------------------------------------------------
// The three outcomes
// ---------------------------------------------------------------------------

#[test]
fn cancel_reports_cancelled_and_not_aborted() {
    let f = fixture();
    reset_store(&f);
    let (session, mut stream) = scripted_session(&f, &["你好"]);
    // Wait until the engine is parked at the prompt, which is the only moment a
    // cancel is supposed to be instant.
    wait_for(&mut stream, "@busy 0");

    let started = Instant::now();
    let report = session.cancel();
    let elapsed = started.elapsed();

    match report {
        CancelReport::Joined { outcome } => {
            assert_eq!(outcome, ChatOutcome::Cancelled);
        }
        CancelReport::Signalled => {
            panic!("a conversation waiting for input must be joinable inside the budget")
        }
    }
    assert!(
        elapsed < DEFAULT_CANCEL_BUDGET,
        "cancel() is called from a button; it took {elapsed:?} of a {:?} budget",
        DEFAULT_CANCEL_BUDGET
    );

    // The stream says the same thing the handle does, and nothing after it.
    let mut lines = Vec::new();
    loop {
        match stream.next_event_within(WAIT).expect("the terminal event") {
            ChatEvent::Line(line) => lines.push(line),
            ChatEvent::Ended(outcome) => {
                assert_eq!(outcome, ChatOutcome::Cancelled, "lines: {lines:?}");
                assert!(!outcome.is_clean(), "a cancel is not a clean end");
                assert!(
                    outcome.is_cancelled(),
                    "and it is not a failure either: {outcome}"
                );
                assert!(outcome.message().is_none(), "nothing to show: {outcome}");
                break;
            }
        }
    }
    assert!(!session.is_live());
    assert_eq!(session.outcome(), Some(ChatOutcome::Cancelled));
    assert!(
        session.send_line("再说一句").is_err(),
        "a stopped conversation cannot be handed another turn"
    );
}

#[test]
fn cancel_is_idempotent_and_safe_after_the_end() {
    let f = fixture();
    let (_lines, outcome) = driven_lines(&f, &["你好", "/quit"]);
    assert!(outcome.is_clean(), "{outcome}");
    // Same session object, two cancels after the fact: no panic, no hang, and
    // the outcome does not change under a second look.
    let (session, mut stream) = scripted_session(&f, &["/quit"]);
    session.send_line("/quit").expect("queued");
    let (_lines, outcome) = collect(&mut stream);
    assert_eq!(outcome, ChatOutcome::Ended { recorded: 0 });
    let first = session.cancel();
    let second = session.cancel();
    for report in [first, second] {
        match report {
            CancelReport::Joined { outcome } => {
                assert_eq!(outcome, ChatOutcome::Ended { recorded: 0 })
            }
            CancelReport::Signalled => panic!("already finished"),
        }
    }
}

#[test]
fn a_host_closing_the_application_can_hand_over_the_input_and_wait() {
    // `close_chat_for_exit` in the Tauri host does exactly two things in a row:
    // `end_input()` (the stdin EOF the child used to get when the app closed and
    // the pipe write end went away) and a bounded wait, cancelling only if that
    // wait runs out. Neither half is expressible with `cancel_within`, which asks
    // for a stop the closing host is not asking for, so both halves are pinned
    // here.
    let f = fixture();
    reset_store(&f);
    let (session, mut stream) = parked_session(&f);
    wait_for(&mut stream, "@parked");

    // Alive, parked at the prompt: a budget cannot make that finished, and a
    // `true` here would let the host close the window on a conversation that is
    // still waiting for the person.
    assert!(
        !session.wait_until_finished(Duration::from_millis(200)),
        "a conversation still parked at the prompt has not finished"
    );
    assert!(session.is_live(), "and nothing about the wait stopped it");

    session.end_input().expect("the input closes");
    assert!(
        session.wait_until_finished(WAIT),
        "told there is no more input, the conversation finishes inside the budget"
    );
    assert_eq!(
        session.outcome(),
        Some(ChatOutcome::Ended { recorded: 0 }),
        "and it ends the way an emptied stdin ended it — not cancelled, which \
         would tell the person their own shutdown was a failure"
    );

    // The stream agrees with the handle, because a host that is closing reads
    // one and reports the other.
    let (_lines, outcome) = collect(&mut stream);
    assert_eq!(outcome, ChatOutcome::Ended { recorded: 0 });
    // Waiting again is free: the outcome already exists.
    assert!(session.wait_until_finished(Duration::from_millis(0)));
}

#[test]
fn a_panicking_engine_is_an_abort_that_carries_its_message() {
    let f = fixture();
    reset_store(&f);
    let marker = "the scripted engine gave up on purpose";
    let (session, mut stream) = ChatSession::start_with(
        request(&f),
        move |args, _settings, source, out, _announcer| {
            // It also *writes* before panicking: the bytes it managed to produce are
            // the host's, and dropping them would hide half of what happened.
            writeln!(out, "@echo {}", args.cards)
                .map_err(|e| crate::AppError::Io(e.to_string()))?;
            let _ = source;
            panic!("{marker}");
        },
    )
    .expect("the session starts");

    let (lines, outcome) = collect(&mut stream);
    let message = match &outcome {
        ChatOutcome::Aborted { message } => message.clone(),
        other => panic!("a panic must be an abort, not {other:?} — lines: {lines:?}"),
    };
    assert!(
        message.contains(marker),
        "the abort has to say what happened: {message}"
    );
    assert!(
        message.contains(&session.token().to_string()),
        "and name which conversation died: {message}"
    );
    assert!(!outcome.is_clean(), "an abort never looks clean");
    assert!(
        lines.iter().any(|l| l.starts_with("@echo ")),
        "the line written before the panic still arrives: {lines:?}"
    );
    assert!(
        !session.is_live(),
        "a dead thread never leaves a live session"
    );
    // Cancel is still callable, and still returns: the thread is already gone,
    // so this is a lookup rather than a wait.
    assert!(matches!(session.cancel(), CancelReport::Joined { .. }));
}

#[test]
fn a_model_that_panics_inside_the_real_loop_leaves_no_live_session() {
    // The case the child process used to absorb by dying: the panic is now two
    // frames inside this process, and the loop owns a `BgJobRunner` whose lanes
    // must be joined on the way out — the one place a "crash" could hang.
    let f = fixture();
    reset_store(&f);
    let cards = f.cards.clone();
    let me = f.me.clone();
    let (session, mut stream) = ChatSession::start_with(
        request(&f),
        move |args, settings, source, out, announcer| {
            let library = CardLibrary::load_dir(&cards).expect("cards load");
            let id = CharacterId::try_new(&me).expect("cast id");
            let card = library.get(&id).expect("the card").card.clone();
            let roster = vec![(
                id,
                card,
                CharacterPosition::new("冥界", "渡口", "石阶"),
                HealthStatus::Normal,
            )];
            run_chat_multi_char_announcing(
                args,
                settings,
                source,
                out,
                &Panicking,
                "stub://offline",
                // A write model means the loop spawns a real runner, so the
                // unwind has lanes to join — which is the hang this asserts
                // against.
                Some(StubWriteModel::new()),
                None,
                None,
                roster,
                announcer,
            )
        },
    )
    .expect("the session starts");
    session.send_line("你好").expect("the turn is queued");

    // `collect`'s own deadline is what makes this a *bounded* wait: a thread
    // stranded inside the runner's drop fails here, with the lines it managed
    // to deliver, rather than hanging the suite.
    let (lines, outcome) = collect(&mut stream);
    match &outcome {
        ChatOutcome::Aborted { message } => assert!(
            message.contains("the model reached into the conversation"),
            "the panic message is the report: {message}"
        ),
        other => panic!("a model panic must not read as {other:?}; lines: {lines:?}"),
    }
    assert!(!session.is_live(), "and no session survives its own thread");
    // A cancel after the fact is a lookup, not a wait.
    assert!(session.cancel().is_joined());
}

#[test]
fn an_error_from_the_engine_is_an_abort() {
    let f = fixture();
    reset_store(&f);
    let (_session, mut stream) = ChatSession::start_with(request(&f), |_, _, _, _, _| {
        Err(crate::AppError::Turn(
            "the store refused to open".to_owned(),
        ))
    })
    .expect("the session starts");
    let (_lines, outcome) = collect(&mut stream);
    assert_eq!(
        outcome,
        ChatOutcome::Aborted {
            message: "the store refused to open".to_owned()
        },
        "`Err` is reported as what it said, and is never a clean end"
    );
    assert!(!outcome.is_clean());
}

// ---------------------------------------------------------------------------
// `@bg-job` on the same stream as everything else
// ---------------------------------------------------------------------------

#[test]
fn a_background_job_announce_arrives_on_the_conversation_stream() {
    // The runner is built the way the loop builds it, with the announcer the
    // driver handed down, so this exercises the real path: lane thread →
    // `announce` → the host's single stream.
    let f = fixture();
    reset_store(&f);
    let queue_path = f.store.with_extension("driver.jobs");
    let store_path = f.store.clone();
    let (session, mut stream) = ChatSession::start_with(
        request(&f),
        move |args, _settings, _source, out, announcer| {
            let repo = store::open(&store_path).expect("the store opens");
            let mut queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
                db_path: queue_path.clone(),
                ..Default::default()
            })
            .expect("the queue opens");
            let runner = BgJobRunner::spawn_with_announcer(
                queue_path.clone(),
                repo,
                Some(StubWriteModel::new()),
                None,
                None,
                Duration::from_millis(10),
                QueueBackoff::default(),
                args.session.clone().unwrap_or_else(|| "s1".to_owned()),
                // No card generation in this fixture.
                None,
                announcer,
            );
            // A payload the write lane refuses: it still has to report that it
            // refused, and the report is the line under test.
            let job_id = queue
                .submit(dio_bg_queue::JobKind::WriteLlm, serde_json::json!({}), None)
                .expect("a job is queued");
            let outcome = runner
                .wait_for_job(&job_id, Duration::from_secs(20))
                .expect("the lane reports back");
            let announced_kind = format!("{outcome:?}");
            // Dropped here, so the lane threads are joined before this returns.
            drop(runner);
            drop(queue);
            writeln!(out, "@echo {announced_kind}").map_err(io_err)?;
            Ok(0)
        },
    )
    .expect("the session starts");

    let (lines, _outcome) = collect(&mut stream);
    let announced: Vec<&String> = lines.iter().filter(|l| l.starts_with("@bg-job ")).collect();
    assert_eq!(
        announced.len(),
        1,
        "the finished job's line is on the stream, once: {lines:?}"
    );
    // Read back as the type the UI's reader parses, so "the same bytes" is a
    // checked claim and not a comment: same prefix, same object, same labels.
    let dto: crate::bg_jobs::BgJobOutcomeDto =
        serde_json::from_str(&announced[0]["@bg-job ".len()..])
            .expect("the announced payload is the JSON the reader parses");
    assert_eq!(dto.status, "trouble", "a refused job says so: {dto:?}");
    assert!(dto.error_redacted.is_some(), "and says what: {dto:?}");
    let echo_at = lines
        .iter()
        .position(|l| l.starts_with("@echo "))
        .expect("the engine's own line shares the stream");
    let job_at = lines
        .iter()
        .position(|l| l.starts_with("@bg-job "))
        .expect("the lane's line shares it too");
    assert!(
        job_at < echo_at,
        "one stream, one order: the announce was queued before the engine's own \
         line, and the consumer must not be able to see it the other way round: {lines:?}"
    );
    assert!(!session.is_live());
}

#[test]
fn an_announcer_line_and_a_written_line_cannot_split_each_other() {
    // Two producers, one stream: the lane's line and the loop's line must each
    // arrive whole. Interleaving inside a line is the failure this rules out.
    let queue = Arc::new(EventQueue::new(16));
    let announcer = QueueAnnouncer {
        queue: Arc::clone(&queue),
    };
    let mut writer = ProtocolWriter::new(Arc::clone(&queue));
    announcer.announce("@bg-job {\"job_id\":\"a\"}");
    writer
        .write_all(b"@busy 1\n")
        .expect("the writer accepts bytes");
    drop(writer);

    let first = queue.try_next_event().expect("the announce came out whole");
    assert_eq!(
        first.as_line().expect("a line"),
        "@bg-job {\"job_id\":\"a\"}",
        "the announcer adds the newline stdout used to carry, and nothing else"
    );
    assert_eq!(
        queue.try_next_event().expect("the busy line").as_line(),
        Some("@busy 1")
    );
}

// ---------------------------------------------------------------------------
// The writer and the reader, on their own
// ---------------------------------------------------------------------------

#[test]
fn a_partial_line_waits_for_its_newline() {
    let queue = Arc::new(EventQueue::new(8));
    let mut writer = ProtocolWriter::new(Arc::clone(&queue));
    writer.write_all(b"@bus").expect("bytes are accepted");
    writer.flush().expect("a flush cannot invent a line");
    assert!(
        queue.try_next_event().is_none(),
        "`@bus` is not a protocol line and must not reach the parser"
    );
    writer.write_all(b"y 1\n").expect("the rest arrives");
    assert_eq!(
        queue.try_next_event().expect("now it is a line").as_line(),
        Some("@busy 1")
    );
    assert!(queue.try_next_event().is_none(), "and only one line");
}

#[test]
fn a_write_may_carry_several_lines_and_keeps_their_order() {
    let queue = Arc::new(EventQueue::new(8));
    let mut writer = ProtocolWriter::new(Arc::clone(&queue));
    writer
        .write_all("第一行\n第二行\n第三".as_bytes())
        .expect("one write, two lines and a remainder");
    assert_eq!(
        queue.try_next_event().expect("first").as_line(),
        Some("第一行")
    );
    assert_eq!(
        queue.try_next_event().expect("second").as_line(),
        Some("第二行")
    );
    assert!(
        queue.try_next_event().is_none(),
        "the remainder is not a line yet"
    );
    drop(writer);

    // The remainder is what a flushed stdout handed over at exit.
    let queue = Arc::new(EventQueue::new(8));
    let mut writer = ProtocolWriter::new(Arc::clone(&queue));
    writer.write_all(b"> ").expect("a prompt");
    writer.finish();
    assert_eq!(
        queue
            .try_next_event()
            .expect("the prompt is delivered")
            .as_line(),
        Some("> ")
    );
    assert!(
        queue.try_next_event().is_none(),
        "an empty buffer delivers nothing"
    );
}

#[test]
fn a_line_written_in_pieces_of_a_multibyte_character_still_arrives_whole() {
    // Splitting on the `\n` byte is safe because no UTF-8 sequence contains it —
    // and an engine that writes one `writeln!` per line can still be handed a
    // buffer that the caller chose to cut.
    let queue = Arc::new(EventQueue::new(8));
    let mut writer = ProtocolWriter::new(Arc::clone(&queue));
    let text = "她说「好」\n";
    let bytes = text.as_bytes();
    writer
        .write_all(&bytes[..5])
        .expect("a cut inside a character");
    assert!(queue.try_next_event().is_none());
    writer.write_all(&bytes[5..]).expect("the rest of it");
    assert_eq!(
        queue.try_next_event().expect("one whole line").as_line(),
        Some("她说「好」")
    );
}

#[test]
fn the_reader_parks_at_the_prompt_instead_of_guessing_at_one() {
    // Two properties in one shape: the engine must *wait* for the line rather
    // than answer early (a phantom EOF), and it must draw the prompt exactly
    // once — a reader that polled the channel in a loop would prefix the next
    // line with one `> ` per lap, which is a spin made visible.
    let f = fixture();
    reset_store(&f);
    let (session, mut stream) = ChatSession::start_with(request(&f), |_, _, source, out, _| {
        writeln!(out, "@waiting").map_err(io_err)?;
        match source.next_line("> ", out).map_err(io_err)? {
            Spoken::Line(line) => writeln!(out, "@got {line}"),
            Spoken::EndOfInput => writeln!(out, "@eof"),
            Spoken::Cancelled => writeln!(out, "@cancelled"),
        }
        .map_err(io_err)?;
        Ok(1)
    })
    .expect("the session starts");

    // The engine is at the prompt: that line proves it got as far as the read.
    let first = stream
        .next_event_within(WAIT)
        .expect("the engine reports waiting");
    assert_eq!(first.as_line(), Some("@waiting"));

    // And it stays there. Nothing arrives on its own — no early `@eof`, no
    // invented line — while the host has sent nothing.
    assert!(
        stream
            .next_event_within(Duration::from_millis(300))
            .is_none(),
        "a reader that does not block produces output before there is input"
    );

    session.send_line("喂").expect("a turn is handed over");
    let mut answer = None;
    let deadline = Instant::now() + WAIT;
    while answer.is_none() {
        let event = stream
            .next_event_within(deadline.saturating_duration_since(Instant::now()))
            .expect("the queued line reaches the engine");
        match event {
            ChatEvent::Line(line) if line.contains("@got") => answer = Some(line),
            ChatEvent::Line(_) => continue,
            ChatEvent::Ended(outcome) => panic!("ended on {outcome} before the line arrived"),
        }
    }
    assert_eq!(
        answer.expect("an answer"),
        "> @got 喂",
        "one prompt drawn, one line read, no spin in between"
    );
    let (_lines, outcome) = collect(&mut stream);
    assert_eq!(outcome, ChatOutcome::Ended { recorded: 1 });
}

// ---------------------------------------------------------------------------
// The slot: identity without a pid
// ---------------------------------------------------------------------------

#[test]
fn tokens_are_distinct_and_monotonic() {
    let f = fixture();
    reset_store(&f);
    let (first, mut s1) = empty_session(&f);
    let (second, mut s2) = empty_session(&f);
    assert_ne!(first.token(), second.token());
    assert!(
        second.generation() > first.generation(),
        "a generation that can repeat is a token that will one day match the \
         wrong conversation"
    );
    assert_eq!(first.token().generation(), first.generation());
    let (_lines, outcome) = collect(&mut s1);
    assert!(outcome.is_clean(), "{outcome}");
    let (_lines, outcome) = collect(&mut s2);
    assert!(outcome.is_clean(), "{outcome}");
}

#[test]
fn a_slot_releases_only_the_conversation_it_holds() {
    let f = fixture();
    reset_store(&f);
    let (first, mut s1) = empty_session(&f);
    let (_lines, _outcome) = collect(&mut s1);
    let (second, mut s2) = empty_session(&f);
    let (_lines, _outcome) = collect(&mut s2);

    let slot = ChatSlot::new();
    assert!(
        slot.install(first.clone()).is_none(),
        "an empty slot hands back nobody"
    );
    // Installing over an occupant returns it rather than cancelling it: "restart
    // with a new cast" and "a second window opened" want different answers.
    let displaced = slot
        .install(second.clone())
        .expect("something was displaced");
    assert_eq!(displaced.token(), first.token());
    assert_eq!(slot.current_token(), Some(second.token()));

    // The stale reader's report: the conversation it belongs to is no longer in
    // the slot, so the slot must stay exactly as it is.
    assert!(
        slot.take_if_current(first.token()).is_none(),
        "a finished conversation's late report must not clear the live one"
    );
    assert_eq!(slot.current_token(), Some(second.token()));
    assert!(slot.is_current(second.token()));
    assert!(!slot.is_current(first.token()));
    assert!(slot.take_if_current(second.token()).is_some());
    assert_eq!(slot.current_token(), None);
    assert!(slot.take_if_current(second.token()).is_none());
}

#[test]
fn a_slot_can_replace_and_stop_what_it_held() {
    let f = fixture();
    reset_store(&f);
    let (previous, mut s1) = parked_session(&f);
    wait_for(&mut s1, "@parked");
    let (fresh, mut s2) = empty_session(&f);

    // The restart path: the new conversation goes in, the old one is stopped by
    // the same call, and the caller is told which of the two it is holding.
    let slot = ChatSlot::new();
    slot.install(previous.clone());
    let report = slot
        .replace_and_cancel(fresh.clone(), DEFAULT_CANCEL_BUDGET)
        .expect("the slot was occupied");
    assert!(
        report.is_joined(),
        "a conversation parked at the prompt is joinable inside the budget"
    );
    match report {
        CancelReport::Joined { outcome } => assert_eq!(outcome, ChatOutcome::Cancelled),
        CancelReport::Signalled => unreachable!("already asserted joined"),
    }
    assert!(!previous.is_live());
    assert_eq!(
        slot.current_token(),
        Some(fresh.token()),
        "the replacement owns the slot now"
    );
    assert!(
        slot.take_if_current(previous.token()).is_none(),
        "and the old reader's late report must not empty it"
    );
    assert!(slot.is_current(fresh.token()));
    // Shut the replacement down so the test leaves no thread behind.
    assert!(slot
        .cancel_current(DEFAULT_CANCEL_BUDGET)
        .expect("somebody is in the slot")
        .is_joined());
    let (_lines, _outcome) = collect(&mut s2);
}

// ---------------------------------------------------------------------------
// The `@note` prompt-template lines
// ---------------------------------------------------------------------------

#[test]
fn seeded_notes_lead_the_stream_in_order_before_anything_the_engine_writes() {
    // The private seam `ChatSession::start` uses: what the CLI child printed
    // before its loop must arrive here as the same protocol lines, ahead of
    // every engine and lane line, because the child's stdout put them there.
    let f = fixture();
    reset_store(&f);
    let (_session, mut stream) = ChatSession::start_with_notes(
        request(&f),
        |_, _, _, out, _| {
            writeln!(out, "@idle").map_err(io_err)?;
            Ok(0)
        },
        vec![
            "提示词「旁白」：重写文件不是合法的 UTF-8".to_owned(),
            "second note".to_owned(),
        ],
    )
    .expect("the session starts");
    let (lines, _outcome) = collect(&mut stream);
    assert_eq!(
        lines,
        vec![
            "@note 提示词「旁白」：重写文件不是合法的 UTF-8".to_owned(),
            "@note second note".to_owned(),
            "@idle".to_owned(),
        ],
        "the notes are the first lines on the stream, in the order given, each \
         framed as exactly `@note <text>` with no trailing newline — and the \
         engine's own output follows them, never precedes them"
    );
}

#[test]
fn start_with_seeds_no_note_lines() {
    // `start_with` is what the byte-identity suite drives: if the seam that
    // takes no notes grew one — or any other line the engine did not write —
    // every line-for-line comparison against a reference run would drift. This
    // pins the seam's silence rather than trusting the suite to notice.
    let f = fixture();
    reset_store(&f);
    let (_session, mut stream) = ChatSession::start_with(request(&f), |_, _, _, out, _| {
        writeln!(out, "@idle").map_err(io_err)?;
        Ok(0)
    })
    .expect("the session starts");
    let (lines, outcome) = collect(&mut stream);
    assert_eq!(
        lines,
        vec!["@idle".to_owned()],
        "no note lines, nothing extra"
    );
    assert_eq!(outcome, ChatOutcome::Ended { recorded: 0 });
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn wait_for(stream: &mut ChatEventStream, needle: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let event = stream
            .next_event_within(remaining)
            .unwrap_or_else(|| panic!("never saw {needle:?}"));
        match event {
            ChatEvent::Line(line) if line.contains(needle) => return,
            ChatEvent::Line(_) => continue,
            ChatEvent::Ended(outcome) => {
                panic!("the conversation ended on {outcome} before {needle:?}")
            }
        }
    }
}

/// A session whose engine says one line and ends: enough to own a token and sit
/// in a slot, with no model, no store, and no thread left running.
fn empty_session(f: &Fixture) -> (ChatSession, ChatEventStream) {
    ChatSession::start_with(request(f), |_, _, _, out, _| {
        writeln!(out, "@idle").map_err(io_err)?;
        Ok(0)
    })
    .expect("the session starts")
}

/// A session that reaches the prompt and stays there until the host cancels it:
/// the state a UI leaves a conversation in, and the one a cancel must be able to
/// escape without waiting for a model.
fn parked_session(f: &Fixture) -> (ChatSession, ChatEventStream) {
    ChatSession::start_with(request(f), |_, _, source, out, _| {
        // A complete line, so a test can wait for *proof* that the thread has
        // reached the blocking read rather than guessing at a sleep.
        writeln!(out, "@parked").map_err(io_err)?;
        while let Spoken::Line(line) = source.next_line("> ", out).map_err(io_err)? {
            if line.trim() == "/quit" {
                break;
            }
        }
        Ok(0)
    })
    .expect("the session starts")
}

/// `io::Error` into the crate's error, with the message kept: `AppError::Io`
/// carries text rather than the typed error, so that every existing caller keeps
/// its `PartialEq`.
fn io_err(error: std::io::Error) -> crate::AppError {
    crate::AppError::Io(error.to_string())
}

// ---------------------------------------------------------------------------
// 车卡提案占住回合：暂停、恢复、不写新用户行
// ---------------------------------------------------------------------------

#[test]
fn a_card_proposal_that_outlived_a_restart_is_announced_at_startup() {
    use dio_core::card_gen::Importance;
    use dio_core::session::SessionId;

    let f = fixture();
    reset_store(&f);
    let held = crate::card_gen_tool::stage(
        f.cards.to_str().expect("utf8"),
        &SessionId::new("s1"),
        "一个信使".to_owned(),
        Importance::Minor,
        crate::card_gen::ProposalCaller::Chat,
        None,
    )
    .expect("stage a proposal");

    // 提案在上一局就存在；新一局一开口就要说出来，宿主才知道要暂停。
    let (session, mut stream) = scripted_session(&f, &[]);
    let announced = loop {
        match stream
            .next_event_within(WAIT)
            .unwrap_or_else(|| panic!("never saw the startup proposal line"))
        {
            ChatEvent::Line(line) if line.starts_with("@card-proposal ") => break line,
            ChatEvent::Line(_) => continue,
            ChatEvent::Ended(outcome) => panic!("对话提前结束：{outcome}"),
        }
    };
    assert_eq!(announced, format!("@card-proposal {held} chat"));

    // 提案占着回合，`/quit` 也会被挡回；用取消结束这一局。
    let _ = session.cancel();
}

#[test]
fn a_card_proposal_holds_the_turn_until_the_host_resolves_it() {
    use dio_core::memory::SourceType;
    use dio_core::session::SessionId;
    use dio_core::transcript::TranscriptStore;

    let f = fixture();
    reset_store(&f);

    // 角色在这一回合里用工具提一张草稿 —— 提案就是这样占住回合的。
    let tool_call = r#"{"tool": "request_card_generation", "args": {"intent": "一个在渡口等人的人", "importance": "minor"}}"#;
    let (session, mut stream) = scripted_session(&f, &[tool_call, "提案解决之后才说这句。"]);
    session.send_line("先别说。").expect("the input is queued");

    let held_id = loop {
        let event = stream
            .next_event_within(WAIT)
            .unwrap_or_else(|| panic!("never saw @card-proposal"));
        match event {
            ChatEvent::Line(line) if line.starts_with("@card-proposal ") => {
                break line
                    .split_whitespace()
                    .nth(1)
                    .expect("协议行带提案 id")
                    .to_owned();
            }
            ChatEvent::Line(_) => continue,
            ChatEvent::Ended(outcome) => panic!("提案出现后对话不该结束：{outcome}"),
        }
    };
    let pending = crate::card_pending::PendingStore::new(&f.cards);
    assert!(pending.read(&held_id).is_ok(), "提案已经落进 .pending/");

    // 提案没解决之前，一条角色发言都不该出现。暂停期间仍会有 `@busy 0` 这类
    // 协议行，所以判据是「没有台词行」，不是「没有任何事件」。
    let quiet_deadline = Instant::now() + Duration::from_millis(300);
    loop {
        let remaining = quiet_deadline.saturating_duration_since(Instant::now());
        match stream.next_event_within(remaining) {
            None => break,
            Some(ChatEvent::Line(line)) => {
                assert!(!line.starts_with('['), "提案待决时不该有角色发言：{line}");
                assert!(!line.contains("提案解决之后才说这句。"), "{line}");
            }
            Some(ChatEvent::Ended(outcome)) => {
                panic!("提案待决时对话不该结束：{outcome}")
            }
        }
    }

    // 暂停期间新输入被拒，而不是被当成下一回合。
    session.send_line("还在吗？").expect("the input is queued");
    wait_for(&mut stream, "角色卡提案待处理");

    // 宿主侧的命令先把提案移走，再把恢复行交给引擎。
    pending.remove(&held_id).expect("withdraw the proposal");
    let resolve = crate::card_gate::Resolve {
        id: held_id,
        caller: crate::card_gen::ProposalCaller::Chat,
        saved: false,
        new_character_id: None,
    };
    session
        .send_line(&resolve.to_line())
        .expect("the resolve line is queued");
    wait_for(&mut stream, "提案解决之后才说这句。");

    let repo = dio_store::SqliteCharacterMemoryRepository::open(&f.store).expect("store");
    let turns = repo
        .recent_turns(&SessionId::new("s1"), 50)
        .expect("recent turns");
    let user_lines = turns
        .iter()
        .filter(|t| t.kind == SourceType::UserMessage)
        .count();
    assert_eq!(user_lines, 1, "恢复行不能写一条新的用户发言");
}
