//! A conversation long enough to be remembered, played end to end.
//!
//! # What this is here to catch
//!
//! The extraction machinery was green for two whole steps before anything
//! called it: the gate that decides *when* a character owes an extraction, the
//! port that decides *what* a segment contains, and the transaction that writes
//! memories and watermark together were all tested, all passing, and all
//! unreachable from `dio chat`. A suite in that state can prove every part works
//! and still be describing a program that never remembers anything.
//!
//! So the assertions here are deliberately not about the parts. They are about
//! the two claims that only exist once the parts are wired to each other:
//!
//! * **a long enough conversation leaves memories a reader can find** — not
//!   proposals in a table, but Active memory heads, which is what `recall`
//!   actually reads. See [`a_long_conversation_becomes_memories`];
//! * **a short one leaves nothing and says nothing** — the gate is what makes
//!   this affordable, and a wire that extracted on every turn would pass every
//!   test above this line while making the program unusable. See
//!   [`a_short_conversation_is_silent`].
//!
//! ⚠ What no test in this file can check is whether the memories are any
//! *good*. The stub proposes mechanically, so this proves the wire and not the
//! judgement; the judgement is what `--dump` exists to put in front of a person.

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::memory::{ActiveMemoryHeadSource, CharacterMemoryScope};
use dio_core::session::CharacterId;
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

/// ⭐ The backstop threshold this fixture runs at.
///
/// The stub chat model never calls `write_own_memory` — it has no tool use at
/// all — so the *only* path to a memory in this file is the write-LLM backstop.
/// That is the right thing for a stub to exercise: a character that never
/// records anything is precisely the case a backstop exists for.
///
/// The threshold is lowered rather than the conversation lengthened, because
/// typing fifty exchanges to prove a wiring change works would make the suite
/// slow for a reason that has nothing to do with the wiring. The production
/// default stays fifty; this is the knob doing what a knob is for.
const BACKSTOP_ROUNDS: u32 = 5;

fn settings() -> dio_app::config::Settings {
    dio_app::config::Settings {
        self_write_rounds: BACKSTOP_ROUNDS,
        ..Default::default()
    }
}

fn say(f: &Fixture, extra: &[&str], script: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &parsed(f, extra),
        &settings(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

/// Six exchanges: past `GATE_USER_TURNS`, so the gate trips at least once.
const LONG: &str = "灯塔亮着吗\n你一个人住多久了\n海上有船经过吗\n冬天冷不冷\n\
                    你有养猫吗\n明天我还来\n/quit\n";

/// The Active memories on file for the one session this fixture ever writes.
fn memories(f: &Fixture) -> Vec<String> {
    let repo = dio_app::store::open(&f.db).expect("store opens");
    let sessions = repo.sessions().expect("sessions");
    let mut found = Vec::new();
    for session in sessions {
        let scope =
            CharacterMemoryScope::new(session, CharacterId::try_new(&f.hero).expect("hero id"));
        for head in repo.active_memory_heads_for(&scope).expect("heads") {
            found.push(head.content.body);
        }
    }
    found
}

#[test]
fn a_long_conversation_becomes_memories() {
    let f = fixture();
    let out = say(&f, &[], LONG);

    let found = memories(&f);
    assert!(
        !found.is_empty(),
        "a six-exchange conversation left nothing on file; output was:\n{out}"
    );

    // ⭐ The bodies are in **placeholder** form, which is the whole point of
    // storing them at all: a memory that hardcoded a display name would be
    // wrong the moment the card was renamed. Checking for a brace here is
    // checking that the write side never got a rendered string.
    assert!(
        found.iter().all(|b| b.contains('{')),
        "a stored memory was not in placeholder form: {found:?}"
    );
}

#[test]
fn extraction_announces_itself_and_says_what_it_kept() {
    let f = fixture();
    let out = say(&f, &[], LONG);

    assert!(
        out.contains("回想中"),
        "the pause was never announced; output was:\n{out}"
    );
    assert!(
        out.contains("记住了") || out.contains("没有值得记的"),
        "the pass never said what it did; output was:\n{out}"
    );
}

#[test]
fn a_short_conversation_is_silent() {
    let f = fixture();
    let out = say(&f, &[], "灯塔亮着吗\n/quit\n");

    // ⛔ Not "extracted nothing" — *asked* nothing. One exchange is below the
    // gate, and a wire that called the model here would be spending a provider
    // request on every single turn.
    assert!(
        !out.contains("回想中"),
        "one exchange was enough to trigger extraction; output was:\n{out}"
    );
    assert!(
        memories(&f).is_empty(),
        "one exchange left a memory behind: {:?}",
        memories(&f)
    );
}

#[test]
fn the_watermark_stops_the_same_segment_being_extracted_twice() {
    let f = fixture();
    say(&f, &[], LONG);
    let after_first = memories(&f);

    // Resume the same story and leave immediately. The turns are all still
    // there, all still below the gate's threshold *since the watermark* — so a
    // second pass must not run, and nothing new can appear.
    let out = say(&f, &[], "/quit\n");
    assert!(
        !out.contains("回想中"),
        "resuming re-extracted a segment that was already done:\n{out}"
    );
    assert_eq!(
        memories(&f),
        after_first,
        "resuming changed what was on file"
    );
}

#[test]
fn the_dump_records_what_was_asked_and_what_came_back() {
    let f = fixture();
    let path = f._dir.path().join("extract.txt");
    say(&f, &["--dump", &path.display().to_string()], LONG);

    let text = std::fs::read_to_string(&path).expect("the dump was written");
    assert!(text.contains("送出的提示"), "no prompt section:\n{text}");
    assert!(text.contains("模型的回答"), "no reply section:\n{text}");
    // The segment the model was shown, verbatim: without it the reply cannot be
    // checked against anything.
    assert!(
        text.contains("灯塔亮着吗"),
        "the segment is missing:\n{text}"
    );
}

#[test]
fn the_dump_carries_no_credential_shaped_thing() {
    let f = fixture();
    let path = f._dir.path().join("extract.txt");
    say(&f, &["--dump", &path.display().to_string()], LONG);

    let text = std::fs::read_to_string(&path).expect("the dump was written");
    // ⛔ The real guarantee is structural — `Dump` is never given a `Hub`, an
    // `Endpoint` or a `Settings`, so it has nothing to leak. This is the
    // cheap second line: a dump is a file people paste into messages, and a
    // header block appearing in it later would be an easy edit to make and an
    // easy one to miss.
    for forbidden in ["Authorization", "Bearer", "api_key", "http://", "https://"] {
        assert!(
            !text.contains(forbidden),
            "the dump contained {forbidden}:\n{text}"
        );
    }
}

#[test]
fn a_chat_without_a_write_model_remembers_nothing() {
    // The behaviour that existed before this step, still reachable and still
    // exactly itself: turns are recorded, memories are not made.
    let f = fixture();
    let mut out: Vec<u8> = Vec::new();
    let recorded = dio_app::run_chat_extracting(
        &parsed(&f, &[]),
        &dio_app::config::Settings::default(),
        &mut dio_app::chat::PipedLines::new(LONG.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");

    assert_eq!(recorded, 12, "six exchanges are twelve turns");
    assert!(
        memories(&f).is_empty(),
        "a loop with no write model wrote memories anyway"
    );
}
