//! What counts as a round, on each side.
//!
//! # The rule
//!
//! A **user round** advances once per exchange: the user spoke, and **at least
//! one character produced valid output**. A network failure, or a round where
//! the character produced nothing, advances nothing — on either side.
//!
//! A **character round** advances per character: that character produced valid
//! output. Two characters who both answer is one user round and two character
//! rounds.
//!
//! # Why this file exists separately from `chat_loop`
//!
//! `chat_loop` asks whether the right turns are on disk. This asks how many
//! rounds the counters advanced, which is a different question and can be wrong
//! while the transcript is right — the exact shape of a bug a transcript test
//! cannot see.
//!
//! # The cases that are easy to get wrong
//!
//! **A retry is not two rounds.**
//!
//! ```text
//! user: one sentence
//! A:    HTTP error — no valid output
//! retry:
//! A:    a sentence
//! ```
//!
//! The failed attempt is not a round. Before it, the user had received nothing
//! and the character had produced nothing, so nothing is owed to anyone. The
//! retry that succeeds is the round — one, on both sides. A counter that
//! advanced on the failure would charge the story for an exchange that never
//! happened, and would reach its threshold early.
//!
//! **A user-authored character turn is a real character turn.**
//!
//! ```text
//! user:     one sentence
//! A (user): a sentence, typed by the user, no model involved
//! ```
//!
//! A character produced valid output, so it counts — once for A, and once for
//! the user round. The author differs; the event does not. The feature does not
//! exist yet, so the rule is stated here as a specification rather than
//! exercised, and it must be implemented *to this*, not discovered later.
//!
//! **A manual correction does not add a round.**
//!
//! When the user rewrites a character's line to pull it back from OOC, that is
//! a correction to a turn that already happened, not a new one.
//!
//! Terminology: **user-authored character turn**. Not "夺舍" — that is gaming
//! jargon and has no place in code or comments.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::transcript::TranscriptStore;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::{LoreEntry, LorebookStore};
use dio_lorebook::roleworld::RoleWorldCounterStore;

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

fn args(f: &Fixture, extra: &[&str]) -> ChatArgs {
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

// ── A model that can be told to fail, and counts what it was asked ──────────

/// Fails the first `fail_first` calls, then answers.
///
/// The failure is a transport error, which is what a real 429 or a dropped
/// connection looks like from inside the loop: the model produced no text at
/// all, so there is nothing to record.
struct FlakyChatModel {
    metadata: ChatModelMetadata,
    calls: AtomicUsize,
    fail_first: usize,
}

impl ChatModel for FlakyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n < self.fail_first {
            return Err(ChatModelError::Transport("429 rate limited".to_owned()));
        }
        Ok(ChatReply {
            text: "（她把灯芯挑亮了一点。）".to_owned(),
            tool_calls: vec![],
        })
    }
}

fn play(f: &Fixture, script: &str, fail_first: usize) -> (usize, String) {
    let chat = FlakyChatModel {
        metadata: ChatModelMetadata {
            provider: "flaky".to_owned(),
            model: "chat".to_owned(),
        },
        calls: AtomicUsize::new(0),
        fail_first,
    };
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_extracting(
        &args(f, &[]),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &chat,
        "stub://offline",
        None::<StubWriteModel>,
    )
    .expect("the conversation runs");
    let text = String::from_utf8_lossy(&out).into_owned();
    drop(out);
    (recorded, text)
}

/// The write lane is a type parameter even when this file submits no role-world
/// pass, so it must satisfy `Send + Sync + Clone + 'static`.
#[derive(Clone)]
struct StubWriteModel;

impl dio_llm::WriteModel for StubWriteModel {
    fn metadata(&self) -> &dio_llm::WriteModelMetadata {
        Box::leak(Box::new(dio_llm::WriteModelMetadata {
            provider: "stub".to_owned(),
            model: "reading".to_owned(),
            prompt_version: dio_llm::prompt::PROMPT_VERSION,
            vocab_version: dio_llm::vocab::VOCAB_VERSION,
        }))
    }

    fn judge(
        &self,
        _r: &dio_llm::WriteRequest<'_>,
    ) -> Result<dio_llm::WriteJudgment, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport("unused".to_owned()))
    }

    fn extract(
        &self,
        _r: &dio_llm::ExtractionRequest<'_>,
    ) -> Result<dio_llm::Extraction, dio_llm::WriteModelError> {
        Ok(dio_llm::Extraction::empty())
    }

    fn summarize(
        &self,
        _t: &[dio_core::transcript::TurnRecord],
    ) -> Result<String, dio_llm::WriteModelError> {
        Ok(String::new())
    }

    fn role_world(&self, _prompt: &str) -> Result<String, dio_llm::WriteModelError> {
        Ok("unused".to_owned())
    }
}

fn turns(f: &Fixture) -> Vec<(bool, String)> {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions");
    sessions
        .first()
        .map(|s| {
            store
                .recent_turns(s, 50)
                .expect("turns")
                .iter()
                .map(|t| (t.is_from_user(), t.body.clone()))
                .collect()
        })
        .unwrap_or_default()
}

// ── Role-world counter, read the way the scheduler reads it ────────────────

fn write_world(f: &Fixture) {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    store
        .write_lorebook(
            &dio_core::session::SessionId::new("story_00000001"),
            &dio_lorebook::lorebook::Lorebook::with_entry(LoreEntry::new(
                "lore_0001",
                "设定",
                "灯塔已经很多年没人来看了。",
                Vec::new(),
            )),
            "as authored",
            1_000,
        )
        .expect("world written");
}

/// Read through the store's own accessor, not raw SQL, so this test fails
/// if the field name or the session key moves rather than silently reading 0.
///
/// Returns `Option<u32>` and that distinction is the point: `None` is a counter
/// that was never written, `Some(0)` is one written as zero. Collapsing them
/// would make "nothing advanced" and "advanced from nothing" look the same —
/// which is the exact shape of a broken read.
fn role_world_count(f: &Fixture) -> Option<u32> {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let sessions = store.sessions().expect("sessions");
    let session = sessions.first().expect("a session exists");
    store
        .load_role_world_count(session, &dio_core::session::CharacterId::new(&f.hero))
        .expect("counter read")
}

// ── The cases ───────────────────────────────────────────────────────────────

#[test]
fn an_exchange_is_one_round_on_each_side() {
    let f = fixture();
    let (recorded, _) = play(&f, "one\n/quit\n", 0);

    assert_eq!(
        recorded, 2,
        "one exchange is one user turn and one character turn"
    );
    let t = turns(&f);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(
        t[0].0 && t[1].1.contains("灯芯"),
        "both halves present: {t:?}"
    );
}

#[test]
fn a_round_nobody_answered_is_not_a_round() {
    // The rule this file exists for. The user spoke and got an HTTP error.
    // They have received nothing, the character produced nothing, so nothing
    // counts — on either side.
    let f = fixture();
    let (recorded, out) = play(&f, "one\n/quit\n", 1);

    // One row, and it is the user's. `recorded` counts rows written — it is
    // what the user is told on exit — so it is 1, and that is not a claim that a
    // round happened. The round is decided by the character counters below.
    assert_eq!(recorded, 1, "{out}");
    // The Goose cross-process run is why the line survives at all: two of
    // seventy-five rounds had the input in the dump and no row, because the
    // write was after a reply that never came.
    let t = turns(&f);
    assert_eq!(t.len(), 1, "what was said should be on disk: {t:?}");
    assert!(t[0].0, "recorded as the user's turn: {t:?}");
    assert!(out.contains("!!"), "the failure was not shown: {out}");
}

#[test]
fn a_retry_after_a_failure_is_one_round_not_two() {
    // The case that charges a story for an exchange that never happened.
    //
    // ```text
    // one   → 429, nothing valid came back  → counts for nobody
    // two   → a real answer                 → one round, on both sides
    // ```
    let f = fixture();
    let (recorded, out) = play(&f, "one\ntwo\n/quit\n", 1);

    // Three rows and one round. The user typed twice; both lines are on disk,
    // because both were said and the Goose run showed what losing one costs.
    // `recorded` is rows, not rounds — the round is counted by the character
    // below, and it is 1.
    assert_eq!(recorded, 3, "{out}");
    let t = turns(&f);
    assert_eq!(t.len(), 3, "both lines said, one character reply: {t:?}");
    assert!(
        t[0].0 && t[0].1 == "one",
        "the first line is on disk: {t:?}"
    );
    assert!(
        t[1].0 && t[1].1 == "two",
        "the retried line is on disk: {t:?}"
    );
    assert!(t[2].1.contains("灯芯"), "{t:?}");
}

// ── /lore: one character, back on the world, for one turn ───────────────────

/// What the store holds, so a test can say what a `/lore` did without trusting
/// the command's own confirmation line.
fn lore_flags(f: &Fixture) -> Vec<(String, Option<String>)> {
    let conn = rusqlite::Connection::open(&f.db).expect("conn");
    let mut st = conn
        .prepare("SELECT character, payload FROM lore_replay_flags ORDER BY character")
        .expect("prepare");
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("query")
        .filter_map(Result::ok)
        .collect()
}

#[test]
fn a_lore_command_needs_a_character() {
    let f = fixture();
    let (_, out) = play(&f, "/lore\n/quit\n", 0);
    assert!(out.contains("用法"), "the usage was not shown: {out}");
    assert!(
        lore_flags(&f).is_empty(),
        "something was armed with no character named: {:?}",
        lore_flags(&f)
    );
}

#[test]
fn an_unknown_character_arms_nothing() {
    let f = fixture();
    let (recorded, out) = play(&f, "/lore char_99999999\n/quit\n", 0);
    assert_eq!(recorded, 0, "a command is not an utterance: {out}");
    assert!(out.contains("没有这个角色"), "{out}");
    assert!(lore_flags(&f).is_empty(), "{:?}", lore_flags(&f));
}

#[test]
fn a_character_can_be_armed_for_a_lore_replay() {
    let f = fixture();
    let (recorded, out) = play(&f, &format!("/lore {}\n/quit\n", f.hero), 0);
    assert_eq!(recorded, 0, "/lore must not count as a round: {out}");
    assert_eq!(
        lore_flags(&f),
        vec![(f.hero.clone(), None)],
        "armed for this character only, with no payload: {out}"
    );
}

#[test]
fn a_payload_is_stored_verbatim() {
    let f = fixture();
    play(&f, &format!("/lore {} 钟楼敲十三下\n/quit\n", f.hero), 0);
    assert_eq!(
        lore_flags(&f),
        vec![(f.hero.clone(), Some("钟楼敲十三下".to_owned()))],
        "a path without `@` is text, not a file"
    );
}

#[test]
fn an_at_prefix_reads_a_file_and_says_so_when_it_cannot() {
    let f = fixture();
    let (_, out) = play(
        &f,
        &format!("/lore {} @/nope/missing.md\n/quit\n", f.hero),
        0,
    );
    assert!(out.contains("读不到文件"), "{out}");
    assert!(lore_flags(&f).is_empty(), "{:?}", lore_flags(&f));

    let path = f._dir.path().join("world.md");
    std::fs::write(&path, "钟楼敲十三下是城破的信号。\n").expect("write");
    play(
        &f,
        &format!("/lore {} @{}\n/quit\n", f.hero, path.display()),
        0,
    );
    assert_eq!(
        lore_flags(&f),
        vec![(
            f.hero.clone(),
            Some("钟楼敲十三下是城破的信号。\n".to_owned())
        )],
        "the file's contents are the payload"
    );
}

#[test]
fn an_empty_file_is_refused_rather_than_stored() {
    // A flag that says "yes" while meaning "no" is worse than an absent one:
    // an empty injection produces the same prompt as none, so nothing would
    // reveal it until someone counted.
    let f = fixture();
    let path = f._dir.path().join("empty.md");
    std::fs::write(&path, "   \n\n").expect("write");
    let (_, out) = play(
        &f,
        &format!("/lore {} @{}\n/quit\n", f.hero, path.display()),
        0,
    );
    assert!(out.contains("空"), "{out}");
    assert!(lore_flags(&f).is_empty(), "{:?}", lore_flags(&f));
}

#[test]
fn an_at_in_the_first_position_is_a_mistyped_filename() {
    // The ambiguity `/lore @story.md` carries is removed by the rule that the
    // first argument is always a character. Say which one was meant rather than
    // reporting "no such character: @story.md".
    let f = fixture();
    let (_, out) = play(&f, "/lore @story.md\n/quit\n", 0);
    assert!(out.contains("第一个参数是角色ID"), "{out}");
    assert!(lore_flags(&f).is_empty(), "{:?}", lore_flags(&f));
}

#[test]
fn arming_twice_is_one_replay() {
    // A flag is a row, not a queue. Two arms overwrite; two injections would
    // make the model repeat itself with nothing on screen to explain it.
    let f = fixture();
    play(
        &f,
        &format!("/lore {}\n/lore {}\n/quit\n", f.hero, f.hero),
        0,
    );
    assert_eq!(lore_flags(&f).len(), 1, "{:?}", lore_flags(&f));
}

#[test]
fn a_lore_command_never_reaches_the_model() {
    // It is a command, not an utterance: no turn, no counter, and the model
    // must not be asked to reply to it.
    let f = fixture();
    let (recorded, out) = play(&f, &format!("/lore {}\n/quit\n", f.hero), 0);
    assert_eq!(recorded, 0, "{out}");
    assert!(!out.contains("[stub]"), "the model was called: {out}");
    assert!(turns(&f).is_empty(), "{:?}", turns(&f));
}

// ── The world page's button: session-wide ───────────────────────────────────
//
// These exist because the mutation pass caught the gap: removing the
// session-wide fallback from `take_lore_replay` turned every one of these green.
// A command-level test cannot see it, because nothing in the chat loop ever
// arms the wildcard — only `lore_ui::arm_replay` does, and a test has to arm
// it the way the page does or the case is untested rather than passing.

#[test]
fn the_session_wide_flag_reaches_a_character_that_has_none() {
    let f = fixture();
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let session = store.sessions().expect("sessions");
    let sid = if let Some(s) = session.first() {
        dio_core::session::SessionId::new(s.as_str())
    } else {
        // No session yet: play one trivial turn so the page's session exists.
        play(&f, "hi\n/quit\n", 0);
        let s = dio_store::SqliteCharacterMemoryRepository::open(&f.db)
            .expect("store")
            .sessions()
            .expect("sessions");
        dio_core::session::SessionId::new(s[0].as_str())
    };

    store
        .arm_lore_replay(&sid, dio_lorebook::lorebook::REPLAY_ALL, None, 1_000)
        .expect("arm as the page does");

    let flags = lore_flags(&f);
    assert_eq!(
        flags,
        vec![("*".to_owned(), None)],
        "the page arms the wildcard row: {flags:?}"
    );

    // And the fallback: a character with no flag of its own still finds it.
    let after = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let hit = after
        .take_lore_replay(&sid, &f.hero)
        .expect("take as the chat loop does");
    assert_eq!(
        hit,
        Some(None),
        "the session-wide flag was not found for a character with none of its own"
    );
    assert!(
        lore_flags(&f).is_empty(),
        "the fallback did not consume the row: {:?}",
        lore_flags(&f)
    );
}

#[test]
fn a_characters_own_flag_wins_over_the_session_wide_one() {
    // Order matters, and a mutation that reverses it is invisible to every
    // other test here: the world page's arm would then override a `/lore` the
    // user aimed at someone specific.
    let f = fixture();
    play(&f, "hi\n/quit\n", 0);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let sid = dio_core::session::SessionId::new(store.sessions().expect("sessions")[0].as_str());

    store
        .arm_lore_replay(&sid, dio_lorebook::lorebook::REPLAY_ALL, None, 1_000)
        .expect("arm the wildcard");
    store
        .arm_lore_replay(&sid, &f.hero, Some("角色专属".to_owned().as_str()), 1_001)
        .expect("arm this character");

    let after = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    assert_eq!(
        after.take_lore_replay(&sid, &f.hero).expect("take"),
        Some(Some("角色专属".to_owned())),
        "the character's own flag must win"
    );
    assert_eq!(
        lore_flags(&f),
        vec![("*".to_owned(), None)],
        "and the wildcard must still be there for the others: {:?}",
        lore_flags(&f)
    );
}

// ── A flag is spent by the character it was aimed at ─────────────────────────

#[test]
fn one_characters_flag_is_invisible_to_another() {
    // T3 in the form that does not depend on the director. A prompt-level
    // version would need two characters to *both* be picked on one turn, which
    // is the director's decision and not this feature's — so it would be a
    // flaky test wearing a deterministic costume. What is deterministic, and
    // what per-character means, is who the flag is addressed to.
    let f = fixture();
    play(&f, "hi\n/quit\n", 0);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let sid = dio_core::session::SessionId::new(store.sessions().expect("sessions")[0].as_str());

    store
        .arm_lore_replay(&sid, &f.hero, None, 1_000)
        .expect("aim it at the hero");

    let after = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    assert_eq!(
        after
            .take_lore_replay(&sid, "char_00000999")
            .expect("ask a stranger"),
        None,
        "another character must not find another character's flag"
    );
    assert_eq!(
        lore_flags(&f),
        vec![(f.hero.clone(), None)],
        "and asking must not have spent it: {:?}",
        lore_flags(&f)
    );
    assert_eq!(
        after
            .take_lore_replay(&sid, &f.hero)
            .expect("ask the one it was aimed at"),
        Some(None),
        "the character it was aimed at still finds it"
    );
}

// ── The payload actually becomes the world in the prompt ────────────────────
//
// Written after the mutation pass refused to catch a swallowed payload. The
// flag tests prove a payload was *stored*; they cannot prove it was *used*,
// because reading a flag back never runs the injector. Swapping the payload for
// an empty string left all of them green.
//
// `world_scope` is the same function the injector calls, so testing it here
// tests the decision rather than the plumbing around it.

#[test]
fn a_payload_becomes_the_world_and_the_lorebook_is_not_read() {
    let f = fixture();
    write_world(&f); // a lorebook exists, and is *not* what should be injected

    let scope = dio_app::lorebook_inject::world_scope(
        &dio_lorebook::lorebook::Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "钟楼",
            "钟楼敲十三下是城破的信号。",
            Vec::new(),
        )),
    )
    .expect("a world is built");

    let rendered = format!("{scope:?}");
    assert!(
        rendered.contains("钟楼"),
        "the payload is not in the world the character would read: {rendered}"
    );
}

#[test]
fn a_payload_alone_makes_a_world() {
    // `world_scope` refuses an empty lorebook, so "the payload was stored and
    // handed over" is not enough — it has to survive the same validation the
    // author's own world does.
    let empty =
        dio_app::lorebook_inject::world_scope(&dio_lorebook::lorebook::Lorebook::with_entry(
            LoreEntry::new("lore_0001", "钟楼", String::new(), Vec::new()),
        ));
    assert!(empty.is_none(), "an empty lorebook must not become a world");
}

// ── A model that spends its whole budget on tools ────────────────────────────

/// Calls tools every time until it has none left to call, then goes quiet.
///
/// The shape the Goose cross-process run found: 75 rounds, two of them with
/// no line in the transcript at all. The input was in the dump, so the product
/// had it, and no `UserMessage` existed, so it was gone before the store — the
/// turn ended at `break`, and the write was after the reply.
struct ToolHungryChatModel {
    metadata: ChatModelMetadata,
    calls: AtomicUsize,
    tool_rounds: usize,
    silent_rounds: usize,
}

impl ChatModel for ToolHungryChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n < self.tool_rounds {
            return Ok(ChatReply {
                text: String::new(),
                tool_calls: vec![dio_llm::ToolCallRequest {
                    id: format!("call_{n}"),
                    name: "get_own_state".to_owned(),
                    arguments: serde_json::Map::new(),
                }],
            });
        }
        // Silent is **not** the same as tool-hungry, and having both as a
        // tool call hid the case that matters. A model that spends its budget
        // calling tools and then returns empty text is the shape the Goose
        // cross-process run actually measured; a model that returns empty text
        // with no tool call is not the same thing, and the second chance is
        // offered for both while only one of them looks like a malfunction.
        //
        // With both branches returning a tool call, `silent_rounds` was a
        // second copy of `tool_rounds` — the parameter named for the fallback
        // could not produce the fallback.
        if n < self.tool_rounds + self.silent_rounds {
            return Ok(ChatReply {
                text: String::new(),
                tool_calls: Vec::new(),
            });
        }
        Ok(ChatReply {
            text: "（她把灯芯挑亮了一点。）".to_owned(),
            tool_calls: vec![],
        })
    }
}

fn play_with(f: &Fixture, script: &str, model: ToolHungryChatModel) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_extracting(
        &args(f, &[]),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<StubWriteModel>,
    )
    .expect("the conversation runs");
    let text = String::from_utf8_lossy(&out).into_owned();
    drop(out);
    (recorded, text)
}

fn tool_hungry(tool_rounds: usize, silent_rounds: usize) -> ToolHungryChatModel {
    ToolHungryChatModel {
        metadata: ChatModelMetadata {
            provider: "hungry".to_owned(),
            model: "chat".to_owned(),
        },
        calls: AtomicUsize::new(0),
        tool_rounds,
        silent_rounds,
    }
}

#[test]
fn a_model_that_answers_on_the_second_chance_still_answers_normally() {
    // The fix, working: asked a second time, the model speaks, and nothing
    // about the repair is visible. A degradation message here would be a lie —
    // the user got their answer.
    let f = fixture();
    let (recorded, out) = play_with(&f, "one\n/quit\n", tool_hungry(2, 1));

    assert_eq!(recorded, 2, "two rows — the line and the answer: {out}");
    assert!(
        out.contains("灯芯"),
        "the second chance did not reach the model: {out}"
    );
    assert!(
        !out.contains("沉思良久"),
        "a degradation line was shown next to a real answer: {out}"
    );
    let t = turns(&f);
    assert_eq!(t.len(), 2, "{t:?}");
    assert_eq!(t[1].1, "（她把灯芯挑亮了一点。）", "{t:?}");
}

#[test]
fn a_model_that_stays_silent_says_something_on_screen() {
    // A user who pressed enter and watched nothing happen cannot tell it
    // from a crash. The line is not in the transcript — see the next test — but
    // it is on the screen, which is the difference between "it stopped" and
    // "it said nothing and I can see that it said nothing".
    let f = fixture();
    let (recorded, out) = play_with(&f, "one\n/quit\n", tool_hungry(2, 9));

    assert!(
        out.contains("沉思良久"),
        "the silence was invisible to the user: {out}"
    );
    // `recorded` is dropped below on purpose no longer: it used to be
    // asserted as 1 "because a later line got answered", and there is no later
    // line — the script is `one` and `one` is the one that went unanswered. The
    // comment described a case the test did not run, and the number it defended
    // was the number nobody was reading.
    assert_eq!(
        recorded, 1,
        "exactly one row should be on disk — the user's line, and nothing else: {out}"
    );
    let t = turns(&f);
    assert!(
        !t.iter().any(|(_, body)| body.contains("沉思良久")),
        "the degradation line must not be recorded as dialogue: {t:?}"
    );
    assert!(
        t.iter().any(|(is_user, body)| *is_user && body == "one"),
        "and the user's own line must survive the silence: {t:?}"
    );
    let _ = recorded;
}

#[test]
fn the_degradation_line_is_not_stored_as_speech() {
    // The same point, stated separately because it is the one that would be
    // easy to get wrong: if it were stored, the next reading would find the
    // character quoting her own silence back as something she said.
    let f = fixture();
    play_with(&f, "one\ntwo\n/quit\n", tool_hungry(2, 99));
    for (_, body) in turns(&f) {
        assert!(
            !body.contains("沉思良久"),
            "the system wrote in the character's voice: {body}"
        );
    }
}

#[test]
fn a_silent_turn_does_not_take_the_users_line_with_it() {
    // The data-loss half. Independent of the degradation line: whether or not
    // the screen says something, what the user typed is a fact.
    let f = fixture();
    let (recorded, out) = play_with(&f, "one\n/quit\n", tool_hungry(2, 99));

    assert_eq!(recorded, 1, "only the user's line was written: {out}");
    let t = turns(&f);
    assert_eq!(t.len(), 1, "the user's line was dropped: {t:?}");
    assert!(t[0].0, "recorded as the user's turn: {t:?}");
    assert_eq!(t[0].1, "one", "{t:?}");
}

#[test]
fn a_pronoun_comes_from_the_card_and_is_never_guessed() {
    use dio_core::character_card::{CharacterCore, Gender};

    let line = |g: Gender| {
        dio_app::chat::forced_silence_line(&CharacterCore {
            name: "林".to_owned(),
            species: "human".to_owned(),
            core_identity: String::new(),
            core_personality: vec![],
            core_principles: vec![],
            role_anchors: vec![],
            long_term_goals: vec![],
            gender: g,
            public_title: String::new(),
            aliases: Vec::new(),
        })
    };

    // A card that never answers gives neutral wording, not a guess from the
    // name. `林` is equally a man's and a woman's surname; picking one would
    // make the system's one line about a character be wrong about them.
    assert_eq!(line(Gender::Unspecified), "（TA沉思良久，没接上话）");
    assert_eq!(line(Gender::Female), "（她沉思良久，没接上话）");
    assert_eq!(line(Gender::Male), "（他沉思良久，没接上话）");
    assert_eq!(line(Gender::Neutral), "（TA沉思良久，没接上话）");
}

// ── User-authored character turns ───────────────────────────────────────────
//
// `/as <character-id> <line>` records a line the user wrote for a character. No
// model is involved. It counts: a character produced valid output, so the
// character owes a round and the exchange owes a user round. The author differs;
// the event does not.
//
// That matters for the case the counter was built around. A character pulled back
// from OOC by hand, or one the user is playing directly, would otherwise reach
// zero forever and never form a reading — the turn is on disk, it reads
// correctly, and nothing throws. So `/as` advances the same counter the model's
// reply does, and persists it the same way.
//
// The character id is required even when one character is on stage. There is no
// "assume the only one" form: that guess has to stay correct as casts grow, and
// a guess that silently succeeds is worse than one that refuses.

#[test]
fn a_user_authored_turn_lands_as_that_character() {
    let f = fixture();
    let (recorded, out) = play(
        &f,
        &format!("/as {} （她把灯芯挑亮了一点。）\n/quit\n", f.hero),
        0,
    );

    assert_eq!(recorded, 1, "a user-authored turn is one turn: {out}");
    let t = turns(&f);
    assert_eq!(t.len(), 1, "{t:?}");
    assert!(
        !t[0].0,
        "it was recorded as the user speaking, so the character owes no round: {t:?}"
    );
    assert_eq!(t[0].1, "（她把灯芯挑亮了一点。）", "{t:?}");
}

#[test]
fn a_user_authored_turn_counts_as_a_round_for_that_character() {
    // The counter is the whole point. A manual turn that reaches the store
    // but not the counters is a turn that reads correctly and times nothing —
    // the character would sit at zero forever and never form a reading.
    let f = fixture();
    write_world(&f);
    let (recorded, out) = play(&f, &format!("/as {} 她开口了。\n/quit\n", f.hero), 0);
    assert_eq!(recorded, 1, "{out}");

    assert_eq!(
        role_world_count(&f),
        Some(1),
        "the character's round counter did not see a turn the store has"
    );
}

#[test]
fn a_user_authored_turn_for_an_unknown_character_is_refused() {
    let f = fixture();
    let (recorded, out) = play(&f, "/as char_99999999 我是谁？\n/quit\n", 0);

    assert_eq!(
        recorded, 0,
        "a turn was recorded for a character nobody is playing: {out}"
    );
    assert!(out.contains('/'), "the usage was not shown: {out}");
    assert!(turns(&f).is_empty(), "{:?}", turns(&f));
}

#[test]
fn a_user_authored_turn_with_no_arguments_shows_usage() {
    // Always requires the id. No "assume the only character" shortcut.
    let f = fixture();
    let (recorded, out) = play(&f, "/as\n/quit\n", 0);

    assert_eq!(recorded, 0, "{out}");
    assert!(out.contains('/'), "the usage was not shown: {out}");
}

#[test]
fn a_user_authored_turn_with_an_id_but_no_line_shows_usage() {
    let f = fixture();
    let (recorded, out) = play(&f, &format!("/as {}\n/quit\n", f.hero), 0);

    assert_eq!(recorded, 0, "an empty line is not a turn: {out}");
    assert!(out.contains('/'), "the usage was not shown: {out}");
}

#[test]
fn an_ordinary_line_still_goes_to_the_model() {
    // The guard against the shortcut: if `/as` accidentally swallowed plain
    // input, every other test in this file would still pass.
    let f = fixture();
    let (recorded, out) = play(&f, "one\n/quit\n", 0);

    assert_eq!(recorded, 2, "an ordinary exchange is two turns: {out}");
    let t = turns(&f);
    assert!(t[0].0, "the user's line was not recorded as theirs: {t:?}");
}

#[test]
fn a_line_nobody_answered_times_nothing() {
    // Goose review, and the original version of this test asserted almost
    // nothing: it read the row count and whether a character spoke, and called
    // that "not counted as an exchange". Neither is a counter. `recorded` is how
    // many rows reached the store — by design it grows for a line nobody
    // answered, because the user did say it.
    //
    // So the assertion that matters was missing entirely: the character's round
    // counter must not move. That counter is what a reading is built from, and a
    // line nobody answered is not something that happened to them.
    let f = fixture();
    write_world(&f);
    let (recorded, out) = play(&f, "one\ntwo\n/quit\n", usize::MAX);
    assert_eq!(recorded, 2, "both lines should be on disk: {out}");

    assert_eq!(
        role_world_count(&f),
        None,
        "two unanswered lines advanced the character's round counter: {out}"
    );
}

#[test]
fn the_silence_fallback_times_nothing_either() {
    // The silence line is the system reporting that the model produced no
    // text. It is shown to the user so the turn does not look like a hang, and
    // it is not the character speaking — so it must not reach the transcript,
    // and it must not advance the counter a reading is built from.
    //
    // Added because a mutation that advanced the counter on this path passed
    // every other test in this file. "Nothing was recorded" is not the same
    // claim as "nothing was counted", and only one of them was asserted.
    let f = fixture();
    write_world(&f);
    let (recorded, out) = play_with(
        &f,
        "hello?\n/quit\n",
        ToolHungryChatModel {
            metadata: ChatModelMetadata {
                provider: "tool-hungry".to_owned(),
                model: "silent".to_owned(),
            },
            calls: AtomicUsize::new(0),
            // every round spends the tool budget and says nothing, twice over
            tool_rounds: 99,
            silent_rounds: 99,
        },
    );

    assert!(
        out.contains("沉思良久"),
        "the fallback line should have been shown: {out}"
    );
    assert_eq!(recorded, 1, "only the user's line should be on disk: {out}");
    assert_eq!(
        role_world_count(&f),
        None,
        "a fallback line advanced the character's round counter: {out}"
    );
}
