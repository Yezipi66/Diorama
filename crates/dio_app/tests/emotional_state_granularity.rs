//! An emotional state is a state, and a divergence counter must not be able to
//! fire forty times on one.
//!
//! # What the real run showed
//!
//! `emotional_state` fired 40 times in a single session, and every trigger's
//! `detail` carried the same shape of thing:
//!
//! ```text
//! card baseline: 防备 | current: 她来管闲事。我靠在檐下。箭还在坛里。空坛压了三年。
//! ```
//!
//! The mechanism worked exactly as designed: the value differed from the card's
//! baseline, the streak counted, the threshold arrived, the job was submitted,
//! the streak cleared, and the next interval did it again. Forty times, because
//! the model kept writing a different paragraph.
//!
//! # Why this is not the identity bug the core fields had
//!
//! Worth stating, because the fix would differ. For the five `core` fields the
//! comparison was *constructionally* incapable of reading anything but a match:
//! the state was a projection of the very card the baseline was read from, so
//! "diverged" was an arithmetic identity rather than an observation.
//!
//! `emotional_state` has no such problem. The two sides are genuinely
//! independent:
//!
//! - **baseline** — `card.adaptive_interface.default_emotional_state`, read off
//!   the card, and the card is the only thing that ever writes it.
//! - **current** — `binding.emotional_state`, written only by
//!   `set_own_emotional_state` and restored from the store on restart. No
//!   projection touches it; `apply_card_identity` deliberately does not fill it.
//!
//! So the comparison is falsifiable and the counter is honest. The defect is
//! upstream of it: the field's only writer accepts a paragraph, and a paragraph
//! is never going to equal a two-character mood word, so the field is divergent
//! by construction *in practice* even though it is not in theory.
//!
//! That means the fix belongs at the writer, not at the comparison. Loosening
//! the comparison would have reintroduced exactly the class of bug the core
//! fields were fixed for — a second, subtler version of "counting the
//! difference between a value and itself".
//!
//! # The two things checked here
//!
//! 1. **A paragraph is refused.** The field is a mood, and a mood is short. A
//!    value too long to be one is refused at the tool, so it never becomes the
//!    current side of anybody's comparison.
//! 2. **Firing backs off.** A counter that has just submitted an evaluation for
//!    a field does not immediately start a new interval for the *same*
//!    divergence, so a field that stays wrong costs one job per interval rather
//!    than one job per threshold.

use dio_app::chat_tools::{
    chat_tool_specs, execute_chat_tool, ChatToolContext, SELF_EMOTIONAL_MARKER_OPEN,
};
use dio_app::divergence::{observe_divergence, DivergenceWatcher};
use dio_app::tool_call::ToolCall;
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::character_card::{AdaptiveInterface, CharacterCard, CharacterCore};
use dio_core::divergence::{DivergenceConfig, DivergenceField};
use dio_core::session::position::HealthStatus;
use dio_core::session::{
    CharacterId, CharacterPosition, LifecycleMode, SequentialIds, SessionId, SessionKernel,
};
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000101";

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

/// A card that *has* an emotional baseline, so the comparison has two sides.
///
/// The baseline is the whole point: with `default_emotional_state: None` the
/// field is `Undefined` and nothing is ever counted, which would make every
/// assertion below pass for the wrong reason.
fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: Vec::new(),
            default_relationship_state: None,
            default_emotional_state: Some("防备".to_string()),
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

// ---------------------------------------------------------------------------
// The writer
// ---------------------------------------------------------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    kernel: SessionKernel,
    session: SessionId,
    painter: CharacterId,
    roster: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        let mut kernel = SessionKernel::new("s1", &mut SequentialIds::new());
        kernel.start().unwrap();
        let who = painter();
        kernel
            .bind_character(
                who.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .expect("bind");
        kernel.initialize_evolved(&who, &card()).expect("baseline");
        let roster = vec![(
            who.clone(),
            card(),
            CharacterPosition::new("长安", "酒馆", "大厅"),
            HealthStatus::Normal,
        )];
        Self {
            _dir: dir,
            repo,
            kernel,
            session: SessionId::new("s1"),
            painter: who,
            roster,
        }
    }

    /// A shared default configuration, so the `&Settings` the context borrows
    /// outlives it.
    fn test_settings() -> &'static dio_app::Settings {
        static SETTINGS: std::sync::OnceLock<dio_app::Settings> = std::sync::OnceLock::new();
        SETTINGS.get_or_init(dio_app::Settings::default)
    }

    fn ctx(&self) -> ChatToolContext<'_> {
        ChatToolContext {
            session: &self.session,
            self_id: &self.painter,
            roster: &self.roster,
            kernel: &self.kernel,
            repo: &self.repo,
            current_seq: 1,
            // A test fixture has no background queue, so a tool that submits
            // work refuses in-character rather than reporting a success that
            // queued nothing.
            queue: None,
            cards_dir: "",
            settings: Self::test_settings(),

            card_request_available: &false,

            player: None,
        }
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

/// Write an emotion through the real tool and report whether it was accepted.
fn write_emotion(f: &Fixture, value: &str) -> (bool, String) {
    let mut ctx = f.ctx();
    execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_emotional_state",
            json!({ "emotional_state": value }),
        ),
    )
}

/// The observed failure, refused.
///
/// This is a real `dump.log` value: the model handed the tool the whole paragraph
/// it had just written as the character's line, and the tool took it. The field
/// then held prose for the rest of the session, so it could never match a
/// two-character baseline and the counter fired on schedule for the rest of the
/// story.
///
/// The refusal is bilingual-ready because it is user-visible — the model reads
/// it and has to be able to act on it.
#[test]
fn a_paragraph_written_as_an_emotion_is_refused() {
    let f = Fixture::new();
    let prose = "她说那又怎样。雨没停。天快亮了。我没动。";
    let (ok, text) = write_emotion(&f, prose);
    assert!(!ok, "a paragraph is not a mood: {text}");
    assert!(
        text.contains("emotion") || text.contains("情绪"),
        "the refusal must be readable: {text}"
    );
    assert!(
        f.kernel
            .character_state(&f.painter)
            .unwrap()
            .emotional_state
            .is_none(),
        "a refused value must not reach the state, or the counter reads it anyway"
    );
}

/// The same, at the length boundary rather than by example.
///
/// A cap stated as "reject paragraphs" cannot be tested at a boundary; a cap
/// stated in characters can, and the boundary is where an off-by-one would hide.
#[test]
fn an_emotion_longer_than_the_cap_is_refused() {
    let f = Fixture::new();
    let cap = dio_app::chat_tools::EMOTIONAL_STATE_MAX_CHARS;
    let at_cap = "低".repeat(cap);
    let over = "低".repeat(cap + 1);

    let (ok, text) = write_emotion(&f, &at_cap);
    assert!(ok, "a value exactly at the cap is legal: {text}");
    assert!(text.starts_with(SELF_EMOTIONAL_MARKER_OPEN), "{text}");

    let (ok, text) = write_emotion(&f, &over);
    assert!(!ok, "one character over the cap is not: {text}");
}

/// The distinction the fix actually turns on: a mood is a phrase, a line of
/// dialogue is sentences.
///
/// The length cap cannot make this distinction — the observed paragraph is 20
/// characters, shorter than a cap loose enough to admit any English mood. What
/// separates them is that the paragraph is made of sentences and a mood is not,
/// so that is what is checked. Pinned separately because it is the load-bearing
/// half: someone tightening or removing the cap must not be able to remove the
/// rule with it.
#[test]
fn a_value_made_of_sentences_is_refused_even_when_it_is_short() {
    let f = Fixture::new();
    for line in [
        // The observed value, verbatim.
        "她说那又怎样。雨没停。天快亮了。我没动。",
        // Short enough that no length cap could catch it.
        "她走了。我留下了。",
        // The same shape in the other script, since a bilingual model writes both.
        "She left. I stayed.",
        "她走了！",
        "她走了？",
    ] {
        let (ok, text) = write_emotion(&f, line);
        assert!(!ok, "{line:?} is a line of dialogue, not a mood: {text}");
    }
}

/// The complement of the rule above, and the reason it is narrow.
///
/// A comma is not a sentence terminator, and a mood with a comma in it is still a
/// mood. A check that refused punctuation generally would be a check that
/// refused the interesting phrasings, and the model would learn to write worse
/// values to get past it.
#[test]
fn a_mood_containing_a_comma_is_still_accepted() {
    let f = Fixture::new();
    for mood in [
        "如鲠在喉，说不出话",
        "想留，没留",
        "half-grieved, half-relieved",
    ] {
        let (ok, text) = write_emotion(&f, mood);
        assert!(ok, "{mood:?} is a mood and must be accepted: {text}");
    }
}

/// A mood is short, and the ordinary ones are. Nothing that reads like a feeling
/// may be caught by the cap — a cap that refuses real input is a bug that looks
/// like a fix.
#[test]
fn every_ordinary_mood_is_accepted() {
    let f = Fixture::new();
    for mood in [
        "隐忍",
        "悲恸",
        "如释重负",
        "烦躁",
        "平静",
        "a quiet, settled certainty",
    ] {
        let (ok, text) = write_emotion(&f, mood);
        assert!(ok, "{mood:?} must be a legal emotion: {text}");
    }
}

/// The tool is still advertised, with a description that says what the value is.
///
/// The cap is a refusal the model can only avoid by understanding the field, so
/// the description has to carry the same rule the cap enforces. A tool that
/// says "write how you feel" and then refuses a paragraph teaches the model that
/// the tool is unreliable.
#[test]
fn the_tool_description_states_what_the_value_may_be() {
    let spec = chat_tool_specs(0, 0)
        .into_iter()
        .find(|s| s.name == "set_own_emotional_state")
        .expect("advertised");
    let param = spec
        .params
        .iter()
        .find(|p| p.name == "emotional_state")
        .expect("the value is named");
    assert!(
        param.description.contains("几") || param.description.contains("短"),
        "the parameter must say the value is short: {}",
        param.description
    );
}

// ---------------------------------------------------------------------------
// The counter
// ---------------------------------------------------------------------------

struct Story {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    queue: Queue,
    kernel: SessionKernel,
    watcher: DivergenceWatcher,
    session: SessionId,
}

impl Story {
    fn new(threshold: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).unwrap();
        let queue = Queue::open(QueueConfig {
            db_path: dir.path().join("story.jobs.db"),
            ..Default::default()
        })
        .unwrap();
        let mut kernel = SessionKernel::new("s1", &mut SequentialIds::new());
        kernel.start().unwrap();
        let who = painter();
        kernel
            .bind_character(
                who.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .unwrap();
        kernel.initialize_evolved(&who, &card()).unwrap();
        Self {
            _dir: dir,
            repo,
            queue,
            kernel,
            watcher: DivergenceWatcher::new(DivergenceConfig::new(threshold).unwrap()),
            session: SessionId::new("s1"),
        }
    }

    fn round(&mut self) -> Vec<dio_app::divergence::LongTermEvaluationRequest> {
        let who = painter();
        let card = card();
        let state = self
            .kernel
            .character_state_with_identity(&who, &card)
            .expect("a bound character has a state");
        observe_divergence(
            &self.repo,
            &mut self.queue,
            &self.session,
            &who,
            &card,
            &state,
            &mut self.watcher,
            &[],
        )
        .expect("the store and the queue accept the observation")
    }

    fn long_term_jobs(&self) -> usize {
        self.queue
            .recent_of(JobKind::StateLongTerm, 200)
            .expect("queue reads")
            .len()
    }
}

/// The backoff: a field that stays divergent across many intervals costs one
/// job, not one per threshold-crossing.
///
/// Before this, a `threshold` of 3 over 120 rounds produced 40 jobs for the same
/// unchanged disagreement — the mechanism working perfectly on a field that had
/// nothing new to say. The evaluation it asks for has already been asked for; a
/// second one is the same question twice, and it is the same question the retry
/// machinery was built to avoid.
#[test]
fn one_unresolved_divergence_fires_once_not_once_per_interval() {
    let mut story = Story::new(3);
    story
        .kernel
        .set_emotional_state(&painter(), "隐忍")
        .expect("the character records its own emotion");

    let mut fired = 0;
    for _ in 0..30 {
        fired += story.round().len();
    }

    assert_eq!(
        fired, 1,
        "thirty rounds of the same disagreement are one thing to look at"
    );
    assert_eq!(story.long_term_jobs(), 1, "and one job in the queue");
}

/// The backoff is not a mute button. A field that *returns to baseline* and then
/// diverges again is a new observation and owes a new evaluation — otherwise the
/// first firing would suppress every later one for the rest of the session.
#[test]
fn a_divergence_that_ends_and_restarts_fires_again() {
    let mut story = Story::new(2);
    let who = painter();
    story
        .kernel
        .set_emotional_state(&who, "隐忍")
        .expect("first divergence");
    for _ in 0..2 {
        story.round();
    }

    // Back on the card's baseline: the streak resets and the backoff lifts.
    story
        .kernel
        .set_emotional_state(&who, "防备")
        .expect("back");
    story.round();
    story
        .kernel
        .set_emotional_state(&who, "隐忍")
        .expect("again");
    let mut fired = 0;
    for _ in 0..2 {
        fired += story.round().len();
    }

    assert_eq!(fired, 1, "the second interval is a real second interval");
    assert_eq!(story.long_term_jobs(), 2);
}

/// The backoff is per `(character, field)`, not global. One character's stuck
/// emotion must not silence another character's.
#[test]
fn the_backoff_does_not_silence_a_different_character() {
    let mut story = Story::new(2);
    let healer = CharacterId::new("char_00000102");
    story
        .kernel
        .bind_character(
            healer.clone(),
            LifecycleMode::Manual,
            CharacterPosition::new("长安", "医馆", "后院"),
        )
        .expect("bind the second character");
    story
        .kernel
        .set_emotional_state(&painter(), "隐忍")
        .expect("painter diverges");
    story
        .kernel
        .set_emotional_state(&healer, "悲恸")
        .expect("healer diverges");

    let who = painter();
    let painter_card = card();
    let mut fired = 0;
    for _ in 0..2 {
        let state = story
            .kernel
            .character_state_with_identity(&who, &painter_card)
            .expect("state");
        fired += observe_divergence(
            &story.repo,
            &mut story.queue,
            &story.session,
            &who,
            &painter_card,
            &state,
            &mut story.watcher,
            &[],
        )
        .expect("observe")
        .len();
        // The healer's own round, against the same card baseline.
        let mut healer_card = card();
        healer_card.character_id = healer.clone();
        healer_card.core.name = "医者".to_string();
        let healer_state = story
            .kernel
            .character_state_with_identity(&healer, &healer_card)
            .expect("healer state");
        fired += observe_divergence(
            &story.repo,
            &mut story.queue,
            &story.session,
            &healer,
            &healer_card,
            &healer_state,
            &mut story.watcher,
            &[],
        )
        .expect("observe the healer")
        .len();
    }

    assert_eq!(
        fired, 2,
        "one stuck field must not silence another character's evaluation"
    );
}

/// The counter's own streak is still the streak: backoff is about the *firing*,
/// not about the count a reader can inspect. A test that found the streak
/// suppressed would mean the mechanism had stopped measuring.
#[test]
fn the_backoff_does_not_stop_the_streak_from_being_counted() {
    let mut story = Story::new(3);
    story
        .kernel
        .set_emotional_state(&painter(), "隐忍")
        .expect("diverge");
    for _ in 0..2 {
        story.round();
    }
    assert_eq!(
        story
            .watcher
            .streak(&painter(), DivergenceField::EmotionalState.as_key()),
        2,
        "two observations before the threshold are still two observations"
    );
}
