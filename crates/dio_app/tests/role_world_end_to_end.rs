//! Slice 4, end to end: a role-world actually gets written, from both triggers.
//!
//! # What the unit tests do not cover
//!
//! `role_world_counter` proves a count reaches 5. `role_world_tool` proves a
//! submit lands a row. Neither proves the two are connected, and the connection
//! is where a feature lives or dies quietly: a counter nobody consults, a
//! submit nobody consumes, a lane that polls the wrong kind. All three compile.
//! All three pass their own tests. Together they produce a system that never
//! forms a single reading.
//!
//! So this file runs a real conversation and asks what landed in the store.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_lorebook::roleworld::RoleWorldStore;
use dio_store::SqliteCharacterMemoryRepository;

/// A chat model that says one thing, and can be told to call a tool instead.
struct ScriptedChatModel {
    metadata: ChatModelMetadata,
    /// Tool calls to emit, one per turn, cycled. Empty means never call.
    script: Vec<Vec<dio_llm::ToolCallRequest>>,
    turn: Arc<Mutex<usize>>,
}

impl ChatModel for ScriptedChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let mut t = self.turn.lock().unwrap();
        let i = *t;
        *t += 1;
        let calls = self.script.get(i).cloned().unwrap_or_default();
        Ok(ChatReply {
            text: "（点了点头）".to_owned(),
            tool_calls: calls,
        })
    }
}

/// A write model that always answers with the same reading, and counts calls.
///
/// `Clone` because `run_chat_extracting`'s bound requires it — the write model
/// is moved into the background lane, and the counter is shared through an
/// `Arc` so the clone observes the same calls.
#[derive(Clone)]
struct ScriptedWriteModel {
    calls: Arc<Mutex<Vec<String>>>,
    answer: String,
}

impl dio_llm::WriteModel for ScriptedWriteModel {
    fn metadata(&self) -> &dio_llm::WriteModelMetadata {
        // A leaked static: the metadata is constant, and constructing one per
        // call would be noise in a fixture that exists to count calls.
        Box::leak(Box::new(dio_llm::WriteModelMetadata {
            provider: "scripted".to_owned(),
            model: "reading".to_owned(),
            prompt_version: dio_llm::prompt::PROMPT_VERSION,
            vocab_version: dio_llm::vocab::VOCAB_VERSION,
        }))
    }
    fn judge(
        &self,
        _r: &dio_llm::WriteRequest<'_>,
    ) -> Result<dio_llm::WriteJudgment, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "unused in this test".into(),
        ))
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
    fn role_world(&self, prompt: &str) -> Result<String, dio_llm::WriteModelError> {
        self.calls.lock().unwrap().push(prompt.to_owned());
        Ok(self.answer.clone())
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

fn write_world(f: &Fixture) {
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_lorebook(
        &dio_core::session::SessionId::new("story_00000001"),
        &Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "设定",
            "蜀汉正在北伐，魏国危在旦夕。",
            Vec::new(),
        )),
        "as authored",
        1_000,
    )
    .expect("world written");
}

fn run(f: &Fixture, script: &str, tool_script: Vec<Vec<dio_llm::ToolCallRequest>>) -> Vec<String> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let chat = ScriptedChatModel {
        metadata: ChatModelMetadata {
            provider: "scripted".to_owned(),
            model: "chat".to_owned(),
        },
        script: tool_script,
        turn: Arc::new(Mutex::new(0)),
    };
    let writer = ScriptedWriteModel {
        calls: calls.clone(),
        answer: "我以为蜀汉会赢，但我开始不确定了。".to_owned(),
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
    ];
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &ChatArgs::parse(&v).expect("args"),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &chat,
        "stub://offline",
        Some(writer),
    )
    .expect("the conversation runs");
    let prompts = calls.lock().unwrap().clone();
    drop(out);
    prompts
}

fn stored(f: &Fixture) -> Option<String> {
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let session = latest_session(&f.db);
    repo.read_role_world(&session, &dio_core::session::CharacterId::new(&f.character))
        .ok()
        .flatten()
        .map(|rw| rw.content)
}

fn latest_session(db: &std::path::Path) -> dio_core::session::SessionId {
    // The chat loop resolves the newest session it finds; asking the store the
    // same way keeps the test from hardcoding one.
    let conn = rusqlite::Connection::open(db).expect("conn");
    let id: String = conn
        .query_row(
            "SELECT session FROM turns ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .or_else(|_| conn.query_row("SELECT id FROM sessions LIMIT 1", [], |r| r.get(0)))
        .expect("a session exists after a conversation");
    dio_core::session::SessionId::new(id)
}

#[test]
fn a_character_that_asks_gets_a_reading_written() {
    let f = fixture();
    write_world(&f);

    // The tool path. One call, on the first turn.
    let tool =
        dio_llm::ToolCallRequest::parsed("call_1", dio_app::role_world_tool::TOOL_NAME, "{}");
    let prompts = run(&f, "现在怎么办？\n", vec![vec![tool]]);

    assert_eq!(
        prompts.len(),
        1,
        "the tool submitted exactly one role-world pass"
    );
    assert!(
        prompts[0].contains("蜀汉正在北伐"),
        "the frozen prompt carries the world's rules: {}",
        prompts[0]
    );
    assert_eq!(
        stored(&f).as_deref(),
        Some("我以为蜀汉会赢，但我开始不确定了。"),
        "the answer became the character's position"
    );
}

#[test]
fn a_story_with_no_world_forms_no_reading() {
    let f = fixture();
    // No `write_world`. A character must not be able to hold a view of rules
    // it was never shown, and the tool must say so rather than queue a prompt
    // assembled from nothing.
    let tool =
        dio_llm::ToolCallRequest::parsed("call_1", dio_app::role_world_tool::TOOL_NAME, "{}");
    let prompts = run(&f, "现在怎么办？\n", vec![vec![tool]]);
    assert!(
        prompts.is_empty(),
        "no pass may run without a world to read: {prompts:?}"
    );
    assert_eq!(stored(&f), None, "and nothing may be stored");
}

#[test]
fn the_reading_survives_and_is_readable_after_the_conversation_ends() {
    // The property the whole thing is for: a position that outlives the
    // session that formed it. If this fails, the reading was only ever visible
    // inside the run that produced it.
    let f = fixture();
    write_world(&f);
    let tool =
        dio_llm::ToolCallRequest::parsed("call_1", dio_app::role_world_tool::TOOL_NAME, "{}");
    run(&f, "现在怎么办？\n", vec![vec![tool]]);

    // A second process, opening the same store.
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("reopen");
    let rw = repo
        .read_role_world(
            &latest_session(&f.db),
            &dio_core::session::CharacterId::new(&f.character),
        )
        .expect("read")
        .expect("the reading survived the process");
    assert!(!rw.content.is_empty());
}

#[test]
fn five_rounds_of_silence_produce_a_reading_on_the_fifth() {
    // The scheduled trigger, end to end — the one path in this slice that
    // unit tests cannot reach, because it lives in the chat loop's end-of-round
    // block and needs five real turns to get there.
    //
    // The character never calls the tool in this conversation. Everything that
    // happens is the counter.
    let f = fixture();
    write_world(&f);

    // All five turns in **one** conversation. Splitting this into "four
    // then one" is a bug I wrote and then caught: the counter is keyed by
    // `(session, character)`, so a second conversation is a second session and
    // its first turn is turn one, not turn five. The test would have gone
    // green against a counter that fired far too eagerly.
    let five: String = (1..=5).map(|i| format!("第{i}句\n")).collect();
    let passes = run(&f, &five, vec![]);

    assert_eq!(
        passes.len(),
        1,
        "exactly one pass is due across five rounds"
    );
    assert!(
        passes[0].contains("蜀汉正在北伐"),
        "and it carries the world's rules: {}",
        passes[0]
    );
    assert_eq!(
        stored(&f).as_deref(),
        Some("我以为蜀汉会赢，但我开始不确定了。"),
        "the scheduled pass produced the character's position"
    );
}

#[test]
fn a_second_conversation_does_not_immediately_regenerate() {
    // The counter's persistence, end to end. The reading exists, so the next
    // interval is 50 rounds rather than 5 — and the count that was persisted
    // at the first clear is what makes the second conversation start from 0
    // rather than from 4. Without that persistence a restart would leave the
    // character one round from due.
    let f = fixture();
    write_world(&f);

    let five: String = (1..=5).map(|i| format!("第{i}句\n")).collect();
    assert_eq!(run(&f, &five, vec![]).len(), 1, "the first reading lands");
    let first = stored(&f).expect("a reading exists");

    // A fresh conversation, same store, same character. Well under 50 rounds,
    // so nothing may be regenerated.
    let five_again = "甲\n乙\n丙\n丁\n戊\n";
    assert!(
        run(&f, five_again, vec![]).is_empty(),
        "a new conversation must not restart the old counter at the threshold"
    );
    assert_eq!(
        stored(&f).as_deref(),
        Some(first.as_str()),
        "and the existing position is untouched"
    );
}

#[test]
fn four_rounds_produce_nothing() {
    // The assertion that actually pins the threshold.
    //
    // `five_rounds_...` alone does not: with the interval set to 4 the count
    // would still be 1, because the first pass lands at round 4, the reading is
    // then stored, and every later round is inside the 50-round follow-up
    // interval. Both thresholds satisfy "exactly one pass" — so that test, on
    // its own, would have passed against a counter that fires one round too
    // eagerly. Verified by setting `FIRST_INTERVAL` to 4 and watching this file
    // stay green before adding this case.
    let f = fixture();
    write_world(&f);

    let four: String = (1..=4).map(|i| format!("第{i}句\n")).collect();
    assert!(
        run(&f, &four, vec![]).is_empty(),
        "a round short of the interval must produce nothing"
    );
    assert_eq!(stored(&f), None, "and store nothing");
}

#[test]
fn the_fifty_fifth_round_regenerates_with_a_longer_interval() {
    // Plan acceptance: "recompute after the follow-up interval". The remaining
    // unverified line on the checklist, and the one place the two intervals
    // have to be told apart.
    //
    // A reading lands at round 5. The next one is 50 rounds later, not 5 — so
    // it is due at round 55. If both intervals were 5 the second pass would
    // land at round 10 and this test would see two passes by round 55 as well,
    // which is why the boundary is checked in both directions below rather than
    // only counting.
    let f = fixture();
    write_world(&f);

    let fifty_five: String = (1..=55).map(|i| format!("第{i}句\n")).collect();
    let passes = run(&f, &fifty_five, vec![]);

    assert_eq!(
        passes.len(),
        2,
        "one pass at round 5 and one at round 55, not one and not three"
    );
    assert_eq!(
        stored(&f).as_deref(),
        Some("我以为蜀汉会赢，但我开始不确定了。"),
        "the later pass is the character's current position"
    );
}

#[test]
fn fifty_four_rounds_regenerate_only_once() {
    // The other direction, and the half that actually pins RECUR_INTERVAL.
    //
    // `the_fifty_fifth_...` alone would also pass against a counter whose
    // second interval was 5: it would fire at 10 and at 15, and 55 rounds would
    // still contain at least the pass this file counts. Asserting the count is
    // exactly 2 is what makes the second interval's length load-bearing — a
    // 5-round repeat would produce many more.
    let f = fixture();
    write_world(&f);

    let fifty_four: String = (1..=54).map(|i| format!("第{i}句\n")).collect();
    let passes = run(&f, &fifty_four, vec![]);

    assert_eq!(
        passes.len(),
        1,
        "the follow-up is due at 55, so 54 rounds must produce only the first"
    );
}

#[test]
fn rounds_spent_are_durable_before_any_reading_is_owed() {
    // The production path, not the store's. A test that calls
    // `store_role_world_count` directly proves the method works; it says nothing
    // about whether the chat loop calls it — and the bug was exactly that it
    // called it only at submit time, so four rounds wrote nothing and
    // `FIRST_INTERVAL` was unreachable across a restart.
    //
    // Two conversations, same session, each far short of the threshold. If the
    // count is durable per round, the second one continues from where the first
    // stopped rather than starting over.
    use dio_lorebook::roleworld::RoleWorldCounterStore as _;

    let f = fixture();
    write_world(&f);

    let first: String = (1..=2).map(|i| format!("第{i}句\n")).collect();
    run(&f, &first, vec![]);

    let after_first = {
        let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
        repo.load_role_world_count(&latest_session(&f.db), &chara(&f))
            .expect("load")
    };
    assert_eq!(
        after_first,
        Some(2),
        "two rounds happened, so two are on disk whether or not a reading was due"
    );

    let second: String = (1..=2).map(|i| format!("再{i}句\n")).collect();
    run(&f, &second, vec![]);

    let after_second = {
        let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
        repo.load_role_world_count(&latest_session(&f.db), &chara(&f))
            .expect("load")
    };
    assert_eq!(
        after_second,
        Some(4),
        "the second conversation continues the first: 2 + 2, not 2 again"
    );
}

fn chara(f: &Fixture) -> dio_core::session::CharacterId {
    dio_core::session::CharacterId::new(&f.character)
}
