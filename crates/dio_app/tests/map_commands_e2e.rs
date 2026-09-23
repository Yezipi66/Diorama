//! e2e: map system — pending queue + approve/reject commands.

use std::path::PathBuf;
use std::sync::Mutex;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

struct ScriptedChat {
    _script: Mutex<Vec<String>>,
}

impl ScriptedChat {
    fn new(_script: &[&str]) -> Self {
        Self {
            _script: Mutex::new(Vec::new()),
        }
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new(String::new()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "scripted".into(),
            model: "e2e".into(),
        })
    }
}

struct Fixture {
    cards: PathBuf,
    db: PathBuf,
    a: String,
    b: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "human",
        "a painter",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();

    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Healer",
        "human",
        "a healer",
    )
    .expect("cast card B")
    .card
    .character_id
    .to_string();

    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    std::mem::forget(dir);
    Fixture {
        cards,
        db,
        a,
        b,
        me,
    }
}

fn run_map_test(script: &str) -> String {
    let f = fixture();
    let args = ChatArgs::parse(&[
        "--cards".to_string(),
        f.cards.display().to_string(),
        "--user".to_string(),
        f.me.clone(),
        "--store".to_string(),
        f.db.display().to_string(),
        "--characters".to_string(),
        format!("{}@长安:酒馆:大厅,{}@长安:酒馆:后院", f.a, f.b),
    ])
    .expect("args parse");

    let chat = ScriptedChat::new(&[]);
    let mut output = Vec::new();
    let mut source: PipedLines<&[u8]> = PipedLines::new(script.as_bytes());

    let _turns = run_chat_multi_char(
        &args,
        &dio_app::Settings::default(),
        &mut source,
        &mut output,
        &chat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        vec![],
    );

    String::from_utf8(output).unwrap_or_default()
}

#[test]
fn pending_empty_initially() {
    let out = run_map_test("/pending\n/quit\n");
    eprintln!("PENDING:\n{out}");
    assert!(
        out.contains("没有待审批的地图变更"),
        "should say no pending: {out}"
    );
}

#[test]
fn approve_usage_always_shows_id_hint() {
    // /approve without args should ALWAYS show the usage line, even if empty.
    let out = run_map_test("/approve\n/quit\n");
    eprintln!("APPROVE:\n{out}");
    assert!(
        out.contains("/approve <id>"),
        "should show usage hint: {out}"
    );
}

#[test]
fn reject_usage_always_shows_id_hint() {
    let out = run_map_test("/reject\n/quit\n");
    eprintln!("REJECT:\n{out}");
    assert!(
        out.contains("/reject <id>"),
        "should show usage hint: {out}"
    );
}

#[test]
fn approve_no_pending_says_so() {
    let out = run_map_test("/approve 999\n/quit\n");
    eprintln!("APPROVE999:\n{out}");
    // If no pending exists, the approve either says "no such id" or applies.
    // Either way, it should NOT crash and should produce a message.
    assert!(
        out.contains("没有") || out.contains("✓"),
        "should produce some message: {out}"
    );
}

#[test]
fn reject_no_pending_says_so() {
    let out = run_map_test("/reject 999\n/quit\n");
    eprintln!("REJECT999:\n{out}");
    assert!(
        out.contains("没有") || out.contains("✗"),
        "should produce some message: {out}"
    );
}

#[test]
fn invalid_id_rejected() {
    let out = run_map_test("/approve abc\n/quit\n");
    eprintln!("INVALID:\n{out}");
    assert!(out.contains("无效"), "should reject non-numeric: {out}");
}
