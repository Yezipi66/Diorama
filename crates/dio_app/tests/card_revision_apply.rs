//! Debt-2 phase 8, end to end: an accepted long-term candidate moves the
//! session's card instance, and the global version chain can still be read,
//! compared and rolled back.
//!
//! # What this file is for
//!
//! Phase 7 proved a candidate is validated and *not* applied. This file proves
//! the other half, over the same real machinery: a real `Queue` on a real file,
//! a real SQLite store, a real card directory, and a scripted model that answers
//! the long-term prompt with real JSON. Nothing here asserts a conclusion the
//! mechanism produced about itself — every assertion is about what the
//! evaluation's application says.
//!
//! # The boundary under test
//!
//! **Evaluation and application stay apart.** The model is asked exactly once,
//! and everything after that is mechanical. A test that only checked "the card
//! changed" would pass just as well if the change had been reasoned about by
//! hand; these tests check *who* changed it, against which baseline, with what
//! evidence, and that the things which must never change did not.
//!
//! The model's change lands on the session's instance, never on the global
//! chain: one conversation's conclusion about the card it is talking to is not
//! a version everybody else is talking to. The chain's own writer — a person's
//! hand edit — is what the history, compare and rollback tests drive.
//!
//! The four refusals worth the most attention are at the bottom: a relationship
//! field, an undeclared field, a stale baseline, and a claim aimed at another
//! character. Each is a way this mechanism could let a State LLM rewrite
//! somebody's self-model, and each is pinned by a name a reader can match
//! against the rule that fired.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dio_app::bg_jobs::{BgJobOutcome, BgJobRunner};
use dio_app::card_apply;
use dio_app::divergence::LongTermEvaluationRequest;
use dio_app::long_term::{self, LongTermContext, LongTermEvaluation, LongTermVerdict};
use dio_app::state_llm::{StateError, StateLlm};
use dio_app::CardLibrary;
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::card_field::{card_content_hash, card_field_value, ClaimSource, FieldChangeClaim};
use dio_core::card_revision::{CardRevision, CardRevisionStore};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::session::{CardInstance, CharacterId, InstanceTag, SessionId};
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
    cards: PathBuf,
    queue: PathBuf,
    card: CharacterCard,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let card = card();
        write_card(&cards, &card);
        Self {
            db: dir.path().join("story.db"),
            cards,
            queue: dir.path().join("story.jobs.db"),
            card,
            _dir: dir,
        }
    }

    fn repo(&self) -> SqliteCharacterMemoryRepository {
        SqliteCharacterMemoryRepository::open(&self.db).expect("store opens")
    }

    fn library(&self) -> CardLibrary {
        CardLibrary::load_dir(&self.cards).expect("cards load")
    }

    /// The card file's bytes, so a test can prove nothing wrote it.
    fn card_file(&self) -> Vec<u8> {
        std::fs::read(self.cards.join(format!("{PAINTER}.json"))).expect("card file reads")
    }

    /// Record the baseline and take the session's instance, so a long-term job
    /// has an instance to land on. A session that never snapshotted has no card
    /// portion to move, and the evaluation would answer `applied: None` for the
    /// wrong reason.
    fn seed_session(&self) {
        let repo = self.repo();
        let painter = CharacterId::new(PAINTER);
        card_apply::seed_baseline(&repo, &painter, &self.card, 900).expect("baseline recorded");
        repo.save_card_instance(
            &SessionId::new("s1"),
            &painter,
            &CardInstance::new(0, self.card.clone()),
        )
        .expect("the instance is taken");
    }
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: CharacterId::new(PAINTER),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: None,
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

fn write_card(dir: &Path, card: &CharacterCard) {
    let json = serde_json::to_string_pretty(card).expect("card serializes");
    std::fs::write(
        dir.join(format!("{}.json", card.character_id)),
        format!("{json}\n"),
    )
    .expect("card written");
}

/// The trigger names `core_personality`, because that is the field this
/// file's card declares mutable and every candidate it applies is about.
///
/// It used to say `relationship_state` while applying personality changes. The
/// evaluation is scoped to the field that reached its threshold, so that
/// combination is refused — correctly, and it means this fixture was only
/// coherent while nothing checked. These tests are about the version chain, not
/// about scope, so the trigger is stated as what they actually mean: a streak on
/// the field they then write.
fn request() -> LongTermEvaluationRequest {
    LongTermEvaluationRequest {
        session_id: "s1".to_string(),
        character: PAINTER.to_string(),
        field: "core_personality".to_string(),
        observations: 50,
        threshold: 50,
        detail: "core_personality 与角色卡基线不一致，已连续 50 轮。".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Scripted State LLM
// ---------------------------------------------------------------------------

struct ScriptedStateLlm {
    reply: String,
    /// Shared with the test, so a test can assert *how many times* the model was
    /// asked after handing the model itself to a lane thread.
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl ScriptedStateLlm {
    fn answering(reply: &str) -> Self {
        Self {
            reply: reply.to_string(),
            calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }
}

impl ChatModel for ScriptedStateLlm {
    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        Ok(ChatReply::new(self.reply.clone()))
    }

    fn metadata(&self) -> &ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| ChatModelMetadata {
            provider: "scripted".into(),
            model: "test".into(),
        })
    }
}

impl StateLlm for ScriptedStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(
            CharacterId,
            CharacterCard,
            dio_core::session::position::HealthStatus,
            String,
        )],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, StateError> {
        Ok(Vec::new())
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, StateError> {
        Ok(false)
    }

    fn evaluate_long_term(&self, ctx: &LongTermContext) -> Result<LongTermVerdict, StateError> {
        // Counted here rather than in `ChatModel::reply`, because this is the
        // method the lane actually calls: the long-term lane answers through
        // `evaluate_with_prompt` and never goes through a chat transport.
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        long_term::evaluate_with_prompt(&ctx.prompt(), |_| Ok(self.reply.clone()))
    }
}

// ---------------------------------------------------------------------------
// Driving one long-term job end to end
// ---------------------------------------------------------------------------

/// Run one `StateLongTerm` job through the real runner and return the outcome.
///
/// The job is submitted by hand rather than by a divergence counter because
/// phase 6 already covers the counter; what is under test here starts at the
/// moment the job is picked up.
fn run_long_term_raw(f: &Fixture, llm: ScriptedStateLlm) -> BgJobOutcome {
    f.seed_session();
    let runner = BgJobRunner::spawn(
        f.queue.clone(),
        f.repo(),
        None::<NoWriter>,
        Some(Box::new(llm)),
        Some(f.library()),
        Duration::from_millis(20),
        dio_app::bg_jobs::QueueBackoff::default(),
        // No delegation: these fixtures drive one world explicitly and
        // the runner's own store is a temp file with no sibling queues.
        "s1".to_owned(),
        // No card generation in this fixture.
        None,
    );
    let mut queue = Queue::open(QueueConfig {
        db_path: f.queue.clone(),
        ..Default::default()
    })
    .expect("queue opens");
    let job_id = queue
        .submit(
            JobKind::StateLongTerm,
            serde_json::to_value(request()).expect("payload serializes"),
            None,
        )
        .expect("job submitted");
    runner
        .wait_for_job(&job_id, Duration::from_secs(10))
        .expect("an outcome arrives")
}

/// Run one job with a scripted verdict, and take whatever it produced.
fn run_long_term(f: &Fixture, reply: &str) -> BgJobOutcome {
    run_long_term_raw(f, ScriptedStateLlm::answering(reply))
}

/// A write lane that refuses to do anything.
///
/// The write lane is not started here (no writer is passed), and this exists so
/// the intent is explicit rather than inferred from a `None`. Every method fails
/// loudly: if a long-term evaluation ever reached the write lane, the test
/// would say so instead of quietly extracting nothing.
#[derive(Clone)]
struct NoWriter;

impl dio_llm::WriteModel for NoWriter {
    fn metadata(&self) -> &dio_llm::WriteModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::WriteModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::WriteModelMetadata {
            provider: "none".into(),
            model: "none".into(),
            prompt_version: 0,
            vocab_version: 0,
        })
    }

    fn judge(
        &self,
        _request: &dio_llm::WriteRequest<'_>,
    ) -> Result<dio_llm::WriteJudgment, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "the long-term lane must not judge".to_string(),
        ))
    }

    fn extract(
        &self,
        _request: &dio_llm::ExtractionRequest<'_>,
    ) -> Result<dio_llm::Extraction, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "the long-term lane must not extract".to_string(),
        ))
    }

    fn summarize(
        &self,
        _turns: &[dio_core::transcript::TurnRecord],
    ) -> Result<String, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "the long-term lane must not summarize".to_string(),
        ))
    }

    /// Refused like the others: this fixture proves the card-revision lane
    /// does not reach the write model, and a method that returned a value would
    /// let that pass while the lane did the one thing it must not.
    fn role_world(&self, _prompt: &str) -> Result<String, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "the card-revision lane must not form a role-world".to_string(),
        ))
    }
}

/// A verdict that changes one declared field, cited and reasoned.
fn accepting_verdict() -> String {
    serde_json::json!({
        "type": "candidate",
        "summary": "五十轮过去，他已经不是作者写下的那个寡言的人",
        "candidates": [{
            "character": PAINTER,
            "field": "core.core_personality",
            "before": "寡言",
            "after": "寡言; 记仇",
            "reason": "他开始记住每一次被辜负的事，且跨越了多段连续对话",
            "source_turn_ids": ["turn_00000001"]
        }]
    })
    .to_string()
}

fn history_of(f: &Fixture) -> Vec<CardRevision> {
    f.repo()
        .load_card_revisions(&CharacterId::new(PAINTER))
        .expect("history reads")
}

// ---------------------------------------------------------------------------
// The model asked, the card moved
// ---------------------------------------------------------------------------

#[test]
fn an_accepted_candidate_moves_the_session_instance_with_its_evidence() {
    let f = Fixture::new();
    let before_file = f.card_file();
    let (applied, evaluation) = match run_long_term(&f, &accepting_verdict()) {
        BgJobOutcome::LongTermEvaluated {
            applied,
            evaluation,
            ..
        } => (
            applied.expect("an accepted candidate moves the session's instance"),
            *evaluation,
        ),
        other => panic!("expected a long-term evaluation, got {other:?}"),
    };
    let applied = *applied;

    assert_eq!(
        applied.version, 0,
        "the instance is still based on the version it was taken from"
    );
    assert_eq!(applied.changes.len(), 1);
    assert!(
        applied.changes[0].contains("core.core_personality"),
        "the summary names the field that moved: {:?}",
        applied.changes
    );
    assert_ne!(
        applied.content_hash,
        card_content_hash(&f.card),
        "the card's content hash must move with it"
    );

    // The evidence travels with the evaluation, which is the difference between
    // a change and a mutation.
    assert_eq!(
        evaluation.summary, "五十轮过去，他已经不是作者写下的那个寡言的人",
        "the evaluator's own words are kept"
    );
    assert_eq!(evaluation.accepted.len(), 1);
    assert_eq!(
        evaluation.accepted[0].candidate.source_turn_ids,
        vec!["turn_00000001".to_string()]
    );

    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    let instance = repo
        .load_card_instance(&SessionId::new("s1"), &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card.core.core_personality,
        vec!["寡言".to_string(), "记仇".to_string()],
        "the instance holds the model's value"
    );
    assert_eq!(instance.base_version, 0, "a model's edit is not a rebase");
    assert_eq!(
        dio_app::instance_edit::instance_tag(&repo, &instance),
        InstanceTag::Detached,
        "the instance reads detached from the base it claims"
    );
    assert_eq!(
        card_apply::history(&repo, &painter)
            .expect("the history reads")
            .len(),
        1,
        "the global chain keeps only its baseline: an instance write is not a chain write"
    );

    assert_eq!(
        f.card_file(),
        before_file,
        "the authoring file is not a runtime card: an LLM's evaluation must not \\
         edit a human's source"
    );
}

#[test]
fn a_no_change_verdict_leaves_the_card_at_version_zero() {
    let f = Fixture::new();
    let outcome = run_long_term(
        &f,
        &serde_json::json!({
            "type": "no_change",
            "reason": "五十轮里他一直寡言，只是这一晚不太说话"
        })
        .to_string(),
    );
    match outcome {
        BgJobOutcome::LongTermEvaluated { applied, .. } => {
            assert!(
                applied.is_none(),
                "a conclusion of 'no change' writes nothing"
            );
        }
        other => panic!("expected a long-term evaluation, got {other:?}"),
    }
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    let instance = repo
        .load_card_instance(&SessionId::new("s1"), &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card, f.card,
        "a conclusion of 'no change' moves neither the chain nor the instance"
    );
    let history = history_of(&f);
    assert_eq!(history.len(), 1, "only the baseline was recorded");
    assert_eq!(history[0].version, 0);
}

#[test]
fn the_model_is_asked_once_per_evaluation_and_the_rest_is_mechanical() {
    // The separation this phase is built on: the model proposes, the mechanism
    // disposes. A second call for the same interval would mean an opinion was
    // being asked for twice, which is how a boundary quietly becomes a
    // conversation.
    let f = Fixture::new();
    f.seed_session();
    let llm = ScriptedStateLlm::answering(&accepting_verdict());
    let calls = Arc::clone(&llm.calls);
    let runner = BgJobRunner::spawn(
        f.queue.clone(),
        f.repo(),
        None::<NoWriter>,
        Some(Box::new(llm)),
        Some(f.library()),
        Duration::from_millis(20),
        dio_app::bg_jobs::QueueBackoff::default(),
        // No delegation: these fixtures drive one world explicitly and
        // the runner's own store is a temp file with no sibling queues.
        "s1".to_owned(),
        // No card generation in this fixture.
        None,
    );
    let mut queue = Queue::open(QueueConfig {
        db_path: f.queue.clone(),
        ..Default::default()
    })
    .expect("queue opens");
    let job_id = queue
        .submit(
            JobKind::StateLongTerm,
            serde_json::to_value(request()).expect("payload serializes"),
            None,
        )
        .expect("submitted");
    runner
        .wait_for_job(&job_id, Duration::from_secs(10))
        .expect("an outcome");
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "exactly one evaluation per scheduled interval: the model is asked once, \
         and everything after that is the mechanism"
    );
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    let instance = repo
        .load_card_instance(&SessionId::new("s1"), &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card.core.core_personality,
        vec!["寡言".to_string(), "记仇".to_string()],
        "the one evaluation is enough: the mechanism did the rest"
    );
    assert_eq!(
        card_apply::history(&repo, &painter)
            .expect("the history reads")
            .len(),
        1,
        "and it wrote no chain version"
    );
}

// ---------------------------------------------------------------------------
// History, compare, rollback
// ---------------------------------------------------------------------------

/// Three versions: authored, then two hand edits. The chain's own writer, not
/// the model's job — the job moves a session's instance and appends nothing.
fn three_versions(f: &Fixture) {
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");
    card_apply::apply_manual_edit(
        &repo,
        &painter,
        "core.core_personality",
        "寡言; 记仇",
        2_000,
    )
    .expect("v1");
    card_apply::apply_manual_edit(
        &repo,
        &painter,
        "core.core_personality",
        "寡言; 记仇; 怕人",
        3_000,
    )
    .expect("v2");
}

#[test]
fn history_reads_back_as_a_line_and_survives_a_restart() {
    let f = Fixture::new();
    three_versions(&f);

    // A fresh process: the history is a fact about the data, not about a run.
    let reopened = f.repo();
    let history = card_apply::history(&reopened, &CharacterId::new(PAINTER)).expect("reads");
    assert_eq!(
        history.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(
        history.iter().map(|r| r.parent).collect::<Vec<_>>(),
        [None, Some(0), Some(1)]
    );
    for r in &history {
        assert_eq!(
            r.content_hash,
            card_content_hash(&r.card),
            "a version whose hash disagrees with its content is a version \\
             nothing can be trusted to say anything about"
        );
    }
}

#[test]
fn comparing_two_versions_names_the_fields_that_differ() {
    let f = Fixture::new();
    three_versions(&f);
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);

    let adjacent = card_apply::compare(&repo, &painter, 1, 2).expect("both versions exist");
    assert!(!adjacent.identical());
    assert_eq!(adjacent.fields.len(), 1);
    assert_eq!(adjacent.fields[0].before, Some("寡言; 记仇".to_string()));
    assert_eq!(
        adjacent.fields[0].after,
        Some("寡言; 记仇; 怕人".to_string())
    );

    let apart = card_apply::compare(&repo, &painter, 0, 2).expect("both versions exist");
    assert_eq!(apart.fields[0].before, Some("寡言".to_string()));

    let same = card_apply::compare(&repo, &painter, 2, 2).expect("both exist");
    assert!(same.identical(), "a version against itself differs nowhere");
}

#[test]
fn a_rollback_restores_an_earlier_card_and_leaves_the_history_intact() {
    let f = Fixture::new();
    three_versions(&f);
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    let file_before = f.card_file();

    let rolled = card_apply::rollback(&repo, &painter, 1, "第二步改得太快，退回一步", 4_000)
        .expect("a rollback appends");
    assert_eq!(
        rolled.version, 3,
        "a rollback is a new version, not a deletion"
    );
    assert_eq!(rolled.parent, Some(2));
    assert_eq!(
        rolled.card,
        history_of(&f)[1].card,
        "the restored content is the target's"
    );
    assert_eq!(rolled.diff.len(), 1);
    assert_eq!(rolled.diff[0].before, Some("寡言; 记仇; 怕人".to_string()));
    assert_eq!(rolled.diff[0].after, Some("寡言; 记仇".to_string()));
    assert!(rolled.reason.contains("v1"), "{}", rolled.reason);
    assert!(
        rolled.reason.contains("退回一步"),
        "the reason must carry the caller's own words: {}",
        rolled.reason
    );

    let history = history_of(&f);
    assert_eq!(
        history.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1, 2, 3],
        "every version is still readable: the history is the reason to roll back"
    );
    assert_eq!(
        card_field_value(
            &card_apply::current_card_of(&repo, &painter, &f.card),
            "core.core_personality"
        ),
        Some("寡言; 记仇".to_string()),
        "the character now reads the restored version"
    );
    assert_eq!(f.card_file(), file_before);
}

#[test]
fn a_rollback_to_the_version_already_in_force_is_refused() {
    let f = Fixture::new();
    three_versions(&f);
    let repo = f.repo();
    let e = card_apply::rollback(&repo, &CharacterId::new(PAINTER), 2, "", 5_000)
        .expect_err("that changes nothing");
    assert!(e.to_string().contains("already reads"), "{e}");
    assert_eq!(history_of(&f).len(), 3, "a refused rollback writes nothing");
}

// ---------------------------------------------------------------------------
// The refusals
// ---------------------------------------------------------------------------

#[test]
fn a_relationship_candidate_runs_the_whole_path_and_still_never_touches_a_card() {
    // This is the boundary with the most pressure on it: the divergent field
    // that fires most often is `relationship_state`. The job runs, the model is
    // asked, the candidate is validated, and it is refused at the last step —
    // and the card is byte-identical afterwards.
    let f = Fixture::new();
    // The card is re-declared to make the relationship field mutable *on
    // purpose*: the refusal must not depend on the card having left the field
    // undeclared. The file is read after the edit, so the "unchanged"
    // assertion below is about this card and not about the previous one.
    let mut declared = f.card.clone();
    declared
        .adaptive_interface
        .dynamic_field_declarations
        .push("adaptive.default_relationship_state".to_string());
    write_card(&f.cards, &declared);
    let file_before = f.card_file();

    let verdict = serde_json::json!({
        "type": "candidate",
        "summary": "他不再跟所有人保持距离了",
        "candidates": [{
            "character": PAINTER,
            "field": "adaptive.default_relationship_state",
            "before": "与所有人保持距离",
            "after": "只信任药师",
            "reason": "连续五十轮里他只对药师开口",
            "source_turn_ids": ["turn_00000001"]
        }]
    })
    .to_string();

    let outcome = run_long_term(&f, &verdict);
    match outcome {
        BgJobOutcome::LongTermEvaluated {
            applied,
            evaluation,
            ..
        } => {
            // Refused twice over: at validation, and again at the handover.
            // Either refusal is sufficient; both being present is the point.
            assert!(evaluation.accepted.is_empty());
            assert!(!evaluation.rejected.is_empty());
            assert!(applied.is_none(), "no version may be written");
        }
        other => panic!("expected a long-term evaluation, got {other:?}"),
    }
    let history = history_of(&f);
    assert_eq!(history.len(), 1, "only the baseline exists");
    assert_eq!(
        history[0]
            .card
            .adaptive_interface
            .default_relationship_state,
        Some("与所有人保持距离".to_string())
    );
    assert_eq!(f.card_file(), file_before);
}

#[test]
fn a_field_the_card_never_declared_is_refused_at_the_handover_too() {
    let f = Fixture::new();
    let verdict = serde_json::json!({
        "type": "candidate",
        "summary": "他的原则也变了",
        "candidates": [{
            "character": PAINTER,
            "field": "core.core_principles",
            "before": "不欠人情",
            "after": "不欠人情; 敢赌命",
            "reason": "他开始主动拿命去赌",
            "source_turn_ids": ["turn_00000001"]
        }]
    })
    .to_string();

    match run_long_term(&f, &verdict) {
        BgJobOutcome::LongTermEvaluated { applied, .. } => {
            assert!(applied.is_none())
        }
        other => panic!("expected a long-term evaluation, got {other:?}"),
    }
    assert_eq!(history_of(&f).len(), 1);
}

#[test]
fn a_claim_aimed_at_another_character_never_reaches_a_card() {
    // Phase 7 refuses this at validation. The handover refuses it again,
    // because the handover is the last function between a proposal and a card
    // and a rule enforced only one layer up is a rule another caller can walk
    // around. This test drives the handover directly, against a session's
    // instance: the claim is aimed at somebody else, so neither the instance
    // nor the global chain may move.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline recorded");
    let session = SessionId::new("s1");
    let instance = CardInstance::new(0, f.card.clone());
    repo.save_card_instance(&session, &painter, &instance)
        .expect("the session holds an instance");

    let context = long_term::gather_context(&repo, &request(), &f.library()).expect("context");
    let mut evaluation = long_term::validate(
        &context,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![long_term::CardChangeCandidate {
                character: HEALER.to_string(),
                field: "core.core_personality".to_string(),
                before: "寡言".to_string(),
                after: "寡言; 记仇".to_string(),
                reason: "r".to_string(),
                source_turn_ids: vec!["turn_00000001".to_string()],
            }],
        },
    );
    // Force it past validation to reach the handover: the claim is accepted on
    // paper so that the *second* line of defence is the one under test.
    assert!(
        evaluation.accepted.is_empty(),
        "validation catches it first"
    );
    evaluation
        .accepted
        .push(dio_app::long_term::AcceptedCandidate {
            candidate: long_term::CardChangeCandidate {
                character: HEALER.to_string(),
                field: "core.core_personality".to_string(),
                before: "寡言".to_string(),
                after: "寡言; 记仇".to_string(),
                reason: "r".to_string(),
                source_turn_ids: vec!["turn_00000001".to_string()],
            },
            base_card_version: card_content_hash(&f.card),
        });

    let outcome =
        card_apply::apply_evaluation_to_instance(&repo, &session, &painter, &evaluation, 2_000)
            .expect("the handover answers");
    assert!(
        outcome.applied.is_none(),
        "a claim about somebody else writes nothing"
    );
    assert_eq!(outcome.refused.len(), 1);
    assert!(
        outcome.refused[0].reason.contains(HEALER),
        "the refusal must name who it aimed at: {}",
        outcome.refused[0].reason
    );
    assert_eq!(
        repo.load_card_instance(&session, &painter)
            .expect("the instance reads")
            .expect("the instance is still there"),
        instance,
        "a refused claim leaves the session's copy exactly where it was"
    );
    assert_eq!(history_of(&f).len(), 1, "only the baseline exists");
}

#[test]
fn a_claim_against_a_baseline_that_moved_is_refused() {
    // Somebody changed the card between the evaluation and the application. The
    // claim is about a version that no longer exists, and applying it would
    // silently discard whatever the newer version decided.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let stale = FieldChangeClaim {
        character: painter.clone(),
        field: "core.core_personality".to_string(),
        before: "寡言".to_string(),
        after: "寡言; 记仇".to_string(),
        reason: "r".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
        // Pinned to a version that is not the head.
        base_card_version: format!("{CARD_SCHEMA_VERSION}:0000000000000000"),
        source: ClaimSource::Llm,
    };
    let e = repo
        .apply_card_claim(&stale, 2_000)
        .expect_err("the baseline moved");
    assert!(e.contains("no longer current"), "{e}");
    assert_eq!(history_of(&f).len(), 1);
}

// ---------------------------------------------------------------------------
// Two claims in one batch
// ---------------------------------------------------------------------------

#[test]
fn two_claims_about_the_same_field_move_the_instance_once_and_say_so() {
    // A model asked for two different values of one field. Applying both in turn
    // would let the second silently overwrite the first; applying neither and
    // calling it a conflict would lose a change that was legal. The rule here:
    // each claim is checked against the instance plus the batch's work so far,
    // so the one that matches the card survives and the other is refused as
    // stale. The instance moves once; the global chain does not move at all.
    let f = Fixture::new();
    let verdict = serde_json::json!({
        "type": "candidate",
        "summary": "他自己也说不清是哪一种",
        "candidates": [
            {
                "character": PAINTER,
                "field": "core.core_personality",
                "before": "寡言",
                "after": "寡言; 记仇",
                "reason": "他开始记住每一次被辜负的事",
                "source_turn_ids": ["turn_00000001"]
            },
            {
                "character": PAINTER,
                "field": "core.core_personality",
                "before": "寡言",
                "after": "寡言; 怕人",
                "reason": "他开始躲着人",
                "source_turn_ids": ["turn_00000002"]
            }
        ]
    })
    .to_string();

    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000)
        .expect("the baseline is recorded, so there is something to apply onto");
    let session = SessionId::new("s1");
    repo.save_card_instance(&session, &painter, &CardInstance::new(0, f.card.clone()))
        .expect("the session holds an instance");

    let outcome = card_apply::apply_evaluation_to_instance(
        &repo,
        &session,
        &painter,
        &evaluation_from(&f, &verdict),
        2_000,
    )
    .expect("the handover answers");
    let applied = outcome
        .applied
        .expect("one of the two is legal against the card");
    assert_eq!(
        applied.changes.len(),
        1,
        "a batch is one move of the instance, not two"
    );
    assert_eq!(outcome.refused.len(), 1);
    assert!(
        outcome.refused[0].reason.contains("no longer reads"),
        "the loser must be told it lost to the card, not to a rule: {}",
        outcome.refused[0].reason
    );
    let instance = repo
        .load_card_instance(&session, &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card.core.core_personality,
        vec!["寡言".to_string(), "记仇".to_string()],
        "the surviving claim is the one the instance holds"
    );
    assert_eq!(
        card_apply::history(&repo, &painter)
            .expect("the history reads")
            .len(),
        1,
        "the global chain keeps only its baseline: an instance write is not a chain write"
    );
}

// ---------------------------------------------------------------------------
// A person editing the card
// ---------------------------------------------------------------------------

#[test]
fn a_person_editing_a_field_appends_a_version_through_the_same_chain() {
    // The claim under test is the one that matters most for this feature: a hand
    // edit produces a version with a parent, a diff and a hash, exactly as a
    // model's change does. If it did not, the character would have two histories
    // and "what did they used to believe" would have two answers.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let edit = card_apply::apply_manual_edit(
        &repo,
        &painter,
        "core.core_personality",
        "寡言; 记仇",
        2_000,
    )
    .expect("a person may edit the personality");

    assert_eq!(
        edit.before, "寡言",
        "the value the head held, read not asked for"
    );
    assert_eq!(edit.after, "寡言; 记仇");
    assert_eq!(edit.revision.version, 1);
    assert_eq!(edit.revision.parent, Some(0));
    assert_eq!(edit.revision.diff.len(), 1);
    assert_eq!(
        edit.revision.card.core.core_personality,
        vec!["寡言", "记仇"]
    );
    assert_eq!(
        edit.revision.source_turn_ids,
        vec!["user:manual-edit"],
        "the evidence column says a person did this, and does not invent a turn"
    );
    assert!(
        edit.revision.reason.contains("手动编辑"),
        "a hand edit must not be mistakable for a decision the runtime took: {}",
        edit.revision.reason
    );
    assert!(
        history_of(&f).len() == 2,
        "the edit is a version in the same chain, not a side channel"
    );
}

#[test]
fn a_person_editing_an_identity_field_is_warned_rather_than_refused() {
    // The design decision this file's sibling tests cannot see: a person is not
    // a machine, and the consequence of renaming somebody is the author's to
    // weigh. What must NOT happen is silence — an edit that quietly orphans a
    // character's memories is the failure mode a warning exists to prevent.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let edit = card_apply::apply_manual_edit(&repo, &painter, "core.name", "游方画师", 2_000)
        .expect("the author may rename their own character");

    assert_eq!(edit.revision.card.core.name, "游方画师");
    assert_eq!(
        edit.warnings.len(),
        1,
        "a rename is not free of consequence"
    );
    let message = &edit.warnings[0].message;
    assert!(
        message.contains("记忆") && message.contains("LLM"),
        "the warning must name the consequence, not just announce itself: {message}"
    );
}

#[test]
fn a_person_editing_an_ordinary_field_gets_no_warning() {
    // A warning on every save is a warning nobody reads, and a habit of
    // dismissing them is how the one that mattered gets dismissed too.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let edit = card_apply::apply_manual_edit(
        &repo,
        &painter,
        "core.core_personality",
        "寡言; 记仇",
        2_000,
    )
    .expect("an ordinary edit applies");
    assert!(edit.warnings.is_empty(), "{:?}", edit.warnings);
}

#[test]
fn a_person_cannot_edit_a_field_the_card_has_no_slot_for() {
    // Offered as a field in the UI, refused as a fact about the schema. The
    // refusal has to name the field, because "编辑失败" with no field is a
    // message the user cannot act on.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let e = card_apply::apply_manual_edit(&repo, &painter, "core.nonexistent", "x", 2_000)
        .expect_err("there is no such field to edit");
    assert!(e.to_string().contains("core.nonexistent"), "{e}");
    assert_eq!(history_of(&f).len(), 1, "a refused edit writes nothing");
}

#[test]
fn a_person_cannot_edit_the_cold_start_lifecycle_by_hand() {
    // `cold_start` carries thresholds, counters and an active flag that the
    // runtime advances on its own schedule. The author's standing over the
    // character's prose does not extend over that machinery, so this is the one
    // place "you may edit everything" stops — and it stops for a stated reason
    // rather than by accident.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let e = card_apply::apply_manual_edit(&repo, &painter, "cold_start.threshold", "5", 2_000)
        .expect_err("the lifecycle is not the author's to hand-edit");
    assert!(e.to_string().contains("cold_start"), "{e}");
    assert_eq!(history_of(&f).len(), 1);
}

#[test]
fn a_person_cannot_edit_a_relationship_field() {
    // A relationship is written by the Chat LLM in the moment. A hand edit would
    // set a baseline the character never agreed to — the exact divergence the
    // field boundary exists to prevent, and it applies to people too.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let e = card_apply::apply_manual_edit(
        &repo,
        &painter,
        "adaptive.default_relationship_state",
        "只信任药师",
        2_000,
    )
    .expect_err("a relationship is not card content");
    assert!(e.to_string().contains("Chat LLM"), "{e}");
    assert_eq!(history_of(&f).len(), 1);
}

#[test]
fn a_person_edits_the_chain_and_a_model_edits_the_instance() {
    // The two writers no longer share one chain. The person's edit is the global
    // chain's own new version; the model's evaluation moves only this session's
    // instance. The audit question is whether the two can still be told apart,
    // and they can: the chain's new version cites the person's marker, and the
    // instance reads detached from the base it still claims.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");
    let session = SessionId::new("s1");
    repo.save_card_instance(&session, &painter, &CardInstance::new(0, f.card.clone()))
        .expect("the session holds an instance");

    let verdict = serde_json::json!({
        "type": "candidate",
        "summary": "他开始记住每一次被辜负的事",
        "candidates": [{
            "character": PAINTER,
            "field": "core.core_personality",
            "before": "寡言",
            "after": "寡言; 记仇",
            "reason": "他开始记住每一次被辜负的事",
            "source_turn_ids": ["turn_00000001"]
        }]
    })
    .to_string();
    let outcome = card_apply::apply_evaluation_to_instance(
        &repo,
        &session,
        &painter,
        &evaluation_from(&f, &verdict),
        2_000,
    )
    .expect("the model's change applies to the instance");
    assert!(
        outcome.applied.is_some(),
        "the model's change moved the session's copy"
    );

    card_apply::apply_manual_edit(
        &repo,
        &painter,
        "core.core_personality",
        "寡言; 记仇; 怕人",
        3_000,
    )
    .expect("then the author corrects the chain");

    let history = history_of(&f);
    assert_eq!(
        history.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1],
        "the chain got exactly its own new version, and the model's change is not on it"
    );
    assert_eq!(history[1].source_turn_ids, vec!["user:manual-edit"]);
    assert_eq!(
        history[1].card.core.core_personality,
        vec!["寡言", "记仇", "怕人"],
        "the author's value is the one the chain holds"
    );

    let instance = repo
        .load_card_instance(&session, &painter)
        .expect("the instance reads")
        .expect("the instance is still there");
    assert_eq!(
        instance.card.core.core_personality,
        vec!["寡言", "记仇"],
        "the instance holds the model's value, not the author's"
    );
    assert_eq!(
        instance.base_version, 0,
        "a model's edit is not a rebase: the provenance claim stays where it was"
    );
    assert_eq!(
        dio_app::instance_edit::instance_tag(&repo, &instance),
        InstanceTag::Detached,
        "the instance reads detached from the base it claims"
    );
}

#[test]
fn a_person_editing_a_value_the_card_already_holds_is_refused() {
    // Not a warning — a no-op appended to history would put a row in the audit
    // trail that changed nothing, and a reader counting versions would be
    // counting edits that did not happen.
    let f = Fixture::new();
    let repo = f.repo();
    let painter = CharacterId::new(PAINTER);
    card_apply::seed_baseline(&repo, &painter, &f.card, 1_000).expect("baseline");

    let e = card_apply::apply_manual_edit(&repo, &painter, "core.core_personality", "寡言", 2_000)
        .expect_err("nothing changed");
    assert!(e.to_string().contains("already reads"), "{e}");
    assert_eq!(history_of(&f).len(), 1);
}

/// Validate a verdict the way the job would, so a test can drive the handover
/// with a real evaluation rather than a hand-built struct.
fn evaluation_from(f: &Fixture, verdict: &str) -> LongTermEvaluation {
    let repo = f.repo();
    let context = long_term::gather_context(&repo, &request(), &f.library()).expect("context");
    let parsed = long_term::parse_verdict(verdict).expect("the verdict parses");
    long_term::validate(&context, &parsed)
}
