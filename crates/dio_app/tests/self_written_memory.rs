//! A character writing its own memory, end to end, and what the user sees.
//!
//! # The four things that had to be true at once
//!
//! The unit tests in `self_write`, `display` and `voice` each prove one piece.
//! This file exists because the pieces are only worth anything together, and
//! because the two failure modes that matter most here are *silent*:
//!
//! 1. **A conformant write reaches the store and nothing else does.** Every
//!    observed bad body — a judgement, a bare feeling, a placeholder — must not
//!    land, and a mechanical fault must not stop one landing.
//! 2. **The user sees no trace of the mechanism.** Not the tool name, not the
//!    arguments, and not a character id. A user watching a roleplay should not
//!    be able to tell that a database write happened at all.
//! 3. **The model still sees the id.** This is the half that a global
//!    id→name substitution would quietly break, and the reason the display
//!    function has one set of callers rather than being applied on the way out
//!    of `recall_memories`.
//! 4. **A write zeroes that character's silence counter**, and only that
//!    character's.
//!
//! # Why duplicate names get their own test
//!
//! The whole reason the body carries an id is that a name cannot be relied on.
//! Two characters called 阿宁 is not a contrived case — it is the case the design
//! is for — so it is exercised here rather than argued about in a comment.

use std::path::PathBuf;

use dio_app::chat_tools::{
    execute_chat_tool, parse_self_memory_marker, ChatToolContext, SELF_MEMORY_MARKER_OPEN,
};
use dio_app::self_write::{self, SelfWrite};
use dio_app::tool_call::{parse_tool_calls, strip_tool_lines, ToolCall};
use dio_app::voice;
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::memory::{ActiveMemoryHeadSource, CharacterMemoryScope};
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SequentialIds, SessionId,
    SessionKernel,
};
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";
const TWIN: &str = "char_00000003";

/// A card whose personality is unmistakably a hard soldier's. Every test that
/// checks the user-facing line uses this, because the Owner named "a soft line
/// handed to a hard man" as the failure to design out and a test that used a
/// neutral card would not catch it.
fn stoic_card(id: &str) -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: CharacterId::new(id),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "人类".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["冷硬".to_string(), "寡言".to_string()],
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
    twin: CharacterId,
    roster: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("m.db");
        let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();

        let mut ids = SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new(PAINTER);
        let healer = CharacterId::new(HEALER);
        let twin = CharacterId::new(TWIN);
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        for (id, pos) in [
            (painter.clone(), hall.clone()),
            (healer.clone(), hall.clone()),
            (twin.clone(), hall.clone()),
        ] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, pos)
                .expect("bind");
        }

        // The twin carries the healer's name on purpose: the roster may hold
        // two people called 医者, and every association in this file has to
        // survive that.
        let mut healer_card = stoic_card(HEALER);
        healer_card.core.name = "医者".to_string();
        let mut twin_card = stoic_card(TWIN);
        twin_card.core.name = "医者".to_string();
        let mut painter_card = stoic_card(PAINTER);
        painter_card.core.name = "画师".to_string();

        let roster = vec![
            (
                painter.clone(),
                painter_card,
                hall.clone(),
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                healer_card,
                hall.clone(),
                HealthStatus::Normal,
            ),
            (twin.clone(), twin_card, hall, HealthStatus::Normal),
        ];
        Self {
            _dir: dir,
            _db: db,
            repo,
            kernel,
            session: SessionId::new("s1"),
            painter,
            healer,
            twin,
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
            // A test session has no background queue, so the submit tools
            // refuse in-character rather than pretending to have acted.
            queue: None,
            cards_dir: "",
            settings: Self::test_settings(),

            card_request_available: &false,

            player: None,
        }
    }

    /// The memories currently in `who`'s head, oldest first.
    fn memories(&self, who: &CharacterId) -> Vec<String> {
        let scope = CharacterMemoryScope::new(self.session.clone(), who.clone());
        self.repo
            .active_memory_heads_for(&scope)
            .expect("read")
            .into_iter()
            .map(|h| h.content.body)
            .collect()
    }

    /// What `recall_memories` hands the model, verbatim.
    fn what_the_model_reads(&self) -> String {
        let mut ctx = self.ctx();
        let call = ToolCall {
            name: "recall_memories".into(),
            args: json!({"query": "箭"}).as_object().unwrap().clone(),
        };
        execute_chat_tool(&mut ctx, &call).1
    }

    /// The id → name map the display layer is given, built the way `chat.rs`
    /// builds it from the live roster.
    fn names(&self) -> std::collections::BTreeMap<CharacterId, String> {
        self.roster
            .iter()
            .map(|(id, card, ..)| (id.clone(), card.core.name.clone()))
            .collect()
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

fn a_good_write(actor: &str) -> serde_json::Value {
    json!({
        "actor_id": actor,
        "action": "替我挡下了一箭",
        "outcome": "箭擦着肩膀钉进木柱",
    })
}

/// Dispatch, then take the marker apart exactly as `chat.rs` does, then commit.
fn dispatch_and_commit(fx: &mut Fixture, args: serde_json::Value) -> Result<SelfWrite, String> {
    let mut ctx = fx.ctx();
    let (ok, result) = execute_chat_tool(&mut ctx, &call("write_own_memory", args));
    if !ok {
        return Err(result);
    }
    let marker = parse_self_memory_marker(&result, &fx.painter).ok_or("not a marker")?;
    let write = SelfWrite {
        owner: marker.owner,
        body: marker.body,
    };
    self_write::commit(&mut fx.repo, &fx.session, &write, 1).map_err(|e| e.to_string())?;
    Ok(write)
}

// ---------------------------------------------------------------------------
// 1. The write path
// ---------------------------------------------------------------------------

/// The happy path, asserted at every stage: the marker, the store, and the
/// scope it landed in.
#[test]
fn a_conformant_write_reaches_the_writers_own_memory() {
    let mut fx = Fixture::new();
    let write = dispatch_and_commit(&mut fx, a_good_write(HEALER)).expect("a legal write");

    assert!(
        write.body.contains(HEALER),
        "the id is in the body: {}",
        write.body
    );
    assert_eq!(fx.memories(&fx.painter), vec![write.body.clone()]);
    assert!(
        fx.memories(&fx.healer).is_empty(),
        "the owner is the caller: this is the painter's memory of the healer, \
         not the healer's memory"
    );
}

/// Each observed bad body is refused, and refusal means the store is
/// untouched — a gate that refused but still wrote would pass every
/// message-shape test and be completely broken.
#[test]
fn every_observed_bad_body_is_refused_and_nothing_lands() {
    for (label, args) in [
        (
            "a judgement of a person",
            json!({"actor_id": HEALER, "action": "他是个勇敢的人", "outcome": "大家都很佩服他"}),
        ),
        (
            "a bare feeling",
            json!({"actor_id": HEALER, "action": "我很感动", "outcome": "眼睛湿了"}),
        ),
        (
            "a placeholder for an event",
            json!({"actor_id": HEALER, "action": "今天发生了很多事", "outcome": "什么都记不清了"}),
        ),
        (
            "an actor who was never there",
            json!({"actor_id": "char_00000999", "action": "递了一把伞", "outcome": "我接住了"}),
        ),
    ] {
        let fx = Fixture::new();
        let mut ctx = fx.ctx();
        let (ok, message) = execute_chat_tool(&mut ctx, &call("write_own_memory", args));
        assert!(!ok, "{label} must be refused, got: {message}");
        assert!(
            fx.memories(&fx.painter).is_empty(),
            "{label} stored something"
        );
    }
}

/// A refusal names the part that is missing, because a model told only
/// 「不合格」 writes the same sentence again.
#[test]
fn a_refusal_says_which_part_is_missing() {
    let fx = Fixture::new();
    let mut ctx = fx.ctx();
    let (_, judgement) = execute_chat_tool(
        &mut ctx,
        &call(
            "write_own_memory",
            json!({"actor_id": HEALER, "action": "他是个勇敢的人", "outcome": "大家都很佩服他"}),
        ),
    );
    assert!(judgement.contains("action"), "names the field: {judgement}");

    let (_, stranger) = execute_chat_tool(
        &mut ctx,
        &call(
            "write_own_memory",
            json!({"actor_id": "char_00000999", "action": "递了一把伞", "outcome": "我接住了"}),
        ),
    );
    assert!(stranger.contains("actor_id"), "names the field: {stranger}");
}

// ---------------------------------------------------------------------------
// 2. M3 — mechanical faults are repaired, not refused
// ---------------------------------------------------------------------------

/// A truncated call still writes. This is the whole of M3: the model meant a
/// real event, mangled the container, and refusing it would teach it the tool
/// is unreliable — which is how a model stops calling a tool at all.
#[test]
fn a_truncated_call_is_repaired_and_the_write_lands() {
    let mut fx = Fixture::new();
    let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "替我挡下了一箭", "outcome": "箭擦着肩膀钉进木柱""#;

    // The strict parser sees nothing — it requires a complete object.
    assert!(
        parse_tool_calls(line).is_empty(),
        "a truncated line is not a call to the strict parser, and that is correct"
    );

    // The salvage pass finds it, and the loop dispatches what it recovered.
    let (raw, repair) = self_write::salvage_call(line).expect("one missing brace is mechanical");
    assert_eq!(repair, Some(self_write::Repair::UnclosedObject));
    let write = dispatch_and_commit(
        &mut fx,
        json!({"actor_id": raw.actor_id, "action": raw.action, "outcome": raw.outcome}),
    )
    .expect("the repaired write is legal");
    assert_eq!(fx.memories(&fx.painter), vec![write.body]);
}

/// The repair and the refusal are different mechanisms, and a closed brace does
/// not make a judgement into an event.
#[test]
fn a_repair_does_not_rescue_invalid_content() {
    let fx = Fixture::new();
    let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "他是个勇敢的人", "outcome": "大家都很佩服他""#;
    let (raw, _) = self_write::salvage_call(line).expect("the container was repairable");
    let mut ctx = fx.ctx();
    let (ok, _) = execute_chat_tool(
        &mut ctx,
        &call(
            "write_own_memory",
            json!({"actor_id": raw.actor_id, "action": raw.action, "outcome": raw.outcome}),
        ),
    );
    assert!(!ok, "the container was fine to fix; the content was not");
    assert!(fx.memories(&fx.painter).is_empty());
}

/// A name the scrubber does not know is treated as the character speaking, so
/// the new tool has to be in that list or its protocol lands in the transcript.
#[test]
fn the_tool_name_is_scrubbed_from_the_characters_own_speech() {
    let text = "（她顿了顿）\n{\"tool\": \"write_own_memory\", \"args\": {\"actor_id\": \
                \"char_00000102\", \"action\": \"挡下一箭\", \"outcome\": \"箭落地\"}}";
    let cleaned = strip_tool_lines(text);
    assert!(
        !cleaned.contains("write_own_memory") && !cleaned.contains("\"tool\""),
        "protocol reached the transcript: {cleaned}"
    );
    assert!(
        cleaned.contains("（她顿了顿）"),
        "the prose survives: {cleaned}"
    );
}

// ---------------------------------------------------------------------------
// 3. The two paths are different
// ---------------------------------------------------------------------------

/// The property the whole design turns on, asserted end to end through the
/// real store and the real recall tool: the model reads the id, the user reads
/// a name, and the *same* stored body produces both.
#[test]
fn the_model_reads_the_id_and_the_user_reads_a_name() {
    let mut fx = Fixture::new();
    let write = dispatch_and_commit(&mut fx, a_good_write(HEALER)).expect("legal");

    // Model side: `recall_memories` output, verbatim, no substitution anywhere.
    let for_the_model = fx.what_the_model_reads();
    assert!(
        for_the_model.contains(HEALER),
        "the model must see the id — retrieval, dedup and relationship updates \
         all resolve by it: {for_the_model}"
    );

    // User side: the same body, through the one display entry point.
    let names = fx.names();
    let resolver = dio_app::display::resolver_from(names);
    let for_the_user = dio_app::display::for_user(&write.body, &resolver);
    assert!(
        !for_the_user.contains("char_"),
        "the user must not see an id: {for_the_user}"
    );
    assert!(for_the_user.contains("医者"), "{for_the_user}");
}

/// Duplicate names. The two 医者 each resolve to their own entry, and neither
/// id crosses over — which is exactly what a name-keyed substitution would get
/// wrong, and what makes the id worth carrying in the first place.
#[test]
fn two_characters_with_the_same_name_do_not_cross_over_on_display() {
    let mut fx = Fixture::new();
    let first = dispatch_and_commit(&mut fx, a_good_write(HEALER)).expect("legal");
    let second = dispatch_and_commit(&mut fx, a_good_write(TWIN)).expect("legal");

    // The stored bodies are distinguishable even though the actions are not.
    assert_ne!(first.body, second.body, "the ids are what tell them apart");

    let names = fx.names();
    let resolver = dio_app::display::resolver_from(names);
    let shown_first = dio_app::display::for_user(&first.body, &resolver);
    let shown_second = dio_app::display::for_user(&second.body, &resolver);
    assert!(!shown_first.contains("char_") && !shown_second.contains("char_"));
    assert!(shown_first.contains("医者") && shown_second.contains("医者"));
}

/// A rename changes the name and not the id, so a body written before it
/// resolves to the **current** name. That is the correct answer — the id is what
/// the body recorded and it did not change — and it is why no migration is
/// needed when a character is renamed.
#[test]
fn a_renamed_character_still_resolves_because_the_id_did_not_change() {
    let mut fx = Fixture::new();
    let write = dispatch_and_commit(&mut fx, a_good_write(HEALER)).expect("legal");

    // Same body, a roster where the healer has been renamed.
    let mut renamed: std::collections::BTreeMap<CharacterId, String> = fx
        .roster
        .iter()
        .map(|(id, card, ..)| (id.clone(), card.core.name.clone()))
        .collect();
    renamed.insert(fx.healer.clone(), "药师".to_string());
    let resolver = dio_app::display::resolver_from(renamed);

    let shown = dio_app::display::for_user(&write.body, &resolver);
    assert!(
        shown.contains("药师"),
        "the memory does not go stale: {shown}"
    );
    assert!(!shown.contains("char_"));
}

/// An id the cast cannot name — a character who has left the session — never
/// reaches the user as a raw id. This is the decision the Owner was asked to
/// confirm; see `display::UNRESOLVED`.
#[test]
fn an_unresolvable_id_never_reaches_the_user_as_an_id() {
    let mut fx = Fixture::new();
    let write = dispatch_and_commit(&mut fx, a_good_write(HEALER)).expect("legal");
    // A resolver that knows nobody — the character has left the cast.
    let empty = std::collections::BTreeMap::new();
    let resolver = dio_app::display::resolver_from(empty);
    let shown = dio_app::display::for_user(&write.body, &resolver);
    assert!(!shown.contains("char_"), "{shown}");
    assert!(shown.contains(dio_app::display::UNRESOLVED), "{shown}");
}

// ---------------------------------------------------------------------------
// 4. M6 — the user sees no mechanism
// ---------------------------------------------------------------------------

/// The line the user is shown in place of the tool call. The card is a hard
/// soldier's, and the assertion is on the absence of every soft marker — the
/// failure the Owner named explicitly.
#[test]
fn the_line_the_user_sees_is_the_stoic_one_and_names_nothing() {
    let card = stoic_card(PAINTER);

    for salt in 0..8u64 {
        let line = voice::for_user(&card, salt);
        for marker in ["轻轻", "温柔", "体贴", "柔顺", "和善"] {
            assert!(
                !line.contains(marker),
                "a hard soldier was handed a line carrying {marker:?}: {line}"
            );
        }
        for leak in [
            "write_own_memory",
            "actor_id",
            "action",
            "outcome",
            "char_",
            "tool",
        ] {
            assert!(
                !line.contains(leak),
                "the user can see the mechanism ({leak:?}): {line}"
            );
        }
    }
}

/// The same run through the display layer — which is what `chat.rs` actually
/// prints — carries no id either.
#[test]
fn the_printed_line_carries_no_id() {
    let fx = Fixture::new();
    let names = fx.names();
    let resolver = dio_app::display::resolver_from(names);
    let printed = dio_app::display::for_user(voice::for_user(&stoic_card(PAINTER), 0), &resolver);
    assert!(!printed.contains("char_"), "{printed}");
}

/// The model's acknowledgement is a *different sentence* from the user's, so
/// one audience is never handed the other's text.
#[test]
fn the_model_and_the_user_are_told_different_sentences() {
    let card = stoic_card(PAINTER);
    for salt in 0..8u64 {
        assert_ne!(voice::for_model(&card, salt), voice::for_user(&card, salt));
    }
}

// ---------------------------------------------------------------------------
// 5. M2 — a write zeroes that character's counter
// ---------------------------------------------------------------------------

/// The counter is per character: a painter who writes does not reset the
/// healer's silence, which is the property that makes it a silence count rather
/// than a global cadence.
#[test]
fn a_write_resets_only_the_writers_own_silence() {
    use dio_app::self_write_counter::SelfWriteCounter;

    let mut counter = SelfWriteCounter::new();
    for _ in 0..50 {
        counter.observe_round([fx_painter(), fx_healer()]);
    }
    assert!(counter.is_due(&fx_painter()) && counter.is_due(&fx_healer()));

    counter.record_write(&fx_painter());

    assert_eq!(counter.silent_rounds(&fx_painter()), 0, "it wrote");
    assert!(
        counter.is_due(&fx_healer()),
        "the healer has not written, and the painter's memory is not a substitute"
    );
}

fn fx_painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn fx_healer() -> CharacterId {
    CharacterId::new(HEALER)
}

// ---------------------------------------------------------------------------
// 6. The tool surface
// ---------------------------------------------------------------------------

/// The surface moved 13 → 14 → 15 → 16 → 18. The fourteenth was the role-anchor
/// writer (gated behind its unlock turn, so this call with `0` sees it), the
/// sixteenth is the move writer, the eighteenth is the lorebook reader —
/// `recall_world_lorebook`, which reads the character's own reading of the world
/// back. Its writer half (`write_world_setting`) is deliberately **not** a tool:
/// the owner moved that to a background lane, so the surface carries the read
/// and not the write. The nineteenth is the state proposal —
/// `propose_character_state`, which lets a character ask to change somebody
/// else's state and routes the request to the owner for review. Every
/// self-write tool is self-owned like every other: there is no parameter
/// through which a model could aim at somebody else, because the owner is the
/// caller.
///
/// The count is a literal on purpose — see the note in
/// `pre_speech_self_check.rs` about why it is not derived from a constant. A
/// derived count would be true by construction and could not catch the commit
/// that adds a tool and forgets that adding a tool is a decision.
#[test]
fn the_tool_surface_is_nineteen_and_the_new_one_is_self_owned() {
    let specs = dio_app::chat_tools::chat_tool_specs(0, 0);
    assert_eq!(specs.len(), 19);

    let spec = specs
        .iter()
        .find(|s| s.name == "write_own_memory")
        .expect("the tool is advertised");
    for field in ["actor_id", "action", "outcome"] {
        assert!(
            spec.params.iter().any(|p| p.name == field),
            "{field} must be advertised: a model cannot fill in a field it was \
             never shown"
        );
    }
    assert!(
        !spec.params.iter().any(|p| p.name == "owner"),
        "there is deliberately no owner parameter: the owner is the caller"
    );
}

/// A `target_id` naming somebody else is refused, on the same rule as every
/// other self-owned writer.
#[test]
fn aiming_the_write_at_another_character_is_refused() {
    let fx = Fixture::new();
    let mut ctx = fx.ctx();
    let mut args = a_good_write(HEALER);
    args["target_id"] = json!(HEALER);
    let (ok, message) = execute_chat_tool(&mut ctx, &call("write_own_memory", args));
    assert!(!ok, "{message}");
    assert!(message.contains("只能写自己"), "{message}");
    assert!(fx.memories(&fx.painter).is_empty());
    // The twin exists in the roster under the healer's name; the refusal above
    // must not have reached either of them.
    assert!(fx.memories(&fx.twin).is_empty());
}

/// The marker is the only thing that reaches the transcript, and it never names
/// an owner — the same rule the other five markers obey.
#[test]
fn the_marker_carries_no_owner_and_a_forged_one_cannot_be_expressed() {
    let fx = Fixture::new();
    let mut ctx = fx.ctx();
    let (ok, result) = execute_chat_tool(&mut ctx, &call("write_own_memory", a_good_write(HEALER)));
    assert!(ok, "{result}");
    assert!(result.starts_with(SELF_MEMORY_MARKER_OPEN));

    let write = parse_self_memory_marker(&result, &fx.painter).expect("round-trips");
    assert_eq!(write.owner, fx.painter, "the caller is the owner");

    // A body that tries to name an owner is simply a body; there is no field
    // for it, so it cannot become a different character's write.
    let forged = format!("{SELF_MEMORY_MARKER_OPEN}{{\"owner\":\"{HEALER}\",\"body\":\"x\"}}]]");
    let parsed = parse_self_memory_marker(&forged, &fx.painter).expect("parses");
    assert_eq!(parsed.owner, fx.painter, "the owner is the caller, always");
}
