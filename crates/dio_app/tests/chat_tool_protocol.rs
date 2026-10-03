//! The tool protocol, exercised through the chat loop with a model that speaks it.
//!
//! # What this is here to catch
//!
//! The whole point of moving to the standard protocol is that the transcript
//! stops being a place tool syntax leaks into. These tests pin the three places
//! that could put it back:
//!
//! * the model asked by **data** — a `tools` field with a name and a parameters
//!   schema each — not by a prompt example it has to imitate;
//! * a turn that is **only** tool calls is a real turn, not an empty one, so the
//!   loop asks again instead of answering the user with nothing;
//! * what the user finally reads carries **no** protocol, which is the claim
//!   that the earlier text protocol kept failing on a third of the time.

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_llm::{
    ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ToolCallRequest,
};
use std::cell::Cell;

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

fn parsed(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ])
    .expect("arguments parse")
}

/// A model that calls one tool, then answers.
///
/// Records what it was given so the tests can assert on the *request*, which is
/// where the protocol is supposed to live now. Speaks no text protocol at all:
/// the text in its first turn is a single plain sentence, so a loop that were
/// still parsing the prompt's example would find nothing and answer that
/// sentence instead of using the tool.
struct SpeaksTheProtocol {
    tool: &'static str,
    args: &'static str,
    answer: &'static str,
    turns: Cell<usize>,
    saw_tools: Cell<usize>,
    saw_replay: Cell<bool>,
    last_ids: std::cell::RefCell<Vec<String>>,
    metadata: ChatModelMetadata,
}

impl SpeaksTheProtocol {
    fn new(tool: &'static str, args: &'static str, answer: &'static str) -> Self {
        Self {
            tool,
            args,
            answer,
            turns: Cell::new(0),
            saw_tools: Cell::new(0),
            saw_replay: Cell::new(false),
            last_ids: std::cell::RefCell::new(Vec::new()),
            metadata: ChatModelMetadata {
                provider: "stub".to_owned(),
                model: "speaks the protocol".to_owned(),
            },
        }
    }
}

impl ChatModel for SpeaksTheProtocol {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.saw_tools.set(request.tools.len());
        let n = self.turns.get();
        self.turns.set(n + 1);
        if n == 0 {
            // ⭐ A turn that is nothing but the call: no JSON in the prose for a
            // text-protocol parser to find even if one were still running.
            return Ok(ChatReply {
                text: String::new(),
                tool_calls: vec![ToolCallRequest::parsed("call_alpha", self.tool, self.args)],
            });
        }
        // Every call that came in on the wire has to have been answered.
        if !request.prior_tool_calls.is_empty() {
            self.saw_replay.set(true);
            *self.last_ids.borrow_mut() = request
                .tool_results
                .iter()
                .map(|r| r.call_id.clone())
                .collect();
        }
        Ok(ChatReply::new(self.answer))
    }
}

fn play<M: ChatModel>(f: &Fixture, script: &str, model: &M) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let recorded = run_chat_extracting(
        &parsed(f),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        model,
        "stub://protocol",
        Some(dio_llm::StubWriteModel::new()),
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("utf-8"))
}

/// ⭐ The definitions travel as data. A model asked to imitate a format from a
/// prompt example is the thing being replaced, so this asserts the request
/// carried the tool surface and the model was handed something to call.
#[test]
fn the_request_carries_the_tool_definitions_as_data() {
    let f = fixture();
    let model = SpeaksTheProtocol::new("perceive_nearby", "{\"query\":\"四周\"}", "岸上有个人。");
    let (_, out) = play(&f, "hello?\n/quit\n", &model);

    let n = model.saw_tools.get();
    assert!(n > 0, "the request carried no tool definitions: {out}");
    let surface = dio_app::chat_tools::chat_tool_definitions();
    assert_eq!(n, surface.len());
}

/// The call is executed and the answer is the model's, not the loop's.
#[test]
fn a_structured_tool_call_is_answered_with_the_model_s_own_words() {
    let f = fixture();
    let model = SpeaksTheProtocol::new("perceive_nearby", "{\"query\":\"四周\"}", "岸上有个人。");
    let (recorded, out) = play(&f, "hello?\n/quit\n", &model);

    assert!(out.contains("岸上有个人。"), "{out}");
    // One exchange is two turns: the sentence asked and the sentence answered.
    assert_eq!(recorded, 2, "{out}");
    // The tool ran, so the model was asked a second time.
    assert_eq!(model.turns.get(), 2, "{out}");
}

/// ⭐ A result has to name the call it answers. A provider that gets one is not
/// enough: it matches on the id it issued, and a result with the wrong one is a
/// message about something that never happened.
#[test]
fn every_call_is_answered_with_the_id_the_provider_issued() {
    let f = fixture();
    let model = SpeaksTheProtocol::new("perceive_nearby", "{\"query\":\"四周\"}", "岸上有个人。");
    let (_, out) = play(&f, "hello?\n/quit\n", &model);

    assert!(
        model.saw_replay.get(),
        "the exchange was never replayed: {out}"
    );
    assert_eq!(
        *model.last_ids.borrow(),
        vec!["call_alpha".to_owned()],
        "the result must carry the provider's own call id"
    );
}

/// ⭐ The user-visible transcript carries no protocol at all. This is the claim
/// the text protocol could not make: the tools were served by the field, so
/// there is no format in the prose to strip, and this test is what would notice
/// if the loop had quietly gone back to asking the model to type JSON.
#[test]
fn the_transcript_carries_no_tool_protocol() {
    let f = fixture();
    let model = SpeaksTheProtocol::new("perceive_nearby", "{\"query\":\"四周\"}", "岸上有个人。");
    let (recorded, out) = play(&f, "hello?\n/quit\n", &model);
    assert_eq!(recorded, 2, "{out}");

    for marker in ["\"tool\":", "<tool_call", "function=", "tool_calls"] {
        assert!(
            !out.contains(marker),
            "the transcript leaked {marker:?}: {out}"
        );
    }
}

/// A tool the model named but that does not exist must be reported back as a
/// failure the model can act on, not a panic and not a silent success — a
/// structured call is untrusted input arriving by a new route.
#[test]
fn an_unknown_tool_is_reported_rather_than_fatal() {
    let f = fixture();
    let model = SpeaksTheProtocol::new("no_such_tool", "{}", "好。");
    let (recorded, out) = play(&f, "hello?\n/quit\n", &model);

    // A failed tool must not cost the turn: the model still gets to answer.
    assert_eq!(recorded, 2, "{out}");
    assert!(out.contains("好。"), "{out}");
    assert_eq!(
        model.turns.get(),
        2,
        "the failure was sent back for a retry: {out}"
    );
}

/// ⭐ ⭐ The degradation path, end to end. This is a model that has never heard
/// of `tools` — it does the only thing it was ever able to do, which is type a
/// call as text. The loop must still execute it and still answer.
///
/// It is written as it was before any of this: the call is a JSON line in the
/// prose, the same shape the prompt example taught. If a change to the
/// structured path ever costs the text path its tools, this is the test that
/// notices.
#[test]
fn a_model_that_only_speaks_the_text_protocol_still_gets_its_tools() {
    struct TextOnly {
        turns: Cell<usize>,
        metadata: ChatModelMetadata,
    }
    impl TextOnly {
        fn reply_of(&self, n: usize) -> ChatReply {
            if n == 0 {
                ChatReply::new(r#"{"tool":"perceive_nearby","args":{"query":"四周"}}"#)
            } else {
                ChatReply::new("岸上有个人。")
            }
        }
    }
    impl ChatModel for TextOnly {
        fn metadata(&self) -> &ChatModelMetadata {
            &self.metadata
        }
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            let n = self.turns.get();
            self.turns.set(n + 1);
            Ok(self.reply_of(n))
        }
    }
    let model = TextOnly {
        turns: Cell::new(0),
        metadata: ChatModelMetadata {
            provider: "stub".to_owned(),
            model: "text only".to_owned(),
        },
    };

    let f = fixture();
    let (recorded, out) = play(&f, "hello?\n/quit\n", &model);

    assert_eq!(
        model.turns.get(),
        2,
        "the text-protocol call was not run: {out}"
    );
    assert_eq!(recorded, 2, "{out}");
    // ⭐ And the answer the user reads is still protocol-free. This is the
    // guarantee the text path could only keep by stripping after the fact, and
    // the structured path keeps for free.
    for marker in ["\"tool\":", "<tool_call", "function="] {
        assert!(!out.contains(marker), "leaked {marker:?}: {out}");
    }
    assert!(out.contains("岸上有个人。"), "{out}");
}

/// ⭐ A model that keeps calling never reaches an answer. The budget caps it,
/// the session survives it, and the half-answer is not recorded as if it were
/// one — an empty turn body is refused by the store, and that refusal used to
/// end the conversation outright.
#[test]
fn a_model_that_never_stops_calling_costs_the_turn_not_the_session() {
    struct NeverStops {
        turns: Cell<usize>,
        metadata: ChatModelMetadata,
    }
    impl ChatModel for NeverStops {
        fn metadata(&self) -> &ChatModelMetadata {
            &self.metadata
        }
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            self.turns.set(self.turns.get() + 1);
            Ok(ChatReply {
                text: String::new(),
                tool_calls: vec![ToolCallRequest::parsed(
                    "call_loop",
                    "perceive_nearby",
                    "{\"query\":\"四周\"}",
                )],
            })
        }
    }
    let model = NeverStops {
        turns: Cell::new(0),
        metadata: ChatModelMetadata {
            provider: "stub".to_owned(),
            model: "never stops".to_owned(),
        },
    };

    let f = fixture();
    // Two inputs: the first one the model never answers, the second proves the
    // loop was still reading afterwards.
    let (recorded, out) = play(&f, "hello?\nare you there?\n/quit\n", &model);
    // ⭐ 8, not 6: the budget is 3 tool rounds, and a model that spends all of
    // them without speaking gets asked once more for a line. That second chance
    // is inside the budget, not on top of it — the bound above it is what stops
    // this becoming unbounded, and this number is what notices if it does.
    assert!(
        model.turns.get() <= 8,
        "the budget did not cap the loop: {} turns",
        model.turns.get()
    );
    // Nothing was recorded rather than something empty, and the run finished
    // normally instead of failing the conversation.
    // ⭐ 2 rows, not 0: the two lines the user typed are on disk even though
    // nothing answered them. Losing them is the defect the Goose cross-process
    // run measured — the input reached the dump and never reached the store.
    assert_eq!(recorded, 2, "{out}");
    assert!(!out.contains("cannot record the reply"), "{out}");
}
