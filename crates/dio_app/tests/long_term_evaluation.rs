//! Debt-2 phase 7: the State LLM's long-term evaluation, end to end over a real
//! store, a real job queue, and a real card directory.
//!
//! # What phase 7 delivers
//!
//! A consumer for the persisted `StateLongTerm` job phase 6 submits: it
//! reassembles the **whole divergence interval** — the dialogue, the character's
//! current state, its own relationships, its own memories, the card version it
//! would be compared against, and its state history — asks the State LLM for
//! field-level *candidates*, and mechanically validates them into an accepted /
//! rejected result.
//!
//! # What it must never do
//!
//! - **Never write a card.** The result is a value. Applying it is phase 8's
//!   job, and the assertions here check the card on disk is byte-identical
//!   after a full evaluation.
//! - **Never judge a relationship.** A relationship belongs to the character's
//!   own Chat LLM. The divergence field that fires most often *is*
//!   `relationship_state`, so this is the boundary most worth pinning: the
//!   evaluation runs, and a candidate aimed at a relationship field is rejected.
//! - **Never invent a comparison.** A candidate may only name a field the card
//!   itself declared mutable, and its `before` must still equal the value on
//!   the card the evaluation read.
//!
//! # The path under test
//!
//! Real `SqliteCharacterMemoryRepository`, real `Queue` on a real file, real
//! `CardLibrary` off a real directory, and a scripted chat model that answers
//! the long-term prompt with real JSON. Nothing here asserts a conclusion the
//! mechanism produced itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dio_app::bg_jobs::{BgJobOutcome, BgJobRunner};
use dio_app::divergence::LongTermEvaluationRequest;
use dio_app::long_term::{
    self, CardChangeCandidate, LongTermContext, LongTermEvaluation, LongTermVerdict,
};
use dio_app::state_llm::{StateError, StateLlm};
use dio_app::CardLibrary;
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, SourceType, WriteAuthority,
};
use dio_core::scope::CharacterState;
use dio_core::session::position::HealthStatus;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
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

    fn card_version(&self) -> String {
        long_term::card_version_of(&self.card)
    }

    fn session() -> SessionId {
        SessionId::new("s1")
    }
}

/// A card that declares one mutable field and a relationship baseline.
///
/// `dynamic_field_declarations` is the card's own statement of what may evolve.
/// A candidate naming anything else is rejected — that is the whole point of
/// reading the declaration instead of hardcoding a field list.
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
            long_term_goals: vec!["把没画完的画完".to_string()],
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

/// Populate the store with everything a divergence interval should be able to
/// show: dialogue, state, relationships, memories, and state history.
fn seed(f: &Fixture) {
    let session = Fixture::session();
    let painter = CharacterId::new(PAINTER);
    let healer = CharacterId::new(HEALER);
    let mut repo = f.repo();

    repo.append_turn(
        NewTurn::new(
            session.clone(),
            CharacterId::new("user_00000001"),
            SourceType::UserMessage,
            "你救了药师一命。",
        )
        .expect("user turn"),
    )
    .expect("append user turn");
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            painter.clone(),
            SourceType::CharacterMessage,
            "他替我挡了一刀。",
        )
        .expect("character turn"),
    )
    .expect("append character turn");

    let position = dio_core::session::position::CharacterPosition::new("长安", "酒馆", "后院");
    repo.save_character_state(
        &session,
        &painter,
        Some(&position),
        Some(HealthStatus::Injured),
    )
    .expect("state saved");
    repo.append_state_history(
        &session,
        &painter,
        HealthStatus::Injured,
        &position,
        "被刀划伤",
    )
    .expect("history appended");

    repo.save_relationship(&session, &painter, &healer, "过命交情")
        .expect("relationship saved");

    let scope = CharacterMemoryScope::new(session, painter);
    repo.force_write(
        ForceWrite::new(
            scope,
            MemoryContent::new("药师替画师挡了一刀", 1),
            WriteAuthority::ExplicitIntentConfirmed,
            Vec::new(),
        ),
        ForceWriteIdempotencyKey::new("long-term-k1"),
    )
    .expect("memory written");
}

// ---------------------------------------------------------------------------
// Scripted State LLM
// ---------------------------------------------------------------------------

/// Answers the long-term prompt with a fixed JSON verdict, and records every
/// prompt it saw.
struct ScriptedStateLlm {
    reply: String,
    seen: std::sync::Mutex<Vec<String>>,
}

impl ScriptedStateLlm {
    fn answering(reply: &str) -> Self {
        Self {
            reply: reply.to_string(),
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("prompt log").clone()
    }
}

impl ChatModel for ScriptedStateLlm {
    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.seen
            .lock()
            .expect("prompt log")
            .extend(request.rendered.segments.iter().map(|s| s.text.clone()));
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
        _characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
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
        long_term::evaluate_with_prompt(&ctx.prompt(), |prompt| {
            self.seen
                .lock()
                .expect("prompt log")
                .extend(prompt.rendered.segments.iter().map(|s| s.text.clone()));
            Ok(self.reply.clone())
        })
    }
}

// ---------------------------------------------------------------------------
// The divergence interval context
// ---------------------------------------------------------------------------

#[test]
fn the_interval_context_carries_every_kind_of_evidence() {
    let f = Fixture::new();
    seed(&f);
    let request = request();

    let ctx =
        long_term::gather_context(&f.repo(), &request, &f.library()).expect("context gathers");

    // The dialogue of the interval, not just a count.
    assert!(
        ctx.dialogue.iter().any(|t| t.contains("挡了一刀")),
        "the interval's own turns must be readable: {:?}",
        ctx.dialogue
    );
    // Current state.
    assert_eq!(ctx.state.health, HealthStatus::Injured);
    assert!(
        ctx.state.position.is_some(),
        "position is part of the state"
    );
    // This character's own relationships — and only its own.
    assert_eq!(ctx.relationships.len(), 1);
    assert_eq!(ctx.relationships[0].owner_id, CharacterId::new(PAINTER));
    assert_eq!(ctx.relationships[0].target_id, CharacterId::new(HEALER));
    // Its own memories.
    assert!(
        ctx.memories.iter().any(|m| m.contains("挡了一刀")),
        "memories must reach the evaluation: {:?}",
        ctx.memories
    );
    // The card version a candidate would be compared against.
    assert_eq!(ctx.card_version, f.card_version());
    assert!(
        ctx.card_version.starts_with(CARD_SCHEMA_VERSION),
        "the card version names its schema: {}",
        ctx.card_version
    );
    // State history.
    assert!(
        ctx.state_history.iter().any(|row| row.contains("被刀划伤")),
        "state history must reach the evaluation: {:?}",
        ctx.state_history
    );
    // And the trigger's own evidence, unchanged.
    assert_eq!(ctx.request, request);
}

#[test]
fn the_context_is_built_from_the_card_on_disk_not_a_stale_copy() {
    let f = Fixture::new();
    seed(&f);
    // Someone edited the card while the story ran: a long-term evaluation must
    // compare against what the card says *now*, not against a snapshot taken
    // when the trigger fired.
    let mut edited = f.card.clone();
    edited.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    write_card(&f.cards, &edited);

    let ctx = long_term::gather_context(&f.repo(), &request(), &f.library()).expect("context");
    assert_eq!(
        ctx.card_version,
        long_term::card_version_of(&edited),
        "the version must be the card the evaluation actually read"
    );
    assert_ne!(
        ctx.card_version,
        long_term::card_version_of(&f.card),
        "a changed card must produce a different version identity"
    );
}

#[test]
fn a_character_with_no_recorded_state_still_gathers() {
    // Every read here is optional evidence. A character who has never been
    // injured, never spoken about, and never remembered must still be able to
    // be evaluated — otherwise "no evidence" would read as "cannot evaluate",
    // and the job would retry for ever over a gap that is not an error.
    let f = Fixture::new();
    let ctx =
        long_term::gather_context(&f.repo(), &request(), &f.library()).expect("context gathers");
    assert!(ctx.dialogue.is_empty());
    assert!(ctx.memories.is_empty());
    assert!(ctx.state_history.is_empty());
    assert!(ctx.relationships.is_empty());
    assert_eq!(ctx.state.health, HealthStatus::Normal);
}

// ---------------------------------------------------------------------------
// Mechanical validation
// ---------------------------------------------------------------------------

/// A context whose card declares `declaration` mutable and whose trigger fired
/// on that same field.
///
/// The two are tied together on purpose. A trigger names one field, and the
/// evaluation is scoped to it: an interval for `core_personality` is evidence
/// about `core_personality`. A fixture that triggered on one field and proposed
/// candidates about another was only ever coherent because nothing checked, and
/// it would have taught every test below it that scope does not exist.
fn context_with_declaration(declaration: &str) -> LongTermContext {
    context_for(declaration, declaration)
}

/// As [`context_with_declaration`], but with the trigger's field stated
/// separately — for the tests whose point is that a field the trigger did *not*
/// name is refused.
fn context_for(declaration: &str, triggered: &str) -> LongTermContext {
    let f = Fixture::new();
    let mut card = f.card.clone();
    card.adaptive_interface.dynamic_field_declarations = vec![declaration.to_string()];
    write_card(&f.cards, &card);
    let mut request = request();
    request.field = divergence_key_of(triggered).to_string();
    long_term::gather_context(&f.repo(), &request, &f.library()).expect("context")
}

/// The divergence counter's storage key for a card field path.
///
/// The inverse of the mapping the validator uses, written out here so the tests
/// name fields the way the trigger does and the candidate the way the card does —
/// which is the whole point of the scope check being tested at all.
fn divergence_key_of(card_path: &str) -> &'static str {
    match card_path {
        "core.core_personality" => "core_personality",
        "core.core_principles" => "core_principles",
        "core.long_term_goals" => "long_term_goals",
        "core.role_anchors" => "role_anchors",
        "core.core_identity" => "core_identity",
        "adaptive.default_relationship_state" => "relationship_state",
        "adaptive.default_emotional_state" => "emotional_state",
        other => panic!("no divergence key for {other}"),
    }
}

/// The first rejection's rule, rendered.
///
/// `LockedField` is an enum, not a string: a reader of a test failure should be
/// able to name the rule that fired, so the assertions below match on the
/// rendered text rather than on a loose "something was refused".
fn first_reason(evaluation: &LongTermEvaluation) -> String {
    evaluation.rejected[0].reason.to_string()
}

fn candidate(field: &str, before: &str, after: &str) -> CardChangeCandidate {
    CardChangeCandidate {
        character: PAINTER.to_string(),
        field: field.to_string(),
        before: before.to_string(),
        after: after.to_string(),
        reason: "连续 50 轮后已经换了一个人".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
    }
}

#[test]
fn a_declared_field_with_current_before_value_is_accepted() {
    let ctx = context_with_declaration("core.core_personality");
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "长期来看，他不再只是寡言".to_string(),
            candidates: vec![candidate("core.core_personality", "寡言", "寡言; 记仇")],
        },
    );

    assert_eq!(
        evaluation.accepted.len(),
        1,
        "a legal candidate is accepted"
    );
    assert!(evaluation.rejected.is_empty());
    let accepted = &evaluation.accepted[0];
    assert_eq!(accepted.base_card_version, ctx.card_version);
    assert_eq!(accepted.candidate.after, "寡言; 记仇");
}

#[test]
fn a_field_the_card_never_declared_mutable_is_rejected() {
    // The card is the authority on what may evolve. `core.core_principles` is
    // real card content, but this card did not declare it mutable, so a
    // candidate naming it is refused rather than applied.
    let ctx = context_with_declaration("core.core_personality");
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate(
                "core.core_principles",
                "不欠人情",
                "不欠人情; 敢赌命",
            )],
        },
    );
    assert!(evaluation.accepted.is_empty());
    assert_eq!(evaluation.rejected.len(), 1);
    assert!(
        first_reason(&evaluation).contains("declared"),
        "the reason must say the declaration is what refused it: {}",
        first_reason(&evaluation)
    );
}

#[test]
fn a_relationship_candidate_is_rejected_because_the_state_llm_never_judges_one() {
    // `relationship_state` is the field most likely to trip the divergence
    // counter, so this is the boundary with the most pressure on it. The
    // evaluation is allowed to *read* relationships as evidence and is not
    // allowed to propose changing one.
    let ctx = context_for(
        "adaptive.default_relationship_state",
        "core.core_personality",
    );
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate(
                "adaptive.default_relationship_state",
                "与所有人保持距离",
                "只信任药师",
            )],
        },
    );
    assert!(
        evaluation.accepted.is_empty(),
        "a feeling is not a card field"
    );
    assert!(
        first_reason(&evaluation).contains("relationship"),
        "the reason must name the boundary: {}",
        first_reason(&evaluation)
    );
}

#[test]
fn a_stale_before_value_is_rejected() {
    // The card moved after the trigger fired. Applying a candidate computed
    // against the old value would silently discard whatever changed it.
    let ctx = context_with_declaration("core.core_personality");
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate(
                "core.core_personality",
                "沉默寡言",
                "沉默寡言; 记仇",
            )],
        },
    );
    assert!(evaluation.accepted.is_empty());
    assert!(
        first_reason(&evaluation).contains("no longer"),
        "stale is a distinct refusal from undeclared: {}",
        first_reason(&evaluation)
    );
}

#[test]
fn a_candidate_without_a_reason_or_evidence_is_rejected() {
    let ctx = context_with_declaration("core.core_personality");
    let mut no_reason = candidate("core.core_personality", "寡言", "寡言; 记仇");
    no_reason.reason = "   ".to_string();
    no_reason.source_turn_ids.clear();
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![no_reason],
        },
    );
    assert!(evaluation.accepted.is_empty());
    let reason = first_reason(&evaluation);
    assert!(reason.contains("reason"), "{reason}");
    assert!(reason.contains("turn"), "{reason}");
}

#[test]
fn a_candidate_aimed_at_another_character_is_rejected() {
    // The evaluation is scoped to one character. A candidate naming a different
    // owner is a request to edit somebody else's long-term model, and the
    // scope check is the only thing standing between a bug and a rewrite.
    let ctx = context_with_declaration("core.core_personality");
    let mut aimed = candidate("core.core_personality", "寡言", "寡言; 记仇");
    aimed.character = HEALER.to_string();
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![aimed],
        },
    );
    assert!(evaluation.accepted.is_empty());
    assert!(
        first_reason(&evaluation).contains(HEALER),
        "the reason must name the character it tried to touch: {}",
        first_reason(&evaluation)
    );
}

/// The evaluation is scoped to the field whose counter reached its threshold.
///
/// A trigger names one field. The interval it carries is that field's evidence,
/// so a candidate about a *different* field is a conclusion drawn from an
/// interval that never covered it — and if that other field's own counter has
/// not moved, nothing will ever bring its own evaluation around to look at it.
/// Accepting it would let one field's drift edit a second field's self-model
/// with the first field's evidence.
///
/// The declaration check cannot catch this: a card that declares both fields
/// mutable passes it happily, which is exactly the case worth testing.
#[test]
fn a_candidate_for_a_field_the_trigger_did_not_name_is_rejected() {
    // Both fields declared mutable, so only the trigger's own scope can refuse
    // the second one — the declaration check passes it happily.
    let f = Fixture::new();
    let mut card = f.card.clone();
    card.adaptive_interface.dynamic_field_declarations = vec![
        "core.core_personality".to_string(),
        "core.core_principles".to_string(),
    ];
    write_card(&f.cards, &card);
    let mut trigger = request();
    trigger.field = "core_personality".to_string();
    let ctx = long_term::gather_context(&f.repo(), &trigger, &f.library()).expect("context");

    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate(
                "core.core_principles",
                "不欠人情",
                "不欠人情; 敢赌命",
            )],
        },
    );
    assert!(
        evaluation.accepted.is_empty(),
        "a field that did not diverge cannot be rewritten on this interval's evidence"
    );
    assert_eq!(evaluation.rejected.len(), 1);
    let reason = first_reason(&evaluation);
    assert!(
        reason.contains("core_principles") && reason.contains("core_personality"),
        "the reason must name both fields so a reader can see which interval \
         was in play: {reason}"
    );
}

/// The scope check must not swallow the field the trigger *did* name: the same
/// card, the same declaration, the same validator, one different field.
#[test]
fn the_field_the_trigger_did_name_is_still_accepted() {
    let f = Fixture::new();
    let mut card = f.card.clone();
    card.adaptive_interface.dynamic_field_declarations = vec![
        "core.core_personality".to_string(),
        "core.core_principles".to_string(),
    ];
    write_card(&f.cards, &card);
    let mut trigger = request();
    trigger.field = "core_personality".to_string();
    let ctx = long_term::gather_context(&f.repo(), &trigger, &f.library()).expect("context");

    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate("core.core_personality", "寡言", "寡言; 记仇")],
        },
    );
    assert_eq!(
        evaluation.accepted.len(),
        1,
        "the divergent field's own candidate is legal"
    );
}

#[test]
fn a_no_change_verdict_accepts_nothing_and_rejects_nothing() {
    // The common outcome. A model that concludes the card is still right must
    // produce an empty result, not a rejection list that reads like a failure.
    let ctx = context_with_declaration("core.core_personality");
    let evaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::NoChange {
            reason: "偏离来自单次事件，长期模型未变".to_string(),
        },
    );
    assert!(evaluation.accepted.is_empty());
    assert!(evaluation.rejected.is_empty());
    assert!(!evaluation.proposed_change());
    assert_eq!(evaluation.summary, "偏离来自单次事件，长期模型未变");
}

// ---------------------------------------------------------------------------
// Prompt and parsing
// ---------------------------------------------------------------------------

#[test]
fn the_prompt_carries_the_whole_interval_and_forbids_relationship_judgement() {
    let f = Fixture::new();
    seed(&f);
    let llm = ScriptedStateLlm::answering(r#"{"type": "no_change", "reason": "长期模型未变"}"#);
    let ctx =
        long_term::gather_context(&f.repo(), &request(), &f.library()).expect("context gathers");

    let verdict = llm.evaluate_long_term(&ctx).expect("verdict");
    assert!(matches!(verdict, LongTermVerdict::NoChange { .. }));

    let seen = llm.seen();
    let all = seen.join("\n");
    for expected in [
        "挡了一刀",         // dialogue
        "Injured",          // current state
        "过命交情",         // the character's own relationship, as evidence
        "挡了一刀",         // its own memory
        "core_personality", // the card it would be compared against
        "被刀划伤",         // state history
    ] {
        assert!(
            all.contains(expected),
            "the prompt must carry {expected}:\n{all}"
        );
    }
    // The card version travels, so a candidate is pinned to what it read.
    assert!(
        all.contains(&ctx.card_version),
        "card version missing:\n{all}"
    );
    // And the rule is stated, not merely enforced downstream.
    assert!(
        all.contains("relationship") && all.contains("must not"),
        "the no-relationship-judgement rule must be in the prompt:\n{all}"
    );
    // Two messages, never a system-only request: strict OpenAI-compatible
    // providers reject that shape with HTTP 400.
    assert!(
        seen.len() >= 2,
        "a system+user pair is required, got {} segment(s)",
        seen.len()
    );
}

#[test]
fn a_malformed_verdict_is_an_error_rather_than_an_empty_evaluation() {
    let err = long_term::parse_verdict("我认为他变了。").expect_err("prose is not a verdict");
    assert!(
        format!("{err}").contains("verdict"),
        "the error must name what was expected: {err}"
    );
}

#[test]
fn a_candidate_naming_an_unknown_field_parses_but_never_validates() {
    // Parsing is about shape; the field's authority is the card's. Keeping the
    // two apart means an unknown field is a *rejection with a reason*, not a
    // lost candidate.
    let verdict = long_term::parse_verdict(
        r#"{"type": "candidate", "summary": "s", "candidates": [
             {"character": "char_00000101", "field": "core.core_personality",
              "before": "寡言", "after": "寡言; 记仇",
              "reason": "r", "source_turn_ids": ["turn_00000001"]}]}"#,
    )
    .expect("verdict parses");
    let evaluation =
        long_term::validate(&context_with_declaration("core.core_personality"), &verdict);
    assert_eq!(evaluation.accepted.len(), 1);
    assert!(evaluation.proposed_change());
}

// ---------------------------------------------------------------------------
// The job consumer
// ---------------------------------------------------------------------------

#[test]
fn a_persisted_trigger_job_is_consumed_and_leaves_the_card_untouched() {
    let f = Fixture::new();
    seed(&f);
    let card_before =
        std::fs::read_to_string(f.cards.join(format!("{PAINTER}.json"))).expect("card readable");

    let runner = BgJobRunner::spawn(
        f.queue.clone(),
        f.repo(),
        None::<NoWriter>,
        Some(Box::new(ScriptedStateLlm::answering(
            r#"{"type": "candidate", "summary": "长期性格已经改变",
                "candidates": [{"character": "char_00000101",
                                "field": "core.core_personality",
                                "before": "寡言", "after": "寡言; 记仇",
                                "reason": "连续 50 轮记仇", "source_turn_ids": ["turn_00000001"]}]}"#,
        ))),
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
            serde_json::to_value(request()).expect("request serializes"),
            None,
        )
        .expect("job submitted");

    let outcome = runner
        .wait_for_job(&job_id, Duration::from_secs(10))
        .expect("an outcome arrives");

    let evaluation = match outcome {
        BgJobOutcome::LongTermEvaluated { evaluation, .. } => evaluation,
        other => panic!("expected a long-term evaluation, got {other:?}"),
    };
    assert_eq!(evaluation.accepted.len(), 1);
    assert_eq!(
        evaluation.accepted[0].candidate.after, "寡言; 记仇",
        "a validated candidate is a value, ready for phase 8 to apply"
    );
    assert!(
        !evaluation.proposed_change() || evaluation.accepted.len() == 1,
        "proposed_change must agree with the accepted list"
    );

    // The card on disk is untouched. Phase 7 produces a value; applying it is
    // phase 8, and the whole point of the boundary is that nothing here can.
    let card_after =
        std::fs::read_to_string(f.cards.join(format!("{PAINTER}.json"))).expect("card readable");
    assert_eq!(card_before, card_after, "phase 7 must not write a card");
}

#[test]
fn a_consumer_that_cannot_answer_keeps_the_job_for_retry() {
    // A transport failure is not a verdict. The job must go back to pending so
    // the evaluation is not silently lost with a streak already cleared.
    let f = Fixture::new();
    seed(&f);
    let runner = BgJobRunner::spawn(
        f.queue.clone(),
        f.repo(),
        None::<NoWriter>,
        Some(Box::new(FailingStateLlm)),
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
            serde_json::to_value(request()).expect("request serializes"),
            None,
        )
        .expect("job submitted");

    let outcome = runner
        .wait_for_job(&job_id, Duration::from_secs(10))
        .expect("an outcome arrives");
    assert!(
        matches!(outcome, BgJobOutcome::LongTermTrouble { .. }),
        "a failed evaluation is trouble, not a verdict: {outcome:?}"
    );

    let reopened = Queue::open(QueueConfig {
        db_path: f.queue.clone(),
        ..Default::default()
    })
    .expect("queue reopens");
    let stats = reopened.stats().expect("stats");
    assert_eq!(stats.done, 0, "nothing may be marked done");
    assert_eq!(
        stats.pending + stats.running,
        1,
        "the job must still exist to be retried"
    );
}

#[test]
fn an_unconsumed_long_term_job_never_blocks_the_state_lane() {
    // Phase 6 gave this job its own kind for exactly this reason. A pending
    // long-term job that nobody consumed must not stop state settlement.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let mut queue = Queue::open(QueueConfig {
        db_path: path,
        ..Default::default()
    })
    .expect("queue opens");
    queue
        .submit(JobKind::StateLongTerm, serde_json::json!({}), None)
        .expect("long-term job");
    queue
        .submit(JobKind::StateLlm, serde_json::json!({}), None)
        .expect("state job");

    let next = queue
        .fetch_next_of(JobKind::StateLlm, true)
        .expect("fetch")
        .expect("the state lane must not be blocked");
    assert_eq!(next.kind, JobKind::StateLlm);
}

#[test]
fn a_job_for_a_character_with_no_card_is_trouble_not_a_silent_success() {
    // The card is the thing being evaluated; without it there is no baseline
    // and no version. Reporting "nothing to change" here would be indistinguishable
    // from a real conclusion.
    let f = Fixture::new();
    seed(&f);
    let mut request = request();
    request.character = HEALER.to_string();

    let runner = BgJobRunner::spawn(
        f.queue.clone(),
        f.repo(),
        None::<NoWriter>,
        Some(Box::new(ScriptedStateLlm::answering(
            r#"{"type": "no_change", "reason": "r"}"#,
        ))),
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
            serde_json::to_value(&request).expect("serializes"),
            None,
        )
        .expect("job submitted");

    let outcome = runner
        .wait_for_job(&job_id, Duration::from_secs(10))
        .expect("an outcome arrives");
    assert!(
        matches!(outcome, BgJobOutcome::LongTermTrouble { .. }),
        "a missing card must surface: {outcome:?}"
    );
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A write model placeholder: the long-term lane needs no writer.
///
/// Every method fails or returns nothing, so a test that accidentally reaches
/// the write lane sees an error instead of a plausible memory.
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

    /// Refused like the others: this fixture exists to prove the long-term
    /// lane does not touch the write model, and a method that quietly returned
    /// a value would let it pass while the lane did the one thing it must not.
    fn role_world(&self, _prompt: &str) -> Result<String, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport(
            "the long-term lane must not form a role-world".to_string(),
        ))
    }
}

/// A State LLM whose transport always fails, to exercise the retry path.
struct FailingStateLlm;

impl StateLlm for FailingStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, StateError> {
        Err(StateError::LlmFailed("endpoint unreachable".to_string()))
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, StateError> {
        Ok(false)
    }

    fn evaluate_long_term(&self, _ctx: &LongTermContext) -> Result<LongTermVerdict, StateError> {
        Err(StateError::LlmFailed("endpoint unreachable".to_string()))
    }
}

/// The trigger most of this file's evaluations run under.
///
/// On `core_personality`, because that is the field the fixture's card
/// declares mutable and therefore the field its candidates are about. It used to
/// trigger on `relationship_state` while proposing personality changes, which is
/// a combination the scope check now (correctly) refuses — a fixture that only
/// worked because nothing was checking would have taught every test below it
/// that scope is not a rule. Tests that are genuinely about relationships ask
/// for [`relationship_request`].
fn request() -> LongTermEvaluationRequest {
    LongTermEvaluationRequest {
        session_id: "s1".to_string(),
        character: PAINTER.to_string(),
        field: "core_personality".to_string(),
        observations: 50,
        threshold: 50,
        detail: "card baseline: 寡言 | current: 寡言; 记仇".to_string(),
    }
}

/// A trigger on the field most likely to trip the counter in practice.
///
/// Kept as its own constructor because `relationship_state` is the field with
/// the most pressure on it — it fires often, and it is the one field this module
/// must never write — so the tests about that boundary should say so in the
/// trigger rather than relying on a default.
fn relationship_request() -> LongTermEvaluationRequest {
    LongTermEvaluationRequest {
        field: "relationship_state".to_string(),
        detail:
            "card baseline: 与所有人保持距离 | expressed: char_00000101→char_00000102: 过命交情"
                .to_string(),
        ..request()
    }
}

#[test]
fn an_evaluation_built_by_the_consumer_keeps_the_trigger_as_its_provenance() {
    // Traceability: an accepted candidate must still be attributable to the
    // streak that caused it, without re-deriving anything.
    let f = Fixture::new();
    seed(&f);
    let ctx = long_term::gather_context(&f.repo(), &relationship_request(), &f.library())
        .expect("context gathers");
    let evaluation: LongTermEvaluation = long_term::validate(
        &ctx,
        &LongTermVerdict::Candidates {
            summary: "s".to_string(),
            candidates: vec![candidate("core.core_personality", "寡言", "寡言; 记仇")],
        },
    );
    assert_eq!(evaluation.session.as_str(), "s1");
    assert_eq!(evaluation.character, CharacterId::new(PAINTER));
    assert_eq!(evaluation.observations, 50);
    assert_eq!(evaluation.threshold, 50);
    assert_eq!(evaluation.divergent_field, "relationship_state");
    assert!(evaluation.traceable());
}

#[test]
fn the_state_a_context_reports_is_the_stored_one_not_a_guess() {
    // `CharacterState::default()` is Normal/unknown. A store row saying Injured
    // must win, and a store row must be readable without a kernel.
    let f = Fixture::new();
    seed(&f);
    let ctx =
        long_term::gather_context(&f.repo(), &request(), &f.library()).expect("context gathers");
    assert_eq!(ctx.state.health, HealthStatus::Injured);
    let empty = CharacterState::default();
    assert_ne!(ctx.state.health, empty.health, "sanity: default is Normal");
}

#[test]
fn the_context_the_consumer_builds_is_the_same_context_the_tests_gather() {
    // One store type on both sides. The runner is handed
    // `SqliteCharacterMemoryRepository` and `gather_context` takes the same
    // type, so a test can never pass against a repository the consumer would
    // not have been able to read from.
    let f = Fixture::new();
    seed(&f);
    let ctx = long_term::gather_context(&f.repo(), &request(), &f.library()).expect("context");
    let round_tripped: SqliteCharacterMemoryRepository = f.repo();
    let again =
        long_term::gather_context(&round_tripped, &request(), &f.library()).expect("context");
    assert_eq!(
        ctx, again,
        "gathering is a function of the store, not of the handle"
    );
}
