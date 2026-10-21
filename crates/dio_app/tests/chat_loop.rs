//! A whole conversation, played through the public API into a real database.
//!
//! # What this is here to catch
//!
//! Every layer under `chat` was already green before any of them had held a
//! conversation, and the two things this file checks are exactly the two that
//! a green unit suite cannot see:
//!
//! * **that the turns are still there afterwards** — every test of the
//!   transcript store until now wrote into a `tempfile::tempdir()` that was
//!   deleted before a second reader could exist, so "the store works" and "the
//!   store is written to" had never been asked in the same breath;
//! * **that the sentence being answered is not also in the history** — a
//!   duplicate there breaks nothing, throws nothing, and would ship. See
//!   [`the_input_being_answered_is_not_also_in_the_window`], which is the only
//!   test in this file that would fail on a plausible wrong implementation.

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::transcript::TranscriptStore;

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    hero: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let hero = create_card_in(
        &cards,
        IdNamespace::Cast,
        "Ling",
        "human",
        "keeps a lighthouse nobody has visited in years",
    )
    .expect("cast card");
    let me = create_card_in(
        &cards,
        IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card");

    Fixture {
        _dir: dir,
        cards,
        db,
        hero: hero.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

fn parsed(f: &Fixture, extra: &[&str]) -> ChatArgs {
    let mut v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    v.extend(extra.iter().map(|s| (*s).to_owned()));
    ChatArgs::parse(&v).expect("arguments parse")
}

/// Play `script` through a whole session; returns turns recorded and output.
///
/// Goes through [`run_chat_extracting`] with a stub chat model and a stub
/// write model, rather than [`run_chat`]. The two are the same loop body —
/// the only thing [`run_chat`] adds is building a model from [`Settings`], and
/// that build is feature-gated: under `llm-http` it dials a real endpoint,
/// under the default build it hands back the same stub wired in here. Routing
/// the conversation-level tests through the seam keeps them green in **both**
/// builds, which is the point of a suite that pins behaviour rather than a
/// transport.
fn say(f: &Fixture, extra: &[&str], script: &str) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_extracting(
        &parsed(f, extra),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("output is utf-8"))
}

/// What the window would show the model, as body text.
///
/// Reads through `windowed_history` rather than scraping the prompt: the
/// prompt is a rendering, and a test that asserts on a rendering measures the
/// renderer. `superseded_by` is decided by the window, so the window is the
/// thing to ask.
fn window_bodies(f: &Fixture, limit: usize) -> Vec<String> {
    use dio_core::transcript::TranscriptStore;
    use dio_core::window::{windowed_history, ConversationWindow};

    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    if sessions.is_empty() {
        return Vec::new();
    }
    let history = windowed_history(&store, &sessions[0], ConversationWindow::new(limit))
        .expect("window built");
    history.turns.into_iter().map(|t| t.text).collect()
}
/// How many messages the stub says it was given, once per reply.
///
/// The stub reports its own input size, which makes the prompt's *shape*
/// observable from outside without this test knowing how a turn is composed.
fn message_counts(out: &str) -> Vec<usize> {
    // Found anywhere in the line, not at its start. The prompt is written
    // without a newline -- that is the whole point of a prompt -- so the reply
    // lands on the same line as the `> ` that asked for it. Anchoring this to
    // the start of the line matched nothing at all, and an empty result is the
    // shape that makes an `all()` assertion pass without checking anything.
    out.lines()
        .filter_map(|line| line.split_once("[stub] ").map(|(_, rest)| rest))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter_map(|n| n.parse::<usize>().ok())
        .collect()
}

fn reopen(f: &Fixture) -> dio_store::SqliteCharacterMemoryRepository {
    dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

#[test]
fn both_sides_of_an_exchange_are_recorded() {
    let f = fixture();
    let (recorded, out) = say(&f, &[], "hello?\n/quit\n");

    assert_eq!(recorded, 2, "one exchange is two turns, not one: {out}");
    assert!(out.contains("[stub]"), "nothing answered: {out}");
    assert!(
        out.contains("hello?"),
        "the reply does not quote what was said, so the input never reached the prompt: {out}"
    );
}

#[test]
fn the_transcript_is_still_there_after_the_process_that_wrote_it() {
    let f = fixture();
    say(&f, &[], "hello?\n/quit\n");

    // A second handle on the same file — the check the suite could not make
    // while every store lived in a tempdir the test deleted.
    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    assert_eq!(sessions.len(), 1, "{sessions:?}");

    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    assert_eq!(turns.len(), 2);
    assert!(turns[0].is_from_user(), "the human speaks first");
    assert_eq!(turns[0].body, "hello?");
    assert!(!turns[1].is_from_user());
    assert_eq!(turns[1].speaker.as_str(), f.hero);
}

#[test]
fn leaving_and_coming_back_stays_in_the_same_story() {
    let f = fixture();
    say(&f, &[], "first\n/quit\n");
    say(&f, &[], "second\n/quit\n");

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    assert_eq!(
        sessions.len(),
        1,
        "omitting --session started a second world instead of resuming the first: {sessions:?}"
    );
    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[0].body, "first");
    assert_eq!(turns[2].body, "second");
}

#[test]
fn a_new_story_is_a_second_world_and_says_so() {
    let f = fixture();
    say(&f, &[], "first\n/quit\n");
    let (_, out) = say(&f, &["--new"], "second\n/quit\n");
    assert!(out.contains("new story"), "{out}");

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    // Most recently spoken in, first.
    let newest = store.recent_turns(&sessions[0], 10).expect("turns read");
    assert_eq!(newest[0].body, "second");
    let older = store.recent_turns(&sessions[1], 10).expect("turns read");
    assert_eq!(older[0].body, "first");
}

#[test]
fn the_input_being_answered_is_not_also_in_the_window() {
    // The one test here that a plausible wrong implementation fails.
    //
    // Recording the input and *then* reading the window puts the current
    // sentence in `recent_context` as well as in `current_user_input` — the
    // model is shown it twice, and the second copy is not marked as the thing
    // being answered. Nothing errors; the transcript is right; only the prompt
    // is wrong.
    //
    // SPEC CHANGE. The user's line is now written *before* the model is
    // called — the Goose cross-process run put 75 inputs through and 73 arrived,
    // the two missing ones present in the dump and absent from the store. So the
    // sentence being answered is on disk while the prompt is being built.
    //
    // That does not put it in the window: the window is built from turns written
    // *before* this one, and the current line travels as `current_user_input`.
    // The distinction the test pins is exactly that — recorded early, but read as
    // history only from the next turn onwards.
    //
    // `--window 0` gives the baseline, because a zero window is empty no matter
    // which order the implementation uses. The windowed run is allowed exactly
    // one more segment than the baseline, and no more.
    let f = fixture();
    let (_, baseline) = say(&f, &["--window", "0"], "hello?\n/quit\n");
    let (_, windowed_raw) = say(&f, &["--new"], "hello?\n/quit\n");
    let windowed = message_counts(&windowed_raw);

    // Read the segments themselves, not their number.
    //
    // This assertion used to compare `windowed.len()` against `baseline.len()`
    // after both were pinned to 1, which is true by construction and was true
    // while the sentence was being duplicated into the prompt — the defect it
    // was written for was live the whole time. Counting cannot see a repeated
    // line; reading the segments can.
    let baseline = message_counts(&baseline);
    // A windowed first turn must produce exactly what a zero-window run
    // produces. Not "one more": the opening turn has nothing legitimate for the
    // window to contribute, so the two runs are supposed to be indistinguishable,
    // and a run that adds anything is showing the current sentence twice.
    assert_eq!(
        windowed, baseline,
        "a windowed opening turn must match the zero-window baseline: {windowed:?} \
         against {baseline:?} — the sentence being answered is in the window too"
    );

    // The sentence being answered, in the window.
    //
    // A user message carrying the current input is always present —
    // `current_user_input`. What must not be there is a *second* copy of the
    // same sentence in the history segments. This is the shape a
    // record-then-read implementation produces, and it is invisible to every
    // count in this file.
    let history_copies = windowed_raw.matches("hello?").count();
    assert_eq!(
        history_copies, 1,
        "the sentence being answered appears {history_copies} times, so it is in \
         the window as well as in the input"
    );
}

#[test]
fn the_window_grows_with_the_conversation() {
    // The companion to the test above: having established that nothing leaks
    // in, check that history reaches the prompt at all. Without this, an
    // implementation that never fills `recent_context` passes everything else.
    let f = fixture();
    let (_, out) = say(&f, &[], "one\ntwo\n/quit\n");
    let counts = message_counts(&out);
    assert_eq!(counts.len(), 2, "{out}");
    assert!(
        counts[1] > counts[0],
        "the second turn saw no more than the first, so the conversation is not \
         reaching the prompt: {counts:?}"
    );
}

#[test]
fn a_stray_newline_is_not_an_utterance() {
    let f = fixture();
    let (recorded, _) = say(&f, &[], "\n   \nhello?\n/quit\n");
    assert_eq!(recorded, 2, "blank lines were recorded as turns");
}

#[test]
fn the_end_of_the_input_ends_the_conversation() {
    // No `/quit`: closing the input is how a pipe, and Ctrl-D, leave.
    let f = fixture();
    let (recorded, _) = say(&f, &[], "hello?\n");
    assert_eq!(recorded, 2);
}

#[test]
fn nothing_said_is_a_story_that_was_never_started() {
    let f = fixture();
    let (recorded, _) = say(&f, &[], "/quit\n");
    assert_eq!(recorded, 0);

    let store = reopen(&f);
    assert!(
        store.sessions().expect("sessions read").is_empty(),
        "a session nobody spoke in was recorded, so the next run would resume an \
         empty world"
    );
}

#[test]
fn a_persona_that_is_not_on_file_is_refused_before_a_turn_is_recorded() {
    let f = fixture();
    let mut v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        // Well-formed and in the right namespace, and still nobody.
        "user_0000000Z".to_owned(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    v.push("--window".to_owned());
    v.push("4".to_owned());
    let args = ChatArgs::parse(&v).expect("a well-formed id parses");

    let mut out: Vec<u8> = Vec::new();
    let err = run_chat_extracting(
        &args,
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(&b"hello?\n"[..]),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect_err("an unknown persona is refused");
    assert!(err.to_string().contains("no card for"), "{err}");
}

// ---------------------------------------------------------------------------
// Orphan turns: what a *failed* exchange leaves behind.
//
// None of the tests above can fail here, and that is the point. They all go
// through `run_chat`, which builds its own model, and the model the offline
// build gets is a healthy stub — so "the provider did not answer" was
// unreachable through the public API. The first real session against a
// provider had two orphans in twenty turns: a user turn with no reply after
// it, which then entered the window of every following turn, showing the model
// the same sentence twice.
//
// These go through `run_chat_with`, which takes the model as an argument.
// ---------------------------------------------------------------------------

use std::cell::Cell;

use dio_app::chat::run_chat_with;
use dio_llm::{
    ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, StubChatMode,
    StubChatModel,
};

/// Play `script` against a model that is always in `mode`.
fn say_to(f: &Fixture, extra: &[&str], script: &str, mode: StubChatMode) -> (usize, String) {
    against(f, extra, script, &StubChatModel::with_mode(mode))
}

fn against<M: ChatModel>(f: &Fixture, extra: &[&str], script: &str, model: &M) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_with(
        &parsed(f, extra),
        script.as_bytes(),
        &mut out,
        model,
        "stub://offline",
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("output is utf-8"))
}

/// Refuses the first call, then behaves like a healthy stub.
///
/// A single-mode stub cannot express "it failed and then it worked", which is
/// the shape that produced the orphans — a transient 429 in the middle of a
/// session, not a provider that was never reachable.
struct RefusesFirstCall {
    inner: StubChatModel,
    calls: Cell<usize>,
}

impl RefusesFirstCall {
    fn new() -> Self {
        Self {
            inner: StubChatModel::new(),
            calls: Cell::new(0),
        }
    }
}

impl ChatModel for RefusesFirstCall {
    fn metadata(&self) -> &ChatModelMetadata {
        self.inner.metadata()
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        if n == 0 {
            return Err(ChatModelError::Transport(
                "the first call is refused".into(),
            ));
        }
        self.inner.reply(request)
    }
}

#[test]
fn a_failed_exchange_records_neither_half() {
    let f = fixture();
    let (recorded, out) = say_to(&f, &[], "hello?\n/quit\n", StubChatMode::Transport);

    assert!(out.contains("!!"), "the failure was not shown: {out}");
    // `recorded` counts rows on disk, which is what the user is told on exit.
    // One row — the user's own line — and no exchange. See the note below on why
    // the line survives.
    assert_eq!(recorded, 1, "{out}");

    // SPEC CHANGE. This used to assert "nothing at all is on disk — a story
    // with no turns does not exist". That is no longer true, and the reason is
    // a measured defect: the Goose cross-process run put 75 rounds of input
    // through the binary and 73 arrived in the transcript, with the missing two
    // present in the prompt dump and absent from the store. The write sat after
    // a reply that never came, so an unanswered line took the user's own words
    // with it.
    //
    // What the user typed is a fact whether or not anybody answered. What still
    // does not happen is an exchange: no character's row, and the character
    // counters stay where they were.
    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    assert_eq!(
        turns.len(),
        1,
        "exactly the user's line, and no character's: {turns:?}"
    );
    assert_eq!(turns[0].body, "hello?", "{turns:?}");
}

#[test]
fn a_failure_does_not_end_the_conversation() {
    // `Role::chat()` is `FailurePolicy::Surface`, whose doc is explicit that
    // surfacing means showing the failure, not ending the session. Two inputs,
    // two failures shown — so the loop was still reading after the first.
    let f = fixture();
    let (recorded, out) = say_to(&f, &[], "one\ntwo\n/quit\n", StubChatMode::Transport);

    assert_eq!(
        out.matches("!!").count(),
        2,
        "the loop stopped reading after the first failure: {out}"
    );
    // Two inputs, two lines on disk, two failures shown, no exchanges.
    assert_eq!(recorded, 2, "{out}");
}

#[test]
fn the_turn_after_a_failure_sees_the_line_that_nobody_answered() {
    // SPEC CHANGE, and the reverse of what this used to assert.
    //
    // It used to require that a failed line stayed *out* of the window, on the
    // reasoning that the model should not see a sentence nobody answered. The
    // user settled it the other way: the line was said, saying something else
    // afterwards does not un-say it, and a character who cannot see that the
    // traveller already asked is a character answering a question they were
    // never asked.
    //
    // So this is case ②. Case ① — the window showing one line — is
    // `/retry`, and lives in `turn_accounting.rs`, because it has to name the
    // unanswered line to get there.
    let f = fixture();
    let (_, after_failure) = against(&f, &[], "hello?\nhello?\n/quit\n", &RefusesFirstCall::new());

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    let bodies: Vec<_> = turns.iter().map(|t| t.body.as_str()).collect();
    assert_eq!(
        bodies.len(),
        3,
        "both lines the user typed, plus the answer: {bodies:?} — {after_failure}"
    );
    assert_eq!(bodies[0], "hello?", "{bodies:?}");
    assert_eq!(
        bodies[1], "hello?",
        "the retry is a second line, not an edit: {bodies:?}"
    );
    // The answer being on disk at all is the proof the retry reached a model:
    // the first call refused, so the third row exists only if a second call ran.
}

#[test]
fn the_question_is_stored_before_the_answer_to_it() {
    // Both halves are appended after the reply arrives, so the order they are
    // appended in is now a choice rather than a consequence. The transcript is
    // read back by `seq`; getting this backwards would hand every later window
    // an answer that precedes its question.
    let f = fixture();
    against(&f, &[], "hello?\n/quit\n", &StubChatModel::new());

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    assert_eq!(turns.len(), 2);
    assert!(turns[0].is_from_user(), "the answer was stored first");
    assert_eq!(turns[0].body, "hello?");
    assert!(!turns[1].is_from_user());
}

// ---------------------------------------------------------------------------
// Cancelling a line: what Ctrl-C does now that it is not the kernel doing it.
//
// None of the tests above can reach this, for the same reason the orphan
// block above exists: they all read from a pipe, and a pipe has no key for
// "forget what I typed". `Spoken::Cancelled` is unreachable through `run_chat`
// and `run_chat_with` both — it exists only because `LineSource` is a public
// trait, and these are the only callers in the workspace that can produce it.
//
// What is pinned here is that a cancel is *cheaper than a blank line*, which
// was already the cheapest thing the loop does: nothing is stored, nothing is
// asked of the provider, the window does not move, and the conversation does
// not end. Each of those four is a way this could plausibly be written wrong,
// and not one of them would throw.
//
// These scripts were written when Ctrl-C was defined as "abandon the line,
// never a way out", and they say `Spoken::Cancelled` where they mean "the user
// cancelled and stayed". That is now **two** steps, because the loop asks: the
// key, and then an answer to `LEAVE_CONFIRM_PROMPT`. So the scripts below spell
// both, through [`cancelled_and_stayed`] — the invariants are unchanged and it
// is the number of keystrokes they take that moved. The new half, that a cancel
// *can* now end the conversation when the user says so, is pinned in its own
// block further down rather than by weakening any of these.
// ---------------------------------------------------------------------------

use std::io::Write;

use dio_app::chat::{run_chat_lines, LineSource, Spoken, PROMPT, QUIT_COMMAND};

/// A scripted keyboard: each step is a line, or the key that abandons one.
///
/// Draws the prompt, because the trait says a reader that does not own the
/// terminal must — which is also what makes the prompt count below mean
/// anything. Runs out into `EndOfInput` rather than panicking, so a script does
/// not have to spell out its own ending.
struct Keyboard {
    steps: std::vec::IntoIter<Spoken>,
}

impl Keyboard {
    fn new(steps: Vec<Spoken>) -> Self {
        Self {
            steps: steps.into_iter(),
        }
    }
}

impl LineSource for Keyboard {
    fn next_line(&mut self, prompt: &str, out: &mut dyn Write) -> Result<Spoken, std::io::Error> {
        write!(out, "{prompt}")?;
        out.flush()?;
        Ok(self.steps.next().unwrap_or(Spoken::EndOfInput))
    }
}

fn line(s: &str) -> Spoken {
    Spoken::Line(s.to_owned())
}

/// Ctrl-C, and then declining the offer to leave.
///
/// Spelled as a pair everywhere, because that is what "cancel a line and
/// carry on" costs now, and a script that writes only the first half is a
/// script whose next line gets eaten by the confirmation. Declining with an
/// empty line rather than `n` is deliberate: it is what a real user presses,
/// and it is the reading that has to keep working for the `[y/N]` in the prompt
/// to be true.
fn cancelled_and_stayed() -> Vec<Spoken> {
    vec![Spoken::Cancelled, line("")]
}

/// Builds a script out of pieces, so a cancel can be written as the pair it is.
fn script(parts: Vec<Vec<Spoken>>) -> Vec<Spoken> {
    parts.into_iter().flatten().collect()
}

/// Counts how many times the provider was actually asked.
///
/// The stub reports its input size once per reply, which says what a call
/// looked like but not how many there were — and a cancel that quietly cost a
/// request would leave the transcript perfect and the bill wrong.
struct Counting {
    inner: StubChatModel,
    calls: Cell<usize>,
}

impl Counting {
    fn new() -> Self {
        Self {
            inner: StubChatModel::new(),
            calls: Cell::new(0),
        }
    }
}

impl ChatModel for Counting {
    fn metadata(&self) -> &ChatModelMetadata {
        self.inner.metadata()
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.calls.set(self.calls.get() + 1);
        self.inner.reply(request)
    }
}

/// Type a `script` on a keyboard; returns turns recorded and what was shown.
fn typed<M: ChatModel>(f: &Fixture, script: Vec<Spoken>, model: &M) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_lines(
        &parsed(f, &[]),
        &mut Keyboard::new(script),
        &mut out,
        model,
        "stub://offline",
        &dio_app::config::Settings::default(),
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("output is utf-8"))
}

/// What the user actually said, in order, as the store has it.
fn said_by_user(f: &Fixture) -> Vec<String> {
    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    if sessions.is_empty() {
        return Vec::new();
    }
    store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .filter(|t| t.is_from_user())
        .map(|t| t.body)
        .collect()
}

#[test]
fn a_cancelled_line_leaves_no_trace() {
    let f = fixture();
    let (recorded, out) = typed(
        &f,
        script(vec![
            vec![line("one")],
            cancelled_and_stayed(),
            vec![line("two"), line(QUIT_COMMAND)],
        ]),
        &StubChatModel::new(),
    );

    assert_eq!(recorded, 4, "a cancel disturbed the turns around it: {out}");
    assert_eq!(
        said_by_user(&f),
        vec!["one".to_owned(), "two".to_owned()],
        "the cancel is visible in the transcript"
    );
}

#[test]
fn cancelling_does_not_end_the_conversation() {
    // The behaviour this replaces: without a line editor, Ctrl-C is the
    // kernel ending the process right here, and the two exchanges below become
    // zero. That is what a user lost for wanting to retype a sentence.
    //
    // The two cancels at the top are deliberately *separated by a decline*.
    // Written back to back they would now mean the opposite — see
    // `pressing_ctrl_c_twice_leaves_without_asking_twice` — and this test would
    // be passing for a reason that has nothing to do with its name.
    let f = fixture();
    let (recorded, out) = typed(
        &f,
        script(vec![
            cancelled_and_stayed(),
            cancelled_and_stayed(),
            vec![line("hello?")],
            cancelled_and_stayed(),
            vec![line("still there?"), line(QUIT_COMMAND)],
        ]),
        &StubChatModel::new(),
    );

    assert_eq!(
        recorded, 4,
        "the conversation did not survive a cancel: {out}"
    );
}

#[test]
fn a_cancelled_line_costs_no_provider_call() {
    let f = fixture();
    let model = Counting::new();
    let (_, out) = typed(
        &f,
        script(vec![
            cancelled_and_stayed(),
            cancelled_and_stayed(),
            vec![line("hello?"), line(QUIT_COMMAND)],
        ]),
        &model,
    );

    assert_eq!(
        model.calls.get(),
        1,
        "a cancelled line was still sent to the provider: {out}"
    );
}

#[test]
fn a_cancelled_line_does_not_move_the_window() {
    // The window is read fresh each turn, so a cancel cannot corrupt it by
    // writing — but it could by *reading*, if the read ever moved above the
    // cancel check. What the stub reports is the message count it was handed,
    // which makes the second turn's view observable from outside.
    let f = fixture();
    let (_, with) = typed(
        &f,
        script(vec![
            vec![line("one")],
            cancelled_and_stayed(),
            vec![line("two"), line(QUIT_COMMAND)],
        ]),
        &StubChatModel::new(),
    );
    let g = fixture();
    let (_, without) = typed(
        &g,
        vec![line("one"), line("two"), line(QUIT_COMMAND)],
        &StubChatModel::new(),
    );

    assert_eq!(
        message_counts(&with),
        message_counts(&without),
        "the cancel changed what the second turn was shown"
    );
}

#[test]
fn a_cancel_asks_again() {
    // A cancel that did not redraw the prompt would leave the user looking at a
    // terminal with no prompt on it, unsure whether anything is still listening.
    //
    // The decline is spelled out rather than letting `/quit` answer the
    // confirmation. It would: `/quit` is not a yes, so it declines and the loop
    // carries on — and this test would then be counting prompts in a run where
    // the quit command was silently eaten instead of obeyed.
    let f = fixture();
    let (_, out) = typed(
        &f,
        script(vec![cancelled_and_stayed(), vec![line(QUIT_COMMAND)]]),
        &StubChatModel::new(),
    );

    assert_eq!(
        out.matches(PROMPT).count(),
        2,
        "the prompt was not drawn again after the cancel: {out:?}"
    );
}

#[test]
fn cancelling_forever_records_nothing_and_still_returns() {
    // The degenerate case: someone leaning on Ctrl-C. It must accumulate
    // nothing, and it must terminate.
    //
    // It now terminates on the *second* keystroke rather than the fiftieth,
    // and that is the point rather than an accident: a user holding down the
    // key wants out, and gets out. The other 48 are never read. What this still
    // pins is the part that would be a bug either way — that leaning on Ctrl-C
    // cannot write a turn, and cannot loop forever.
    let f = fixture();
    let (recorded, _) = typed(&f, vec![Spoken::Cancelled; 50], &StubChatModel::new());

    assert_eq!(recorded, 0);
    assert!(said_by_user(&f).is_empty(), "cancelling wrote a turn");
}

// ---------------------------------------------------------------------------
// Leaving by Ctrl-C: the half the block above deliberately does not cover.
//
// Ctrl-C at an empty prompt very often does mean "I am done here", and a
// loop that answers that with a fresh prompt forever is not keeping a shell
// convention, it is refusing to listen. It is also not *always* what was meant,
// which is why the answer is a question. What is pinned here is that both
// answers are reachable, and that the one which ends a conversation cannot be
// given by accident.
// ---------------------------------------------------------------------------

#[test]
fn saying_yes_after_ctrl_c_ends_the_conversation() {
    let f = fixture();
    let (recorded, out) = typed(
        &f,
        script(vec![
            vec![line("one")],
            vec![Spoken::Cancelled, line("y")],
            // Never read: the loop has already gone. If it were read, this
            // would be recorded and the count below would not match.
            vec![line("two")],
        ]),
        &StubChatModel::new(),
    );

    assert_eq!(recorded, 2, "the conversation did not end on a yes: {out}");
    assert_eq!(
        said_by_user(&f),
        vec!["one".to_owned()],
        "input after leaving was still read"
    );
}

#[test]
fn pressing_ctrl_c_twice_leaves_without_asking_twice() {
    // The arm that keeps the confirmation from being a trap. Somebody who
    // presses Ctrl-C twice is not asking to be questioned twice — and if the
    // key that raised the question cannot answer it, the only way out of a
    // dialog about leaving is to type a word, which is the complaint filed
    // against every tool that has shipped this prompt badly.
    let f = fixture();
    let (recorded, out) = typed(
        &f,
        vec![Spoken::Cancelled, Spoken::Cancelled, line("unreachable")],
        &StubChatModel::new(),
    );

    assert_eq!(recorded, 0, "a second Ctrl-C did not leave: {out}");
    assert_eq!(
        out.matches("leave?").count(),
        1,
        "the second Ctrl-C was asked about instead of obeyed: {out}"
    );
}

#[test]
fn the_confirmation_is_shown_before_anything_ends() {
    // A confirmation that is not drawn is not a confirmation, it is a silent
    // pause that swallows the next line the user types.
    let f = fixture();
    let (_, out) = typed(
        &f,
        script(vec![cancelled_and_stayed(), vec![line(QUIT_COMMAND)]]),
        &StubChatModel::new(),
    );

    assert!(
        out.contains("leave?"),
        "the cancel was handled without asking: {out}"
    );
}

#[test]
fn near_misses_do_not_end_the_conversation() {
    // The one prompt where guessing wrong throws away a conversation, so the
    // yes list is closed and nothing is matched by prefix. `yesterday` is the
    // reason: it begins with the word that leaves.
    for answer in ["n", "no", "yesterday", "why", ""] {
        let f = fixture();
        let (recorded, out) = typed(
            &f,
            script(vec![
                vec![Spoken::Cancelled, line(answer)],
                vec![line("still here"), line(QUIT_COMMAND)],
            ]),
            &StubChatModel::new(),
        );

        assert_eq!(
            recorded, 2,
            "{answer:?} was taken as agreement to leave: {out}"
        );
    }
}

#[test]
fn the_reader_is_asked_for_the_prompt_and_writes_it_itself() {
    // Pins the half of `LineSource`'s contract that a reader over bytes must
    // keep: the prompt is an argument, and a reader that does not own the
    // terminal writes it. `RichLines` is the other half — it must *not* — and
    // that one cannot be checked without a terminal, so it is stated in its
    // own doc and checked by `check_input.py` instead.
    let f = fixture();
    let (_, out) = typed(&f, vec![line(QUIT_COMMAND)], &StubChatModel::new());

    assert!(
        out.ends_with(PROMPT),
        "the prompt was not written by the reader: {out:?}"
    );
}

// ── The three cases a failed line can end up in ─────────────────────────────
//
// ```text
// ① the user retries                 → the window holds one line (the retry)
// ② the user says something else     → the window holds two lines
// ③ the user edits what they said    → the window holds one line (the edit)
// ```
//
// ① is ③ with the same text typed again, which is what makes them one mechanism:
// both name the unanswered line and replace it. ② is what happens when the user
// does not.
//
// The line is never deleted. It stays in the store because a memory's
// `source_excerpt` quotes it; what changed is only whether the model sees it.

#[test]
fn an_unanswered_line_stays_in_the_window_when_the_user_says_something_else() {
    // ②. The line was said. Nothing came back, and saying something else
    // afterwards does not un-say it — a window that hid it would leave the
    // character unable to know the traveller had already asked.
    let f = fixture();
    let (_, out) = say_to(&f, &[], "one\ntwo\n/quit\n", StubChatMode::Transport);

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = store.recent_turns(&sessions[0], 10).expect("turns read");
    let bodies: Vec<_> = turns.iter().map(|t| t.body.as_str()).collect();
    assert_eq!(
        bodies,
        vec!["one", "two"],
        "both lines are what the user said, and both are on disk: {out}"
    );
}

#[test]
fn an_unanswered_line_is_not_counted_as_an_exchange() {
    // The companion, because "it stays" must not quietly become "it counts".
    // The character counters are what a reading is built from, and a line nobody
    // answered is not something that happened to them.
    let f = fixture();
    let (recorded, out) = say_to(&f, &[], "one\ntwo\n/quit\n", StubChatMode::Transport);
    assert_eq!(recorded, 2, "two rows on disk: {out}");
    assert!(
        !out.contains('（'),
        "nobody answered, so nothing should read as a character speaking: {out}"
    );
}

#[test]
fn a_retry_replaces_the_line_nobody_answered() {
    // ①. `/retry` with no argument re-sends the same text, so the window
    // cannot show the question twice — a character told the traveller asked
    // twice when they asked once answers a question nobody asked.
    //
    // The script has nothing after `/retry` but the retry itself: an earlier
    // version of this test typed a third line, which put a *second* real
    // question in the window and made the count look like a leak.
    let f = fixture();
    let (_, out) = against(&f, &[], "hello?\n/retry\n/quit\n", &RefusesFirstCall::new());

    let window = window_bodies(&f, 20);
    let helloes = window.iter().filter(|b| b.as_str() == "hello?").count();
    assert_eq!(
        helloes, 1,
        "the window shows the question {helloes} times — the replaced line is \
         still in it: {window:?} — {out}"
    );
}

#[test]
fn a_retry_keeps_the_original_line_in_the_store() {
    // The other half of the same move, and the reason it is not a delete: a
    // memory's `source_excerpt` quotes these bodies, so the record of what was
    // typed outlives the conversation that stopped using it.
    //
    // `turns_before`（不按版本过滤的读法）而不是 `recent_turns` —— 后者自
    // 2026-10-22 起只回「现在这一版」，而这条测试要断言的正是**被取代的
    // 旧行仍在库里**。
    let f = fixture();
    let (_, out) = against(&f, &[], "hello?\n/retry\n/quit\n", &RefusesFirstCall::new());

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = store
        .turns_before(&sessions[0], i64::MAX as u64, 10)
        .expect("turns read");
    let helloes = turns.iter().filter(|t| t.body.as_str() == "hello?").count();
    assert_eq!(
        helloes, 2,
        "both copies should be readable: {turns:?} — {out}"
    );
}

#[test]
fn an_edit_replaces_the_line_nobody_answered() {
    // ③. Same mechanism, different text.
    let f = fixture();
    let (_, out) = against(
        &f,
        &[],
        "hello?\n/edit 这灯塔怎么了？\n/quit\n",
        &RefusesFirstCall::new(),
    );

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    // `turns_before`：全量读法 —— 「旧版本仍在库里」这条契约断言的是被取代
    // 的行，而 `recent_turns`（2026-10-22 起）只回「现在这一版」。
    let turns = store
        .turns_before(&sessions[0], i64::MAX as u64, 10)
        .expect("turns read");
    let bodies: Vec<_> = turns.iter().map(|t| t.body.as_str()).collect();
    assert!(
        bodies.contains(&"hello?") && bodies.contains(&"这灯塔怎么了？"),
        "the original is kept and the edit is added: {bodies:?} — {out}"
    );

    let window = window_bodies(&f, 20);
    assert!(
        !window.iter().any(|b| b == "hello?"),
        "the edited line is still in the window: {window:?}"
    );
    assert!(
        window.iter().any(|b| b == "这灯塔怎么了？"),
        "the edit is not in the window: {window:?}"
    );
}

#[test]
fn an_edit_with_nothing_to_edit_says_so_and_stores_nothing() {
    // Using the command early is not a fault.
    //
    // The wording changed with the command's meaning. `/edit` used to act on
    // the line *nobody answered* ("没有待改写的话 —— 上一次发言已经收到回复"),
    // and it now acts on the last *round* — the user's line plus that round's
    // replies. So the refusal names a round, not a line. The claim the test
    // makes is unchanged: the command explains itself and stores nothing.
    let f = fixture();
    let (recorded, out) = say_to(&f, &[], "/edit something\n/quit\n", StubChatMode::Healthy);

    assert!(
        out.contains("没有可改写"),
        "the refusal was not explained: {out}"
    );
    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let turns = if sessions.is_empty() {
        Vec::new()
    } else {
        store.recent_turns(&sessions[0], 10).expect("turns read")
    };
    assert!(turns.is_empty(), "{turns:?}");
    assert_eq!(recorded, 0, "{out}");
}

#[test]
fn saying_something_else_after_a_failure_puts_both_lines_in_the_window() {
    // Case ②, read through the window.
    //
    // This behaviour was specified, and two same-named tests existed that
    // both read the *store* — which is right either way, so neither could fail.
    // Only the window decides what the character is shown, so only the window
    // can assert it.
    let f = fixture();
    let (_, out) = against(&f, &[], "第一句\n第二句\n/quit\n", &RefusesFirstCall::new());

    let window = window_bodies(&f, 20);
    assert!(
        window.iter().any(|b| b == "第一句"),
        "the line nobody answered is missing from the window: {window:?} — {out}"
    );
    assert!(
        window.iter().any(|b| b == "第二句"),
        "the line that did get answered is missing: {window:?} — {out}"
    );
}
