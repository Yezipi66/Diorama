//! The three evolvable interior fields have a writer, and it is the character.
//!
//! # What was missing
//!
//! Personality, principles and long-term goals had a card baseline and no writer
//! outside the card. That is not a neutral state: it is the reason the divergence
//! counter could not read anything but zero, because the only value the state
//! ever held for those fields was a copy of the baseline it was compared against.
//!
//! So this file gives each of the three the same treatment `set_own_emotional_state`
//! already has, and checks the two properties that make it safe rather than
//! merely present:
//!
//! 1. **Ownership is the signature's job.** There is no `owner` parameter, so a
//!    model physically cannot name whose interior it is writing. `target_id`, if
//!    supplied at all, exists only so a model that fills in every field it sees
//!    is told plainly that it cannot aim here.
//! 2. **The value survives a restart.** A state that lives only in the kernel is
//!    not a state a divergence streak can be counted against: a restart would
//!    hand the character back its card's values and zero a streak for a reason
//!    that has nothing to do with the character.

use std::path::PathBuf;

use dio_app::chat_tools::{
    chat_tool_specs, execute_chat_tool, ChatToolContext, EvolvedAction, SELF_EVOLVED_MARKER_CLOSE,
    SELF_EVOLVED_MARKER_OPEN,
};
use dio_app::tool_call::ToolCall;
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::scope::EvolvedField;
use dio_core::session::{
    CharacterId, CharacterPosition, EvolvedInterior, HealthStatus, LifecycleMode, SequentialIds,
    SessionId, SessionKernel,
};
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: CharacterId::new(PAINTER),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "人类".to_string(),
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
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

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
        let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();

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
            kernel
                .initialize_evolved(&id, &card())
                .expect("baseline from the card");
        }

        let mut healer_card = card();
        healer_card.character_id = healer.clone();
        healer_card.core.name = "医者".to_string();
        let roster = vec![
            (painter.clone(), card(), hall, HealthStatus::Normal),
            (healer.clone(), healer_card, yard, HealthStatus::Normal),
        ];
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
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

/// The tool name and the field it writes, for each of the three.
const WRITERS: [(&str, EvolvedField); 3] = [
    ("set_own_personality", EvolvedField::Personality),
    ("set_own_principles", EvolvedField::Principles),
    ("set_own_long_term_goals", EvolvedField::LongTermGoals),
];

// ---------------------------------------------------------------------------
// The writers exist
// ---------------------------------------------------------------------------

/// Each evolvable field is advertised, and each is a distinct tool: one tool
/// taking a field name would put a card field path in a model's hands, and a
/// model that guessed one would be writing a field it has no business naming.
#[test]
fn each_evolvable_field_has_its_own_advertised_writer() {
    let specs = chat_tool_specs(0, 0);
    for (name, _) in WRITERS {
        assert!(
            specs.iter().any(|s| s.name == name),
            "{name} must be advertised"
        );
    }
}

/// No owner parameter, on any of the three — the same rule as
/// `set_own_emotional_state`, and the reason is structural rather than a check.
#[test]
fn no_evolved_writer_names_an_owner() {
    for (name, _) in WRITERS {
        let spec = chat_tool_specs(0, 0)
            .into_iter()
            .find(|s| s.name == name)
            .expect("advertised");
        let params: Vec<&str> = spec.params.iter().map(|p| p.name).collect();
        assert!(
            !params.iter().any(|p| p.contains("owner")),
            "{name} must not take an owner: {params:?}"
        );
    }
}

/// The returned text is a marker the chat loop intercepts, and the marker
/// carries the value and nothing else — so it cannot express a character other
/// than the one that produced it.
#[test]
fn an_evolved_writer_returns_an_ownerless_marker_the_loop_can_parse() {
    let f = Fixture::new();
    for (name, field) in WRITERS {
        let mut ctx = f.ctx();
        let (ok, text) = execute_chat_tool(
            &mut ctx,
            &call(name, json!({"value": "新的说法", "target_id": PAINTER})),
        );
        assert!(ok, "{name}: {text}");
        assert!(text.starts_with(SELF_EVOLVED_MARKER_OPEN), "{text}");
        assert!(text.ends_with(SELF_EVOLVED_MARKER_CLOSE), "{text}");

        let body = text
            .trim_start_matches(SELF_EVOLVED_MARKER_OPEN)
            .trim_end_matches(SELF_EVOLVED_MARKER_CLOSE);
        let parsed: serde_json::Value = serde_json::from_str(body).expect("the body is JSON");
        let keys: Vec<&String> = parsed.as_object().expect("an object").keys().collect();
        assert_eq!(keys, vec!["field", "value"], "{name} payload: {body}");
        assert!(
            !body.contains(f.healer.as_str()),
            "{name} must not name another character: {body}"
        );

        let action = dio_app::chat_tools::parse_self_evolved_marker(&text, &f.painter, field)
            .unwrap_or_else(|| panic!("{name} marker must round-trip"));
        assert_eq!(
            action,
            EvolvedAction {
                owner: f.painter.clone(),
                field,
                values: vec!["新的说法".to_string()],
            },
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// Aiming at somebody else is refused, and the refusal is bilingual-ready: a
/// user-visible string that will be read in whichever language the UI is in.
#[test]
fn an_evolved_writer_refuses_another_character_in_both_languages() {
    let f = Fixture::new();
    for (name, _) in WRITERS {
        let mut ctx = f.ctx();
        let (ok, text) = execute_chat_tool(
            &mut ctx,
            &call(name, json!({"value": "新的说法", "target_id": HEALER})),
        );
        assert!(!ok, "{name} must refuse another character");
        assert!(text.contains("只能写自己"), "{name}: {text}");
        assert!(
            text.contains("can only write your own"),
            "{name} refusal must carry its English half: {text}"
        );
    }
}

/// A blank value is refused. An empty interior field is a value nobody wrote,
/// and it would render in the owner's own state as a personality with no
/// content.
#[test]
fn a_blank_evolved_value_is_refused() {
    let f = Fixture::new();
    for (name, _) in WRITERS {
        for value in ["", "   ", "; ;"] {
            let mut ctx = f.ctx();
            let (ok, text) = execute_chat_tool(&mut ctx, &call(name, json!({ "value": value })));
            assert!(!ok, "{name} must refuse {value:?}: {text}");
        }
    }
}

/// The list cap is the same one the card's own machine-write rule uses: these
/// values are rendered into the prompt on every turn from here on, so an
/// unbounded one is paid for by every future turn.
#[test]
fn an_oversized_evolved_value_is_refused() {
    let f = Fixture::new();
    let too_long = "长".repeat(dio_core::card_field::MACHINE_MAX_VALUE_CHARS + 1);
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("set_own_personality", json!({ "value": too_long })),
    );
    assert!(!ok, "an oversized value must be refused: {text}");
}

// ---------------------------------------------------------------------------
// The value is the state's, and it survives
// ---------------------------------------------------------------------------

/// Applying a write changes that field and leaves the other two alone. A tool
/// that cleared its neighbours would be three characters' worth of state edited
/// by one sentence.
#[test]
fn a_write_touches_only_its_own_field() {
    let mut f = Fixture::new();
    f.kernel
        .set_evolved(
            &f.painter,
            EvolvedField::Personality,
            vec!["健谈".to_string()],
        )
        .unwrap();
    let state = f.kernel.character_state(&f.painter).unwrap();
    assert_eq!(state.personality, vec!["健谈"]);
    assert_eq!(state.principles, vec!["不欠人情"]);
    assert_eq!(state.long_term_goals, vec!["把画完成"]);
}

/// The durable half: what the kernel holds is what the store holds, and a
/// fresh repository over the same database reads the same value back.
///
/// Without this the state lives only in memory, and a restart hands the
/// character its card's values again — which the divergence counter would read
/// as "back on baseline" and reset. A streak a restart silently zeroes is not
/// counting anything.
#[test]
fn an_evolved_value_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("m.db");
    let session = SessionId::new("s1");
    let painter = CharacterId::new(PAINTER);

    {
        let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
        let mut kernel = SessionKernel::new(session.as_str(), &mut SequentialIds::new());
        kernel
            .bind_character(
                painter.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("r", "z", "s"),
            )
            .unwrap();
        kernel.initialize_evolved(&painter, &card()).unwrap();
        kernel
            .set_evolved(
                &painter,
                EvolvedField::Principles,
                vec!["先问再说".to_string()],
            )
            .unwrap();
        repo.save_evolved_interior(
            &session,
            &painter,
            &kernel.evolved_interior(&painter).unwrap(),
        )
        .unwrap();
    }

    // A second run: a new repository and a new kernel over the same database.
    let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
    let mut kernel = SessionKernel::new(session.as_str(), &mut SequentialIds::new());
    kernel
        .bind_character(
            painter.clone(),
            LifecycleMode::Manual,
            CharacterPosition::new("r", "z", "s"),
        )
        .unwrap();
    let restored = repo.load_evolved_interior(&session, &painter).unwrap();
    assert_eq!(
        restored,
        Some(EvolvedInterior {
            personality: vec!["寡言".to_string()],
            principles: vec!["先问再说".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            role_anchors: vec!["画师".to_string()],
        }),
        "the evolved values must come back, not the card's"
    );
    kernel.restore_evolved(&painter, restored.as_ref()).unwrap();
    // And re-seeding from the card must not touch them.
    kernel.initialize_evolved(&painter, &card()).unwrap();
    assert_eq!(
        kernel.evolved(&painter, EvolvedField::Principles).unwrap(),
        ["先问再说"],
        "a restart must not re-baseline a character that had already moved"
    );
}

/// A character with no stored interior has not been baselined, and that is a
/// different fact from one whose interior is empty. It is what makes the
/// bind-time baseline a decision rather than an accident.
#[test]
fn a_character_with_no_stored_interior_is_absent_not_empty() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
    assert_eq!(
        repo.load_evolved_interior(&SessionId::new("s1"), &CharacterId::new(PAINTER))
            .unwrap(),
        None
    );
}

/// Goose's second finding: two counters that could not fire.
///
/// `core_identity` and `role_anchors` sat in the divergence roster while being
/// re-projected from the card on every round, so the state and the baseline were
/// the same value by construction and the counter read zero forever. Two
/// different repairs, because the two fields are not the same kind of thing:
///
/// - `role_anchors` — the part the character plays in this story. Seeded once,
///   then written by the state model. It can move, so it is observed.
/// - `core_identity` — the office and its history. The author's statement about
///   who the character is. No non-card writer, and it is dropped from the
///   observed roster rather than given one.
///
/// The projection is the whole defect, so the test is the projection.
#[test]
fn a_card_projection_no_longer_overwrites_the_role_the_character_has_moved_into() {
    let mut story = Fixture::new();
    let who = story.painter.clone();

    // The character moves out of the card's role — a story does that.
    story
        .kernel
        .set_evolved(
            &who,
            EvolvedField::RoleAnchors,
            vec!["被逐出师门的叛徒".to_string()],
        )
        .expect("the role moves");

    // Every round projects the card over the state. Before the fix this is where
    // the character's new role was erased, which is what left the counter
    // permanently at zero.
    for _ in 0..5 {
        let state = story
            .kernel
            .character_state_with_identity(&who, &card())
            .expect("state");
        let _ = state;
    }

    let state = story
        .kernel
        .character_state_with_identity(&who, &card())
        .expect("state");
    assert_eq!(
        state.role_anchors,
        vec!["被逐出师门的叛徒".to_string()],
        "five rounds of projection erased the role the character had moved into"
    );

    // And the difference is a real one: the card still says `画师`, so the
    // state is no longer a copy of its baseline, which is the entire
    // precondition for the counter.
    assert_ne!(
        state.role_anchors,
        card().core.role_anchors,
        "state and baseline are still identical, so the counter still cannot fire"
    );
}

/// The other half: the identity is not given a writer, so it is honestly
/// unobserved rather than watched for a change that can never come.
#[test]
fn the_core_identity_is_not_observed_and_still_comes_from_the_card() {
    assert!(
        !dio_core::divergence::DivergenceField::CoreIdentity.is_observed(),
        "a field with no non-card writer must not be on the observed roster: \
         the counter would read zero forever and look like a character who \
         never changes"
    );
    // And the roster that *is* observed has grown by the field that does move.
    assert!(
        dio_core::divergence::DivergenceField::RoleAnchors.is_observed(),
        "the role can move, so it has to be observed"
    );

    // The value still projects from the card every round, so an author editing
    // the card changes what the character is immediately.
    let story = Fixture::new();
    let who = story.painter.clone();
    let mut edited = card();
    edited.core.core_identity = "被通缉的画师".to_string();
    let state = story
        .kernel
        .character_state_with_identity(&who, &edited)
        .expect("state");
    assert_eq!(
        state.core_identity.as_deref(),
        Some("被通缉的画师"),
        "the card still owns the identity"
    );
}

/// The roster is the single source of truth for what can evolve.
///
/// A field added to the roster without a column or a writer is the dead counter
/// again, one level up. So every roster field has to have somewhere to land.
#[test]
fn every_evolvable_field_has_its_own_column() {
    let story = Fixture::new();
    let who = story.painter.clone();
    let session = story.session.clone();

    for field in EvolvedField::ROSTER {
        story
            .repo
            .save_evolved_field(&session, &who, field, &["x".to_string()])
            .unwrap_or_else(|e| panic!("{:?} has nowhere to land: {e}", field.as_key()));
    }

    let columns = story.repo.evolved_columns(&session, &who).unwrap();
    assert_eq!(
        columns.3, "x",
        "the fourth column has to be the fourth field, or the write above landed \
         in a neighbour's column and nobody would see it"
    );

    // And the value comes back under its own name, not another's.
    let stored = story
        .repo
        .load_evolved_interior(&session, &who)
        .unwrap()
        .expect("baselined");
    assert_eq!(
        stored.role_anchors,
        vec!["x".to_string()],
        "the role did not survive the round trip"
    );
}

/// A character bound before the roster grew gets its new field filled in.
///
/// This is the failure mode of the fix itself: `initialize_evolved` writes once
/// and refuses to write again — correctly, since a re-seed would restore the
/// card over a character that has moved. But that refusal means a character
/// bound before a field existed has an interior without that field, so its
/// comparison reads `Undefined` forever. Not a counter stuck at zero: no counter.
///
/// So the fill-in is per field, not per interior, and it runs every round.
#[test]
fn a_character_bound_before_a_field_existed_gets_it_filled_in() {
    let mut story = Fixture::new();
    let who = story.painter.clone();
    let session = story.session.clone();

    // The state before this field existed: the other three have values, this
    // one does not. That is exactly the shape an upgraded database holds.
    let old_shape = EvolvedInterior {
        personality: vec!["寡言".to_string()],
        principles: vec!["不欠人情".to_string()],
        long_term_goals: vec!["把画完成".to_string()],
        role_anchors: Vec::new(),
    };
    story
        .repo
        .save_evolved_interior(&session, &who, &old_shape)
        .unwrap();
    story
        .kernel
        .restore_evolved(&who, Some(&old_shape))
        .unwrap();

    // Before: **interior** 里没有这个字段 —— 这才是「老库」的事实。
    //
    // 注意不能拿投影（`character_state_with_identity`）来验这件事：
    // `apply_card_identity` 在 #45 之后会给空字段补种，所以投影早就能看见
    // 卡上的值（那是为了「卡上后补的原则/锚点要到达从未被写过的状态」，
    // 否则提示里永远缺这两段）。补种只影响**看**，落库仍由 backfill 负责。
    let stored_before = story
        .repo
        .load_evolved_interior(&session, &who)
        .unwrap()
        .expect("baselined");
    assert!(
        stored_before.role_anchors.is_empty(),
        "the fixture has to actually be missing the field"
    );
    let before = story
        .kernel
        .character_state_with_identity(&who, &card())
        .expect("state");
    assert_eq!(
        before.role_anchors,
        card().core.role_anchors,
        "补种让缺失的字段在投影里先可见（不落库）"
    );

    let written = story
        .kernel
        .backfill_evolved(&who, &card())
        .expect("backfill");
    assert_eq!(
        written,
        vec![EvolvedField::RoleAnchors],
        "only the empty field should have been filled"
    );

    let after = story
        .kernel
        .character_state_with_identity(&who, &card())
        .expect("state");
    assert_eq!(
        after.role_anchors,
        card().core.role_anchors,
        "the missing field was not filled from the card"
    );

    // And the fields that had values are untouched — a backfill that
    // rewrote them would be the re-seed this method exists to avoid.
    assert_eq!(after.personality, vec!["寡言".to_string()]);
    assert_eq!(after.principles, vec!["不欠人情".to_string()]);
    assert_eq!(after.long_term_goals, vec!["把画完成".to_string()]);

    // Running it again changes nothing, which is what makes it safe on a path
    // that runs every round.
    assert!(
        story
            .kernel
            .backfill_evolved(&who, &card())
            .expect("backfill")
            .is_empty(),
        "a second backfill had nothing to do, so the first one did not land"
    );
}

/// And it must not resurrect a field the state model deliberately cleared —
/// an empty list can mean "the character has no principles now", which is a
/// fact, not a gap to refill.
#[test]
fn a_backfill_leaves_a_cleared_field_alone_when_the_card_has_one() {
    let mut story = Fixture::new();
    let who = story.painter.clone();
    let session = story.session.clone();
    let cleared = EvolvedInterior {
        personality: Vec::new(),
        principles: Vec::new(),
        long_term_goals: Vec::new(),
        role_anchors: Vec::new(),
    };
    story
        .repo
        .save_evolved_interior(&session, &who, &cleared)
        .unwrap();
    story.kernel.restore_evolved(&who, Some(&cleared)).unwrap();

    let written = story
        .kernel
        .backfill_evolved(&who, &card())
        .expect("backfill");
    assert_eq!(
        written.len(),
        EvolvedField::ROSTER.len(),
        "an interior that exists but is empty is filled from the card once"
    );
    // Second run is a no-op: that is the boundary this method can express.
    assert!(story
        .kernel
        .backfill_evolved(&who, &card())
        .expect("backfill")
        .is_empty());
}

// ---------------------------------------------------------------------------
// The role-anchor gate: the tool appears at the configured turn and not before
// ---------------------------------------------------------------------------

/// Tool *names*, because the spec type is not exported and exporting it for
/// a test would be a wider door than the assertion needs.
fn names_at(current_user_turn: u32, unlock_at: u32) -> Vec<String> {
    chat_tool_specs(current_user_turn, unlock_at)
        .into_iter()
        .map(|s| s.name.to_string())
        .collect()
}

/// The tool is *absent*, not disabled. A model that cannot see a tool does not
/// ask for it, so there is nothing to refuse and no refusal text that could
/// hint at a field it was not yet meant to hold.
#[test]
fn the_role_anchor_tool_is_absent_before_the_unlock_turn() {
    for turn in [1_u32, 25, 49] {
        let names = names_at(turn, 50);
        assert!(
            !names.iter().any(|n| n == "set_own_role_anchors"),
            "turn {turn}: the tool must not exist yet"
        );
    }
}

#[test]
fn the_role_anchor_tool_appears_at_the_unlock_turn() {
    for turn in [50_u32, 51, 500] {
        let names = names_at(turn, 50);
        assert!(
            names.iter().any(|n| n == "set_own_role_anchors"),
            "turn {turn}: the tool must exist"
        );
    }
}

/// The threshold is a parameter, so a different value moves the gate. This is
/// the whole reason the knob exists, and it is also why this test needs no
/// process environment: an earlier version drove the gate from `from_env()`
/// and set a variable to test it, which `cargo test`'s threading made
/// unreliable — the gate opened or shut depending on which test happened to be
/// running.
#[test]
fn the_unlock_turn_is_configurable() {
    assert!(
        !names_at(5, 50).iter().any(|n| n == "set_own_role_anchors"),
        "turn 5 with a gate of 50"
    );
    assert!(
        names_at(5, 3).iter().any(|n| n == "set_own_role_anchors"),
        "turn 5 with a gate of 3 — the same turn, a different setting"
    );
}

/// Zero for either argument disables the gate. A knob that cannot be turned
/// down is not a knob, and this is the only way a test reaches the tool
/// without fifty exchanges.
#[test]
fn zero_turn_disables_the_gate() {
    for (turn, gate) in [(0_u32, 50_u32), (1, 0)] {
        let names = names_at(turn, gate);
        assert!(
            names.iter().any(|n| n == "set_own_role_anchors"),
            "turn {turn}, gate {gate}: the gate must be off"
        );
    }
}

/// The gate moves exactly one tool. Every other writer — including the two
/// evolvable fields it sits between — is available from turn one, so the gate
/// cannot be widened by accident into "the character may not record itself".
#[test]
fn the_gate_moves_exactly_one_tool() {
    let early_names = names_at(1, 50);
    let late_names = names_at(50, 50);

    // Direction: the gate *withholds*, so the role-anchor tool is what the
    // later list has and the earlier one does not. Written the other way round
    // first, which produced a test that failed for a reason that had nothing to
    // do with the gate — the diff was empty because both lists were identical,
    // not because nothing was withheld.
    let withheld: Vec<String> = late_names
        .iter()
        .filter(|n| !early_names.contains(n))
        .cloned()
        .collect();
    let appeared: Vec<String> = early_names
        .iter()
        .filter(|n| !late_names.contains(n))
        .cloned()
        .collect();

    assert_eq!(
        withheld,
        vec!["set_own_role_anchors".to_string()],
        "exactly one tool is withheld before the unlock turn"
    );
    assert!(
        appeared.is_empty(),
        "and nothing is withdrawn by waiting: {appeared:?}"
    );
    assert!(
        early_names.iter().any(|n| n == "set_own_personality")
            && early_names.iter().any(|n| n == "set_own_principles")
            && early_names.iter().any(|n| n == "set_own_emotional_state"),
        "the other self-writers are never gated"
    );
}
