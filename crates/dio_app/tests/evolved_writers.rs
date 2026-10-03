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
    let specs = chat_tool_specs();
    for (name, _) in WRITERS {
        assert!(
            specs.iter().any(|s| s.name == name),
            "{name} must be advertised"
        );
    }
}

/// ⭐ No owner parameter, on any of the three — the same rule as
/// `set_own_emotional_state`, and the reason is structural rather than a check.
#[test]
fn no_evolved_writer_names_an_owner() {
    for (name, _) in WRITERS {
        let spec = chat_tool_specs()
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

/// ⭐ The durable half: what the kernel holds is what the store holds, and a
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
