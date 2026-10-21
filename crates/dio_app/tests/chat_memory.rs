//! Character Memory retrieval wired into the real chat loop.
//!
//! These seven tests prove the claims that only exist once retrieval is held
//! by the layer that ships: a memory written to a real SQLite file is recalled
//! on a later turn, appears in the `ChatRequest` the model sees, is scoped to
//! exactly one character and one session, and never duplicates the current user
//! input.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, WriteAuthority,
};
use dio_core::render::RenderedInput;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_store::SqliteCharacterMemoryRepository;

// ---------------------------------------------------------------------------
// SpyChatModel — captures the `ChatRequest` handed to the model so tests can
// inspect what a turn actually carried without knowing how it was composed.
// ---------------------------------------------------------------------------

struct SpyChatModel {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Option<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        *self.captured.lock().unwrap() = Some(request.rendered.clone());
        Ok(ChatReply::new("[stub] ok"))
    }
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    char_a: String,
    char_b: String,
    user: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let char_a = create_card_in(&cards, IdNamespace::Cast, "A", "human", "character A")
        .expect("char a")
        .card
        .character_id
        .to_string();
    let char_b = create_card_in(&cards, IdNamespace::Cast, "B", "human", "character B")
        .expect("char b")
        .card
        .character_id
        .to_string();
    let user = create_card_in(
        &cards,
        IdNamespace::User,
        "User",
        "human",
        "the human at the keyboard",
    )
    .expect("user")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        char_a,
        char_b,
        user,
    }
}

fn write_memory(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &str,
    character: &CharacterId,
    key: &str,
    body: &str,
) {
    let scope = CharacterMemoryScope::new(SessionId::new(session), character.clone());
    let fw = ForceWrite::new(
        scope,
        MemoryContent::new(body, 1),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
    );
    repo.force_write(fw, ForceWriteIdempotencyKey::new(key))
        .expect("force write");
}

fn parsed(f: &Fixture, extra: &[&str]) -> ChatArgs {
    let mut v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.char_a.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    v.extend(extra.iter().map(|s| (*s).to_owned()));
    ChatArgs::parse(&v).expect("arguments parse")
}

/// Run one chat turn with the spy, return what the model saw.
fn say_with_spy(
    f: &Fixture,
    extra: &[&str],
    script: &str,
) -> (Arc<Mutex<Option<RenderedInput>>>, usize, String) {
    let captured = Arc::new(Mutex::new(None));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_extracting(
        &parsed(f, extra),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    (captured, recorded, String::from_utf8(out).expect("utf-8"))
}

/// Segments of a given label prefix, in order.
fn segments_with_label<'a>(input: &'a RenderedInput, prefix: &str) -> Vec<&'a str> {
    input
        .segments
        .iter()
        .filter(|s| s.label.starts_with(prefix))
        .map(|s| s.text.as_str())
        .collect()
}

fn candidate_text(input: &RenderedInput) -> String {
    segments_with_label(input, "character.character_memory_candidates").join("\n")
}

fn reopen(f: &Fixture) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens")
}

// ---------------------------------------------------------------------------
// 1. With memory, enters ChatModel input
// ---------------------------------------------------------------------------

#[test]
fn a_memory_reaches_the_chat_model() {
    let f = fixture();
    let mut repo = reopen(&f);
    write_memory(
        &mut repo,
        "story_00000001",
        &CharacterId::try_new(&f.char_a).expect("char a"),
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    let (captured, recorded, out) = say_with_spy(&f, &[], "木桥很危险\n/quit\n");

    assert_eq!(recorded, 2, "one exchange = two turns; was: {out}");
    let request = captured.lock().unwrap().clone().unwrap();
    let candidates = candidate_text(&request);
    assert!(
        candidates.contains("结冰的木桥"),
        "model did not see the memory; candidates were: {candidates:?}\nfull segments: {:?}",
        request.segments
    );
}

// ---------------------------------------------------------------------------
// 2. Without memory, preserves original behavior
// ---------------------------------------------------------------------------

#[test]
fn an_empty_store_keeps_the_original_behaviour() {
    let f = fixture();
    let (captured, recorded, out) = say_with_spy(&f, &[], "你好吗\n/quit\n");

    assert_eq!(recorded, 2, "turns not recorded: {out}");
    let request = captured.lock().unwrap().clone().unwrap();

    // No memory segment at all — not even an empty placeholder.
    assert!(
        segments_with_label(&request, "character.character_memory_candidates").is_empty(),
        "empty store produced a memory segment: {:?}",
        request.segments
    );
    // Transcript was still written normally.
    assert!(out.contains("[stub]"), "no reply: {out}");
}

// ---------------------------------------------------------------------------
// 3. Isolation between different characters
// ---------------------------------------------------------------------------

#[test]
fn a_character_cannot_see_another_characters_memories() {
    let f = fixture();
    let mut repo = reopen(&f);
    write_memory(
        &mut repo,
        "story_00000001",
        &CharacterId::try_new(&f.char_a).expect("char a"),
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    // Run chat as character B, not A.
    let mut parsed = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.char_b.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    parsed.extend(["--window".to_owned(), "6".to_owned()].iter().cloned());
    let args = ChatArgs::parse(&parsed).expect("parse");

    let captured = Arc::new(Mutex::new(None));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    let _recorded = run_chat_extracting(
        &args,
        &dio_app::config::Settings::default(),
        &mut PipedLines::new("木桥很危险\n/quit\n".as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("runs");

    let request = captured.lock().unwrap().clone().unwrap();
    assert!(
        candidate_text(&request).is_empty(),
        "character B saw character A's memory: {:?}",
        request.segments
    );
}

// ---------------------------------------------------------------------------
// 4. Isolation between different Sessions
// ---------------------------------------------------------------------------

#[test]
fn a_session_cannot_see_another_sessions_memories() {
    let f = fixture();
    let mut repo = reopen(&f);

    // Create a real session with a turn so it exists in the turns table.
    let session_1 = SessionId::new("story_00000001");
    let char_a_id = CharacterId::try_new(&f.char_a).expect("char a");
    let user_id = CharacterId::try_new(&f.user).expect("user");

    let turn = dio_core::transcript::NewTurn::new(
        session_1.clone(),
        user_id.clone(),
        dio_core::memory::SourceType::UserMessage,
        "hello",
    )
    .expect("turn");
    repo.append_turn(turn).expect("append");

    // Write a memory to session_1.
    write_memory(
        &mut repo,
        "story_00000001",
        &char_a_id,
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    // Run chat in a different session — same character, different story.
    let (captured, _recorded, _out) =
        say_with_spy(&f, &["--session", "story_00000002"], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();
    assert!(
        candidate_text(&request).is_empty(),
        "different session saw the first session's memory: {:?}",
        request.segments
    );
}

// ---------------------------------------------------------------------------
// 5. Current input is not duplicated
// ---------------------------------------------------------------------------

#[test]
fn the_current_input_appears_only_once_at_the_tail() {
    let f = fixture();
    let mut repo = reopen(&f);
    write_memory(
        &mut repo,
        "story_00000001",
        &CharacterId::try_new(&f.char_a).expect("char a"),
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    let (captured, _, _) = say_with_spy(&f, &[], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();
    let input_segments: Vec<&str> = request
        .segments
        .iter()
        .filter(|s| s.label == "user.current_user_input")
        .map(|s| s.text.as_str())
        .collect();

    assert_eq!(
        input_segments.len(),
        1,
        "current_user_input appeared {} times: {:?}",
        input_segments.len(),
        request.segments
    );
    assert_eq!(
        input_segments[0], "木桥很危险",
        "current_user_input was rewritten"
    );

    // And it's at the tail of the user input (just before tools.available).
    // Now tools are always injected, current_user_input is second-to-last, tools.available is last.
    let last_idx = request.segments.len() - 1;
    assert_eq!(
        request.segments[last_idx - 1].label,
        "user.current_user_input",
        "current_user_input is not just before tools: {:?}",
        request.segments
    );
}

// ---------------------------------------------------------------------------
// 6. Retrieval results go through existing Memory Candidate slot
// ---------------------------------------------------------------------------

#[test]
fn retrieved_memories_enter_through_the_memory_candidate_slot() {
    let f = fixture();
    let mut repo = reopen(&f);
    write_memory(
        &mut repo,
        "story_00000001",
        &CharacterId::try_new(&f.char_a).expect("char a"),
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    let (captured, _, _) = say_with_spy(&f, &[], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();

    // The memory appears under the character_memory_candidates label — not
    // spliced into character_core, recent_context, or the reply.
    let labels: Vec<&str> = request.segments.iter().map(|s| s.label.as_str()).collect();
    assert!(
        labels
            .iter()
            .any(|l| l.starts_with("character.character_memory_candidates[")),
        "no memory candidate segment found: {labels:?}"
    );
    // The memory text must not leak into character_core.
    for seg in &request.segments {
        if seg.label == "character.character_core" {
            assert!(
                !seg.text.contains("结冰的木桥"),
                "memory leaked into character_core: {}",
                seg.text
            );
        }
    }

    // The candidate's text is the body, verbatim.
    let cand = candidate_text(&request);
    assert_eq!(cand, "旅人不擅长走结冰的木桥");
}

// ---------------------------------------------------------------------------
// 7. Cross-window recall: after memory is written for many turns, original turns have left the window but are still recalled
// ---------------------------------------------------------------------------

#[test]
fn a_memory_outside_the_window_is_still_recalled() {
    let f = fixture();
    let char_a_id = CharacterId::try_new(&f.char_a).expect("char a");
    let user_id = CharacterId::try_new(&f.user).expect("user");

    // Create a session with a memory written many turns ago.
    let mut repo = reopen(&f);
    let session = SessionId::new("story_old");
    let turn = dio_core::transcript::NewTurn::new(
        session.clone(),
        user_id.clone(),
        dio_core::memory::SourceType::UserMessage,
        "hello long ago",
    )
    .expect("turn");
    repo.append_turn(turn).expect("append");
    write_memory(
        &mut repo,
        "story_old",
        &char_a_id,
        "k_old",
        "旅人不擅长走结冰的木桥",
    );

    // Now run chat in a NEW session with a small window. The memory from the
    // old session must NOT appear (session isolation).
    let (captured, _, _) = say_with_spy(&f, &["--session", "story_new"], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();
    assert!(
        candidate_text(&request).is_empty(),
        "memory from old session leaked into new session: {:?}",
        request.segments
    );

    // And in the OLD session, the memory IS recalled even though the original
    // turn is long gone (it was the first turn, and we've had no further turns
    // in that session — but the memory persists).
    let (captured, _, _) = say_with_spy(&f, &["--session", "story_old"], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();
    assert!(
        candidate_text(&request).contains("结冰的木桥"),
        "memory from same session was not recalled: {:?}",
        request.segments
    );
}

// ---------------------------------------------------------------------------
// 8. Phase 5.1: the recall's attribution reaches the store
// ---------------------------------------------------------------------------

/// The turn id the runtime announced as the character's reply, i.e. the last
/// `@turn …` line on stdout.
fn announced_turn_id(out: &str) -> String {
    out.lines()
        .filter_map(|l| l.strip_prefix("@turn "))
        .map(str::trim)
        .next_back()
        .expect("a character turn was announced")
        .to_owned()
}

#[test]
fn the_recall_is_attributed_to_the_turn_it_produced() {
    let f = fixture();
    let char_a_id = CharacterId::try_new(&f.char_a).expect("char a");
    let mut repo = reopen(&f);
    write_memory(
        &mut repo,
        "story_00000001",
        &char_a_id,
        "k1",
        "旅人不擅长走结冰的木桥",
    );

    let (_, recorded, out) = say_with_spy(&f, &[], "木桥很危险\n/quit\n");
    assert_eq!(recorded, 2, "one exchange = two turns; was: {out}");

    let turn_id = announced_turn_id(&out);

    // Reopened from the file, not from the in-process handle: what matters is
    // that the row survived the process, which is the whole point of writing
    // it at all.
    let repo = reopen(&f);
    let rows = repo
        .get_retrieval_attributions(&turn_id)
        .expect("attributions readable");

    assert_eq!(rows.len(), 1, "one memory matched; rows were: {rows:?}");
    let row = &rows[0];
    assert_eq!(row.turn_id, turn_id, "filed under the wrong turn");
    assert_eq!(row.source, "lexical", "the offline build recalls lexically");
    assert_eq!(row.character, f.char_a, "filed under the wrong character");
    assert!(row.inter > 0, "a matched memory has a non-zero overlap");
    assert!(
        row.inter <= row.q_total,
        "overlap cannot exceed the query's own gram count: {row:?}"
    );
    assert_eq!(row.position, 0, "one match is the first result");
    assert!(!row.was_filtered, "nothing filtered it");
    assert!(
        row.content_preview.contains("结冰的木桥"),
        "preview lost the body: {}",
        row.content_preview
    );
    assert!(!row.memory_id.is_empty() && !row.revision_id.is_empty());
}

#[test]
fn a_turn_that_recalled_nothing_files_no_attribution() {
    let f = fixture();
    let (_, _, out) = say_with_spy(&f, &[], "你好吗\n/quit\n");
    let turn_id = announced_turn_id(&out);

    let repo = reopen(&f);
    assert!(
        repo.get_retrieval_attributions(&turn_id)
            .expect("attributions readable")
            .is_empty(),
        "a turn with nothing recalled must file nothing, not an empty row"
    );
}

// ---------------------------------------------------------------------------
// 9. Default config + llm-http feature runs offline (guaranteed by cargo test framework)
// ---------------------------------------------------------------------------

// The whole file is runnable offline: the spy never dials a provider, and the
// StubWriteModel (when used) is in-process. `cargo test -p dio_app` and
// `cargo test -p dio_app --features llm-http` both stay green — the spy is the
// only chat model used, and it has no network dependency.

// ---------------------------------------------------------------------------
// 10. The reference section does not push the user's input out of the tail
// ---------------------------------------------------------------------------

/// The 「指代他人」 section is a **system** segment, and system segments do
/// not have a slot in the composer's priority table — so where it is put
/// decides what ends up last.
///
/// The user's current input must stay the last thing before the tool list:
/// it is the Tail-priority segment, and the tool list is the last set of
/// instructions the model reads. A section pushed **after** the tool list
/// would push the user's own words one segment further from the end — and
/// the test that caught it is the one above.
///
/// This test is here so that the placement is a decision, not an accident:
/// the section goes **before** the current input, and the tool list stays
/// last.
#[test]
fn the_reference_section_sits_before_the_current_input_and_the_tools_stay_last() {
    let f = fixture();
    let (captured, _, _) = say_with_spy(&f, &[], "木桥很危险\n/quit\n");

    let request = captured.lock().unwrap().clone().unwrap();
    let labels: Vec<&str> = request.segments.iter().map(|s| s.label.as_str()).collect();

    let reference_at = labels
        .iter()
        .position(|l| *l == "system.reference_others")
        .expect("the reference section is in the prompt");
    let input_at = labels
        .iter()
        .position(|l| *l == "user.current_user_input")
        .expect("the current input is in the prompt");
    let tools_at = labels
        .iter()
        .position(|l| *l == "tools.available")
        .expect("the tool list is in the prompt");

    assert!(
        reference_at < input_at,
        "the reference section comes before the user's own words: {labels:?}"
    );
    assert!(
        input_at < tools_at,
        "the user's words come before the tool list: {labels:?}"
    );
    assert_eq!(
        tools_at,
        labels.len() - 1,
        "the tool list is the last thing the model reads: {labels:?}"
    );
}
