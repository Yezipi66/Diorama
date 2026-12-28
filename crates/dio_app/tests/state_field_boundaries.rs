//! Debt-2 phase 2: the four read paths, each obeying the field classification.
//!
//! # The rule this file exists to hold
//!
//! Phase 2 gave `CharacterState` the seven core fields, which made a new failure
//! available: a field that *exists* in the state is a field some tool can
//! accidentally hand out. The classification in `dio_core::scope` is the
//! authority; this file drives the real tools and asserts each one reads only
//! what its policy allows.
//!
//! * `observe_target` — an outsider. Gets `species`, `health`, `position`, and
//!   nothing else, degrading with distance.
//! * `get_own_state` — the owner. Gets the interior and the subjective, and
//!   never the cold-start material (that is `get_own_card`'s, and only while
//!   the lifecycle says so).
//! * `set_own_emotional_state` — the owner writes its own emotion.
//! * The Composer — renders the state region, and renders the cold start only
//!   through the existing lifecycle-gated projection.

use std::path::PathBuf;

use dio_app::chat_tools::{
    chat_tool_specs, execute_chat_tool, ChatToolContext, SelfEmotionalAction,
    SELF_EMOTIONAL_MARKER_CLOSE, SELF_EMOTIONAL_MARKER_OPEN,
};
use dio_app::tool_call::ToolCall;
use dio_core::scope::{CharacterState, DirectedRelationship};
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

/// A card whose interior carries text no other character may ever read, and
/// whose cold start is switched on so the "not in state" assertions mean
/// something.
fn card() -> CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": HEALER,
        "core": {
            "name": "医者",
            "species": "铁匠",
            "core_identity": "SECRET_IDENTITY",
            "core_personality": ["SECRET_PERSONALITY"],
            "core_principles": ["SECRET_PRINCIPLE"],
            "role_anchors": ["SECRET_ANCHOR"],
            "long_term_goals": ["SECRET_GOAL"]
        },
        "adaptive_interface": {
            "default_relationship_state": "SECRET_RELATIONSHIP_BASELINE",
            "default_emotional_state": "SECRET_EMOTION_BASELINE"
        },
        "cold_start": {
            "enabled": true,
            "relationship_premise": "SECRET_COLD_START",
            "expiry_policy": { "AfterTurns": 3 }
        }
    }))
    .expect("fixture card parses")
}

/// Interior and initialization material that must never cross to another
/// character. `SECRET_GOAL` and the two adaptive baselines join phase 1's five:
/// a projection that forgot to gate a field is exactly what this catches.
const CARD_SECRETS: [&str; 8] = [
    "SECRET_IDENTITY",
    "SECRET_PERSONALITY",
    "SECRET_PRINCIPLE",
    "SECRET_ANCHOR",
    "SECRET_GOAL",
    "SECRET_COLD_START",
    "SECRET_RELATIONSHIP_BASELINE",
    "SECRET_EMOTION_BASELINE",
];

struct Fixture {
    _dir: tempfile::TempDir,
    _db: PathBuf,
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
        //  地图上有长安酒馆的大厅与后院：这些测试判的是有地图时的距离。地图完全
        //  为空是一屋（`dio_core::session::scene_map`），那时谁都「就在你面前」。
        {
            use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};
            dio_core::transcript::TranscriptStore::ensure_session(
                &mut repo,
                &dio_core::session::SessionId::new("s1"),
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
                .bind_character(id.clone(), LifecycleMode::Manual, pos)
                .expect("bind");
        }
        kernel
            .set_health(&painter, HealthStatus::Injured)
            .expect("the painter is hurt");
        kernel
            .initialize_cold_start(painter.clone(), true)
            .expect("painter cold start in force");
        kernel
            .initialize_cold_start(healer.clone(), true)
            .expect("healer cold start in force");

        let mut painter_card = card();
        painter_card.character_id = painter.clone();
        painter_card.core.name = "画师".to_string();
        painter_card.core.species = "人类".to_string();
        let mut healer_card = card();
        healer_card.character_id = healer.clone();

        let roster = vec![
            (painter.clone(), painter_card, hall, HealthStatus::Injured),
            (healer.clone(), healer_card, yard, HealthStatus::Normal),
        ];
        // Baseline the evolvable interior, as `chat.rs` does at bind. Without
        // it a character holds no current value for personality, principles or
        // goals, and `get_own_state` correctly reports an interior with nothing
        // in it — which is the wrong answer for a bound character.
        for (id, card, ..) in &roster {
            kernel.initialize_evolved(id, card).expect("baseline");
        }
        Self {
            _dir: dir,
            _db: db,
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

    /// Render the painter's base prompt through the real pipeline.
    fn render(&self) -> dio_core::render::RenderedInput {
        let card = self
            .roster
            .iter()
            .find(|(id, ..)| id == &self.painter)
            .map(|(_, c, ..)| c.clone())
            .expect("the painter has a card");
        let ri: dio_core::RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("scaffold");
        render_binding(
            &self.kernel,
            &self.painter,
            &card,
            TurnInputs::from_runtime_input(ri),
        )
        .expect("render ok")
        .rendered
    }

    fn segment(&self, input: &dio_core::render::RenderedInput, label: &str) -> String {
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

    /// Move the painter into `pos`, then observe the healer from there.
    fn observe_healer_from(&mut self, pos: CharacterPosition) -> (bool, String) {
        self.kernel
            .set_position(&self.painter, pos)
            .expect("the painter moves");
        let mut ctx = self.ctx();
        execute_chat_tool(
            &mut ctx,
            &ToolCall {
                name: "observe_target".into(),
                args: json!({"target_id": HEALER}).as_object().unwrap().clone(),
            },
        )
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

// ---------------------------------------------------------------------------
// 1. observe_target: species yes, everything interior no
// ---------------------------------------------------------------------------

/// The headline of phase 2: a character in the same scene can see what
/// species the person across from it is. That is a physical fact, and refusing
/// to report it made `observe_target` useless for the one thing a room actually
/// tells you.
///
/// The observer stands in the healer's own scene (the back yard), so the place
/// it can report exactly is the one the observer is actually in — a same-zone
/// observer one room away is covered separately, and gets less.
#[test]
fn observe_target_reports_the_species_in_the_same_scene() {
    let mut f = Fixture::new();
    let (ok, text) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "后院"));
    assert!(ok, "{text}");
    assert!(text.contains("铁匠"), "the species is observable: {text}");
    assert!(text.contains("正常"), "health is observable: {text}");
    assert!(
        text.contains("后院"),
        "the scene it stands in is observable: {text}"
    );
    assert!(
        text.contains("看得清"),
        "same scene is the close range: {text}"
    );
}

/// The interior is not observable, whatever the distance. `SECRET_*` must not
/// appear in an observation at any range — the classification says `SelfOnly`
/// and this is the regression that holds it.
#[test]
fn observe_target_never_leaks_the_targets_interior() {
    let mut f = Fixture::new();
    for pos in [
        CharacterPosition::new("长安", "酒馆", "大厅"),
        CharacterPosition::new("长安", "酒馆", "后院"),
        CharacterPosition::new("洛阳", "客栈", "大堂"),
    ] {
        let (_, text) = f.observe_healer_from(pos);
        for secret in CARD_SECRETS {
            assert!(
                !text.contains(secret),
                "{secret} leaked into an observation: {text}"
            );
        }
    }
}

/// The name is identity, not a physical fact. A stranger in the same room does
/// not learn a name by looking — that comes from being introduced, which is
/// memory, not perception.
#[test]
fn observe_target_never_reports_the_targets_name() {
    let mut f = Fixture::new();
    let (ok, text) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "大厅"));
    assert!(ok, "{text}");
    assert!(!text.contains("医者"), "the name is not observable: {text}");
}

/// The subjective state is the target's own interior. Neither its emotional
/// state nor its relationships are observable, ever.
#[test]
fn observe_target_never_leaks_the_targets_subjective_state() {
    let mut f = Fixture::new();
    f.kernel
        .set_emotional_state(&f.healer, "SECRET_OWN_EMOTION")
        .expect("the healer records its own emotion");
    f.kernel
        .set_relationship(&f.healer, &f.painter, "SECRET_OWN_RELATION")
        .expect("the healer records its own feeling");

    let (ok, text) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "大厅"));
    assert!(ok, "{text}");
    assert!(!text.contains("SECRET_OWN_EMOTION"), "{text}");
    assert!(!text.contains("SECRET_OWN_RELATION"), "{text}");
}

/// Degradation by distance, one step at a time. Each step must strictly
/// *lose* information relative to the one before it, and the last step must
/// lose everything.
#[test]
fn observation_degrades_step_by_step_with_distance() {
    let mut f = Fixture::new();

    // Same scene: the full observable set.
    let (ok, same_scene) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "后院"));
    assert!(ok, "{same_scene}");
    assert!(same_scene.contains("后院"), "exact place: {same_scene}");

    // Same zone, different scene: the zone survives, the scene does not.
    let (ok, same_zone) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "大厅"));
    assert!(ok, "{same_zone}");
    assert!(
        same_zone.contains("酒馆"),
        "the zone is still known: {same_zone}"
    );
    assert!(
        !same_zone.contains("后院"),
        "the scene is no longer legible: {same_zone}"
    );
    assert!(
        same_zone.contains("身影"),
        "a person one room away is a figure, not a face: {same_zone}"
    );
    assert!(
        !same_zone.contains("后院"),
        "naming the scene it just called illegible is not a degradation: {same_zone}"
    );
    assert!(
        !same_zone.contains("看得清"),
        "the close-range description must not survive: {same_zone}"
    );

    // Another zone entirely: not perceived at all.
    let (ok, far) = f.observe_healer_from(CharacterPosition::new("洛阳", "客栈", "大堂"));
    assert!(!ok, "a stranger two zones away is not perceived: {far}");
    for secret in CARD_SECRETS {
        assert!(
            !far.contains(secret),
            "{secret} in a failed observation: {far}"
        );
    }
}

/// The species survives at range, because it is observable at any distance the
/// character is perceived at — but it does not survive losing perception.
#[test]
fn the_species_is_reported_at_every_perceivable_distance() {
    let mut f = Fixture::new();
    let (_, same_scene) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "后院"));
    assert!(same_scene.contains("铁匠"), "{same_scene}");
    assert!(same_scene.contains("后院"), "{same_scene}");
    let (_, same_zone) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "大厅"));
    assert!(same_zone.contains("铁匠"), "{same_zone}");
    let (ok, far) = f.observe_healer_from(CharacterPosition::new("洛阳", "客栈", "大堂"));
    assert!(!ok, "{far}");
    assert!(!far.contains("铁匠"), "{far}");
}

/// The room scan and the direct question must agree. Two tools that disagreed
/// on what a stranger looks like would be a second, looser visibility rule.
#[test]
fn perceive_nearby_and_observe_target_agree() {
    let mut f = Fixture::new();
    // Same scene as the healer, so the two tools are being compared at the range
    // where the most is legible. The room scan deliberately yields the *lesser*
    // answer at a distance; see `observation_degrades_step_by_step_with_distance`.
    f.kernel
        .set_position(&f.painter, CharacterPosition::new("长安", "酒馆", "后院"))
        .expect("the painter is in the back yard");
    let mut ctx = f.ctx();
    let (ok, nearby) = execute_chat_tool(&mut ctx, &call("perceive_nearby", json!({})));
    assert!(ok, "{nearby}");
    let (_, observed) = f.observe_healer_from(CharacterPosition::new("长安", "酒馆", "后院"));
    for fragment in ["铁匠", "后院"] {
        assert!(
            nearby.contains(fragment),
            "{fragment} missing from scan: {nearby}"
        );
        assert!(
            observed.contains(fragment),
            "{fragment} missing: {observed}"
        );
    }
    for secret in CARD_SECRETS {
        assert!(
            !nearby.contains(secret),
            "{secret} in the room scan: {nearby}"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. get_own_state: the interior, never the cold start
// ---------------------------------------------------------------------------

/// The owner reads its own interior through `get_own_state`. Before this
/// phase the only route to `core_identity` was `get_own_card`, so the state's
/// interior fields could not be read at the moment they were true.
#[test]
fn get_own_state_returns_the_interior_and_the_subjective() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("own row");
    f.kernel
        .set_emotional_state(&f.painter, "隐忍")
        .expect("own emotion");

    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok, "{text}");
    for expected in [
        "SECRET_IDENTITY",
        "SECRET_PERSONALITY",
        "SECRET_PRINCIPLE",
        "SECRET_ANCHOR",
        "SECRET_GOAL",
        "隐忍",
        "并肩同行",
    ] {
        assert!(
            text.contains(expected),
            "{expected} missing from own state: {text}"
        );
    }
    assert!(text.contains("受伤"), "the body is state too: {text}");
    assert!(text.contains("人类"), "the species is state: {text}");
}

/// The cold start is not in `get_own_state`. It is initialization material
/// with its own lifecycle, and it reaches the character through
/// `get_own_card` and the Composer's gated projection — not through the current
/// state, which would hand it out forever.
#[test]
fn get_own_state_never_returns_the_cold_start() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok, "{text}");
    assert!(
        !text.contains("SECRET_COLD_START"),
        "cold-start material entered the state read: {text}"
    );
}

/// The state read is the character's own. Another character's id is refused
/// before anything is rendered.
#[test]
fn get_own_state_still_refuses_another_character() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("get_own_state", json!({"target_id": HEALER})),
    );
    assert!(!ok, "{text}");
    for secret in CARD_SECRETS {
        assert!(!text.contains(secret), "{secret} in a refusal: {text}");
    }
}

// ---------------------------------------------------------------------------
// 3. set_own_emotional_state: the Chat-owned writer
// ---------------------------------------------------------------------------

/// The writer exists and is advertised. Without it, `emotional_state` would be
/// a field with no writer — which is the one thing a state structure must never
/// have.
#[test]
fn the_owner_has_a_tool_to_record_its_own_emotional_state() {
    let names: Vec<String> = chat_tool_specs(0, 0)
        .into_iter()
        .map(|s| s.name.to_string())
        .collect();
    assert!(
        names.iter().any(|n| n == "set_own_emotional_state"),
        "set_own_emotional_state must be advertised; got {names:?}"
    );
}

/// It takes no owner argument, exactly like `set_own_relationship`. A model
/// physically cannot name whose emotion it is writing.
#[test]
fn the_emotional_writer_names_no_owner() {
    let spec = chat_tool_specs(0, 0)
        .into_iter()
        .find(|s| s.name == "set_own_emotional_state")
        .expect("advertised");
    let params: Vec<&str> = spec.params.iter().map(|p| p.name).collect();
    assert!(
        !params.iter().any(|p| p.contains("owner")),
        "no owner parameter may exist: {params:?}"
    );
    assert!(params.contains(&"emotional_state"), "{params:?}");
    assert!(params.contains(&"target_id"), "{params:?}");
}

/// The tool returns a marker the loop parses back into an owner-bound action.
#[test]
fn the_emotional_writer_returns_a_marker_the_loop_can_parse() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_emotional_state",
            json!({"emotional_state": "隐忍", "target_id": PAINTER}),
        ),
    );
    assert!(ok, "{text}");
    assert!(text.starts_with(SELF_EMOTIONAL_MARKER_OPEN), "{text}");
    assert!(text.ends_with(SELF_EMOTIONAL_MARKER_CLOSE), "{text}");

    let action = dio_app::chat_tools::parse_self_emotional_marker(&text, &f.painter)
        .expect("the marker must round-trip");
    assert_eq!(
        action,
        SelfEmotionalAction {
            owner: f.painter.clone(),
            emotional_state: "隐忍".to_string(),
        }
    );
}

/// The marker cannot *express* another owner, which is stronger than
/// refusing to apply one.
///
/// The body carries only the emotional state; there is no owner field, so there
/// is no byte sequence that would parse as the healer's action. The parse binds
/// to whichever character it is handed — which is exactly why `chat.rs` passes
/// the character that spoke, and why this test checks the *payload* rather than
/// the return value. (Asserting `parse(..., &healer).is_none()` would be
/// asserting the opposite of the design: the parse has nothing to compare
/// against, so it always succeeds and always binds to the caller.)
#[test]
fn an_emotional_marker_cannot_express_another_owner() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (_, text) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_emotional_state",
            json!({"emotional_state": "隐忍"}),
        ),
    );
    let body = text
        .trim_start_matches(SELF_EMOTIONAL_MARKER_OPEN)
        .trim_end_matches(SELF_EMOTIONAL_MARKER_CLOSE);
    let parsed: serde_json::Value =
        serde_json::from_str(body).expect("the marker body is the JSON it was built from");
    let keys: Vec<&String> = parsed.as_object().expect("an object").keys().collect();
    assert_eq!(
        keys,
        vec!["emotional_state"],
        "the payload is the value only: {body}"
    );
    assert!(
        !body.contains(f.healer.as_str()),
        "no character's id appears in the payload: {body}"
    );

    // And it binds to whoever it is handed, which is the caller's job to get
    // right — so assert the binding, not a refusal.
    let for_painter = dio_app::chat_tools::parse_self_emotional_marker(&text, &f.painter)
        .expect("the speaker's own marker parses");
    assert_eq!(for_painter.owner, f.painter);
    let rebound = dio_app::chat_tools::parse_self_emotional_marker(&text, &f.healer)
        .expect("the payload is ownerless, so the parse binds to the caller");
    assert_eq!(rebound.owner, f.healer);
}

/// A blank emotion is refused: an empty row would render in the owner's own
/// state as a feeling with no content, and would be a value nobody wrote.
#[test]
fn a_blank_emotional_state_is_refused() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    for value in ["", "   "] {
        let (ok, text) = execute_chat_tool(
            &mut ctx,
            &call("set_own_emotional_state", json!({"emotional_state": value})),
        );
        assert!(!ok, "a blank emotion must be refused: {text}");
    }
}

/// `target_id`, if given, must be the caller. An optional self-check is not a
/// way to write somebody else's.
#[test]
fn the_emotional_writer_refuses_to_aim_at_another_character() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call(
            "set_own_emotional_state",
            json!({"emotional_state": "悲恸", "target_id": HEALER}),
        ),
    );
    assert!(!ok, "{text}");
    for secret in CARD_SECRETS {
        assert!(!text.contains(secret), "{secret} in a refusal: {text}");
    }
}

/// The written emotion is visible in the owner's own state read on the next
/// call — the write has a real reader, which is what makes it a fact.
#[test]
fn a_written_emotional_state_is_readable_by_its_owner() {
    let mut f = Fixture::new();
    f.kernel
        .set_emotional_state(&f.painter, "隐忍")
        .expect("the painter records its own emotion");
    let state: CharacterState = f.kernel.character_state(&f.painter).expect("state");
    assert_eq!(state.emotional_state.as_deref(), Some("隐忍"));

    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(&mut ctx, &call("get_own_state", json!({})));
    assert!(ok, "{text}");
    assert!(text.contains("隐忍"), "{text}");
}

/// …and by nobody else. The emotional state is self-only, so it must not reach
/// the healer's observation of the painter.
#[test]
fn a_written_emotional_state_is_invisible_to_other_characters() {
    let mut f = Fixture::new();
    f.kernel
        .set_emotional_state(&f.painter, "SECRET_OWN_EMOTION")
        .expect("write");
    f.kernel
        .set_position(&f.healer, CharacterPosition::new("长安", "酒馆", "大厅"))
        .expect("the healer walks in");

    let settings = dio_app::Settings::default();
    let mut ctx = ChatToolContext {
        session: &f.session,
        self_id: &f.healer,
        roster: &f.roster,
        kernel: &f.kernel,
        repo: &f.repo,
        current_seq: 1,
        // A test fixture has no background queue, so a tool that submits
        // work refuses in-character rather than reporting a success that
        // queued nothing.
        queue: None,
        cards_dir: "",
        settings: &settings,

        card_request_available: &false,

        player: None,
    };
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": PAINTER})),
    );
    assert!(ok, "{text}");
    assert!(!text.contains("SECRET_OWN_EMOTION"), "{text}");
}

// ---------------------------------------------------------------------------
// 4. The Composer
// ---------------------------------------------------------------------------

/// The base prompt carries the state and never the card. The interior now
/// exists in the state, so this is the regression that says the projection does
/// not become a back door around `get_own_card`.
#[test]
fn the_base_prompt_still_carries_the_state_and_not_the_card() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("own row");
    f.kernel
        .set_emotional_state(&f.painter, "隐忍")
        .expect("own emotion");

    let input = f.render();
    let labels: Vec<&str> = input.segments.iter().map(|s| s.label.as_str()).collect();
    assert!(
        !labels.contains(&"character.character_core"),
        "the card must not auto-enter the dialogue: {labels:?}"
    );
    let state = f.segment(&input, "character.character_state");
    assert!(state.contains("受伤"), "live health must show: {state}");
    assert!(
        state.contains("并肩同行"),
        "own relationship must show: {state}"
    );
    assert!(state.contains("隐忍"), "own emotion must show: {state}");
    for secret in CARD_SECRETS {
        assert!(
            !input.segments.iter().any(|s| s.text.contains(secret)),
            "{secret} leaked into the base prompt"
        );
    }
}

/// The state region carries the owner's own facts and nobody else's. A body
/// fact about the healer arrives through `observe_target`, which gates it on
/// where the observer stands.
#[test]
fn the_state_region_never_carries_another_characters_facts() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("own row");
    f.kernel
        .set_emotional_state(&f.healer, "SECRET_HEALER_EMOTION")
        .expect("the healer's own emotion");

    let input = f.render();
    let state = f.segment(&input, "character.character_state");
    assert!(
        !state.contains("后院"),
        "the healer's position leaked: {state}"
    );
    assert!(
        !state.contains("SECRET_HEALER_EMOTION"),
        "the healer's emotion leaked into the painter's state: {state}"
    );
    for secret in CARD_SECRETS {
        assert!(!state.contains(secret), "{secret} in the state region");
    }
}

/// A relationship is a directed row, and the direction survives the projection:
/// a row the painter owns is in the painter's state and nowhere else.
#[test]
fn a_relationship_row_is_directed_and_never_mirrored() {
    let mut f = Fixture::new();
    f.kernel
        .set_relationship(&f.painter, &f.healer, "并肩同行")
        .expect("forward");
    let painter_state: CharacterState = f.kernel.character_state(&f.painter).expect("state");
    let row: &DirectedRelationship = painter_state
        .relationship_toward(&f.healer)
        .expect("painter -> healer");
    assert_eq!(row.owner_id, f.painter);
    assert!(painter_state.relationship_toward(&f.painter).is_none());

    f.kernel
        .set_relationship(&f.healer, &f.painter, "还欠他人情")
        .expect("backward");
    let healer_state: CharacterState = f.kernel.character_state(&f.healer).expect("state");
    assert_eq!(
        healer_state
            .relationship_toward(&f.painter)
            .expect("healer -> painter")
            .summary,
        "还欠他人情"
    );
    assert_ne!(row.summary, "还欠他人情");
}
