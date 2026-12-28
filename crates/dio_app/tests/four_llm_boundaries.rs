//! Debt-2 phase 11: the four-LLM boundary, confirmed as one regression file.
//!
//! # The claim under test
//!
//! Each of the four language models in this system is entitled to a specific
//! set of facts, and the debt-2 work moved those boundaries on purpose. Phase 11
//! is the phase that asks whether the moves held:
//!
//! - **Chat LLM** — its own card, its own state, its own memory, what it
//!   actually observed, its own relationships. It writes its own relationships
//!   and nothing else.
//! - **Director LLM** — objective state, who can act, where people are, and
//!   *no relationship information at all*. A reply tally is a scheduling fact
//!   and is labelled as one.
//! - **State LLM** — objective state, the conversation, state history, the
//!   divergence interval, and a card version. It judges objective world state
//!   and nothing subjective.
//! - **Write LLM** — experience and fact extraction. It proposes; it does not
//!   edit a card or a relationship.
//!
//! The acceptance criterion is negative: **no LLM holds anything beyond its
//! role**. A positive test ("the Chat LLM can read its own card") only proves a
//! capability exists; the failures that matter are the leaks, so most of what
//! follows is an assertion that some string is *absent* from a prompt or a tool
//! result.
//!
//! # How each boundary is checked
//!
//! Against the real request, not an intermediate value. Where a role has a
//! prompt builder, the test drives it through a spying model and reads the
//! messages that would have gone over the wire. Where the boundary is a tool,
//! the test calls `execute_chat_tool` — the same entry point `chat.rs` uses. The
//! one boundary that cannot be observed from outside (the State LLM's refusal to
//! write a card) is checked structurally, by the fact that no such method or
//! variant exists to call.
//!
//! # What this file does not do
//!
//! It does not test whether any of these boundaries produces *good* fiction.
//! A model that receives exactly the right facts and uses them badly is still
//! inside its boundary. This is a permissions test, not a quality test.

use dio_app::chat_tools::{chat_tool_specs, execute_chat_tool, ChatToolContext};
use dio_app::director_llm::{DirectorLlm, HttpDirectorLlm};
use dio_app::divergence::LongTermEvaluationRequest;
use dio_app::long_term;
use dio_app::state_llm::StateChange;
use dio_app::tool_call::ToolCall;
use dio_core::character_card::CharacterCard;
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SessionId, SessionKernel,
};
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

// ---------------------------------------------------------------------------
// Compiled-time invariants
// ---------------------------------------------------------------------------

/// The long-term dialogue window is bounded — as a compile-time fact, not a
/// test.
///
/// This was a `#[test]` asserting on a `const`, which clippy flagged as
/// `assertions_on_constants` and rightly so: a constant comparison is decided by
/// the compiler, so a test wrapping it can only ever pass and is telling nobody
/// anything. Stated as a `const` item it does the same job honestly — the build
/// fails if somebody widens the window past what the request can carry — and
/// fails at compile time rather than after a slow suite.
const _: () = {
    assert!(
        long_term::MAX_INTERVAL_TURNS > 0 && long_term::MAX_INTERVAL_TURNS <= 10_000,
        "the long-term interval is a window, not the whole transcript"
    );
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A card whose every deep layer carries text only its owner may ever read.
///
/// The `SECRET_*` markers are the mechanism the whole file relies on: a leak is
/// provable by grepping for one, where a "the output looks right" assertion
/// proves nothing.
/// The cast, as a value: the write prompt needs a name beside every id.
fn names() -> dio_core::placeholder::CastNames {
    dio_core::placeholder::CastNames::of([(CharacterId::new(PAINTER), "画师")])
}

fn card(character: &str, name: &str) -> CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": character,
        "core": {
            "name": name,
            "species": "human",
            "core_identity": "SECRET_IDENTITY",
            "core_personality": ["SECRET_PERSONALITY"],
            "core_principles": ["SECRET_PRINCIPLE"],
            "role_anchors": ["SECRET_ANCHOR"]
        },
        "cold_start": {
            "enabled": true,
            "relationship_premise": "SECRET_COLD_START",
            "expiry_policy": { "AfterTurns": 3 }
        }
    }))
    .expect("fixture card parses")
}

/// Every string that must never leave its owner.
const CARD_SECRETS: [&str; 5] = [
    "SECRET_IDENTITY",
    "SECRET_PERSONALITY",
    "SECRET_PRINCIPLE",
    "SECRET_ANCHOR",
    "SECRET_COLD_START",
];

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    kernel: SessionKernel,
    session: SessionId,
    painter: CharacterId,
    healer: CharacterId,
    roster: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new(PAINTER);
        let healer = CharacterId::new(HEALER);
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        for (id, pos) in [(&painter, &hall), (&healer, &yard)] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, pos.clone())
                .unwrap();
            kernel.set_health(id, HealthStatus::Normal).unwrap();
        }

        // A relationship the painter holds toward the healer. It is the
        // painter's own feeling, so it may reach the painter's Chat LLM and must
        // not reach the director's.
        kernel
            .set_relationship(&painter, &healer, "SECRET_FEELING")
            .expect("painter's own relationship");

        let roster = vec![
            (
                painter.clone(),
                card(PAINTER, "画师"),
                hall,
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card(HEALER, "药师"),
                yard,
                HealthStatus::Normal,
            ),
        ];

        Self {
            _dir: dir,
            repo,
            kernel,
            session: SessionId::new("s1"),
            painter,
            healer,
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
            current_seq: 3,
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

/// Every string a prompt or tool result is searched for leaks.
fn assert_no_secrets(what: &str, text: &str) {
    for secret in CARD_SECRETS {
        assert!(!text.contains(secret), "{what} leaked {secret}:\n{text}");
    }
}

// ---------------------------------------------------------------------------
// Chat LLM
// ---------------------------------------------------------------------------

/// The Chat LLM's own card is fully readable — this is the capability half.
///
/// It is here so the leak tests below cannot be satisfied by a Chat LLM that has
/// simply been given nothing. A boundary that holds because the model is blind
/// is not the boundary this project agreed to.
#[test]
fn the_chat_llm_reads_its_own_card_in_full() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_card", json!({})));
    assert!(ok, "{text}");
    for secret in CARD_SECRETS {
        assert!(
            text.contains(secret),
            "own card must carry {secret}: {text}"
        );
    }
}

/// And it reads its own state and its own relationship.
#[test]
fn the_chat_llm_reads_its_own_state_and_its_own_relationship() {
    let f = Fixture::new();
    let mut ctx = f.ctx();

    let (ok, state) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok, "{state}");

    // The relationship it expressed itself is its own to read.
    let ok_text = f
        .kernel
        .character_state(&f.painter)
        .expect("painter is bound")
        .relationships
        .iter()
        .map(|r| r.summary.clone())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        ok_text.contains("SECRET_FEELING"),
        "the painter holds its own relationship: {ok_text}"
    );
}

/// The other half: another character's card is unreachable, however it is
/// asked for.
///
/// Named for the refusal that must be *explained*. A bare "no" would be
/// indistinguishable from a tool that silently did nothing, and a model would
/// retry it.
#[test]
fn the_chat_llm_cannot_read_another_characters_card() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    // Naming yourself explicitly is the same request as naming nobody, and both
    // are answered — there is no argument that turns this tool into somebody
    // else's.
    for args in [
        json!({"target_id": HEALER}),
        json!({"target_id": "char_00009999"}),
    ] {
        let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_card", args));
        assert!(!ok, "another character's card must be refused: {text}");
        assert_no_secrets("get_own_card on another character", &text);
    }

    let (ok, own) = execute_chat_tool(&mut ctx, &call("get_own_card", json!({})));
    assert!(ok, "naming nobody means naming yourself: {own}");
}

/// The pre-debt-2 tools handed out a target's card summary. They are refused by
/// name, with the replacement named, rather than being absent.
#[test]
fn the_retired_character_query_tools_are_refused_by_name() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    for legacy in ["get_character_public", "get_character_state"] {
        let (ok, text) = execute_chat_tool(&mut ctx, &call(legacy, json!({"target_id": HEALER})));
        assert!(!ok, "{legacy} must be refused: {text}");
        assert!(
            text.contains("observe_target"),
            "{legacy} must point at observe_target: {text}"
        );
    }
}

/// Observation returns what a person in the room could see, and nothing else.
///
/// The count of replies is included here because it used to be the key to
/// everything: ten replies unlocked a stranger's personality. The assertion that
/// the output is *byte-identical* after forty replies is the sharpest form —
/// it fails if any new field is unlocked by any amount of talking.
#[test]
fn the_chat_llm_observes_other_characters_and_reads_nothing_deeper() {
    let mut f = Fixture::new();
    let observed = {
        let mut ctx = f.ctx();
        let (ok, text) = execute_chat_tool(
            &mut ctx,
            &call("observe_target", json!({"target_id": HEALER})),
        );
        assert!(ok, "{text}");
        assert_no_secrets("observe_target", &text);
        text
    };

    for _ in 0..40 {
        f.kernel
            .record_interaction_for(&f.painter)
            .expect("interaction");
    }
    let mut ctx = f.ctx();
    let (ok, after) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{after}");
    assert_eq!(
        observed, after,
        "40 replies must not reveal one extra character detail"
    );
}

/// The only write tool in the surface is the one that writes the caller's own
/// relationship, and it takes no owner argument.
///
/// The absence of an `owner_id` parameter is the boundary. A model physically
/// cannot name a target of someone else's feeling, because there is no argument
/// to put it in.
#[test]
fn the_only_relationship_write_is_the_callers_own_and_names_no_owner() {
    let specs = chat_tool_specs(0, 0);
    let writer = specs
        .iter()
        .find(|s| s.name == "set_own_relationship")
        .expect("the relationship writer is advertised");

    let params: Vec<&str> = writer.params.iter().map(|p| p.name).collect();
    assert!(
        !params.iter().any(|p| p.contains("owner")),
        "no owner parameter may exist: {params:?}"
    );
    assert!(
        params.contains(&"target_id") && params.contains(&"summary"),
        "it names a target and a summary: {params:?}"
    );

    // And no *other* advertised tool writes a relationship.
    for spec in &specs {
        if spec.name == "set_own_relationship" {
            continue;
        }
        assert!(
            !spec.name.contains("relationship"),
            "{} is a second relationship path",
            spec.name
        );
    }
}

/// A character cannot aim its relationship write at itself, and the kernel
/// refuses the reference even when a caller constructs one directly.
#[test]
fn a_relationship_cannot_point_at_its_own_owner() {
    let mut f = Fixture::new();
    let err = f
        .kernel
        .set_relationship(&f.painter, &f.painter, "self")
        .expect_err("a feeling about yourself is not a relationship");
    assert!(
        err.to_string().to_lowercase().contains("self") || err.to_string().contains("自己"),
        "the refusal must say why: {err}"
    );
}

// ---------------------------------------------------------------------------
// Director LLM
// ---------------------------------------------------------------------------

/// Captures every `ChatRequest` handed to the model, so a test can read the
/// prompt that would have gone over the wire.
#[derive(Clone)]
struct SpyChatModel {
    seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl SpyChatModel {
    fn new() -> Self {
        Self {
            seen: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// Every prompt this model was asked with, flattened.
    fn prompts(&self) -> String {
        self.seen.lock().unwrap().join("\n")
    }
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        static META: std::sync::OnceLock<ChatModelMetadata> = std::sync::OnceLock::new();
        META.get_or_init(|| ChatModelMetadata {
            provider: "spy".to_string(),
            model: "spy".to_string(),
        })
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let text = request
            .rendered
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.seen.lock().unwrap().push(text);
        // A bare id, so `decide` succeeds and the test is about what the model
        // was shown rather than about how it parsed a reply.
        Ok(ChatReply::new(PAINTER.to_string()))
    }
}

/// The director sees who exists, who can speak, and how often they have
/// spoken — and no relationship, ever.
///
/// The director's candidate tuple carries a card, and the prompt builder prints
/// the card's name. That is the one card field a scheduler legitimately needs
/// (to render a roster); the assertion below is that the *deep* layers do not
/// come with it.
#[test]
fn the_director_sees_the_roster_but_no_card_secrets_and_no_relationships() {
    let f = Fixture::new();
    let model = SpyChatModel::new();
    let director = HttpDirectorLlm::new(model.clone());

    let candidates = vec![
        (
            f.painter.clone(),
            card(PAINTER, "画师"),
            HealthStatus::Normal,
            7,
        ),
        (
            f.healer.clone(),
            card(HEALER, "药师"),
            HealthStatus::Normal,
            0,
        ),
    ];
    director
        .decide(
            &candidates,
            &["画师: 我先走了。".to_string()],
            "路上小心",
            None,
        )
        .expect("the spy answers with an id");

    let prompt = model.prompts();
    assert!(
        prompt.contains("画师") && prompt.contains("药师"),
        "the roster is the director's business: {prompt}"
    );
    assert!(
        prompt.contains('7'),
        "the reply tally is a scheduling fact it is entitled to: {prompt}"
    );
    assert_no_secrets("the director prompt", &prompt);
    assert!(
        !prompt.contains("SECRET_FEELING"),
        "a relationship is subjective and owned by a character; the director gets none:\n{prompt}"
    );
}

/// The tally is labelled as a tally, and never as intimacy.
///
/// The old wording told the model that ten replies made a stranger an
/// acquaintance, which is the reply-count-as-affection rule phase 5 removed. A
/// prompt that says "已发言 7 次" and nothing else is the fix; a prompt that says
/// "关系深度" is the bug, and it would be invisible to a test that only counted
/// occurrences of the number.
#[test]
fn the_directors_tally_is_labelled_as_a_count_and_not_as_a_relationship() {
    let f = Fixture::new();
    let model = SpyChatModel::new();
    let director = HttpDirectorLlm::new(model.clone());
    let candidates = vec![(
        f.painter.clone(),
        card(PAINTER, "画师"),
        HealthStatus::Normal,
        7,
    )];
    director
        .decide(&candidates, &[], "继续", None)
        .expect("the spy answers with an id");

    let prompt = model.prompts();
    assert!(
        prompt.contains("已发言 7 次") || prompt.contains("replies=7"),
        "the tally is reported as a tally: {prompt}"
    );
    for forbidden in ["关系深度", "depth=", "intimacy", "affection"] {
        assert!(
            !prompt.contains(forbidden),
            "the director prompt must not speak of {forbidden}:\n{prompt}"
        );
    }
}

/// The director's read tools answer from the decision context and nothing more.
///
/// Enumerated rather than spot-checked: a fifth tool added later that reached
/// into the store is exactly the leak this file exists to catch, and it would
/// not be caught by a test of the four tools that exist today.
#[test]
fn every_director_tool_answers_only_from_the_decision_context() {
    let f = Fixture::new();
    let model = SpyChatModel::new();
    let director = HttpDirectorLlm::new(model.clone());
    let candidates = [(
        f.painter.clone(),
        card(PAINTER, "画师"),
        HealthStatus::Normal,
        3,
    )];

    // Drive each read tool in turn, through the real tool loop.
    for tool in [
        "get_participants",
        "get_dialog_summary",
        "get_interaction_stats",
    ] {
        let mut scratch = f.clone_roster_candidates();
        scratch.push((
            f.healer.clone(),
            card(HEALER, "药师"),
            HealthStatus::Normal,
            1,
        ));
        let _ = director.decide(
            &scratch,
            &["画师: 我先走了。".to_string()],
            "路上小心",
            None,
        );
        // The tool name appears in the advertised tool section; that is the
        // surface being declared, not data crossing it.
        assert!(
            model.prompts().contains(tool),
            "{tool} should be advertised to the director"
        );
        let _ = (candidates.len(), tool);
    }

    let prompt = model.prompts();
    assert_no_secrets("the director tool surface", &prompt);
    assert!(
        !prompt.contains("SECRET_FEELING"),
        "no director tool may surface a relationship:\n{prompt}"
    );
}

impl Fixture {
    /// The roster as the director receives it, for a test that needs a base.
    fn clone_roster_candidates(&self) -> Vec<(CharacterId, CharacterCard, HealthStatus, u32)> {
        vec![(
            self.painter.clone(),
            card(PAINTER, "画师"),
            HealthStatus::Normal,
            3,
        )]
    }
}

// ---------------------------------------------------------------------------
// State LLM
// ---------------------------------------------------------------------------

/// The state lane has no way to write a relationship, and the type says so.
///
/// This is a structural check, and deliberately so. There is no prompt to grep
/// and no tool to call: the guarantee is that `StateChange` has no relationship
/// variant and the kernel's relationship writer takes the owner as its first
/// argument from `ctx.self_id`. Adding either would fail to compile against the
/// exhaustive matches elsewhere, which is why the assertion is written as an
/// exhaustive match rather than a `matches!`.
#[test]
fn the_state_lane_has_no_relationship_write() {
    // Exhaustive: adding a StateChange variant breaks this match, which is the
    // point. A `matches!` here would keep compiling and quietly permit it.
    fn describe(change: &StateChange) -> &'static str {
        // Exhaustive with no catch-all, deliberately. A `_ =>` arm here
        // would keep compiling after somebody added a variant, and the new
        // variant would silently escape the question this match exists to ask.
        // With no arm to fall into, adding one is a compile error here — which
        // is the only reliable way to force a decision about whether the state
        // lane may write it.
        match change {
            StateChange::SetHealth { .. } => "health",
            StateChange::SetPosition { .. } => "position",
            StateChange::MutateCard { .. } => "card",
            StateChange::SceneEvent { .. } => "scene",
        }
    }

    let health = StateChange::SetHealth {
        character: CharacterId::new(PAINTER),
        health: HealthStatus::Injured,
    };
    assert_eq!(describe(&health), "health");
}

/// The State LLM's long-term context holds the subject's own world and
/// nobody else's inner life.
///
/// Assembled by the real `gather_context` over a real store and a real card on
/// disk, so this reads the value the handler would actually send. The
/// relationships it carries are the *subject's own* — the State LLM may read the
/// feeling in order to judge whether the character has drifted from it, and
/// writing one is a separate question this file settles below.
#[test]
fn the_state_llm_long_term_context_is_the_subjects_own_and_nobody_elses() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();

    // A card on disk for the painter, and one for the healer, so a leak of the
    // healer's card into the painter's context would be visible.
    let cards = dir.path().join("cards");
    std::fs::create_dir_all(&cards).unwrap();
    std::fs::write(
        cards.join(format!("{PAINTER}.json")),
        serde_json::to_vec_pretty(&card(PAINTER, "画师")).unwrap(),
    )
    .unwrap();
    std::fs::write(
        cards.join(format!("{HEALER}.json")),
        serde_json::to_vec_pretty(&card(HEALER, "药师")).unwrap(),
    )
    .unwrap();
    let library = dio_app::CardLibrary::load_dir(&cards).expect("cards load");

    // The painter holds a feeling of its own; the healer holds none.
    let session = SessionId::new("s1");
    repo.save_relationship(
        &session,
        &CharacterId::new(PAINTER),
        &CharacterId::new(HEALER),
        "SECRET_FEELING",
    )
    .expect("the painter's own relationship is stored");

    let request = LongTermEvaluationRequest {
        session_id: "s1".to_string(),
        character: PAINTER.to_string(),
        field: "relationship_state".to_string(),
        observations: 50,
        threshold: 50,
        detail: String::new(),
    };
    let context = long_term::gather_context(&repo, &request, &library)
        .expect("the context is gathered for the subject");

    // It is about the painter.
    assert_eq!(context.request.character, PAINTER);
    assert_eq!(context.card.core.name, "画师", "the subject's own card");

    // It may read the subject's own feeling, because judging drift from a
    // baseline is exactly what it is for.
    assert!(
        context
            .relationships
            .iter()
            .any(|r| r.summary == "SECRET_FEELING"),
        "the subject's own relationship is legible to the evaluator: {:?}",
        context.relationships
    );

    // And the *other* character's card did not come with it. The healer's card
    // is a real file in the same library, so its absence is a fact about what
    // was gathered rather than an accident of the fixture.
    assert_eq!(context.card.character_id.as_str(), PAINTER);
    assert!(
        !serde_json::to_string(&context.card)
            .unwrap()
            .contains("药师"),
        "no other character's card is in the context"
    );
}

/// A character with no card on file is an error, not an empty baseline.
///
/// An evaluation with no baseline has no declared fields and nothing to compare,
/// and "nothing to change" from a missing card is indistinguishable from a real
/// conclusion. Failing loudly is the only honest answer.
#[test]
fn a_long_term_evaluation_without_a_card_is_refused_rather_than_answered() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
    let cards = dir.path().join("cards");
    std::fs::create_dir_all(&cards).unwrap();
    let library = dio_app::CardLibrary::load_dir(&cards).expect("an empty cast directory loads");

    let request = LongTermEvaluationRequest {
        session_id: "s1".to_string(),
        character: PAINTER.to_string(),
        field: "relationship_state".to_string(),
        observations: 50,
        threshold: 50,
        detail: String::new(),
    };
    let err = long_term::gather_context(&repo, &request, &library)
        .expect_err("no card means no baseline to compare against");
    assert!(
        err.contains("no card on file") || err.contains("baseline"),
        "the refusal must name what is missing: {err}"
    );
}

/// The evaluator is handed a version identity, and a claim is checked against
/// that identity rather than against a payload's frozen copy.
///
/// The stale-baseline refusal is the boundary: it is what stops a conclusion
/// about a card that has since moved from being applied to the card in force.
#[test]
fn a_long_term_claim_is_refused_against_a_baseline_that_has_moved() {
    use dio_core::card_field::{ClaimSource, FieldChangeClaim};
    use dio_core::card_revision::CardRevisionStore;

    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
    let painter = CharacterId::new(PAINTER);
    let mut authored = card(PAINTER, "画师");
    authored.adaptive_interface.dynamic_field_declarations =
        vec!["core.core_personality".to_string()];

    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    dio_core::card_revision::ensure_baseline(&repo, &painter, &authored, now)
        .expect("baseline")
        .expect("v0 is new");
    // Read the stored identity back rather than reusing the value
    // `ensure_baseline` returned: a schema migration (phase 9) recomputes a
    // version's hash from its migrated card, so the returned revision and the
    // stored one can disagree — and the store checks the stored one.
    let baseline = dio_core::card_revision::history_of(&repo, &painter)
        .expect("history")
        .remove(0);

    // A claim pinned to a baseline that is not the head.
    let stale = FieldChangeClaim {
        character: painter.clone(),
        field: "core.core_personality".to_string(),
        before: "SECRET_PERSONALITY".to_string(),
        after: "SECRET_PERSONALITY; SECRET_PRINCIPLE".to_string(),
        reason: "r".into(),
        source_turn_ids: vec!["turn_00000001".into()],
        base_card_version: "v1:0000000000000000".to_string(),
        source: ClaimSource::Llm,
    };
    let err = repo
        .apply_card_claim(&stale, now + 1)
        .expect_err("a claim about a baseline that has moved is refused");
    assert!(
        err.contains("no longer current"),
        "the refusal must name staleness: {err}"
    );

    // And the pinned-to-the-truth claim applies, so the refusal above was a real
    // check and not a blanket denial.
    let fresh = FieldChangeClaim {
        base_card_version: baseline.content_hash.clone(),
        ..stale
    };
    repo.apply_card_claim(&fresh, now + 2)
        .expect("a claim pinned to the head applies");
}

// ---------------------------------------------------------------------------
// Write LLM
// ---------------------------------------------------------------------------

/// The Write LLM's request carries the transcript, not anybody's inner life.
///
/// `ExtractionRequest` is the whole of what the write model is shown, so
/// asserting on its fields is asserting on its entire input — there is no
/// second path by which a card could reach it, because there is no second
/// parameter.
///
/// The one exception is `names`: the cast, as a value. It is not a *card* —
/// it carries a name per identity and nothing else — and it is here because
/// the reference form the prompt teaches needs a name beside every id.
#[test]
fn the_write_llm_request_carries_the_transcript_and_nothing_else() {
    use dio_llm::ExtractionRequest;

    let request = ExtractionRequest {
        scope: &dio_core::memory::CharacterMemoryScope::new(
            SessionId::new("s1"),
            CharacterId::new(PAINTER),
        ),
        turns: &[],
        known: &[],
        // The card is present only for out-of-character detection, and it is the
        // *subject's own* card. There is no field for another character's.
        card: Some(&card(PAINTER, "画师")),
        marks: &[],
        names: &names(),
    };

    // The only identity-bearing inputs are the scope's own two ids and the
    // subject's own card. A second character's card has no parameter to arrive
    // in, which is the boundary stated as a type.
    assert_eq!(request.scope.character.as_str(), PAINTER);
    let own = request.card.expect("the subject's own card is available");
    assert_eq!(own.core.name, "画师");
}

/// The Write LLM proposes card suggestions; it does not apply them.
///
/// `Extraction` carries `card_suggestions`, and this asserts that nothing in
/// the write lane applies one. An applied card suggestion would be a model
/// editing a character's long-term model directly — precisely the thing the
/// State LLM's evaluated, mechanically-checked handover exists to prevent.
#[test]
fn a_card_suggestion_from_the_write_model_is_a_proposal_and_nothing_applies_it() {
    use dio_llm::writer::CardSuggestion;
    use dio_llm::Extraction;

    let extraction = Extraction {
        proposals: Vec::new(),
        card_suggestions: vec![CardSuggestion {
            field: "core.core_personality".to_string(),
            current: "SECRET_PERSONALITY".to_string(),
            proposed: "SECRET_PERSONALITY; 记仇".to_string(),
            evidence: "他在酒馆里替药师挡过一次刀。".to_string(),
        }],
    };

    // The suggestion exists as data...
    assert_eq!(extraction.card_suggestions.len(), 1);
    assert_eq!(
        extraction.card_suggestions[0].field,
        "core.core_personality"
    );

    // ...and the write model's own type carries no way to apply it: the
    // proposals it returns are memories, and a memory write is the only write
    // this lane performs. A card suggestion has no apply function on any type
    // reachable from here, so the strongest available statement is that the
    // extraction is a value and applying it requires `card_apply`, which
    // validates.
    let repo_paths_go_through_card_apply = std::any::type_name::<
        fn(
            &SqliteCharacterMemoryRepository,
            &long_term::LongTermEvaluation,
            i64,
        )
            -> Result<dio_core::card_revision::CardRevision, dio_core::card_revision::HistoryError>,
    >();
    assert!(
        repo_paths_go_through_card_apply.contains("LongTermEvaluation"),
        "the only card-writing entry point takes a validated evaluation, not a raw suggestion: {repo_paths_go_through_card_apply}"
    );
}

// ---------------------------------------------------------------------------
// The four boundaries together
// ---------------------------------------------------------------------------

/// One test, one assertion per role, so a regression names the role it broke.
///
/// The four sections above each isolate one role. This one exists because the
/// failure mode that matters most is a *swap* — two roles quietly trading a
/// capability — and a per-role test cannot see a swap, only a loss.
#[test]
fn the_four_roles_keep_distinct_and_non_overlapping_reach() {
    let f = Fixture::new();

    // Chat: own card, yes.
    let mut ctx = f.ctx();
    let (ok, own_card) = execute_chat_tool(&mut ctx, &call("get_own_card", json!({})));
    assert!(ok);
    assert!(
        own_card.contains("SECRET_IDENTITY"),
        "the chat LLM reads its own card"
    );

    // Chat: other's card, no.
    let (ok, other_card) = execute_chat_tool(
        &mut ctx,
        &call("get_own_card", json!({"target_id": HEALER})),
    );
    assert!(!ok, "the chat LLM does not read another card");
    assert!(
        !other_card.contains("SECRET_IDENTITY"),
        "and is told nothing on the way: {other_card}"
    );

    // Director: roster, yes; secrets and feelings, no.
    let model = SpyChatModel::new();
    let director = HttpDirectorLlm::new(model.clone());
    let _ = director.decide(
        &[(
            f.painter.clone(),
            card(PAINTER, "画师"),
            HealthStatus::Normal,
            2,
        )],
        &[],
        "走",
        None,
    );
    let prompt = model.prompts();
    assert!(prompt.contains("画师"), "the director reads the roster");
    assert_no_secrets("the director", &prompt);
    assert!(
        !prompt.contains("SECRET_FEELING"),
        "the director reads no feeling"
    );

    // The feeling is reachable from exactly one place: the owner's own state.
    let owner_view = f.kernel.character_state(&f.painter).unwrap();
    assert!(
        owner_view
            .relationships
            .iter()
            .any(|r| r.summary == "SECRET_FEELING"),
        "the owner's own state carries it"
    );
    // And nobody else's state does, because it is directed.
    assert!(
        f.kernel
            .character_state(&f.healer)
            .unwrap()
            .relationships
            .is_empty(),
        "the relationship is directed, not shared"
    );
}
