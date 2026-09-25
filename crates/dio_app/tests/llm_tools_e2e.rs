//! feat/llm-tools: end-to-end verification of the tool pipeline.
//!
//! # What this is here to catch
//!
//! Unit tests pin each tool's behaviour in isolation. What they cannot see is
//! the **wiring**: that a chat model which emits a tool call mid-reply gets its
//! answer from the real kernel/repo, that the mark it files survives to
//! the write LLM's next pass, and that self-state actions are applied and
//! audited. These tests drive the same
//! [`run_chat_extracting`] seam the conversation tests use, with a scripted
//! chat model instead of a stub, so the whole loop body runs.
//!
//! # Known limitations pinned here (documented, not accidental)
//!
//! * Memory perspective filtering approximates position by the CURRENT
//!   character_states row, not by position-at-the-time — a character who
//!   moved zones mid-story has earlier turns judged by where they are now.
//! * The tools section is only injected in multi-character sessions
//!   (`characters.len() > 1`); single-character mode is unchanged.

use std::path::PathBuf;
use std::sync::Mutex;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::session::CharacterId;
use dio_core::transcript::TranscriptStore;

// ─── scripted chat model ───────────────────────────────────────────────────

/// A chat model that plays a fixed script of replies, one per call.
///
/// The loop calls the model once per tool iteration; a script of
/// `[tool_call, final_answer]` exercises the full loop.
struct ScriptedChat {
    script: Mutex<Vec<String>>,
    /// Every prompt the model saw, for asserting what the loop injected.
    seen: Mutex<Vec<String>>,
}

impl ScriptedChat {
    fn new(script: &[&str]) -> Self {
        Self {
            script: Mutex::new(script.iter().map(|s| (*s).to_owned()).collect()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        self.seen.lock().unwrap().push(
            request
                .rendered
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect(),
        );
        let mut script = self.script.lock().unwrap();
        let text = script.remove(0);
        Ok(dio_llm::ChatReply::new(text))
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

// ─── fixture ────────────────────────────────────────────────────────────────

struct Fixture {
    _dir: tempfile::TempDir,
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
        "SuWan",
        "human",
        "a painter who keeps a studio by the river",
    )
    .expect("cast card A");
    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "LinYue",
        "human",
        "a healer who tends the market shrine",
    )
    .expect("cast card B");
    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card");

    Fixture {
        _dir: dir,
        cards,
        db,
        a: a.card.character_id.to_string(),
        b: b.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

/// Two characters in different scenes, so perspective filtering has teeth.
fn args(f: &Fixture, extra: &[&str]) -> ChatArgs {
    let mut v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.a.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--characters".to_owned(),
        format!("{a}@长安:酒馆:大厅,{b}@长安:酒馆:后院", a = f.a, b = f.b),
    ];
    v.extend(extra.iter().map(|s| (*s).to_owned()));
    ChatArgs::parse(&v).expect("arguments parse")
}

fn say<S: AsRef<[u8]>>(
    f: &Fixture,
    extra: &[&str],
    script: S,
    model: &ScriptedChat,
) -> (usize, String) {
    say_with_director(f, extra, script, model, None)
}

fn say_with_director<S: AsRef<[u8]>>(
    f: &Fixture,
    extra: &[&str],
    script: S,
    model: &ScriptedChat,
    director: Option<Box<dyn dio_app::director_llm::DirectorLlm>>,
) -> (usize, String) {
    let mut out: Vec<u8> = Vec::new();
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("cards load");
    let characters = [(&f.a, "长安:酒馆:大厅"), (&f.b, "长安:酒馆:后院")]
        .iter()
        .map(|(id, pos)| {
            let card = library
                .get(&CharacterId::try_new(id).unwrap())
                .expect("card")
                .card
                .clone();
            let mut parts = pos.splitn(3, ':');
            let position = dio_core::session::position::CharacterPosition::new(
                parts.next().unwrap(),
                parts.next().unwrap(),
                parts.next().unwrap(),
            );
            (
                CharacterId::try_new(id).unwrap(),
                card,
                position,
                dio_core::session::position::HealthStatus::Normal,
            )
        })
        .collect::<Vec<_>>();
    let settings = dio_app::Settings::default();
    let recorded = run_chat_multi_char(
        &args(f, extra),
        &settings,
        &mut PipedLines::new(script.as_ref()),
        &mut out,
        model,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        director,
        None, // no State LLM: the scripted turns still exercise tool execution
        characters,
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("output is utf-8"))
}

fn reopen(f: &Fixture) -> dio_store::SqliteCharacterMemoryRepository {
    dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

type CandidateSnapshot = (String, dio_core::session::position::HealthStatus, u32);

#[derive(Default)]
struct CapturingDirector {
    candidates: std::sync::Arc<std::sync::Mutex<Vec<Vec<CandidateSnapshot>>>>,
}

impl dio_app::director_llm::DirectorLlm for CapturingDirector {
    fn decide(
        &self,
        candidates: &[(
            CharacterId,
            dio_core::CharacterCard,
            dio_core::session::position::HealthStatus,
            u32,
        )],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Result<CharacterId, dio_app::director_llm::DirectorError> {
        self.candidates.lock().unwrap().push(
            candidates
                .iter()
                .map(|(id, _, health, depth)| (id.to_string(), *health, *depth))
                .collect(),
        );
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(dio_app::director_llm::DirectorError::NoCandidates)
    }
}

// ─── state timing regressions ───────────────────────────────────────────────

#[test]
fn director_candidates_refresh_health_but_preserve_relation_depth() {
    let f = fixture();
    let model = ScriptedChat::new(&[
        "{\"tool\": \"set_own_state\", \"args\": {\"status\": \"injured\", \"reason\": \"被刀划伤\"}}",
        "（捂住伤口）我没事。",
        "（点头）先包扎。",
        "（安静）。",
        "（点头）。",
        "（倾听）。",
        "（思考）。",
        "（颔首）。",
        "（等待）。",
        "（继续）。",
        "（点头）。",
        "（倾听）。",
    ]);
    let director = CapturingDirector::default();
    let snapshots = director.candidates.clone();
    say_with_director(
        &f,
        &["--session", "e2e_current_health"],
        "继续\n再看\n/quit\n",
        &model,
        Some(Box::new(director)),
    );

    let snapshots = snapshots.lock().unwrap();
    assert!(
        snapshots.len() >= 2,
        "director was called again: {snapshots:?}"
    );
    assert!(snapshots[0]
        .iter()
        .any(|(_, health, _)| *health == dio_core::session::position::HealthStatus::Normal));
    let (_, health, depth) = &snapshots[1][0];
    assert_eq!(
        *health,
        dio_core::session::position::HealthStatus::Injured,
        "second decision must use kernel health, not the stale roster tuple: {snapshots:?}"
    );
    assert_eq!(
        *depth, snapshots[0][0].2,
        "relation depth remains kernel-derived"
    );
}

#[test]
fn timing_now_without_reply_still_persists_user_input() {
    let f = fixture();
    let model = ScriptedChat::new(&[
        "{\"tool\": \"set_own_state\", \"args\": {\"status\": \"dead\", \"reason\": \"伤势过重\", \"timing\": \"now\"}}",
    ]);
    let (recorded, out) = say(
        &f,
        &["--session", "e2e_now_no_reply"],
        "你怎么了？\n/quit\n",
        &model,
    );

    let repo = reopen(&f);
    let turns = repo
        .recent_turns(&dio_core::session::SessionId::new("e2e_now_no_reply"), 10)
        .expect("transcript");
    assert_eq!(recorded, 1, "only the user turn is committed: {out}");
    assert_eq!(
        turns.len(),
        1,
        "self-state is not a character reply: {turns:?}"
    );
    assert_eq!(
        turns[0].speaker,
        CharacterId::try_new(&f.me).unwrap(),
        "speaker must be user: {turns:?}"
    );
    assert_eq!(turns[0].body, "你怎么了？", "user input must be verbatim");
    assert!(turns[0].body.contains("你怎么了"), "input remains readable");
}

// ─── test 1: the tool loop runs end to end ─────────────────────────────────

/// Round 1 the model asks for the room; round 2 it answers. The reply the
/// user sees must be the final answer only — tool rounds are never shown.
#[test]
fn tool_rounds_are_hidden_and_results_reach_the_model() {
    let f = fixture();
    // The multi-char loop may ask several characters to reply per user line;
    // each reply consumes script entries. Give enough for any ordering.
    let model = ScriptedChat::new(&[
        "{\"tool\": \"perceive_nearby\", \"args\": {}}",
        "（看了看四周）这里只有我和你。",
        "（点头）嗯。",
        "（微笑）好的。",
        "（安静）。",
        "（等待）。",
        "（倾听）。",
        "（思考）。",
    ]);
    let (recorded, out) = say(&f, &[], "你好\n/quit\n", &model);

    assert!(recorded >= 2, "the exchange was recorded: {out}");
    assert!(
        out.contains("这里只有我和你"),
        "the final answer must be shown: {out}"
    );
    assert!(
        !out.contains("perceive_nearby"),
        "tool rounds must not be echoed to the user: {out}"
    );

    let prompts = model.prompts();
    // Some round must carry the tools section, and a later one the result.
    assert!(
        prompts.iter().any(|p| p.contains("perceive_nearby")),
        "multi-character sessions inject the tools section"
    );
    assert!(
        prompts
            .iter()
            .any(|p| p.contains("tools.result") || p.contains("工具结果")),
        "a later round must see the tool result"
    );
}

// ─── test 2: mark_for_memory files a mark the write LLM sees ────────────────

#[test]
fn a_mark_survives_to_the_marks_table() {
    let f = fixture();
    // Round 1: mark the line as worth remembering. Round 2: answer.
    let model = ScriptedChat::new(&[
        "{\"tool\": \"mark_for_memory\", \"args\": {\"text\": \"旅人自称来自北方\", \"reason\": \"身份信息\"}}",
        "（点头）北方的来客，少见。",
        "（微笑）好的。",
        "（安静）。",
        "（等待）。",
        "（倾听）。",
        "（思考）。",
        "（颔首）。",
    ]);
    let (_recorded, out) = say(
        &f,
        &["--session", "e2e_marks"],
        "我来自北方的雪原\n/quit\n",
        &model,
    );
    assert!(out.contains("北方的来客"), "the answer arrived: {out}");

    let repo = reopen(&f);
    // The mark is filed under the ANSWERING character's scope (SuWan, A).
    let session = dio_core::session::SessionId::new("e2e_marks");
    let pending = repo
        .pending_marks_for(&session, &CharacterId::try_new(&f.a).unwrap(), 8)
        .expect("marks query");
    assert!(
        pending.iter().any(|m| m.body.contains("北方")),
        "the mark must be filed: {pending:?}"
    );
}

// ─── test 3: memory perspective (Phase 1 e2e pin) ───────────────────────────

/// SuWan (A, 大厅) must not have LinYue's (B, 后院) off-scene line extracted
/// into her memory: memory is what the character experienced.
#[test]
fn off_scene_turns_are_not_extracted_into_the_observers_memory() {
    let f = fixture();
    // All replies plain so the loop records turns; no tools needed.
    let model = ScriptedChat::new(&[
        "（正在大厅作画）",
        "（继续作画）",
        "（在后院整理药草）",
        "（继续整理）",
        "（点头）",
        "（微笑）",
        "（安静）。",
        "（等待）。",
        "（倾听）。",
        "（思考）。",
        "（颔首）。",
        "（执笔）。",
        "（调色）。",
        "（落笔）。",
        "（端详）。",
        "（搁笔）。",
        "（续杯）。",
        "（远眺）。",
        "（沉吟）。",
        "（回神）。",
    ]);
    // Say enough lines to pass the extraction threshold (every 5 user rounds),
    // making sure one of LinYue's 后院 lines lands in the transcript.
    let (recorded, out) = say(
        &f,
        &["--session", "e2e_perspective", "--window", "50"],
        "大厅里聊两句\n继续聊\n再聊\n第四句\n第五句触发提取\n/quit\n",
        &model,
    );
    assert!(recorded >= 10, "the conversation recorded: {out}");

    let repo = reopen(&f);
    let session = dio_core::session::SessionId::new("e2e_perspective");
    // Pull every turn and check perspective filtering at the extraction seam:
    // SuWan's visible window must not contain LinYue's 后院-only lines.
    let turns = repo.recent_turns(&session, 100).expect("turns");
    let positions = {
        let mut m = std::collections::HashMap::new();
        for (id, _h, pos) in repo
            .all_character_states(&session)
            .expect("character states")
        {
            m.insert(id, pos);
        }
        m
    };
    let a_id = CharacterId::try_new(&f.a).unwrap();
    let visible = dio_core::memory::extraction::visible_turns(&a_id, &turns, &positions);
    for t in &visible {
        if t.speaker != a_id && t.speaker.as_str().starts_with("char_") {
            // Another character's line reached SuWan's memory window: it must
            // be because they share a scene.
            let speaker_pos = positions.get(&t.speaker);
            let self_pos = positions.get(&a_id);
            let same_scene = matches!(
                (speaker_pos, self_pos),
                (Some(s), Some(o)) if s.shares_scene(o)
            );
            assert!(
                same_scene || t.speaker.as_str() == f.me,
                "LinYue's off-scene line leaked into SuWan's memory: {} said {}",
                t.speaker,
                t.body
            );
        }
    }
}
