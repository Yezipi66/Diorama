//! `recall_world_lorebook`: the design intent's read-back channel for a
//! character's own understanding of the world.
//!
//! # The claim under test
//!
//! The design intent says a character that has lived through the opening window
//! "可经 recall_world_lorebook 工具返回来读" — can read its own reading back. This
//! file pins the three things that could silently be wrong:
//!
//! - the tool **exists** on the chat surface, and takes no target: it is a read
//!   of the caller's own interior, like `get_own_card` and `recall_memories`;
//! - it returns **the caller's** reading, verbatim, when one exists;
//! - it returns the **absent** message — never blank text, never another
//!   character's reading — when the caller has not formed a view yet.
//!
//! # Why the absent case is the interesting half
//!
//! A character with no reading and a character whose reading is blank are
//! different states (`RoleWorld::is_empty` draws the same line), and only the
//! first is one a caller can act on. A tool that returned an empty string would
//! look identical to a successful read to the model, and a tool that reached
//! across characters would be a leak of exactly the kind the boundary tests
//! exist to catch. Both are asserted here rather than trusted.

use dio_app::chat_tools::{chat_tool_specs, execute_chat_tool, ChatToolContext};
use dio_app::tool_call::ToolCall;
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SessionId, SessionKernel,
};
use dio_lorebook::roleworld::{RoleWorldSource, RoleWorldStore};
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000201";
const HEALER: &str = "char_00000202";

const READING: &str = "这座城宵禁时钟楼敲十三下。我信不过穿铁甲的人。";

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    kernel: SessionKernel,
    session: SessionId,
    painter: CharacterId,
    healer: CharacterId,
    roster: Vec<(
        CharacterId,
        dio_core::character_card::CharacterCard,
        CharacterPosition,
        HealthStatus,
    )>,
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

    fn ctx<'a>(&'a self, me: &'a CharacterId) -> ChatToolContext<'a> {
        ChatToolContext {
            session: &self.session,
            self_id: me,
            roster: &self.roster,
            kernel: &self.kernel,
            repo: &self.repo,
            current_seq: 3,
            queue: None,
            cards_dir: "",
            settings: settings(),

            card_request_available: &false,

            player: None,
        }
    }
}

fn settings() -> &'static dio_app::Settings {
    static SETTINGS: std::sync::OnceLock<dio_app::Settings> = std::sync::OnceLock::new();
    SETTINGS.get_or_init(dio_app::Settings::default)
}

fn card(character: &str, name: &str) -> dio_core::character_card::CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": character,
        "core": {
            "name": name,
            "species": "human",
            "core_identity": "identity",
            "core_personality": ["calm"],
            "core_principles": ["honest"],
            "role_anchors": ["anchor"]
        }
    }))
    .expect("fixture card parses")
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

// ---------------------------------------------------------------------------
// Surface
// ---------------------------------------------------------------------------

/// The tool is on the chat surface, and it is a read of the caller's own
/// interior: no target parameter, because there is nobody else's reading to aim
/// at. A parameter here would be a way to reach a second character's conclusions
/// about the world, which is exactly the leak the boundary tests guard.
#[test]
fn the_tool_is_on_the_surface_and_takes_no_target() {
    let specs = chat_tool_specs(0, 0);
    let spec = specs
        .iter()
        .find(|s| s.name == "recall_world_lorebook")
        .expect("the read-back channel is a callable");

    assert!(
        spec.params.is_empty(),
        "the reading is the caller's own; a parameter would be a way to aim at \
         somebody else: {:?}",
        spec.params
    );
}

// ---------------------------------------------------------------------------
// Read
// ---------------------------------------------------------------------------

/// A character that has formed a view reads it back, verbatim.
///
/// The content is the store's, not a paraphrase: this tool is a read, and a read
/// that rewrote the text would be a second author of the character's position.
#[test]
fn a_character_reads_its_own_reading_back_verbatim() {
    let f = Fixture::new();
    f.repo
        .write_role_world(
            &f.session,
            &f.painter,
            READING,
            RoleWorldSource::Initial,
            1_700_000_000_000,
        )
        .expect("write the reading");

    let mut ctx = f.ctx(&f.painter);
    let (ok, text) = execute_chat_tool(&mut ctx, &call("recall_world_lorebook", json!({})));

    assert!(ok, "the read succeeded: {text}");
    assert!(
        text.contains(READING),
        "the character's own reading comes back intact: {text}"
    );
}

// ---------------------------------------------------------------------------
// Absent
// ---------------------------------------------------------------------------

/// A character that has not formed a view is told so — not handed an empty
/// string.
///
/// An empty result would be indistinguishable from a successful read to the
/// model, and "has no position" is the state a caller can actually act on.
#[test]
fn a_character_with_no_reading_is_told_it_has_none() {
    let f = Fixture::new();
    let mut ctx = f.ctx(&f.painter);

    let (ok, text) = execute_chat_tool(&mut ctx, &call("recall_world_lorebook", json!({})));

    assert!(ok, "an absent reading is not a tool failure: {text}");
    assert!(
        !text.trim().is_empty(),
        "absent is not blank — blank would read as an empty view: {text:?}"
    );
    assert!(
        !text.contains(READING),
        "nothing was invented for a character that has not formed a view: {text}"
    );
}

/// The reading is keyed by `(session, character)`, so another character's view of
/// the world is not reachable — even when that other character has one.
#[test]
fn another_characters_reading_is_not_reachable() {
    let f = Fixture::new();
    f.repo
        .write_role_world(
            &f.session,
            &f.healer,
            READING,
            RoleWorldSource::Periodic,
            1_700_000_000_000,
        )
        .expect("write the healer's reading");

    let mut ctx = f.ctx(&f.painter);
    let (ok, text) = execute_chat_tool(&mut ctx, &call("recall_world_lorebook", json!({})));

    assert!(ok, "the read succeeded: {text}");
    assert!(
        !text.contains(READING),
        "the painter does not hold the healer's conclusions: {text}"
    );
}
