//! Debt-2 Phase 1: the character-card / character-state boundary, locked.
//!
//! # What this file is for
//!
//! Three rules were true only in prose before debt 2:
//!
//! 1. A character may read **its own** card and **its own** state.
//! 2. A character may only **observe** another character — never read that
//!    character's card, and never learn anything that is not externally
//!    observable.
//! 3. A character card is the character's **own long-term model**. Current state
//!    never writes back into it.
//!
//! The sharpest of these is rule 2. The pre-debt-2 tool surface
//! (`get_character_public` / `get_character_state`) handed out the target's
//! card summary at a "visibility depth", and that depth was raised by *counting
//! replies* — so ten replies unlocked another character's personality and twenty
//! unlocked their principles. `reply_count_never_widens_what_a_character_can_observe`
//! below is the regression that kills that.
//!
//! # Where the truth lives
//!
//! * Tools: [`dio_app::chat_tools`] — driven here through `execute_chat_tool`,
//!   the same entry point `chat.rs` uses.
//! * State structure: [`dio_core::scope::CharacterState`] — a real struct, not
//!   a placeholder.
//! * Unified state source: [`dio_core::session::SessionKernel`] (live) and the
//!   `character_states` table (across restart).
//!
//! Not covered here (later debt-2 phases): the composer rendering the state
//! region, card auto-injection into the base prompt, deviation counting, and the
//! card version chain.

use std::path::PathBuf;

use dio_app::chat_tools::{chat_tool_specs, execute_chat_tool, ChatToolContext};
use dio_app::tool_call::ToolCall;
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SessionId, SessionKernel,
};
use dio_core::turn_render::{render_binding, TurnInputs};
use dio_core::CharacterCard;
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

/// The surrounding scopes for a render: system / world / user, never the
/// character slot (B5b fills that from the kernel).
const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

/// A card whose deep layers carry text no other character may ever read.
fn card(name: &str, species: &str) -> CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": PAINTER,
        "core": {
            "name": name,
            "species": species,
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

/// Every `SECRET_*` string that must never leave its owner.
const CARD_SECRETS: [&str; 5] = [
    "SECRET_IDENTITY",
    "SECRET_PERSONALITY",
    "SECRET_PRINCIPLE",
    "SECRET_ANCHOR",
    "SECRET_COLD_START",
];

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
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
        let db = dir.path().join("m.db");
        let mut repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
        //  地图上有大厅与后院：这些测试判的是有地图时的距离。地图完全为空是
        //  一屋（`dio_core::session::scene_map`），那时谁都「就在你面前」。
        {
            use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};
            dio_core::transcript::TranscriptStore::ensure_session(
                &mut repo,
                &SessionId::new("s1"),
                "世界1",
            )
            .unwrap();
            repo.insert_map_state("s1", LAYER_REALM, "r", None, "长安", None, "test")
                .unwrap();
            repo.insert_map_state("s1", LAYER_ZONE, "z", Some("r"), "酒馆", None, "test")
                .unwrap();
            for (id, name) in [("h", "大厅"), ("y", "后院")] {
                repo.insert_map_state("s1", LAYER_SCENE, id, Some("z"), name, None, "test")
                    .unwrap();
            }
        }

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new(PAINTER);
        let healer = CharacterId::new(HEALER);
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        for (id, pos) in [
            (painter.clone(), hall.clone()),
            (healer.clone(), yard.clone()),
        ] {
            kernel
                .bind_character(id, LifecycleMode::Manual, pos)
                .unwrap();
        }
        kernel
            .set_health(&painter, HealthStatus::Normal)
            .expect("painter health");
        kernel
            .set_health(&healer, HealthStatus::Injured)
            .expect("healer health");

        let roster = vec![
            (
                painter.clone(),
                card("画师", "人类"),
                hall,
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card("药师", "半兽人"),
                yard,
                HealthStatus::Injured,
            ),
        ];
        Self {
            _dir: dir,
            db,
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

    /// A context whose observer is the painter, standing in the hall.
    fn ctx(&self) -> ChatToolContext<'_> {
        ChatToolContext {
            session: &self.session,
            self_id: &self.painter,
            roster: &self.roster,
            kernel: &self.kernel,
            repo: &self.repo,
            current_seq: 3,
            // A test session has no background queue, so the submit tools
            // refuse in-character rather than pretending to have acted.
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

fn spec_names() -> Vec<String> {
    chat_tool_specs(0, 0)
        .into_iter()
        .map(|s| s.name.to_string())
        .collect()
}

/// The text of one labelled region of a rendered input.
fn segment(input: &dio_core::render::RenderedInput, label: &str) -> String {
    input
        .segments
        .iter()
        .find(|s| s.label == label)
        .unwrap_or_else(|| {
            panic!(
                "no `{label}` segment; the prompt carried {:?}",
                input.segments.iter().map(|s| &s.label).collect::<Vec<_>>()
            )
        })
        .text
        .clone()
}

/// Render the base prompt the painter speaks from: the real pipeline
/// (`render_binding`), the real kernel, the real card. Returns the rendered
/// input and the projection diagnostics, so a test can assert on what the model
/// would actually see rather than on an intermediate value.
fn render_painter(f: &Fixture) -> (dio_core::render::RenderedInput, Vec<String>) {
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
    let diagnostics = out.diagnostics.iter().map(|d| d.message.clone()).collect();
    (out.rendered, diagnostics)
}

// ---------------------------------------------------------------------------
// Rule 1a: the advertised tool surface
// ---------------------------------------------------------------------------

#[test]
fn the_two_legacy_character_query_tools_are_gone_from_the_tool_list() {
    let names = spec_names();
    assert!(
        !names.iter().any(|n| n == "get_character_public"),
        "get_character_public hands out a card summary; it must be replaced: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "get_character_state"),
        "get_character_state is a card-state query; it must be replaced: {names:?}"
    );
}

#[test]
fn observation_and_self_reads_are_the_advertised_surface() {
    let names = spec_names();
    for expected in [
        "perceive_nearby",
        "observe_target",
        "get_own_card",
        "get_own_state",
    ] {
        assert!(
            names.iter().any(|n| n == expected),
            "missing `{expected}` in {names:?}"
        );
    }
}

/// A stale model that still emits a retired tool name is told what to use
/// instead — not answered with "unknown tool", and certainly not served.
#[test]
fn retired_tool_names_are_rejected_with_the_replacement_named() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    for legacy in ["get_character_public", "get_character_state"] {
        let (ok, text) = execute_chat_tool(&mut ctx, &call(legacy, json!({"target_id": HEALER})));
        assert!(!ok, "{legacy} must be refused, got: {text}");
        assert!(
            text.contains("observe_target"),
            "{legacy} must point at observe_target: {text}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 1b: a character reads its OWN card, in full
// ---------------------------------------------------------------------------

#[test]
fn a_character_reads_its_own_card_including_the_deep_layers() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_card", json!({})));
    assert!(ok, "{text}");
    for expected in CARD_SECRETS {
        assert!(
            text.contains(expected),
            "own card must carry {expected}: {text}"
        );
    }
    assert!(text.contains("画师"), "own card names its owner: {text}");
}

#[test]
fn a_character_cannot_read_another_characters_card() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("get_own_card", json!({"target_id": HEALER})),
    );
    assert!(!ok, "another character's card must be refused: {text}");
    for secret in CARD_SECRETS {
        assert!(!text.contains(secret), "no card content on refusal: {text}");
    }
    assert!(
        text.contains("只有你自己能读"),
        "the refusal must say why: {text}"
    );
}

#[test]
fn a_character_reads_its_own_state_and_may_name_itself() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok, "{text}");
    assert!(text.contains("正常"), "own health must be readable: {text}");

    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("get_own_state", json!({"target_id": PAINTER})),
    );
    assert!(ok, "naming yourself explicitly is fine: {text}");
    assert!(text.contains("正常"), "{text}");
}

#[test]
fn get_own_state_refuses_another_character() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("get_own_state", json!({"target_id": HEALER})),
    );
    assert!(!ok, "{text}");
    assert!(text.contains("自己"), "{text}");
}

// ---------------------------------------------------------------------------
// Rule 2a: another character is OBSERVED, never queried
// ---------------------------------------------------------------------------

#[test]
fn observe_target_returns_no_card_content() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{text}");
    for secret in CARD_SECRETS {
        assert!(
            !text.contains(secret),
            "observation leaked {secret}: {text}"
        );
    }
}

/// The sharpest regression in this file: the count of replies is not affection.
/// Pre-debt-2, ten replies unlocked personality and twenty unlocked principles.
#[test]
fn reply_count_never_widens_what_a_character_can_observe() {
    let mut f = Fixture::new();
    let before = {
        let mut ctx = f.ctx();
        let (ok, text) = execute_chat_tool(
            &mut ctx,
            &call("observe_target", json!({"target_id": HEALER})),
        );
        assert!(ok, "{text}");
        text
    };
    for _ in 0..40 {
        f.kernel
            .record_interaction_for(&f.painter)
            .expect("interaction");
    }
    assert_eq!(
        f.kernel.relation_depth(&f.painter).expect("depth"),
        2,
        "the legacy counter did deepen, on purpose"
    );

    let mut ctx = f.ctx();
    let (ok, after) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{after}");
    assert_eq!(
        before, after,
        "40 replies must not reveal one extra character detail"
    );
}

#[test]
fn observe_target_is_gated_by_where_the_observer_stands() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{text}");
    // The healer is one scene away: a figure, not an identity.
    assert!(
        text.contains("身影"),
        "different scene is a silhouette: {text}"
    );
    assert!(!text.contains("药师"), "no name across scenes: {text}");
    // Health is D0 — always observable, and it is a body fact, not a card fact.
    assert!(text.contains("受伤"), "health stays observable: {text}");
}

#[test]
fn observing_yourself_is_refused_in_favour_of_the_self_reads() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": PAINTER})),
    );
    assert!(!ok, "you do not observe yourself: {text}");
    assert!(text.contains("get_own_state"), "{text}");
}

#[test]
fn observe_target_reports_an_unknown_id_without_panicking() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": "char_00000999"})),
    );
    assert!(!ok);
    assert!(text.contains("没有这个角色"), "{text}");
}

/// `perceive_nearby` and `observe_target` must agree: the same target, seen the
/// same way, is described in the same words by both.
#[test]
fn perceive_nearby_and_observe_target_use_one_observation_vocabulary() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (_, nearby) = execute_chat_tool(&mut ctx, &call("perceive_nearby", json!({})));
    let (_, one) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    for shared in ["受伤", "身影"] {
        assert!(
            nearby.contains(shared) && one.contains(shared),
            "`{shared}` must mean the same thing in both tools:\n{nearby}\n---\n{one}"
        );
    }
    for secret in CARD_SECRETS {
        assert!(
            !nearby.contains(secret),
            "perceive_nearby leaked {secret}: {nearby}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: the card is the character's own model; state is separate
// ---------------------------------------------------------------------------

#[test]
fn character_state_is_a_real_structure_not_a_placeholder() {
    let state = CharacterState::new(
        HealthStatus::Injured,
        Some(CharacterPosition::new("长安", "酒馆", "大厅")),
    );
    assert_eq!(state.health, HealthStatus::Injured);
    assert!(
        state.relationships.is_empty(),
        "no invented relationship state"
    );
    let pos = state.position.expect("position is part of the state");
    assert_eq!(pos.scene.as_str(), "大厅");
}

#[test]
fn directed_relationships_are_owner_to_target_and_never_mirrored() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("the owner may record its own relationship");
    let state = f
        .kernel
        .character_state(&f.painter)
        .expect("painter has state");
    let forward = state
        .relationship_toward(&f.healer)
        .expect("painter -> healer exists");
    assert_eq!(forward.owner_id, f.painter);
    assert_eq!(forward.target_id, f.healer);
    assert!(
        state.relationship_toward(&f.painter).is_none(),
        "the painter's state must not hold a mirrored record"
    );

    // The reverse direction is a separate fact in the healer's own state.
    f.kernel
        .set_relationship(&f.healer, &f.painter, "还欠他人情")
        .expect("the healer may record its own relationship");
    let other = f
        .kernel
        .character_state(&f.healer)
        .expect("healer has state");
    let backward = other
        .relationship_toward(&f.painter)
        .expect("healer -> painter exists");
    assert_eq!(backward.summary, "还欠他人情");
    assert_ne!(forward, backward, "the two directions are not one row");
    assert!(
        other.relationship_toward(&f.healer).is_none(),
        "the healer's state must not hold a mirrored record either"
    );
}

/// Only the owner writes its own relationship. A State LLM, a Director, or any
/// other character has no path into it.
#[test]
fn a_character_cannot_write_another_characters_relationship() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.healer, &f.painter, "被画师救过一次")
        .expect("the healer records its own feeling");
    // The painter's state is untouched by the healer's write.
    let painter_state = f
        .kernel
        .character_state(&f.painter)
        .expect("painter has state");
    assert!(
        painter_state.relationships.is_empty(),
        "writing B -> A must not create A -> B: {:?}",
        painter_state.relationships
    );
}

/// State is read from the kernel — the one live source — and survives a restart
/// through `character_states`.
#[test]
fn state_comes_from_the_kernel_and_survives_a_restart() {
    let mut f = Fixture::new();
    let state = f
        .kernel
        .character_state(&f.painter)
        .expect("a bound character has state");
    assert_eq!(state.health, HealthStatus::Normal);
    let home = state.position.expect("bound characters have a position");
    assert!(home.shares_scene(&CharacterPosition::new("长安", "酒馆", "大厅")));

    // Move and settle the character, persist, reopen: what comes back matches.
    let moved = CharacterPosition::new("洛阳", "客栈", "客房");
    f.kernel
        .set_position(&f.painter, moved.clone())
        .expect("move");
    f.kernel
        .set_health(&f.painter, HealthStatus::Sleeping)
        .expect("settle");
    f.repo
        .save_character_state(
            &f.session,
            &f.painter,
            Some(&moved),
            Some(HealthStatus::Sleeping),
        )
        .expect("persist");

    let reopened = SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens");
    let (health, position) = reopened
        .load_character_state(&f.session, &f.painter)
        .expect("load")
        .expect("a persisted row restores");

    let mut kernel = SessionKernel::new("s1", &mut dio_core::session::SequentialIds::new());
    kernel.start().expect("start");
    kernel
        .bind_character(f.painter.clone(), LifecycleMode::Manual, position)
        .expect("bind");
    kernel.set_health(&f.painter, health).expect("health");
    let restored = kernel.character_state(&f.painter).expect("state");
    assert_eq!(restored.health, HealthStatus::Sleeping);
    assert!(
        restored.position.expect("position").shares_scene(&moved),
        "the restored position is the persisted one"
    );
}

/// Writing state must not touch the card: the card is the long-term model, the
/// state is this story's projection of it.
#[test]
fn state_writes_never_reach_the_character_card() {
    let mut f = Fixture::new();
    f.kernel
        .set_health(&f.painter, HealthStatus::Unconscious)
        .expect("health");
    let (ok, marker) = execute_chat_tool(
        &mut f.ctx(),
        &call(
            "set_own_state",
            json!({"status": "unconscious", "reason": "倒下了"}),
        ),
    );
    assert!(ok, "{marker}");
    assert!(marker.starts_with(dio_app::chat_tools::SELF_STATE_MARKER_OPEN));

    let (ok, card_text) = execute_chat_tool(&mut f.ctx(), &call("get_own_card", json!({})));
    assert!(ok, "{card_text}");
    for secret in CARD_SECRETS {
        assert!(
            card_text.contains(secret),
            "the card is intact after a state change ({secret}): {card_text}"
        );
    }
    assert!(
        !card_text.contains("昏迷"),
        "a state change is not a card change: {card_text}"
    );
}

/// The state structure serializes and restores losslessly, so a session can be
/// written down and read back without inventing or dropping a field.
#[test]
fn character_state_round_trips_through_json() {
    let mut state = CharacterState::new(
        HealthStatus::Injured,
        Some(CharacterPosition::new("长安", "酒馆", "后院").with_detail("井边")),
    );
    state.set_relationship(DirectedRelationship::new(
        CharacterId::new(PAINTER),
        CharacterId::new(HEALER),
        "并肩同行",
    ));
    let json = serde_json::to_string(&state).expect("state serializes");
    let back: CharacterState = serde_json::from_str(&json).expect("state restores");
    assert_eq!(state, back);
}

// ---------------------------------------------------------------------------
// Phase 4: the prompt carries the state, never the card
// ---------------------------------------------------------------------------

/// The base prompt a character speaks from must not contain its own card.
///
/// This is the boundary the whole phase exists to draw. Before it, the card was
/// written into the base prompt every turn, which made `get_own_card` a tool the
/// model had no reason to call — the long-term model was simply always there.
/// Now the card is the character's to ask for.
#[test]
fn the_base_prompt_carries_the_state_and_not_the_card() {
    let mut f = Fixture::new();
    f.kernel
        .set_health(&f.painter, HealthStatus::Injured)
        .expect("painter is hurt");
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("the painter records its own feeling");

    let (input, _) = render_painter(&f);

    let labels: Vec<&str> = input.segments.iter().map(|s| s.label.as_str()).collect();
    assert!(
        !labels.contains(&"character.character_core"),
        "the card must not auto-enter the dialogue: {labels:?}"
    );
    assert!(
        labels.contains(&"character.character_state"),
        "the real state projection must render: {labels:?}"
    );

    let state = segment(&input, "character.character_state");
    assert!(state.contains("受伤"), "the live health must show: {state}");
    assert!(
        state.contains("并肩同行"),
        "the painter's own relationship must show: {state}"
    );
    for secret in CARD_SECRETS {
        assert!(
            !input.segments.iter().any(|s| s.text.contains(secret)),
            "{secret} leaked into the base prompt"
        );
    }
}

/// A state change is visible in the very next prompt, with no restart and no
/// card edit — the state is a live projection, not a stored copy of one.
#[test]
fn a_state_change_shows_up_in_the_next_prompt() {
    let mut f = Fixture::new();
    let (before, _) = render_painter(&f);
    assert!(
        segment(&before, "character.character_state").contains("正常"),
        "starts healthy"
    );

    f.kernel
        .set_health(&f.painter, HealthStatus::Unconscious)
        .expect("the painter falls");

    let (after, _) = render_painter(&f);
    assert!(
        segment(&after, "character.character_state").contains("昏迷"),
        "the new state must be in the next prompt"
    );
}

/// The state region is the character's own record of itself. Another
/// character's health, position, and card are not in it — those come from
/// `observe_target`, which gates them on where the observer is standing.
#[test]
fn the_state_region_never_carries_another_characters_facts() {
    let mut f = Fixture::new();
    // The painter's own rows exist, and are about the healer.
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("own row");

    let (input, _) = render_painter(&f);
    let state = segment(&input, "character.character_state");

    // The healer's *state* — injured, in the back yard — is the healer's, and
    // the painter is in a different scene. Observation is the only route to it.
    assert!(
        !state.contains("后院"),
        "the painter's prompt must not carry the healer's position: {state}"
    );
    for secret in CARD_SECRETS {
        assert!(!state.contains(secret), "{secret} in the state region");
    }
    // ...and it arrives through the observation tool instead.
    let mut ctx = f.ctx();
    let (ok, observed) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{observed}");
    assert!(
        observed.contains("受伤"),
        "observation still works: {observed}"
    );
}
