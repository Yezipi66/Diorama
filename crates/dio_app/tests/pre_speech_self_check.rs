//! S2: the pre-speech self-check, end to end through the real chat loop.
//!
//! # What this file is here to catch
//!
//! `dio_core::self_check` proves the *rule* — when a character sharing a scene
//! with someone else is asked to check itself before speaking. It cannot prove
//! the rule is *reached*: a pure function that returns a string nobody puts in
//! a prompt is a function that changes nothing, and it would sit here passing
//! forever. Every test in this file writes one scenario, and the scenario the
//! first one failed on is the reason the file exists.
//!
//! So these tests read the prompt the model actually received, captured by a
//! chat model that records its request and answers with something inert. That
//! is the only place the whole chain — the trigger, the segment, the tool loop
//! — is visible at once.
//!
//! # Why the wound is the scenario
//!
//! The symptom S2 addresses is a character whose *words* are current and whose
//! *health* is stale: it was stabbed, it knows it, and the state field the
//! Director reads has not been updated yet because settlement has not run. A
//! single-character scene cannot produce that at all, which is why the negative
//! case here is a character alone rather than a character unmentioned.

use std::path::PathBuf;
use std::sync::Mutex;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

/// One bound character, as the multi-char loop takes it.
type CastMember = (
    dio_core::session::CharacterId,
    dio_core::character_card::CharacterCard,
    dio_core::session::position::CharacterPosition,
    dio_core::session::position::HealthStatus,
);

/// Records every prompt it is asked, and answers with an inert line.
///
/// A tool call in the reply would send the loop round again, so the reply is
/// deliberately plain prose: these tests are about the *request*, and a second
/// iteration would only make the capture harder to read.
#[derive(Default)]
struct RecordingChat {
    seen: Mutex<Vec<String>>,
}

impl RecordingChat {
    /// A distinctive fragment of the self-check line, as the *model* sees it.
    ///
    /// Matched on prose, never on the segment label. A rendered segment
    /// reaches the backend as message *content*; its label is a Composer-side
    /// handle that does not cross that boundary. Asserting on the label tests a
    /// string the model cannot see — and it does so in the worst direction: it
    /// passes for a hand-built prompt and fails for a real one, which is exactly
    /// the inversion that makes such a test worthless. That is not hypothetical;
    /// it is how this file's first version of the assertion was written, and it
    /// reported a working feature as broken.
    //  自查行在 #45 之后是**纯中文**（双语对照被判为重复，英文半句删掉了）。
    //  标记跟着改成那句中文的片段 —— 它必须是模型真正看到的那一小段散文，
    //  否则这个断言永远为假，而「永远为假」看起来和「功能坏了」一模一样。
    const MARKER: &'static str = "先对照刚发生的事确认一下自己";

    fn prompts(&self) -> Vec<String> {
        self.seen.lock().expect("lock").clone()
    }

    /// Whether any captured prompt carried the self-check line.
    fn any_prompt_had_self_check(&self) -> bool {
        self.prompts().iter().any(|p| p.contains(Self::MARKER))
    }
}

impl dio_llm::ChatModel for RecordingChat {
    fn reply(
        &self,
        request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        let dump = request
            .messages()
            .iter()
            .map(|m| m.content.clone())
            .collect::<Vec<_>>()
            .join("\n");
        self.seen.lock().expect("lock").push(dump);
        Ok(dio_llm::ChatReply::new("……".to_string()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "recording".into(),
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

fn card(dir: &PathBuf, ns: dio_app::cards::IdNamespace, name: &str, who: &str) -> String {
    dio_app::cards::create_card_in(dir, ns, name, "human", who)
        .expect("card created")
        .card
        .character_id
        .to_string()
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");
    let a = card(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "a painter who talks when nervous",
    );
    let b = card(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Healer",
        "a healer with steady hands",
    );
    let me = card(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "the person at the keyboard",
    );
    std::mem::forget(dir);
    Fixture {
        cards,
        db,
        a,
        b,
        me,
    }
}

/// The roster `run_chat_multi_char` binds.
///
/// Passed explicitly rather than left empty. The multi-char loop takes the
/// live roster as an argument — `--characters` only decides whether the
/// single-char or the multi-char entry point is used — so a test that omits it
/// runs a session with nobody in it, which is not the scene under test. An
/// empty roster does not fail politely either: round-robin indexes into it and
/// panics on a division by zero.
fn roster(f: &Fixture, entries: &[(&str, &str, &str)]) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    entries
        .iter()
        .map(|(id, realm, scene)| {
            let id = dio_core::session::CharacterId::new(*id);
            let card = library.get(&id).expect("card on disk").card.clone();
            let position =
                dio_core::session::position::CharacterPosition::new(*realm, "zone", *scene);
            (
                id,
                card,
                position,
                dio_core::session::position::HealthStatus::Normal,
            )
        })
        .collect()
}

/// Play `script` with `members` bound as the live cast.
fn play(f: &Fixture, members: &[CastMember], script: &str) -> RecordingChat {
    let specs: Vec<String> = members
        .iter()
        .map(|(id, _, pos, _)| format!("{id}@{}:{}:{}", pos.realm, pos.zone, pos.scene))
        .collect();
    let args = ChatArgs::parse(&[
        "--cards".to_string(),
        f.cards.display().to_string(),
        "--user".to_string(),
        f.me.clone(),
        "--store".to_string(),
        f.db.display().to_string(),
        "--characters".to_string(),
        specs.join(","),
    ])
    .expect("args parse");

    let chat = RecordingChat::default();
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
        members.to_vec(),
    );
    chat
}

/// Two characters in one room: A was stabbed by B, and A's next prompt is where
/// the staleness shows. The check must be there.
#[test]
fn a_character_in_a_shared_scene_is_asked_to_check_itself_before_answering() {
    let f = fixture();
    let members = roster(&f, &[(&f.a, "昌平", "大厅"), (&f.b, "昌平", "大厅")]);
    let chat = play(&f, &members, "（Healer 刺了 Painter 一刀）\n/quit\n");

    assert!(
        !chat.prompts().is_empty(),
        "the loop produced no prompt at all, so nothing was tested"
    );
    assert!(
        chat.any_prompt_had_self_check(),
        "a character sharing a scene with someone else must be asked to check \
         its own state before speaking — this is the whole of S2"
    );

    //  位置也是模型看到的东西：自查句排在工具清单**之后**，是开口前最后的
    //  一句。这一段以前由 app 层手工 append，位置没人声明；清单进槽位表后
    //  它被默默挤到了清单后面，正好是这里要钉住的那个位置。
    let prompts = chat.prompts();
    let asked = prompts
        .iter()
        .find(|p| p.contains(RecordingChat::MARKER))
        .expect("a prompt carried the check");
    let list_at = asked
        .find("## 可用工具")
        .expect("the same prompt carries the tool list");
    let check_at = asked.find(RecordingChat::MARKER).expect("found above");
    assert!(
        list_at < check_at,
        "the check closes the prompt, after the list: {asked}"
    );
}

/// Alone on stage, the check is a character talking to itself. The plan's
/// acceptance criterion "when no one is relevant, A does not produce extra actions", stated as a prompt
/// assertion: the line must be *absent*, not merely unused.
#[test]
fn a_character_alone_is_not_asked_to_check_itself() {
    let f = fixture();
    let members = roster(&f, &[(&f.a, "昌平", "大厅")]);
    let chat = play(&f, &members, "你在干什么？\n/quit\n");

    assert!(
        !chat.prompts().is_empty(),
        "the loop produced no prompt at all, so nothing was tested"
    );
    assert!(
        !chat.any_prompt_had_self_check(),
        "a character alone on stage has nothing to be affected by; the check \
         would be a wasted line on every turn of a solo scene"
    );
}

/// S2 is lightweight by construction, and this is the test that holds it: the
/// self-check is a prompt line, never a callable.
///
/// A check that needed a tool would be a second write path on every reply where
/// something happened — a call, a parse, a kernel write and a store write, in
/// front of a user who is waiting for a line of dialogue. So this test does not
/// count the surface; a count is a tripwire that fires on the next feature and
/// invites somebody to bump the number without reading this. It asserts the
/// thing that was actually decided, which is that no callable exists for
/// checking — and that the surface is otherwise exactly the fifteen that
/// shipped, plus the world-recall read, the self-write and the card-generation
/// tool.
///
/// The count is written as a literal rather than derived from a constant in
/// production code. A constant would make the assertion true by construction:
/// raising `chat_tool_specs` and the constant in one commit would leave this
/// test green, which is the outcome it exists to prevent.
#[test]
fn the_self_check_added_no_tool() {
    let names: Vec<String> = dio_app::chat_tools::chat_tool_specs(0, 0)
        .into_iter()
        .map(|s| s.name.to_string())
        .collect();
    let extra: Vec<&String> = names
        .iter()
        .filter(|n| {
            !matches!(
                n.as_str(),
                "perceive_nearby"
                    | "observe_target"
                    | "get_own_card"
                    | "get_own_state"
                    | "recall_memories"
                    | "mark_for_memory"
                    | "listen_to"
                    | "set_own_state"
                    | "set_own_position"
                    | "set_own_emotional_state"
                    | "set_own_personality"
                    | "set_own_role_anchors"
                    | "set_own_principles"
                    | "set_own_long_term_goals"
                    | "set_own_relationship"
            )
        })
        .collect();
    assert_eq!(
        extra,
        vec![
            "recall_world_lorebook",
            "propose_character_state",
            "write_own_memory",
            "request_card_generation"
        ],
        "S2 is a prompt line, not a tool; the additions to the tools that \
         shipped are the world-understanding read, the state proposal, the \
         self-write and the card-generation tool, and anything else is a \
         check that became a call: {names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.contains("check") || n.contains("self_check")),
        "the self-check is a line in the prompt, never a callable: {names:?}"
    );
}
