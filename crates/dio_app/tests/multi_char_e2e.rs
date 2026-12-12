//! Phase 1-2-3 multi-character architecture: end-to-end verification.
//!
//! This test verifies the complete multi-character pipeline:
//! - CharacterPosition (4-tier hierarchy) + HealthStatus (6 states)
//! - filter_witness_view (perspective filtering based on position)
//! - CharacterBinding (position/health/relation_depth/interaction_count)
//! - visibility_depth 3-tier filtering (core_summary + project_character_with_depth)
//! - the reply tally is NOT emotional depth (debt-2 phase 5)
//! - MultiCharDirector (round-robin, @-mention, interaction limiter, decay functions)
//! - parse_mentions (@-mention extraction)
//! - DirectorState (round-robin, interaction threshold)
//! - Multi-character session memory isolation

use dio_app::director::{parse_mentions, DirectorDecision, DirectorState};
use dio_app::multi_char::{DecayFunction, MultiCharDirector};
use dio_core::character_card::{CharacterCard, CharacterCore, ColdStart, ExpiryPolicy};
use dio_core::projection::{
    core_summary, project_character, project_character_with_depth, ColdStartRuntime,
};
use dio_core::session::binding::CharacterBinding;
use dio_core::session::position::{filter_witness_view, CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, LifecycleMode, SequentialIds, SessionKernel};

// =============================================================================
// PART 1: CharacterPosition 4-tier hierarchy
// =============================================================================

fn position(realm: &str, zone: &str, scene: &str) -> CharacterPosition {
    CharacterPosition::new(realm, zone, scene)
}

#[test]
fn position_four_tier_hierarchy() {
    let p1 = position("Earth", "Paris", "Cafe");
    assert_eq!(p1.realm.as_str(), "Earth");
    assert_eq!(p1.zone.as_str(), "Paris");
    assert_eq!(p1.scene.as_str(), "Cafe");
    assert!(p1.detail.is_none());

    let p2 = position("Earth", "Paris", "Cafe").with_detail("Window seat");
    assert_eq!(p2.detail.as_ref().unwrap().as_str(), "Window seat");
    assert_eq!(p2.to_string(), "Earth/Paris/Cafe/Window seat");
}

#[test]
fn position_shares_scene_and_zone() {
    let a = position("Earth", "Paris", "Cafe");
    let b = position("Earth", "Paris", "Cafe");
    assert!(a.shares_scene(&b));
    assert!(a.shares_zone(&b));

    let c = position("Earth", "Paris", "Station");
    assert!(!a.shares_scene(&c));
    assert!(a.shares_zone(&c));

    let d = position("Earth", "London", "Cafe");
    assert!(!a.shares_scene(&d));
    assert!(!a.shares_zone(&d));

    let e = position("Mars", "Paris", "Cafe");
    assert!(!a.shares_scene(&e));
    assert!(!a.shares_zone(&e));
}

#[test]
fn health_status_five_states() {
    // #45 现场裁决：缺席是视觉不是状态，`Absent` 已删 —— 五型四灯。
    let statuses = [
        HealthStatus::Normal,
        HealthStatus::Injured,
        HealthStatus::Unconscious,
        HealthStatus::Dead,
        HealthStatus::Sleeping,
    ];
    assert_eq!(statuses.len(), 5);
    for (i, a) in statuses.iter().enumerate() {
        for (j, b) in statuses.iter().enumerate() {
            if i != j {
                assert_ne!(a, b, "HealthStatus {a:?} should differ from {b:?}");
            }
        }
    }
}

// =============================================================================
// PART 2: filter_witness_view (perspective filtering)
// =============================================================================

#[test]
fn witness_filter_same_scene_no_filtering() {
    let speaker = position("Earth", "Paris", "Cafe");
    let observer = position("Earth", "Paris", "Cafe");
    let text = "Hello *looks around* (waves) 你好（挥手）";
    let filtered = filter_witness_view(text, &speaker, &observer);
    assert_eq!(filtered, text, "Same scene should see everything");
}

#[test]
fn witness_filter_different_scene_strips_visuals() {
    let speaker = position("Earth", "Paris", "Cafe");
    let observer = position("Earth", "Paris", "Station");
    let text = "Hello *looks around* (waves) 你好（挥手）";
    let filtered = filter_witness_view(text, &speaker, &observer);
    let trimmed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(trimmed, "Hello 你好");
    assert!(!filtered.contains("looks around"));
    assert!(!filtered.contains("waves"));
    assert!(!filtered.contains("挥手"));
}

#[test]
fn witness_filter_different_zone_strips_visuals() {
    let speaker = position("Earth", "Paris", "Cafe");
    let observer = position("Earth", "London", "Cafe");
    let text = "Hello *looks around* (waves) 你好（挥手）";
    let filtered = filter_witness_view(text, &speaker, &observer);
    let trimmed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(trimmed, "Hello 你好");
    assert!(!filtered.contains("looks around"));
    assert!(!filtered.contains("waves"));
}

#[test]
fn witness_filter_different_realm_strips_visuals() {
    let speaker = position("Earth", "Paris", "Cafe");
    let observer = position("Mars", "Paris", "Cafe");
    let text = "Hello *looks around* (waves) 你好（挥手）";
    let filtered = filter_witness_view(text, &speaker, &observer);
    let trimmed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(trimmed, "Hello 你好");
    assert!(!filtered.contains("looks around"));
}

// =============================================================================
// PART 3: CharacterBinding (position/health/relation_depth/interaction_count)
// =============================================================================

fn cid(s: &str) -> CharacterId {
    CharacterId::new(s)
}

#[test]
fn binding_extends_with_position_health_and_counters() {
    let pos = position("Earth", "Paris", "Cafe");
    let binding = CharacterBinding::new(cid("char_00000001"), LifecycleMode::Manual, pos.clone());

    assert_eq!(binding.position, pos);
    assert_eq!(binding.health, HealthStatus::Normal);
    assert_eq!(binding.relation_depth, 0);
    assert_eq!(binding.interaction_count, 0);
}

#[test]
fn binding_manually_sets_position_and_health() {
    let pos = position("Earth", "Paris", "Cafe");
    let mut binding =
        CharacterBinding::new(cid("char_00000002"), LifecycleMode::AfterTurns(5), pos);

    binding.position = position("Earth", "Paris", "Station");
    assert!(binding.position.scene.as_str() == "Station");

    binding.health = HealthStatus::Injured;
    assert_eq!(binding.health, HealthStatus::Injured);

    binding.relation_depth = 2;
    assert_eq!(binding.relation_depth, 2);

    binding.interaction_count = 5;
    assert_eq!(binding.interaction_count, 5);
}

// =============================================================================
// PART 4: visibility_depth 3-tier filtering (core_summary)
// =============================================================================

fn test_core() -> CharacterCore {
    CharacterCore {
        name: "药师".to_string(),
        species: "human".to_string(),
        core_identity: "A wise herbalist living in a mountain village.".to_string(),
        core_personality: vec![
            "gentle".to_string(),
            "observant".to_string(),
            "secretive".to_string(),
        ],
        core_principles: vec![
            "never harms the innocent".to_string(),
            "secret recipe must be kept".to_string(),
        ],
        role_anchors: vec![
            "village herbalist".to_string(),
            "mentor to apprentice".to_string(),
        ],
        long_term_goals: vec!["keep the village healthy".to_string()],
        gender: dio_core::character_card::Gender::Unspecified,
        public_title: String::new(),
        aliases: Vec::new(),
    }
}

#[test]
fn visibility_depth_0_only_name_species_identity() {
    let summary = core_summary(&test_core(), 0);
    assert!(summary.contains("Name: 药师"));
    assert!(summary.contains("Species: human"));
    assert!(summary.contains("Identity: A wise herbalist"));
    assert!(
        !summary.contains("Personality:"),
        "depth 0 should not show personality"
    );
    assert!(
        !summary.contains("Principles:"),
        "depth 0 should not show principles"
    );
    assert!(
        !summary.contains("Role anchors:"),
        "depth 0 should not show role anchors"
    );
}

#[test]
fn visibility_depth_1_adds_personality() {
    let summary = core_summary(&test_core(), 1);
    assert!(summary.contains("Personality: gentle, observant, secretive"));
    assert!(!summary.contains("Principles:"));
    assert!(!summary.contains("Role anchors:"));
}

#[test]
fn visibility_depth_2_full_disclosure() {
    let summary = core_summary(&test_core(), 2);
    assert!(summary.contains("Principles: never harms the innocent, secret recipe must be kept"));
    assert!(summary.contains("Role anchors: village herbalist, mentor to apprentice"));
}

#[test]
fn visibility_depth_empty_fields_skipped() {
    let core = CharacterCore {
        name: "Empty".to_string(),
        species: "thing".to_string(),
        core_identity: "Nothing much.".to_string(),
        core_personality: Vec::new(),
        core_principles: Vec::new(),
        role_anchors: Vec::new(),
        long_term_goals: Vec::new(),
        gender: dio_core::character_card::Gender::Unspecified,
        public_title: String::new(),
        aliases: Vec::new(),
    };
    let summary = core_summary(&core, 2);
    assert!(!summary.contains("Personality:"));
    assert!(!summary.contains("Principles:"));
    assert!(!summary.contains("Role anchors:"));
}

// =============================================================================
// PART 5: relation_depth → visibility_depth mapping (FIXED)
// =============================================================================

fn test_card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: cid("char_00000001"),
        core: test_core(),
        cold_start: Some(ColdStart {
            enabled: true,
            relationship_premise: Some("You met at the market.".to_string()),
            first_meeting_context: None,
            initial_user_assumption: None,
            expiry_policy: ExpiryPolicy::AfterTurns(3),
        }),
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

/// debt-2 phase 5 removed `relation_depth_to_visibility_depth`, and with it
/// the rule it encoded: reply count 0 = stranger (name only), 1 = acquaintance
/// (+ personality), 2+ = close (principles too). That mapping made a tally
/// stand in for a relationship, so a character could unlock somebody's
/// principles just by talking to them enough.
///
/// What replaces it is not a higher number but a different question: *who is
/// reading*. A character reads its own card at full depth because it is the
/// owner; nobody reads another's card at all, at any depth. The depth
/// parameter survives on `project_character_with_depth` for entitled readers,
/// but no counter feeds it.
#[test]
fn reply_count_no_longer_maps_to_card_visibility() {
    let mut k = SessionKernel::new("s", &mut SequentialIds::new());
    k.start().expect("start");
    let c = cid("char_00000001");
    k.bind_character(
        c.clone(),
        LifecycleMode::Manual,
        CharacterPosition::new("r", "z", "s"),
    )
    .expect("bind");

    // Forty replies from a stranger. The tally climbs...
    for _ in 0..40 {
        k.record_interaction_for(&c).expect("tally");
    }
    assert_eq!(k.reply_tally(&c).expect("tally"), 40);
    // ...and the character still holds no relationship it did not express.
    let state = k.character_state(&c).expect("state");
    assert!(
        state.relationships.is_empty(),
        "reply count must not synthesize a relationship"
    );
}

/// The card-in projection always fills `character_core`; the state-only one
/// (`project_character_state_only`) never does. Every test in this file is
/// about visibility depth of a *projected card*, so the unwrap is stated once
/// here rather than repeated.
fn core_summary_of(output: &dio_core::projection::ProjectionOutput) -> &str {
    &output
        .scope
        .character_core
        .as_ref()
        .expect("card-in projection fills character_core")
        .node
        .summary
}

#[test]
fn project_character_with_depth_respects_visibility() {
    let card = test_card();
    let runtime = ColdStartRuntime::AfterTurns(0);

    // depth 0: only name, species, identity
    let output = project_character_with_depth(&card, &runtime, 0);
    let summary = core_summary_of(&output);
    assert!(summary.contains("Name: 药师"));
    assert!(summary.contains("Species: human"));
    assert!(!summary.contains("Personality:"));
    assert!(!summary.contains("Principles:"));
    assert!(!summary.contains("Role anchors:"));

    // depth 1: + personality
    let output = project_character_with_depth(&card, &runtime, 1);
    let summary = core_summary_of(&output);
    assert!(summary.contains("Personality: gentle, observant, secretive"));
    assert!(!summary.contains("Principles:"));

    // depth 2: full disclosure
    let output = project_character_with_depth(&card, &runtime, 2);
    let summary = core_summary_of(&output);
    assert!(summary.contains("Principles:"));
    assert!(summary.contains("Role anchors:"));
}

/// Health is a current fact, so it belongs to the state, not the card — at
/// every visibility depth, including the one that reveals everything.
#[test]
fn health_never_appears_in_a_projected_core_summary() {
    let card = test_card();
    let runtime = ColdStartRuntime::AfterTurns(0);
    for depth in 0..=2 {
        let output = project_character_with_depth(&card, &runtime, depth);
        let summary = core_summary_of(&output);
        assert!(
            !summary.contains("Health"),
            "depth {depth} leaked a current fact into the card: {summary}"
        );
    }
}

#[test]
fn projection_depth_is_a_projection_parameter_not_a_reply_count() {
    // debt-2 phase 5: `relation_depth_to_visibility_depth` is deleted. The
    // `visibility_depth` parameter of `project_character_with_depth` remains —
    // it is still a legitimate knob for whoever *does* hold the authority to
    // show a card (today: `get_own_card`, always at depth 2) — but nothing
    // derives it from a reply count any more. Ten replies no longer unlock a
    // stranger's personality, so depth is chosen by a reader's entitlement, not
    // by how much a character has talked.
    let card = test_card();
    let runtime = ColdStartRuntime::AfterTurns(0);

    let shallow = project_character_with_depth(&card, &runtime, 0);
    let full = project_character_with_depth(&card, &runtime, 2);

    assert_ne!(
        core_summary_of(&shallow),
        core_summary_of(&full),
        "an entitled reader still gets a different projection"
    );
}

#[test]
fn project_character_default_is_depth_2() {
    // Backward compatibility: project_character (without _with_depth) uses depth=2
    let card = test_card();
    let runtime = ColdStartRuntime::AfterTurns(0);
    let output = project_character(&card, &runtime);
    let summary = core_summary_of(&output);
    assert!(summary.contains("Principles:"));
    assert!(summary.contains("Role anchors:"));
}

// =============================================================================
// PART 6: MultiCharDirector — round-robin, @-mention, interaction limiter
// =============================================================================

#[test]
fn multi_char_director_round_robin() {
    let chars = vec![
        cid("char_00000001"),
        cid("char_00000002"),
        cid("char_00000003"),
    ];
    let mut director = MultiCharDirector::new(chars.clone())
        .with_decay(DecayFunction::Step)
        .with_step_threshold(100)
        .with_hard_cap(200);

    let known: Vec<(CharacterId, String)> = chars
        .iter()
        .zip(["药师".to_string(), "画师".to_string(), "渔翁".to_string()])
        .map(|(id, name)| (id.clone(), name))
        .collect();

    let mut rng = rand::thread_rng();

    let r1 = director.decide_responder(&[], &known, &mut rng).unwrap();
    assert_eq!(r1, cid("char_00000001"));
    director.advance_round_robin();
    director.record_speech(&r1);

    let r2 = director.decide_responder(&[], &known, &mut rng).unwrap();
    assert_eq!(r2, cid("char_00000002"));
    director.advance_round_robin();
    director.record_speech(&r2);

    let r3 = director.decide_responder(&[], &known, &mut rng).unwrap();
    assert_eq!(r3, cid("char_00000003"));
    director.advance_round_robin();
    director.record_speech(&r3);

    let r4 = director.decide_responder(&[], &known, &mut rng).unwrap();
    assert_eq!(r4, cid("char_00000001"));
}

#[test]
fn multi_char_director_mention_overrides_round_robin() {
    let chars = vec![
        cid("char_00000001"),
        cid("char_00000002"),
        cid("char_00000003"),
    ];
    let director = MultiCharDirector::new(chars.clone());

    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
        (cid("char_00000003"), "渔翁".to_string()),
    ];

    let mut rng = rand::thread_rng();

    let mentions = parse_mentions("@画师 你好");
    let responder = director
        .decide_responder(&mentions, &known, &mut rng)
        .unwrap();
    assert_eq!(responder, cid("char_00000002"));

    let mentions2 = parse_mentions("@char_00000001 你好");
    let responder2 = director
        .decide_responder(&mentions2, &known, &mut rng)
        .unwrap();
    assert_eq!(responder2, cid("char_00000001"));
}

#[test]
fn multi_char_director_hard_cap_forces_user_input() {
    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let mut director = MultiCharDirector::new(chars);

    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
    ];

    let mut rng = rand::thread_rng();

    for _ in 0..10 {
        director.advance_round_robin();
        director.record_speech(&cid("char_00000001"));
    }

    let responder = director.decide_responder(&[], &known, &mut rng);
    assert!(
        responder.is_none(),
        "Should require user input after hard cap"
    );
}

#[test]
fn multi_char_director_user_input_resets_counter() {
    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let mut director = MultiCharDirector::new(chars);

    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
    ];

    let mut rng = rand::thread_rng();

    for _ in 0..10 {
        director.advance_round_robin();
        director.record_speech(&cid("char_00000001"));
    }

    assert!(director.decide_responder(&[], &known, &mut rng).is_none());

    director.record_user_input();

    assert!(director.decide_responder(&[], &known, &mut rng).is_some());
}

#[test]
fn multi_char_director_decay_functions() {
    let g = DecayFunction::Geometric;
    assert!((g.evaluate(0, 0.7) - 1.0).abs() < 0.01);
    assert!((g.evaluate(1, 0.7) - 0.7).abs() < 0.01);
    assert!((g.evaluate(2, 0.7) - 0.49).abs() < 0.01);

    let pg = DecayFunction::PowerLawGentle;
    assert!((pg.evaluate(0, 0.7) - 1.0).abs() < 0.01);
    assert!((pg.evaluate(1, 0.7) - 0.707).abs() < 0.01);

    let ps = DecayFunction::PowerLawSteep;
    assert!((ps.evaluate(0, 0.7) - 1.0).abs() < 0.01);
    assert!((ps.evaluate(1, 0.7) - 0.5).abs() < 0.01);

    let sig = DecayFunction::Sigmoid;
    assert!((sig.evaluate(0, 0.7) - 0.953).abs() < 0.01);
    assert!((sig.evaluate(3, 0.7) - 0.5).abs() < 0.01);

    let lin = DecayFunction::Linear;
    assert!((lin.evaluate(0, 0.7) - 1.0).abs() < 0.01);
    assert!((lin.evaluate(1, 0.7) - 0.85).abs() < 0.01);
    assert!((lin.evaluate(7, 0.7) - 0.0).abs() < 0.01);

    let step = DecayFunction::Step;
    assert!((step.evaluate_with_threshold(0, 4, 0.7) - 1.0).abs() < 0.01);
    assert!((step.evaluate_with_threshold(3, 4, 0.7) - 1.0).abs() < 0.01);
    assert!((step.evaluate_with_threshold(4, 4, 0.7) - 0.0).abs() < 0.01);
}

#[test]
fn multi_char_director_witness_filtering() {
    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let mut director = MultiCharDirector::new(chars);

    director.set_position(cid("char_00000001"), position("Earth", "Paris", "Cafe"));
    director.set_position(cid("char_00000002"), position("Earth", "Paris", "Station"));

    // 跨场景 = 听不到。以前这里返回剪过的 `"Hello 你好"`，而提示词那一头整段
    // 不给，同一条话在两条通道上是两种事实。剪枝不再是跨场景的处理方式。
    let text = "Hello *looks around* (waves) 你好（挥手）";
    assert_eq!(
        director.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002")),
        None,
        "Cafe 和 Station 三级不一致，观察者手里就没有这句话"
    );

    // 同场景 = 原样，一个字都不剪。
    director.set_position(cid("char_00000002"), position("Earth", "Paris", "Cafe"));
    let unfiltered = director
        .filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"))
        .expect("both are placed in the same scene");
    assert_eq!(unfiltered, text);
}

// =============================================================================
// PART 7: parse_mentions (@-mention extraction)
// =============================================================================

#[test]
fn parse_mentions_single_by_name() {
    let mentions = parse_mentions("@药师 你好");
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].name, "药师");
    assert_eq!(mentions[0].raw, "@药师");
}

#[test]
fn parse_mentions_single_by_char_id() {
    let mentions = parse_mentions("@char_00000123 你好");
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].name, "char_00000123");
}

#[test]
fn parse_mentions_multiple() {
    let mentions = parse_mentions("@药师 @画师 你们好");
    assert_eq!(mentions.len(), 2);
    assert_eq!(mentions[0].name, "药师");
    assert_eq!(mentions[1].name, "画师");
}

#[test]
fn parse_mentions_ignores_at_in_word() {
    let mentions = parse_mentions("user@药师");
    assert_eq!(
        mentions.len(),
        0,
        "at-sign inside a word should not be a mention"
    );
}

#[test]
fn parse_mentions_no_mentions() {
    let mentions = parse_mentions("你好世界");
    assert_eq!(mentions.len(), 0);
}

// =============================================================================
// PART 8: DirectorState — round-robin + interaction threshold
// =============================================================================

#[test]
fn director_state_round_robin() {
    let chars = vec![
        cid("char_00000001"),
        cid("char_00000002"),
        cid("char_00000003"),
    ];
    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
        (cid("char_00000003"), "渔翁".to_string()),
    ];
    let mut d = DirectorState::new(chars);

    let decision = d.decide(&[], &known);
    assert!(matches!(
        decision,
        DirectorDecision::CharacterResponse { character } if character == cid("char_00000001")
    ));
    d.record_response(&cid("char_00000001"));

    let decision = d.decide(&[], &known);
    assert!(matches!(
        decision,
        DirectorDecision::CharacterResponse { character } if character == cid("char_00000002")
    ));
}

#[test]
fn director_state_mention_overrides() {
    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
    ];
    let d = DirectorState::new(chars);

    let mentions = parse_mentions("@画师 你好");
    let decision = d.decide(&mentions, &known);
    assert!(matches!(
        decision,
        DirectorDecision::CharacterResponse { character } if character == cid("char_00000002")
    ));
}

#[test]
fn director_state_interaction_threshold_30_percent() {
    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let known: Vec<(CharacterId, String)> = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
    ];
    let mut d = DirectorState::new(chars).with_threshold(0.3);

    for _ in 0..10 {
        d.record_response(&cid("char_00000001"));
    }

    let decision = d.decide(&[], &known);
    assert!(
        matches!(decision, DirectorDecision::RequireUserInput { .. }),
        "Should require user input after too many consecutive character responses"
    );
}

#[test]
fn director_state_user_input_resets_counter() {
    let chars = vec![cid("char_00000001")];
    let known: Vec<(CharacterId, String)> = vec![(cid("char_00000001"), "药师".to_string())];
    let mut d = DirectorState::new(chars);

    for _ in 0..10 {
        d.record_response(&cid("char_00000001"));
    }

    d.record_user_input();

    let decision = d.decide(&[], &known);
    assert!(
        matches!(decision, DirectorDecision::CharacterResponse { .. }),
        "User input should reset interaction counter"
    );
}

// =============================================================================
// PART 9: Multi-character session — memory isolation via kernel
// =============================================================================

#[test]
fn session_kernel_multi_char_memory_isolation() {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test_session", &mut ids);
    kernel.start().unwrap();

    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::AfterTurns(5),
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();
    kernel
        .bind_character(
            cid("char_00000002"),
            LifecycleMode::AfterTurns(3),
            position("Earth", "London", "Station"),
        )
        .unwrap();
    kernel
        .bind_character(
            cid("char_00000003"),
            LifecycleMode::Manual,
            position("Mars", "Olympus", "Cave"),
        )
        .unwrap();

    assert_eq!(kernel.bound_characters().count(), 3);
    assert!(kernel.is_bound(&cid("char_00000001")));
    assert!(kernel.is_bound(&cid("char_00000002")));
    assert!(kernel.is_bound(&cid("char_00000003")));

    assert_eq!(kernel.completed_turns(&cid("char_00000001")).unwrap(), 0);
    assert_eq!(kernel.completed_turns(&cid("char_00000002")).unwrap(), 0);
    assert_eq!(kernel.completed_turns(&cid("char_00000003")).unwrap(), 0);

    kernel.record_turn_for(&cid("char_00000001")).unwrap();
    kernel.record_turn_for(&cid("char_00000001")).unwrap();
    kernel.record_turn_for(&cid("char_00000002")).unwrap();

    assert_eq!(kernel.completed_turns(&cid("char_00000001")).unwrap(), 2);
    assert_eq!(kernel.completed_turns(&cid("char_00000002")).unwrap(), 1);
    assert_eq!(kernel.completed_turns(&cid("char_00000003")).unwrap(), 0);

    let result = kernel.bind_character(
        cid("char_00000001"),
        LifecycleMode::Manual,
        position("Earth", "Paris", "Cafe"),
    );
    assert!(result.is_err(), "Duplicate binding should be rejected");

    let result = kernel.completed_turns(&cid("char_99999999"));
    assert!(result.is_err(), "Unbound character should be rejected");
}

// =============================================================================
// SUMMARY
// =============================================================================

#[test]
fn e2e_summary_all_components() {
    let pos = position("Realm", "Zone", "Scene").with_detail("Detail");
    assert_eq!(pos.to_string(), "Realm/Zone/Scene/Detail");
    let _health = HealthStatus::Normal;

    let speaker = position("Earth", "Paris", "Cafe");
    let observer = position("Earth", "Paris", "Station");
    let filtered = filter_witness_view("Hello *action* (note)", &speaker, &observer);
    let trimmed = filtered.trim();
    assert_eq!(trimmed, "Hello");
    assert!(!filtered.contains("action"));
    assert!(!filtered.contains("note"));

    let binding = CharacterBinding::new(
        cid("char_00000001"),
        LifecycleMode::AfterTurns(5),
        position("Earth", "Paris", "Cafe"),
    );
    assert_eq!(binding.relation_depth, 0);
    assert_eq!(binding.interaction_count, 0);

    let mentions = parse_mentions("@药师 @画师 你们好");
    assert_eq!(mentions.len(), 2);

    let chars = vec![cid("char_00000001"), cid("char_00000002")];
    let director = MultiCharDirector::new(chars.clone());
    let known = vec![
        (cid("char_00000001"), "药师".to_string()),
        (cid("char_00000002"), "画师".to_string()),
    ];
    let mut rng = rand::thread_rng();
    let mentions = parse_mentions("@画师 你好");
    let responder = director
        .decide_responder(&mentions, &known, &mut rng)
        .unwrap();
    assert_eq!(responder, cid("char_00000002"));

    let core = test_core();
    let d0 = core_summary(&core, 0);
    let d1 = core_summary(&core, 1);
    let d2 = core_summary(&core, 2);
    assert!(
        d0.len() < d1.len(),
        "depth 0 should be shorter than depth 1"
    );
    assert!(
        d1.len() < d2.len(),
        "depth 1 should be shorter than depth 2"
    );

    let card = test_card();
    let runtime = ColdStartRuntime::AfterTurns(0);
    let output = project_character_with_depth(&card, &runtime, 0);
    let summary = core_summary_of(&output);
    assert!(!summary.contains("Principles:"));
    assert!(!summary.contains("Role anchors:"));

    let mut dstate = DirectorState::new(chars.clone()).with_threshold(0.3);
    for _ in 0..10 {
        dstate.record_response(&cid("char_00000001"));
    }
    let decision = dstate.decide(&[], &known);
    assert!(matches!(
        decision,
        DirectorDecision::RequireUserInput { .. }
    ));

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::AfterTurns(5),
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();
    kernel
        .bind_character(
            cid("char_00000002"),
            LifecycleMode::AfterTurns(3),
            position("Earth", "London", "Station"),
        )
        .unwrap();
    kernel.record_turn_for(&cid("char_00000001")).unwrap();
    assert_eq!(kernel.completed_turns(&cid("char_00000001")).unwrap(), 1);
    assert_eq!(kernel.completed_turns(&cid("char_00000002")).unwrap(), 0);
}

#[test]
fn session_kernel_set_position_updates_binding() {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();

    // Update position
    kernel
        .set_position(
            &cid("char_00000001"),
            position("Earth", "London", "Station"),
        )
        .unwrap();

    let pos = kernel.position(&cid("char_00000001")).unwrap();
    assert_eq!(pos.realm.as_str(), "Earth");
    assert_eq!(pos.zone.as_str(), "London");
    assert_eq!(pos.scene.as_str(), "Station");
}

#[test]
fn session_kernel_set_health_updates_binding() {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();

    assert_eq!(
        kernel.health(&cid("char_00000001")).unwrap(),
        HealthStatus::Normal
    );

    kernel
        .set_health(&cid("char_00000001"), HealthStatus::Dead)
        .unwrap();

    assert_eq!(
        kernel.health(&cid("char_00000001")).unwrap(),
        HealthStatus::Dead
    );
}

#[test]
fn session_kernel_character_positions_returns_all() {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();
    kernel
        .bind_character(
            cid("char_00000002"),
            LifecycleMode::Manual,
            position("Earth", "London", "Station"),
        )
        .unwrap();

    let positions = kernel.character_positions();
    assert_eq!(positions.len(), 2);
    assert_eq!(
        positions.get(&cid("char_00000001")).unwrap().zone.as_str(),
        "Paris"
    );
    assert_eq!(
        positions.get(&cid("char_00000002")).unwrap().zone.as_str(),
        "London"
    );
}

#[test]
fn heal_director_sync_removes_non_communicative() {
    // Bug 1 fix: /heal death → director removes that character
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();
    kernel
        .bind_character(
            cid("char_00000002"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();

    // Simulate director initialization: filter communicative
    let initial: Vec<CharacterId> = kernel
        .bound_characters()
        .filter(|id| {
            kernel.binding(id).ok().map_or(true, |b| {
                dio_core::session::position::is_communicative(b.health)
            })
        })
        .cloned()
        .collect();
    assert_eq!(initial.len(), 2);

    // Simulate /heal: set char_00000001 to Dead
    kernel
        .set_health(&cid("char_00000001"), HealthStatus::Dead)
        .unwrap();

    // After heal, char_00000001 should not be in director rotation
    let after: Vec<CharacterId> = kernel
        .bound_characters()
        .filter(|id| {
            kernel.binding(id).ok().map_or(true, |b| {
                dio_core::session::position::is_communicative(b.health)
            })
        })
        .cloned()
        .collect();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].as_str(), "char_00000002");
}

#[test]
fn heal_director_sync_adds_back_communicative() {
    // Bug 1 fix: /heal normal → director adds that character back
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("test", &mut ids);
    kernel.start().unwrap();
    kernel
        .bind_character(
            cid("char_00000001"),
            LifecycleMode::Manual,
            position("Earth", "Paris", "Cafe"),
        )
        .unwrap();

    // Set to Dead
    kernel
        .set_health(&cid("char_00000001"), HealthStatus::Dead)
        .unwrap();

    // Set back to Normal
    kernel
        .set_health(&cid("char_00000001"), HealthStatus::Normal)
        .unwrap();

    let after: Vec<CharacterId> = kernel
        .bound_characters()
        .filter(|id| {
            kernel.binding(id).ok().map_or(true, |b| {
                dio_core::session::position::is_communicative(b.health)
            })
        })
        .cloned()
        .collect();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].as_str(), "char_00000001");
}
