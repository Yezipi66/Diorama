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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::session::CharacterId;
use dio_core::transcript::TranscriptStore;

// ─── scripted chat model ───────────────────────────────────────────────────

/// A chat model that plays a fixed script of replies, one per call.
///
/// The loop calls the model once per tool iteration; a script of
/// `[tool_call, final_answer]` exercises the full loop.
struct ScriptedChat {
    script: Mutex<std::collections::VecDeque<String>>,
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
        let text = script
            .pop_front()
            .unwrap_or_else(|| "（保持沉默）".to_owned())
            .replace("{KEEP_ALIVE}", "（保持沉默）");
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
    say_with_models(
        f,
        extra,
        script,
        model,
        director,
        None,
        Some(dio_llm::StubWriteModel::new()),
    )
}

fn say_with_models<S: AsRef<[u8]>>(
    f: &Fixture,
    extra: &[&str],
    script: S,
    model: &ScriptedChat,
    director: Option<Box<dyn dio_app::director_llm::DirectorLlm>>,
    state_llm: Option<Box<dyn dio_app::state_llm::StateLlm>>,
    writer: Option<dio_llm::StubWriteModel>,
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
    // A backoff of milliseconds. The queue's real default doubles from 500 ms
    // to five minutes, and a test that waits out the ceiling takes ten minutes
    // and then fails on a loaded machine — which is the failure this whole change
    // exists to remove. What is under test is the scheduling: the calculation,
    // the deadline, and the kick when a new job arrives. Only the wall clock
    // changes.
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(200),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let recorded = run_chat_multi_char(
        &args(f, extra),
        &settings,
        &mut PipedLines::new(script.as_ref()),
        &mut out,
        model,
        "stub://offline",
        writer,
        director,
        state_llm,
        characters,
    )
    .expect("the conversation runs");
    (recorded, String::from_utf8(out).expect("output is utf-8"))
}

fn reopen(f: &Fixture) -> dio_store::SqliteCharacterMemoryRepository {
    dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

/// The same conversation as [`say_with_models`], but the result is handed back
/// instead of unwrapped.
///
/// A state settlement that fails is not a reason for the story to stop: the
/// job stays on the queue and the conversation carries on. That claim can only
/// be tested if the test can *see* an `Err` rather than panic on it — which is
/// exactly what `say_with_models`'s `.expect` would hide.
#[allow(clippy::too_many_arguments)]
fn try_say_with_models<S: AsRef<[u8]>>(
    f: &Fixture,
    extra: &[&str],
    script: S,
    model: &ScriptedChat,
    director: Option<Box<dyn dio_app::director_llm::DirectorLlm>>,
    state_llm: Option<Box<dyn dio_app::state_llm::StateLlm>>,
    writer: Option<dio_llm::StubWriteModel>,
) -> Result<(usize, String), dio_app::AppError> {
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
    // A backoff of milliseconds — see the note on `try_say_with_models`.
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(200),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let recorded = run_chat_multi_char(
        &args(f, extra),
        &settings,
        &mut PipedLines::new(script.as_ref()),
        &mut out,
        model,
        "stub://offline",
        writer,
        director,
        state_llm,
        characters,
    )?;
    Ok((recorded, String::from_utf8(out).expect("output is utf-8")))
}

/// A State LLM that fails the way a rate-limited provider does.
///
/// This is a *transport* failure, not a malformed answer: the model was never
/// reached. The distinction is the whole point — the queue retries a job it
/// never managed to run, and the story continues on the state it already has.
struct UnreachableStateLlm {
    attempts: Arc<Mutex<usize>>,
}

impl dio_app::state_llm::StateLlm for UnreachableStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(
            CharacterId,
            dio_core::CharacterCard,
            dio_core::session::position::HealthStatus,
            String,
        )],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
        *self.attempts.lock().unwrap() += 1;
        Err(dio_app::state_llm::StateError::LlmFailed(
            "429 Too Many Requests".to_string(),
        ))
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, dio_app::state_llm::StateError> {
        Ok(true)
    }
}

type CandidateSnapshot = (String, dio_core::session::position::HealthStatus, u32);

#[derive(Default)]
struct CapturingDirector {
    candidates: std::sync::Arc<std::sync::Mutex<Vec<Vec<CandidateSnapshot>>>>,
    /// 每一次决策时用户说的是哪一句。
    ///
    /// 记它是因为「第几次提问」不能用来定位「哪个用户回合的提问」：一个回合里
    /// 可能问好几次（回合内每个角色各一次），次数取决于衰减。按输入找才稳定。
    inputs: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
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
        user_input: &str,
        _card_gen: Option<dio_app::director_llm::CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, dio_app::director_llm::DirectorError> {
        self.inputs
            .lock()
            .unwrap()
            .push(user_input.trim().to_string());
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
fn director_candidates_refresh_health_but_keep_the_reply_tally() {
    // debt-2 phase 5: the fourth candidate field is the reply tally
    // (`interaction_count`), not `relation_depth`. It is still kernel-derived
    // and still per-decision, so the staleness guarantee this test exists for
    // is unchanged — only the meaning of the number is.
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
    let inputs = director.inputs.clone();
    say_with_director(
        &f,
        &["--session", "e2e_current_health"],
        "继续\n再看\n/quit\n",
        &model,
        Some(Box::new(director)),
    );

    let snapshots = snapshots.lock().unwrap();
    let inputs = inputs.lock().unwrap();
    assert_eq!(
        inputs.len(),
        snapshots.len(),
        "每一次决策都要有一份候选快照：{inputs:?} vs {snapshots:?}"
    );
    assert!(snapshots[0]
        .iter()
        .any(|(_, health, _)| *health == dio_core::session::position::HealthStatus::Normal));
    // 按**用户说了哪一句**定位，不按「第几次提问」：一个用户回合里会问几次取决于
    // 衰减，也取决于「一次说完」那条规则（回合内每个角色各一次）。位置会漂，
    // 输入不会。
    let second_turn = inputs
        .iter()
        .position(|line| line == "再看")
        .expect("the second user line was asked about");
    let (_, health, replies) = &snapshots[second_turn][0];
    assert_eq!(
        *health,
        dio_core::session::position::HealthStatus::Injured,
        "a decision after the injury must use kernel health, not the stale roster tuple: {snapshots:?}"
    );
    // The tally is re-read from the kernel on every decision, so it can only
    // have gone up. It is a count of replies, not a cached depth bucket: it
    // increments on each reply rather than every tenth, which is why this is
    // monotonic rather than equal to the previous snapshot.
    assert!(
        *replies >= snapshots[0][0].2,
        "the reply tally remains kernel-derived, never a stale roster value: {snapshots:?}"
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
    assert!(
        recorded >= 1,
        "the user turn must be committed even when a character cancels: {out}"
    );
    assert_eq!(
        turns[0].speaker,
        CharacterId::try_new(&f.me).unwrap(),
        "speaker must be user: {turns:?}"
    );
    assert_eq!(turns[0].body, "你怎么了？", "user input must be verbatim");
    assert!(turns[0].body.contains("你怎么了"), "input remains readable");
}

struct DelayedStateLlm {
    delay: Duration,
    finished: Arc<Mutex<Vec<Instant>>>,
    decisions: Arc<Mutex<Vec<Instant>>>,
    decisions_at_finish: Arc<Mutex<Vec<usize>>>,
    change: Option<dio_app::state_llm::StateChange>,
}

impl dio_app::state_llm::StateLlm for DelayedStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(
            CharacterId,
            dio_core::CharacterCard,
            dio_core::session::position::HealthStatus,
            String,
        )],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
        std::thread::sleep(self.delay);
        let decision_count = self.decisions.lock().unwrap().len();
        self.finished.lock().unwrap().push(Instant::now());
        self.decisions_at_finish
            .lock()
            .unwrap()
            .push(decision_count);
        Ok(self.change.clone().into_iter().collect())
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, dio_app::state_llm::StateError> {
        Ok(true)
    }
}

struct TimedDirector {
    decisions: Arc<Mutex<Vec<Instant>>>,
}

impl dio_app::director_llm::DirectorLlm for TimedDirector {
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
        _card_gen: Option<dio_app::director_llm::CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, dio_app::director_llm::DirectorError> {
        self.decisions.lock().unwrap().push(Instant::now());
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(dio_app::director_llm::DirectorError::NoCandidates)
    }
}

#[test]
fn timing_now_cancels_only_the_dead_character_and_allows_another_reply() {
    let f = fixture();
    let model = ScriptedChat::new(&[
        "{\"tool\": \"set_own_state\", \"args\": {\"status\": \"dead\", \"reason\": \"伤势过重\", \"timing\": \"now\"}}",
        "（按住伤口）我还能撑住。",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
    ]);
    let director = TimedDirector {
        decisions: Arc::new(Mutex::new(Vec::new())),
    };
    let (recorded, out) = say_with_director(
        &f,
        &["--session", "e2e_now_one_character"],
        // 两名角色分处大厅与后院。@ 点名跨场景强拉是产品既有契约，
        // 否则后院的 LinYue 听不见这句，测试前提不成立。
        "@char_00000002 你怎么了？\n/quit\n",
        &model,
        Some(Box::new(director)),
    );

    assert!(recorded >= 2, "user + surviving character reply: {out}");
    assert!(
        out.contains("我还能撑住"),
        "another live character replied: {out}"
    );
    assert!(
        out.contains("无法继续说话"),
        "the dead action was announced: {out}"
    );
}

#[test]
fn next_director_decision_waits_for_exact_state_settlement_but_not_write_jobs() {
    let f = fixture();
    let model = ScriptedChat::new(&["（点头）", "（倾听）", "（等待）", "（安静）"]);
    let finished = Arc::new(Mutex::new(Vec::new()));
    let decisions = Arc::new(Mutex::new(Vec::new()));
    let change = dio_app::state_llm::StateChange::SetHealth {
        character: CharacterId::try_new(&f.a).unwrap(),
        health: dio_core::session::position::HealthStatus::Injured,
    };
    let decisions_at_finish = Arc::new(Mutex::new(Vec::new()));
    let state = DelayedStateLlm {
        delay: Duration::from_millis(150),
        finished: finished.clone(),
        decisions: decisions.clone(),
        decisions_at_finish: decisions_at_finish.clone(),
        change: Some(change),
    };
    let director = TimedDirector {
        decisions: decisions.clone(),
    };

    let started = Instant::now();
    say_with_models(
        &f,
        &[
            "--session",
            "e2e_state_barrier",
            "--state-quiet-rounds",
            "0",
        ],
        "第一轮\n继续\n/quit\n",
        &model,
        Some(Box::new(director)),
        Some(Box::new(state)),
        None,
    );
    let elapsed = started.elapsed();

    let decisions = decisions.lock().unwrap().clone();
    let finished = finished.lock().unwrap().clone();
    let decisions_at_finish = decisions_at_finish.lock().unwrap().clone();
    assert!(!decisions.is_empty());
    assert!(!finished.is_empty());
    assert!(
        finished[0] <= decisions[decisions_at_finish[0]],
        "the next Director decision happened before state settlement: state={finished:?}, director={decisions:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(140),
        "barrier did not wait: {elapsed:?}"
    );
}

/// A state settlement the provider refused must not end the story.
///
/// Regression guard for a defect introduced in 7a21992, which turned a
/// settlement failure into `return Err` and made one 429 kill a whole session.
/// The queue's own contract is the opposite: the job is kept, backed off, and
/// replayed. Ending the process throws away the dialogue that the settlement
/// was supposed to describe, so a rate limit destroys the story instead of
/// delaying it by one round.
///
/// Both halves matter. The conversation must survive, and the job must still be
/// on the queue when it does — a loop that swallowed the error by marking the
/// job done would pass the first half and lose the round.
#[test]
fn a_rate_limited_state_settlement_does_not_end_the_conversation() {
    let f = fixture();
    let model = ScriptedChat::new(&["（点头）", "（倾听）"]);
    let attempts = Arc::new(Mutex::new(0usize));
    let state = UnreachableStateLlm {
        attempts: attempts.clone(),
    };

    let result = try_say_with_models(
        &f,
        &[
            "--session",
            "e2e_state_trouble",
            "--state-quiet-rounds",
            "0",
        ],
        "第一轮\n继续\n/quit\n",
        &model,
        None,
        Some(Box::new(state)),
        None,
    );

    let (recorded, out) =
        result.unwrap_or_else(|e| panic!("a rate limit ended the conversation: {e}"));
    assert!(
        recorded > 0,
        "the turns already on disk are part of the story and must survive"
    );
    assert!(
        *attempts.lock().unwrap() > 0,
        "the settlement was never attempted, so this test proved nothing"
    );
    assert!(
        out.contains("将重试") || out.contains("失败"),
        "the user was not told the settlement failed: {out}"
    );
}

/// The failed job is still owed to the conversation.
///
/// The settlement did not happen, so the round it covers is unevaluated. If the
/// job is marked done instead of kept, that round's state change is gone for
/// good — the state lane stops a round short of the story and nothing says so.
#[test]
fn a_failed_settlement_stays_on_the_queue_for_replay() {
    let f = fixture();
    let model = ScriptedChat::new(&["（点头）", "（倾听）"]);
    let attempts = Arc::new(Mutex::new(0usize));
    let state = UnreachableStateLlm {
        attempts: attempts.clone(),
    };

    try_say_with_models(
        &f,
        &[
            "--session",
            "e2e_state_trouble_kept",
            "--state-quiet-rounds",
            "0",
        ],
        "第一轮\n/quit\n",
        &model,
        None,
        Some(Box::new(state)),
        None,
    )
    .unwrap_or_else(|e| panic!("a rate limit ended the conversation: {e}"));

    // Since #53 the queue is one file per world, in a directory beside the
    // memory store: `<store>.jobs/<session>.db`. Before that it was one shared
    // `memory.jobs.db`, and this test looked for that name — which after the
    // redesign simply does not exist, so the assertion failed for a reason
    // that had nothing to do with the behaviour it guards.
    let jobs =
        f.db.parent()
            .expect("store has a parent")
            .join("memory.jobs")
            .join(format!(
                "{}.db",
                // The session this test drives, from the `--session` it passes.
                "e2e_state_trouble_kept"
            ));
    assert!(
        jobs.exists(),
        "no jobs database at {} — the settlement was never queued",
        jobs.display()
    );
    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs,
        ..Default::default()
    })
    .expect("the queue opens");
    let stats = queue.stats().expect("stats");
    assert!(
        stats.pending > 0 || stats.failed > 0,
        "the settlement job vanished instead of waiting for its retry: {stats:?}"
    );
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
    // Protocol lines (`@turn`, `@tools`, `@export`, …) are machine signals on
    // stdout, not user-visible content. The contract being asserted here is
    // that the tool protocol never leaks into what the *character says* — so
    // filter the protocol channel out before checking.
    let visible = out
        .lines()
        .filter(|l| !l.starts_with('@'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !visible.contains("perceive_nearby"),
        "tool rounds must not be echoed to the user: {visible}"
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
    // SuWan never moves in this fixture, so her trail is "no stops, standing
    // where `character_states` says". The filter is asked with that trail, and
    // then every line it hands back is checked against the **stored** position
    // rather than against the filter itself — otherwise the assertion would be
    // a tautology.
    let a_scene = positions
        .get(&a_id)
        .map(|p| p.scene_path())
        .unwrap_or_default();
    let trail = dio_core::memory::SceneTrail::new(
        repo.scene_trail(&session, &a_id).expect("trail"),
        a_scene.clone(),
    );
    let visible = dio_core::memory::visible_turns(&a_id, &turns, &trail);
    for t in &visible {
        if t.speaker != a_id && t.speaker.as_str().starts_with("char_") {
            // Another character's line reached SuWan's window: it must have
            // been said in the room she is standing in.
            assert_eq!(
                t.scene_id, a_scene,
                "LinYue's off-scene line leaked into SuWan's memory: {} said {}",
                t.speaker, t.body
            );
        }
    }
}

// ─── directed relationship (debt-2 phase 5) ────────────────────────────────

/// The whole wiring, end to end: a chat model that calls
/// `set_own_relationship` mid-reply, the real tool dispatch, the real kernel,
/// and the real store. Unit tests cannot see whether the write actually landed
/// after the reply was persisted — this can.
#[test]
fn the_owning_chat_llm_records_and_persists_its_own_relationship() {
    let f = fixture();
    let call = format!(
        "{{\"tool\": \"set_own_relationship\", \"args\": {{\"target_id\": \"{}\", \"summary\": \"并肩同行\"}}}}",
        f.b
    );
    let model = ScriptedChat::new(&[
        &call,
        "（收起画笔）他救过我一次。",
        "{KEEP_ALIVE}",
        "{KEEP_ALIVE}",
    ]);
    let (_, out) = say(
        &f,
        &["--session", "e2e_relationship"],
        "你们认识吗\n/quit\n",
        &model,
    );
    assert!(
        !out.contains("DIO_SELF_RELATIONSHIP"),
        "the internal marker must never reach the transcript or the user: {out}"
    );

    // The row is on disk, owned by the character that spoke.
    let repo = reopen(&f);
    let session = dio_core::session::SessionId::new("e2e_relationship");
    let owner = CharacterId::try_new(&f.a).unwrap();
    let rows = repo
        .load_relationships(&session, &owner)
        .expect("relationships load");
    assert_eq!(rows.len(), 1, "exactly one row was written: {out}");
    assert_eq!(rows[0].owner_id, owner);
    assert_eq!(rows[0].target_id, CharacterId::try_new(&f.b).unwrap());
    assert_eq!(rows[0].summary, "并肩同行");

    // The other character has no row: the tool wrote only the caller's own.
    let other = repo
        .load_relationships(&session, &CharacterId::try_new(&f.b).unwrap())
        .expect("relationships load");
    assert!(
        other.is_empty(),
        "writing A -> B must not create B -> A: {other:?}"
    );
}

/// A second run over the same store must start with the relationship already
/// in the character's state — the row is restored into the kernel before the
/// first prompt, so the character speaks as somebody who already has this
/// history rather than meeting again from zero.
#[test]
fn a_restored_relationship_is_in_the_prompt_from_the_first_turn() {
    let f = fixture();
    let session = dio_core::session::SessionId::new("e2e_relationship_restart");
    {
        let repo = reopen(&f);
        repo.save_relationship(
            &session,
            &CharacterId::try_new(&f.a).unwrap(),
            &CharacterId::try_new(&f.b).unwrap(),
            "并肩同行",
        )
        .expect("seed the row");
    }

    let model = ScriptedChat::new(&["（点头）", "{KEEP_ALIVE}", "{KEEP_ALIVE}"]);
    say(
        &f,
        &["--session", "e2e_relationship_restart"],
        "还记得我吗\n/quit\n",
        &model,
    );
    let prompts = model.prompts();
    let first = &prompts[0];
    assert!(
        first.contains("并肩同行"),
        "the restored relationship must be in the very first prompt: {first}"
    );
    // ...and it is the owner's own row only.
    let b_id = CharacterId::try_new(&f.b).unwrap();
    let repo = reopen(&f);
    assert!(
        repo.load_relationships(&session, &b_id)
            .expect("load")
            .is_empty(),
        "restoring A's row must not create one for B"
    );
}

// ─── cross-character state proposal ────────────────────────────────────────

#[test]
fn a_cross_character_proposal_is_staged_then_lands_on_approval() {
    let f = fixture();
    let session = dio_core::session::SessionId::new("e2e_state_proposal");
    let target = CharacterId::try_new(&f.b).unwrap();

    // A proposes that B is injured. The tool returns a marker; the loop must
    // stage it as a pending change without touching B's objective state.
    let model = ScriptedChat::new(&[
        &format!(
            "{{\"tool\": \"propose_character_state\", \"args\": {{\"target_id\": \"{}\", \"field\": \"health\", \"before\": \"normal\", \"after\": \"injured\", \"reason\": \"他挡了一箭\"}}}}",
            f.b
        ),
        "（提议已记录）",
    ]);
    say(
        &f,
        &["--session", session.as_str()],
        "说他受伤了\n/quit\n",
        &model,
    );

    let repo = reopen(&f);
    let rows = repo
        .list_pending_state_changes(session.as_str())
        .expect("list pending");
    assert_eq!(rows.len(), 1, "the proposal must be staged, not applied");
    assert_eq!(rows[0].target_id, target.as_str());
    assert_eq!(rows[0].after_value, "injured");
    assert_eq!(rows[0].field, "health");
    let early = repo
        .state_history_for(&session, &target, 10)
        .expect("history")
        .into_iter()
        .filter(|row| row.reason != "开场位置")
        .count();
    assert_eq!(
        early, 0,
        "a proposal must not write state history (the seed row is not a change)"
    );

    // Approval writes the after value directly and clears the quiet counter.
    let approve = ScriptedChat::new(&["（点头）", "{KEEP_ALIVE}"]);
    say(
        &f,
        &["--session", session.as_str()],
        format!("/state approve {}\n/quit\n", rows[0].id),
        &approve,
    );

    let repo = reopen(&f);
    assert!(
        repo.list_pending_state_changes(session.as_str())
            .expect("list")
            .is_empty(),
        "approval clears the pending row"
    );
    let history = repo
        .state_history_for(&session, &target, 10)
        .expect("history");
    let changes: Vec<_> = history
        .iter()
        .filter(|row| row.reason != "开场位置")
        .collect();
    assert_eq!(changes.len(), 1, "approval writes one history row");
    assert!(
        changes[0].reason.contains("批准状态提议"),
        "history names the approval: {}",
        changes[0].reason
    );
    assert_eq!(changes[0].health, "Injured", "the after value lands");
    let quiet = repo.quiet_rounds(&session).expect("quiet counter");
    assert_eq!(quiet, 0, "approval resets the quiet-round counter");
}
