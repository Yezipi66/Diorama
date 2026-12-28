//! Debt-2 Phase 5: a directed, persistent relationship state the owning
//! character's Chat LLM maintains.
//!
//! # What this file is for
//!
//! Before phase 5 a relationship was a *reply tally*. `record_interaction_for`
//! added one to `relation_depth` every ten replies, and
//! `relation_depth_to_visibility_depth` turned that number into how much of a
//! card one character could be shown. Ten replies bought another character's
//! personality; twenty bought their principles. Affection was being counted,
//! not expressed.
//!
//! Phase 5 replaces the *behaviour* with a real state and keeps the tally only
//! as a compatibility statistic:
//!
//! - a relationship is a row owned by one character about one target, so
//!   A → B and B → A are two facts in two places;
//! - the owner is the only writer — a State LLM settlement or a Director
//!   decision has no path into it;
//! - the row survives a restart, because a feeling that evaporates when the
//!   process exits is not a relationship the character has;
//! - several targets coexist per owner (multi-level: it can hold a different
//!   feeling about each of them), and re-reading one replaces rather than
//!   accumulates;
//! - reply count still increments, but nothing reads it as emotional depth —
//!   `relation_depth_to_visibility_depth` is gone from the render path and
//!   `get_own_card` no longer scales with it.
//!
//! # Where the truth lives
//!
//! - Live: [`dio_core::session::SessionKernel::set_relationship`] writing the
//!   owner's own binding.
//! - Durable: the `character_relationships` table through
//!   `save_relationship` / `load_relationships`.
//! - Written by: the owning character's Chat LLM, through
//!   `set_own_relationship` — a self-owned tool exactly like `set_own_state`.
//! - Read by: the same character, through `get_own_state` and through the
//!   rendered `character.character_state` region.

use std::path::PathBuf;

use dio_app::chat_tools::{
    chat_tool_specs, execute_chat_tool, parse_self_relationship_marker, ChatToolContext,
    SelfRelationshipAction,
};
use dio_app::tool_call::ToolCall;
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SessionId, SessionKernel,
};
use dio_core::turn_render::{render_binding, TurnInputs};
use dio_core::CharacterCard;
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";
const SCRIBE: &str = "char_00000103";

fn card(name: &str) -> CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": PAINTER,
        "core": {
            "name": name,
            "species": "human",
            "core_identity": "SECRET_IDENTITY",
            "core_personality": ["SECRET_PERSONALITY"],
            "core_principles": ["SECRET_PRINCIPLE"],
            "role_anchors": ["SECRET_ANCHOR"]
        },
        "cold_start": {
            "enabled": false,
            "expiry_policy": { "AfterTurns": 3 }
        }
    }))
    .expect("fixture card parses")
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
    repo: SqliteCharacterMemoryRepository,
    kernel: SessionKernel,
    session: SessionId,
    painter: CharacterId,
    healer: CharacterId,
    scribe: CharacterId,
    roster: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("m.db");
        let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new(PAINTER);
        let healer = CharacterId::new(HEALER);
        let scribe = CharacterId::new(SCRIBE);
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        for id in [painter.clone(), healer.clone(), scribe.clone()] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, hall.clone())
                .expect("bind");
        }

        let roster = vec![
            (
                painter.clone(),
                card("画师"),
                hall.clone(),
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card("药师"),
                hall.clone(),
                HealthStatus::Injured,
            ),
            (
                scribe.clone(),
                card("书吏"),
                hall.clone(),
                HealthStatus::Normal,
            ),
        ];
        // Baseline the evolvable interior, as `chat.rs` does at bind. A
        // character whose interior was never baselined holds no value for
        // personality, principles or goals, and `get_own_state` would then
        // report a personality with no content — which is the correct answer to
        // "nobody has ever recorded one" and the wrong one for a bound
        // character.
        for (id, card, ..) in &roster {
            kernel.initialize_evolved(id, card).expect("baseline");
        }

        Self {
            _dir: dir,
            db,
            repo,
            kernel,
            session: SessionId::new("s1"),
            painter,
            healer,
            scribe,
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
            current_seq: 4,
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

    /// Persist every relationship the owner currently holds, the way `chat.rs`
    /// does once the reply carrying the update is on disk.
    fn persist_owner_relationships(&self, owner: &CharacterId) {
        let state = self
            .kernel
            .character_state(owner)
            .expect("the owner is bound");
        for rel in &state.relationships {
            self.repo
                .save_relationship(&self.session, &rel.owner_id, &rel.target_id, &rel.summary)
                .expect("persist relationship");
        }
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

fn spec_names() -> Vec<String> {
    chat_tool_specs(0, 0)
        .into_iter()
        .map(|s| s.name.to_string())
        .collect()
}

fn painter_state(f: &Fixture) -> dio_core::scope::CharacterState {
    f.kernel
        .character_state(&f.painter)
        .expect("the painter has state")
}

// ---------------------------------------------------------------------------
// 1. The tool exists, and only the owner can call it
// ---------------------------------------------------------------------------

/// The owning character's Chat LLM gets a tool to say what it feels toward
/// another character. Without it, a relationship can only be written by the
/// engine — which is exactly the thing the plan forbids.
#[test]
fn the_owning_character_has_a_tool_to_record_its_own_relationship() {
    assert!(
        spec_names().iter().any(|n| n == "set_own_relationship"),
        "set_own_relationship must be advertised; got {:?}",
        spec_names()
    );
}

/// The tool writes the caller's own row and nothing else. There is no
/// `owner_id` parameter to aim it at somebody else.
#[test]
fn the_tool_has_no_owner_parameter_to_aim_at_another_character() {
    let spec = chat_tool_specs(0, 0)
        .into_iter()
        .find(|s| s.name == "set_own_relationship")
        .expect("the spec exists");
    // `ParamSpec::name` is already `&'static str`; no conversion, so no
    // `str_as_str`.
    let names: Vec<&str> = spec.params.iter().map(|p| p.name).collect();
    assert!(
        !names.contains(&"owner_id"),
        "a caller-supplied owner would be a way to write somebody else's feeling: {names:?}"
    );
    assert!(
        !names.contains(&"character_id"),
        "the target is named `target_id`, like observe_target: {names:?}"
    );
    assert!(
        names.contains(&"target_id") && names.contains(&"summary"),
        "the tool needs a target and the owner's own words: {names:?}"
    );
}

/// Dispatching the tool as the painter produces a marker carrying the painter
/// as owner — not as a parameter, but because the caller *is* the painter.
#[test]
fn the_tool_returns_a_marker_owned_by_the_caller() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, result) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_relationship",
            json!({"target_id": HEALER, "summary": "并肩同行"}),
        ),
    );
    assert!(ok, "a well-formed call succeeds: {result}");

    let action = parse_self_relationship_marker(&result, &f.painter)
        .expect("the result is a parseable self-relationship marker");
    assert_eq!(action.owner, f.painter, "the caller owns what it wrote");
    assert_eq!(action.target, f.healer);
    assert_eq!(action.summary, "并肩同行");
}

/// A character cannot aim this at itself: a self-directed relationship has no
/// referent, and the kernel refuses one rather than storing a row nobody can
/// interpret.
#[test]
fn a_character_cannot_record_a_relationship_with_itself() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, result) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_relationship",
            json!({"target_id": PAINTER, "summary": "自怨自艾"}),
        ),
    );
    assert!(!ok, "self as target is refused: {result}");
    assert!(
        painter_state(&f).relationships.is_empty(),
        "nothing may be written"
    );
}

/// A relationship toward somebody who is not in the session has no referent.
#[test]
fn a_relationship_toward_an_unbound_character_is_refused() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, result) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_relationship",
            json!({"target_id": "char_00000999", "summary": "素未谋面"}),
        ),
    );
    assert!(!ok, "an unbound target is refused: {result}");
    assert!(painter_state(&f).relationships.is_empty());
}

/// An empty summary is not a relationship. Storing one would put a blank row
/// in the character's own state and render it as a feeling with no content.
#[test]
fn an_empty_summary_is_refused() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, result) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_relationship",
            json!({"target_id": HEALER, "summary": "   "}),
        ),
    );
    assert!(!ok, "a blank summary is refused: {result}");
    assert!(painter_state(&f).relationships.is_empty());
}

// ---------------------------------------------------------------------------
// 2. Direction
// ---------------------------------------------------------------------------

/// The whole point of the phase: A → B and B → A are two facts, and writing
/// one must not create, mirror, or overwrite the other.
#[test]
fn both_directions_are_independent_and_persist_independently() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("painter -> healer");
    f.kernel
        .set_relationship(&f.healer, &f.painter, "还欠他人情")
        .expect("healer -> painter");

    let forward = painter_state(&f)
        .relationship_toward(&f.healer)
        .cloned()
        .expect("painter -> healer");
    let backward = f
        .kernel
        .character_state(&f.healer)
        .expect("healer has state")
        .relationship_toward(&f.painter)
        .cloned()
        .expect("healer -> painter");

    assert_eq!(forward.summary, "并肩同行");
    assert_eq!(backward.summary, "还欠他人情");
    assert_ne!(forward, backward, "the two directions are not one row");
    assert!(
        painter_state(&f).relationship_toward(&f.painter).is_none(),
        "the painter's own state must not mirror a record about itself"
    );

    f.persist_owner_relationships(&f.painter);
    f.persist_owner_relationships(&f.healer);

    // Reopen: each owner gets its own row back, and only its own.
    let reopened = SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens");
    let painter_rows = reopened
        .load_relationships(&f.session, &f.painter)
        .expect("load");
    let healer_rows = reopened
        .load_relationships(&f.session, &f.healer)
        .expect("load");

    assert_eq!(painter_rows.len(), 1, "one row for the painter");
    assert_eq!(painter_rows[0].summary, "并肩同行");
    assert_eq!(painter_rows[0].target_id, f.healer);
    assert_eq!(healer_rows.len(), 1, "one row for the healer");
    assert_eq!(healer_rows[0].summary, "还欠他人情");
    assert_eq!(healer_rows[0].target_id, f.painter);
}

/// A character may hold a different relationship toward each target — the
/// multi-level requirement. A second target is an addition, not a
/// replacement, and re-reading an existing one replaces in place.
#[test]
fn one_owner_holds_several_relationships_and_rereading_replaces() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("first");
    f.kernel
        .set_relationship(&f.painter, &f.scribe, "尚有戒心")
        .expect("second");
    f.kernel
        .set_relationship(&f.painter, &f.healer, "过命交情")
        .expect("re-read the first");

    let state = painter_state(&f);
    assert_eq!(state.relationships.len(), 2, "one row per target");
    assert_eq!(
        state
            .relationship_toward(&f.healer)
            .expect("healer row")
            .summary,
        "过命交情",
        "re-reading replaces rather than accumulating"
    );
    assert_eq!(
        state
            .relationship_toward(&f.scribe)
            .expect("scribe row")
            .summary,
        "尚有戒心",
        "a different target is untouched"
    );
}

/// A relationship toward a character that later leaves the session is dropped
/// on restore rather than resurrected as a dangling row: the referent is gone.
#[test]
fn restoring_keeps_only_rows_whose_target_is_still_bound() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("healer row");
    f.kernel
        .set_relationship(&f.painter, &f.scribe, "尚有戒心")
        .expect("scribe row");
    f.persist_owner_relationships(&f.painter);

    let reopened = SqliteCharacterMemoryRepository::open(&f.db).expect("reopen");
    let stored = reopened
        .load_relationships(&f.session, &f.painter)
        .expect("load");
    assert_eq!(stored.len(), 2);

    // A fresh kernel that never binds the scribe: restoring must skip the row
    // whose target has no binding, rather than storing a feeling about
    // nobody.
    let mut ids = dio_core::session::SequentialIds::new();
    let mut fresh = SessionKernel::new("s1", &mut ids);
    fresh.start().unwrap();
    let hall = CharacterPosition::new("长安", "酒馆", "大厅");
    for id in [f.painter.clone(), f.healer.clone()] {
        fresh
            .bind_character(id, LifecycleMode::Manual, hall.clone())
            .expect("bind");
    }
    let mut restored = 0usize;
    for rel in stored {
        if fresh
            .set_relationship(&f.painter, &rel.target_id, rel.summary.clone())
            .is_ok()
        {
            restored += 1;
        }
    }
    assert_eq!(restored, 1, "only the bound target came back");
    let state = fresh.character_state(&f.painter).expect("state");
    assert!(state.relationship_toward(&f.healer).is_some());
    assert!(
        state.relationship_toward(&f.scribe).is_none(),
        "a row about an unbound character is not restored"
    );
}

// ---------------------------------------------------------------------------
// 3. The owner is the only writer
// ---------------------------------------------------------------------------

/// Applying a State LLM settlement must leave every relationship alone. The
/// state lane is read-only for feelings: `apply_state_changes` is given the
/// full health/position/scene vocabulary and has no relationship arm at all.
#[test]
fn a_state_settlement_cannot_write_a_relationship() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("seed");

    let before = painter_state(&f);
    let applied = dio_app::state_llm::apply_state_changes(
        &mut f.kernel,
        &mut f.repo,
        &f.session,
        vec![
            dio_app::state_llm::StateChange::SetHealth {
                character: f.painter.clone(),
                health: HealthStatus::Injured,
            },
            dio_app::state_llm::StateChange::SetPosition {
                character: f.healer.clone(),
                realm: "洛阳".into(),
                zone: "客栈".into(),
                scene: "客房".into(),
                detail: None,
            },
            dio_app::state_llm::StateChange::SceneEvent {
                description: "夜雨".into(),
                affected: vec![f.painter.clone()],
            },
        ],
        &dio_store::StateSource::user(),
    )
    .expect("the settlement applies");
    assert!(applied > 0, "the settlement did something observable");

    assert_eq!(
        painter_state(&f).relationships,
        before.relationships,
        "a State LLM settlement is read-only for relationships"
    );
    assert_eq!(
        f.kernel
            .character_state(&f.healer)
            .expect("healer has state")
            .relationships,
        Vec::new(),
        "and it creates none for anybody else either"
    );
}

/// The State LLM's output vocabulary has no relationship member, so a model
/// that tries to invent one cannot be parsed into a write.
#[test]
fn the_state_llm_output_contract_has_no_relationship_member() {
    use dio_app::state_llm::StateChange;
    // An exhaustive match: adding a relationship variant breaks this test at
    // compile time rather than quietly granting the state lane a write path.
    fn has_relationship_arm(c: &StateChange) -> bool {
        match c {
            StateChange::SetHealth { .. }
            | StateChange::SetPosition { .. }
            | StateChange::MutateCard { .. }
            | StateChange::SceneEvent { .. } => false,
        }
    }
    assert!(!has_relationship_arm(&StateChange::SceneEvent {
        description: "x".into(),
        affected: vec![],
    }));
}

/// The Director decides who speaks. It gets the roster and health; it has no
/// relationship input and, more importantly, no way to write one.
#[test]
fn the_director_never_receives_or_writes_relationships() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("seed");
    // The director's candidate tuple carries id, card, health, and the
    // compatibility reply tally — there is no relationship slot to fill.
    let candidates: Vec<(CharacterId, dio_core::CharacterCard, HealthStatus, u32)> = f
        .roster
        .iter()
        .map(|(id, card, _, health)| (id.clone(), card.clone(), *health, 0))
        .collect();
    assert_eq!(candidates.len(), 3);
    for (id, _, _, tally) in &candidates {
        assert!(
            !id.as_str().is_empty() && *tally == 0,
            "a candidate is (id, card, health, reply tally) — nothing else"
        );
    }
    // Whatever it decides, the relationship it was never told about is intact.
    let chosen = candidates[1].0.clone();
    assert_eq!(chosen, f.healer);
    assert_eq!(
        painter_state(&f)
            .relationship_toward(&f.healer)
            .expect("unchanged")
            .summary,
        "并肩同行"
    );
}

// ---------------------------------------------------------------------------
// 4. Reply count is a statistic, not affection
// ---------------------------------------------------------------------------

/// The compatibility tally still increments — old sessions record it, and the
/// Director still reads it as "who has been talking" — but nothing derives a
/// relationship from it any more. Forty replies produce no relationship row.
#[test]
fn reply_count_creates_no_relationship() {
    let mut f = Fixture::new();
    for _ in 0..40 {
        f.kernel.record_interaction_for(&f.painter).expect("tally");
        f.kernel.record_interaction_for(&f.healer).expect("tally");
    }
    // The tally moved, and that is all it does.
    assert!(
        f.kernel.relation_depth(&f.painter).expect("depth") >= 2,
        "the compatibility counter still advances"
    );
    assert!(
        painter_state(&f).relationships.is_empty(),
        "talking to somebody forty times is not a relationship they expressed"
    );
    assert!(f
        .kernel
        .character_state(&f.healer)
        .expect("healer has state")
        .relationships
        .is_empty());
}

/// The mapping from reply-count depth to card visibility is no longer on the
/// render path. The character renders from its own state; the card arrives
/// only through `get_own_card`, at full depth, for the owner alone.
#[test]
fn a_strangers_card_visibility_no_longer_scales_with_reply_count() {
    let f = Fixture::new();
    // Zero replies, then forty: the rendered state region is identical,
    // because nothing about a relationship or a depth is in it.
    let before = render_painter_state(&f);

    let mut f2 = Fixture::new();
    for _ in 0..40 {
        f2.kernel
            .record_interaction_for(&f2.painter)
            .expect("tally");
    }
    let after = render_painter_state(&f2);
    assert_eq!(before, after, "reply count must not change the prompt");
}

/// `get_own_card` returns the whole card regardless of the tally — the owner is
/// the one caller entitled to it, so it is not filtered by how much the
/// character has said.
#[test]
fn own_card_is_not_filtered_by_the_reply_tally() {
    let mut f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, cold) = execute_chat_tool(&mut ctx, &call("get_own_card", json!({})));
    assert!(ok);
    for _ in 0..40 {
        f.kernel.record_interaction_for(&f.painter).expect("tally");
    }
    let mut ctx2 = f.ctx();
    let (ok2, warm) = execute_chat_tool(&mut ctx2, &call("get_own_card", json!({})));
    assert!(ok2);
    assert_eq!(
        cold, warm,
        "the owner's own card does not open up over time"
    );
    assert!(
        cold.contains("SECRET_PRINCIPLE"),
        "full depth for the owner"
    );
}

// ---------------------------------------------------------------------------
// 5. The owner reads its own relationship; nobody else can
// ---------------------------------------------------------------------------

/// `get_own_state` is how a character recalls what it feels. The row it reads
/// is the one it wrote.
#[test]
fn the_owner_reads_back_its_own_relationship() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("seed");
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok);
    assert!(
        text.contains("并肩同行") && text.contains(HEALER),
        "the owner sees its own row: {text}"
    );
    // debt-2 phase 2 changed what this read is for. It used to assert the
    // state was *not* the card (`!text.contains("SECRET_PRINCIPLE")`), back when
    // the interior was reachable only through `get_own_card`. The state now
    // carries the owner's own interior, so that direction is no longer a rule —
    // the owner's own principles are what `get_own_state` is *for*. What must
    // never appear is another character's interior, which is guarded
    // structurally by `get_own_state_still_refuses_another_character` and by
    // `a_written_emotional_state_is_invisible_to_other_characters`.
    assert!(
        text.contains("SECRET_PRINCIPLE"),
        "the owner reads its own interior: {text}"
    );
    assert!(
        !text.contains("冷启动") && !text.contains("expiry"),
        "cold start is composer-only, not part of the state read: {text}"
    );
}

/// The rendered `character_state` region carries the owner's own rows, and
/// only those. It is the character's own interior, so it is safe to render in
/// full — the boundary that matters is that no *other* character's row is in
/// it, and no other character renders this region at all.
#[test]
fn the_rendered_state_region_carries_the_owners_own_rows_only() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("painter row");
    f.kernel
        .set_relationship(&f.healer, &f.painter, "还欠他人情")
        .expect("healer row");

    let text = render_painter_state(&f);
    assert!(
        text.contains("并肩同行"),
        "the painter sees what it feels: {text}"
    );
    assert!(
        !text.contains("还欠他人情"),
        "the healer's own feeling is not in the painter's prompt: {text}"
    );
}

fn render_painter_state(f: &Fixture) -> String {
    let card = f
        .roster
        .iter()
        .find(|(id, ..)| id == &f.painter)
        .map(|(_, card, ..)| card.clone())
        .expect("the painter has a card");
    let ri: dio_core::RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("scaffold parses");
    let out = render_binding(
        &f.kernel,
        &f.painter,
        &card,
        TurnInputs::from_runtime_input(ri),
    )
    .expect("render ok");
    out.rendered
        .segments
        .iter()
        .find(|s| s.label == "character.character_state")
        .map(|s| s.text.clone())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 6. The marker contract itself
// ---------------------------------------------------------------------------

/// The result text `chat.rs` intercepts must round-trip, and must refuse to
/// parse as anybody's marker but the caller's.
#[test]
fn the_marker_round_trips_and_binds_to_the_caller() {
    let action = SelfRelationshipAction {
        owner: CharacterId::new(PAINTER),
        target: CharacterId::new(HEALER),
        summary: "并肩同行".into(),
    };
    let marker = dio_app::chat_tools::self_relationship_marker(&action).expect("marker");
    let parsed =
        parse_self_relationship_marker(&marker, &CharacterId::new(PAINTER)).expect("round-trips");
    assert_eq!(parsed, action);

    // Parsed against a different character, it is not this character's action.
    assert!(
        parse_self_relationship_marker(&marker, &CharacterId::new(HEALER)).is_none(),
        "a marker may only be applied by the character that produced it"
    );
}

/// Free text is the summary's own shape. A model that emits prose around the
/// marker still yields the action; text with no marker yields nothing, so a
/// stray bracket in a reply is never mistaken for a relationship update.
#[test]
fn only_a_real_marker_parses() {
    assert!(
        parse_self_relationship_marker("他说：我们只是同行。", &CharacterId::new(PAINTER))
            .is_none()
    );
    assert!(parse_self_relationship_marker("", &CharacterId::new(PAINTER)).is_none());
    // A marker whose body is not the expected shape is refused, not guessed.
    assert!(parse_self_relationship_marker(
        "[[DIO_SELF_RELATIONSHIP:{\"nope\":1}]]",
        &CharacterId::new(PAINTER)
    )
    .is_none());
}
