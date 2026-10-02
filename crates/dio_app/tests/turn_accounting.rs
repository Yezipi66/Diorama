//! ⭐ What counts as a round, on each side.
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
    // ⭐ The rule this file exists for. The user spoke and got an HTTP error.
    // They have received nothing, the character produced nothing, so nothing
    // counts — on either side.
    let f = fixture();
    let (recorded, out) = play(&f, "one\n/quit\n", 1);

    assert_eq!(
        recorded, 0,
        "a round with no valid output recorded something: {out}"
    );
    assert!(turns(&f).is_empty(), "the store holds an unexchanged line");
    assert!(out.contains("!!"), "the failure was not shown: {out}");
}

#[test]
fn a_retry_after_a_failure_is_one_round_not_two() {
    // ⭐ The case that charges a story for an exchange that never happened.
    //
    // ```text
    // one   → 429, nothing valid came back  → counts for nobody
    // two   → a real answer                 → one round, on both sides
    // ```
    let f = fixture();
    let (recorded, out) = play(&f, "one\ntwo\n/quit\n", 1);

    assert_eq!(
        recorded, 2,
        "the failed attempt and the retry are two rounds, not one: {out}"
    );
    let t = turns(&f);
    assert_eq!(
        t.len(),
        2,
        "only the exchange that happened is on disk: {t:?}"
    );
    assert!(
        t[0].0 && t[0].1 == "two",
        "the failed line was recorded: {t:?}"
    );
    assert!(t[1].1.contains("灯芯"), "{t:?}");
}

#[test]
fn consecutive_exchanges_each_count_once() {
    let f = fixture();
    let (recorded, out) = play(&f, "one\ntwo\nthree\n/quit\n", 0);

    assert_eq!(recorded, 6, "three exchanges, not four: {out}");
    let t = turns(&f);
    assert_eq!(t.len(), 6, "{t:?}");
    assert_eq!(t[0].1, "one");
    assert_eq!(t[2].1, "two");
    assert_eq!(t[4].1, "three");
}

// ── Specification, not yet exercisable ─────────────────────────────────────

/// A user-authored character turn counts for the character and for the user
/// round, because a character did produce valid output.
///
/// The feature does not exist. This test documents the rule it must be built
/// to, so that implementing it does not start by asking what a manual turn
/// should be worth and answering it locally.
///
/// ⛔ Deliberately not asserting on the store: with no way to author a turn by
/// hand, any assertion here would pass vacuously or fail for unrelated reasons.
#[test]
fn a_user_authored_character_would_count_on_both_sides() {
    // Spec: user speaks → user writes A's line directly, no model → one user
    // round, one character round for A. Same as if the model had written it.
    //
    // Implementation note for whoever adds this: the counting sites are
    // `round_counted` and `role_world_speakers` in `chat.rs`, both of which sit
    // after the character's reply reaches disk. A manual turn must reach those
    // same sites, or it will count for nobody — which is the failure mode that
    // looks correct, because nothing throws.
    let _spec_only = ();
}
