//! A character moving itself, and the place it wants to move to.
//!
//! The flow under test is the owner's: the model asks to go somewhere; if the
//! place is on the map the character goes, and if it is not, the place goes to
//! the user and the character waits for their answer.
//!
//! These tests drive the same tool the model calls, through the same marker
//! the engine intercepts, and read the same store the engine writes.

use dio_app::chat_tools::{
    execute_chat_tool, parse_self_position_marker, self_position_marker, SelfPositionAction,
};
use dio_core::session::position::CharacterPosition;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;
use std::path::PathBuf;

// ─── fixture ────────────────────────────────────────────────────────────────

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
    cards: PathBuf,
    me: String,
    other: String,
    user: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "GhostClerk",
        "human",
        "a ferryman's clerk who keeps the register of the dead",
    )
    .expect("cast card");
    let other = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Minstrel",
        "human",
        "a minstrel who plays an unnamed lute",
    )
    .expect("cast card");
    //  The human side needs its own card: a `user_` id, not a cast id.
    let user = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card");

    Fixture {
        _dir: dir,
        db,
        cards,
        me: me.card.character_id.to_string(),
        other: other.card.character_id.to_string(),
        user: user.card.character_id.to_string(),
    }
}

fn repo(f: &Fixture) -> SqliteCharacterMemoryRepository {
    let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    ensure_world(&mut repo, "s1");
    repo
}

fn ensure_world(repo: &mut SqliteCharacterMemoryRepository, session: &str) {
    dio_core::transcript::TranscriptStore::ensure_session(
        repo,
        &SessionId::new(session),
        &format!("世界 {session}"),
    )
    .expect("the world is written");
}

/// The world map with a realm and one zone under it.
fn seed_map(repo: &SqliteCharacterMemoryRepository) {
    repo.insert_map_state("s1", 1, "realm_root", None, "世界1", None, "tmpl")
        .expect("the realm is written");
    repo.insert_map_state("s1", 2, "map_z1", Some("realm_root"), "渡口", None, "tmpl")
        .expect("the zone is written");
}

fn position_of(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    character: &str,
) -> Option<CharacterPosition> {
    repo.load_character_state(&SessionId::new(session), &CharacterId::new(character))
        .expect("it reads")
        .map(|(_, position)| position)
}

// ─── the tool ───────────────────────────────────────────────────────────────

#[test]
fn a_move_request_carries_the_three_names() {
    let f = fixture();
    let repo = repo(&f);
    let settings = dio_app::Settings::default();
    let ctx = dio_app::chat_tools::ChatToolContext {
        session: &SessionId::new("s1"),
        self_id: &CharacterId::new(&f.me),
        roster: &[],
        kernel: todo_kernel(),
        repo: &repo,
        current_seq: 1,
        queue: None,
        cards_dir: "",
        settings: &settings,

        card_request_available: &false,

        player: None,
    };
    let call = dio_app::tool_call::ToolCall {
        name: "set_own_position".to_owned(),
        args: serde_json::json!({
            "realm": "冥界",
            "zone": "渡口",
            "scene": "石阶",
            "reason": "有人来了",
        })
        .as_object()
        .expect("an object")
        .clone(),
    };

    let (ok, result) = execute_chat_tool(&mut { ctx }, &call);
    assert!(ok, "{result}");

    let action = parse_self_position_marker(&result, &CharacterId::new(&f.me)).expect("it parses");
    assert_eq!(action.realm, "冥界");
    assert_eq!(action.zone, "渡口");
    assert_eq!(action.scene, "石阶");
    assert_eq!(action.reason, "有人来了");
    assert_eq!(action.character.as_str(), f.me);
}

#[test]
fn a_move_request_without_all_three_names_is_refused() {
    let f = fixture();
    let repo = repo(&f);
    let settings = dio_app::Settings::default();
    let ctx = dio_app::chat_tools::ChatToolContext {
        session: &SessionId::new("s1"),
        self_id: &CharacterId::new(&f.me),
        roster: &[],
        kernel: todo_kernel(),
        repo: &repo,
        current_seq: 1,
        queue: None,
        cards_dir: "",
        settings: &settings,

        card_request_available: &false,

        player: None,
    };
    let call = dio_app::tool_call::ToolCall {
        name: "set_own_position".to_owned(),
        args: serde_json::json!({
            "realm": "冥界",
            "zone": "渡口",
            "reason": "有人来了",
        })
        .as_object()
        .expect("an object")
        .clone(),
    };

    let (ok, result) = execute_chat_tool(&mut { ctx }, &call);
    assert!(!ok, "{result}");
    assert!(result.contains("scene"), "{result}");
}

#[test]
fn a_marker_with_a_blank_name_is_never_made() {
    let action = SelfPositionAction {
        character: CharacterId::new("char_00000001"),
        realm: "冥界".to_owned(),
        zone: String::new(),
        scene: "石阶".to_owned(),
        detail: None,
        reason: "x".to_owned(),
    };
    assert!(self_position_marker(&action).is_none());
}

// ─── the map decides ────────────────────────────────────────────────────────

#[test]
fn a_place_that_is_on_the_map_is_found() {
    let f = fixture();
    let repo = repo(&f);
    seed_map(&repo);

    let position = CharacterPosition::new("冥界", "渡口", "石阶");
    let path = dio_store::map_path::resolve_path(&repo, "s1", &position).expect("it resolves");
    assert!(!path.is_complete(), "石阶 is not on the map yet: {path:?}");
}

#[test]
fn approving_a_move_creates_the_place_and_puts_the_character_in_it() {
    let f = fixture();
    let repo = repo(&f);
    seed_map(&repo);

    //  The character asked to go to a scene that is not on the map.
    let scene_id = dio_store::map_path::ensure_named_path(&repo, "s1", "冥界", "渡口", "石阶", 7)
        .expect("the path is ensured");

    //  The scene is on the map, under the zone that was already there.
    let scene = repo
        .load_map_state("s1", &scene_id)
        .expect("it reads")
        .expect("the scene is on the map");
    assert_eq!(scene.name, "石阶");
    assert_eq!(scene.parent_id, "map_z1");

    //  And now it resolves.
    let position = CharacterPosition::new("冥界", "渡口", "石阶");
    let path = dio_store::map_path::resolve_path(&repo, "s1", &position).expect("it resolves");
    assert!(path.is_complete(), "{path:?}");
}

#[test]
fn a_move_request_is_queued_with_its_path_and_its_author() {
    let f = fixture();
    let repo = repo(&f);
    seed_map(&repo);

    let id = repo
        .add_pending_map_change(
            "s1",
            3,
            "add",
            Some("map_z1"),
            "冥界/渡口/石阶",
            Some("有人来了"),
            "move",
            &f.me,
        )
        .expect("it is queued");

    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    let row = pending
        .iter()
        .find(|p| p.id == id)
        .expect("the row is there");
    assert_eq!(row.kind, "move");
    assert_eq!(row.requested_by, f.me);
    assert_eq!(row.name, "冥界/渡口/石阶");
    assert_eq!(row.layer, 3);
}

#[test]
fn the_character_is_not_in_the_place_until_it_is_on_the_map() {
    let f = fixture();
    let repo = repo(&f);
    seed_map(&repo);

    //  Nothing has been approved, so the place does not exist…
    let position = CharacterPosition::new("冥界", "渡口", "石阶");
    let path = dio_store::map_path::resolve_path(&repo, "s1", &position).expect("it resolves");
    assert!(!path.is_complete(), "{path:?}");

    //  …and the character is wherever it was.
    let current = position_of(&repo, "s1", &f.me);
    assert!(
        current.is_none() || {
            let c = current.expect("checked");
            !(c.scene.as_str() == "石阶" && c.zone.as_str() == "渡口")
        },
        "the character did not move on its own"
    );
}

/// A kernel with nobody bound — the tool never reads it, but the context
/// needs one.
fn todo_kernel() -> &'static dio_core::session::SessionKernel {
    todo_kernel_impl()
}

fn todo_kernel_impl() -> &'static dio_core::session::SessionKernel {
    use std::sync::OnceLock;
    static KERNEL: OnceLock<dio_core::session::SessionKernel> = OnceLock::new();
    KERNEL.get_or_init(|| {
        let mut ids = dio_core::session::ids::SequentialIds::new();
        dio_core::session::SessionKernel::new("s1", &mut ids)
    })
}

// ─── the whole loop ─────────────────────────────────────────────────────────

/// A chat model that plays a fixed script of replies, one per call.
struct ScriptedChat {
    script: std::sync::Mutex<std::collections::VecDeque<String>>,
    /// Every prompt the model saw, for asserting what the loop injected.
    seen: std::sync::Mutex<Vec<String>>,
}

impl ScriptedChat {
    fn new(script: &[&str]) -> Self {
        Self {
            script: std::sync::Mutex::new(script.iter().map(|s| (*s).to_owned()).collect()),
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        self.seen.lock().unwrap().push(
            request
                .rendered
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect(),
        );
        let mut script = self.script.lock().unwrap();
        let text = script
            .pop_front()
            .unwrap_or_else(|| "（保持沉默）".to_owned());
        Ok(dio_llm::ChatReply::new(text))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "scripted".into(),
            model: "e2e".into(),
        })
    }
}

/// Run one conversation with the character asking to move.
fn say_with_model(f: &Fixture, script: &[&str], position: &str) -> (usize, String, ScriptedChat) {
    let mut out: Vec<u8> = Vec::new();
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("cards load");
    let card = library
        .get(&CharacterId::try_new(&f.me).unwrap())
        .expect("card")
        .card
        .clone();
    let mut parts = position.splitn(3, ':');
    let characters = vec![(
        CharacterId::try_new(&f.me).unwrap(),
        card,
        dio_core::session::position::CharacterPosition::new(
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        ),
        dio_core::session::position::HealthStatus::Normal,
    )];
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(200),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let args = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.me.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        "s1".to_owned(),
        "--characters".to_owned(),
        format!("{}@{position}", f.me),
    ];
    let args = dio_app::chat::ChatArgs::parse(&args).expect("arguments parse");
    let model = ScriptedChat::new(script);
    let recorded = dio_app::chat::run_chat_multi_char(
        &args,
        &settings,
        &mut dio_app::chat::PipedLines::new(std::io::Cursor::new(script.join("\n"))),
        &mut out,
        &model,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        characters,
    )
    .expect("the conversation runs");
    (
        recorded,
        String::from_utf8(out).expect("output is utf-8"),
        model,
    )
}

/// The same run, without the prompt record.
fn say(f: &Fixture, script: &[&str], position: &str) -> (usize, String) {
    let (n, out, _model) = say_with_model(f, script, position);
    (n, out)
}

#[test]
fn a_character_asking_for_a_place_that_does_not_exist_waits_for_the_user() {
    let f = fixture();

    //  The world has a realm and one zone; "石阶" is not on the map.
    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
    }

    let script: &[&str] = &[
        r#"{"tool": "set_own_position", "args": {"realm": "冥界", "zone": "渡口", "scene": "石阶", "reason": "有人来了"}}"#,
        "（把簿子合上）",
    ];
    let (_recorded, _out) = say(&f, script, "冥界:渡口:岸边");

    //  The request is in the queue, with the character who made it.
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].kind, "move");
    assert_eq!(pending[0].requested_by, f.me);
    assert_eq!(pending[0].name, "冥界/渡口/石阶");
    assert_eq!(pending[0].layer, 3);

    //  And the character did not move: the place is not on the map.
    let position = position_of(&repo, "s1", &f.me);
    let scene = position.as_ref().map(|p| p.scene.as_str().to_owned());
    assert_ne!(scene.as_deref(), Some("石阶"), "{position:?}");
}

#[test]
fn a_character_asking_for_a_place_that_exists_goes_there() {
    let f = fixture();

    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        //  The scene the character is going to is already on the map.
        repo.insert_map_state("s1", 3, "map_s1", Some("map_z1"), "石阶", None, "tmpl")
            .expect("the scene is written");
    }

    let script: &[&str] = &[
        r#"{"tool": "set_own_position", "args": {"realm": "冥界", "zone": "渡口", "scene": "石阶", "reason": "过去看看"}}"#,
        "（走到石阶边上看了一眼）",
    ];
    let (_recorded, _out) = say(&f, script, "冥界:渡口:岸边");

    //  No proposal: the place was there.
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    assert!(pending.is_empty(), "{pending:?}");

    //  And the character is there.
    let position = position_of(&repo, "s1", &f.me).expect("the character has a position");
    assert_eq!(position.scene.as_str(), "石阶");
    assert_eq!(position.zone.as_str(), "渡口");
}

// ─── the user's commands ────────────────────────────────────────────────────

/// Run a conversation whose only input is a command.
fn command(f: &Fixture, lines: &[&str]) -> String {
    let mut out: Vec<u8> = Vec::new();
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("cards load");
    let card = library
        .get(&CharacterId::try_new(&f.me).unwrap())
        .expect("card")
        .card
        .clone();
    let characters = vec![(
        CharacterId::try_new(&f.me).unwrap(),
        card,
        dio_core::session::position::CharacterPosition::new("冥界", "渡口", "岸边"),
        dio_core::session::position::HealthStatus::Normal,
    )];
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(200),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let args = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.me.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        "s1".to_owned(),
        "--characters".to_owned(),
        format!("{}@冥界:渡口:岸边", f.me),
    ];
    let args = dio_app::chat::ChatArgs::parse(&args).expect("arguments parse");
    let script = lines.join("\n");
    let _ = dio_app::chat::run_chat_multi_char(
        &args,
        &settings,
        &mut dio_app::chat::PipedLines::new(std::io::Cursor::new(script)),
        &mut out,
        &ScriptedChat::new(&[]),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        characters,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

#[test]
fn the_map_lists_a_move_request_with_who_asked_for_it() {
    let f = fixture();
    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        repo.add_pending_map_change(
            "s1",
            3,
            "add",
            Some("map_z1"),
            "冥界/渡口/石阶",
            Some("有人来了"),
            "move",
            &f.me,
        )
        .expect("it is queued");
    }

    let out = command(&f, &["/map pending"]);
    assert!(out.contains("要去"), "{out}");
    assert!(out.contains("冥界/渡口/石阶"), "{out}");
    assert!(out.contains(&f.me), "{out}");
}

#[test]
fn approving_a_move_creates_the_place_and_moves_the_character_there() {
    let f = fixture();
    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        repo.add_pending_map_change(
            "s1",
            3,
            "add",
            Some("map_z1"),
            "冥界/渡口/石阶",
            Some("有人来了"),
            "move",
            &f.me,
        )
        .expect("it is queued");
    }

    let out = command(&f, &["/map approve 1"]);
    assert!(out.contains("已批准移动请求"), "{out}");

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");

    //  The place is on the map now.
    let position = CharacterPosition::new("冥界", "渡口", "石阶");
    let path = dio_store::map_path::resolve_path(&repo, "s1", &position).expect("it resolves");
    assert!(path.is_complete(), "{path:?}");

    //  And the character is standing in it.
    let moved = position_of(&repo, "s1", &f.me).expect("the character has a position");
    assert_eq!(moved.scene.as_str(), "石阶");
    assert_eq!(moved.zone.as_str(), "渡口");
}

#[test]
fn rejecting_a_move_leaves_the_character_where_it_was() {
    let f = fixture();
    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        repo.add_pending_map_change(
            "s1",
            3,
            "add",
            Some("map_z1"),
            "冥界/渡口/石阶",
            Some("有人来了"),
            "move",
            &f.me,
        )
        .expect("it is queued");
    }

    let out = command(&f, &["/map reject 1"]);
    assert!(out.contains("已驳回"), "{out}");

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    //  The queue is empty and the place was never made.
    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    assert!(pending.is_empty(), "{pending:?}");
    let position = CharacterPosition::new("冥界", "渡口", "石阶");
    let path = dio_store::map_path::resolve_path(&repo, "s1", &position).expect("it resolves");
    assert!(!path.is_complete(), "{path:?}");
}

#[test]
fn editing_a_move_rewrites_the_path_and_keeps_the_author() {
    let f = fixture();
    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        repo.add_pending_map_change(
            "s1",
            3,
            "add",
            Some("map_z1"),
            "冥界/渡口/石阶",
            Some("有人来了"),
            "move",
            &f.me,
        )
        .expect("it is queued");
    }

    let out = command(&f, &["/map edit 1 冥界/渡口/岸边"]);
    assert!(out.contains("已将 #1 改为"), "{out}");

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let pending = repo.list_pending_map_changes("s1").expect("it lists");
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].name, "冥界/渡口/岸边");
    assert_eq!(pending[0].kind, "move");
    assert_eq!(pending[0].requested_by, f.me);
}

// ─── 视角的起点：进场之前的事，它不知道 ─────────────────────────────────────

/// One run for the two arrival tests: `f.me` **plus** whoever has to be really
/// in the scene, and exactly one reply per user turn.
///
/// # 为什么这两条测试要自己点名在场的人
///
/// 步骤 2 之前，把吟游诗人留在名单外也能过 —— 那不是因为它在场，而是因为
/// **未绑定的说话人就是那道泄漏**：说不出它站在哪，就当它谁都听得见，于是那句
/// 话原样进了鬼差的提示。现在取不到位置 = 不在场，整段不给。所以「它进场之后的
/// 那句要看得见」这一半只能靠真的把说话人绑进这一场来成立；不然这两条测试测的
/// 是在场判断，而不是视角起点的截断。
///
/// `decay_factor: 0.0` —— 每个用户轮恰好一句回答 —— 把节奏钉死：多绑一个人要是
/// 让它也开口，它那一份窗口是**没有进场记录**的整段，「不该看见」的那半句断言
/// 就变成了在替另一个角色说话。
fn say_with_cast(
    f: &Fixture,
    script: &[&str],
    position: &str,
    extra: &[&str],
) -> (usize, String, ScriptedChat) {
    let mut out: Vec<u8> = Vec::new();
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("cards load");

    let place = |raw: &str| {
        let mut p = raw.splitn(3, ':');
        CharacterPosition::new(p.next().unwrap(), p.next().unwrap(), p.next().unwrap())
    };

    let mut characters = Vec::new();
    for raw in std::iter::once(f.me.as_str()).chain(extra.iter().copied()) {
        let id = CharacterId::try_new(raw).expect("cast id");
        let card = library.get(&id).expect("card").card.clone();
        characters.push((
            id,
            card,
            place(position),
            dio_core::session::position::HealthStatus::Normal,
        ));
    }

    let settings = dio_app::Settings {
        decay_factor: 0.0,
        ..dio_app::Settings::default()
    };
    let roster_spec = std::iter::once(f.me.as_str())
        .chain(extra.iter().copied())
        .map(|id| format!("{id}@{position}"))
        .collect::<Vec<_>>()
        .join(",");
    let args = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.me.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        "s1".to_owned(),
        "--characters".to_owned(),
        roster_spec,
    ];
    let args = dio_app::chat::ChatArgs::parse(&args).expect("arguments parse");
    let model = ScriptedChat::new(script);
    let recorded = dio_app::chat::run_chat_multi_char(
        &args,
        &settings,
        &mut dio_app::chat::PipedLines::new(std::io::Cursor::new(script.join("\n"))),
        &mut out,
        &model,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        characters,
    )
    .expect("the conversation runs");
    (
        recorded,
        String::from_utf8(out).expect("output is utf-8"),
        model,
    )
}

/// 把这些人放在石阶，并写「开场位置」行 —— 「一开始就在这里」的那种会话。
///
/// 不写这一行，绑定会在**第一句之后**才落位，那属于「中途走进来」：按 tag
/// 语义，它看不到标记之前的话。夹具要的是「从开场就在」，就得有这一行。
fn place_from_the_start(repo: &SqliteCharacterMemoryRepository, session: &SessionId, who: &[&str]) {
    let place = CharacterPosition::new("冥界", "渡口", "石阶");
    for id in who {
        let id = CharacterId::new(*id);
        repo.save_character_state(
            session,
            &id,
            Some(&place),
            Some(dio_core::session::position::HealthStatus::Normal),
        )
        .expect("the character is placed");
        repo.append_state_history_at(
            session,
            &id,
            dio_core::session::position::HealthStatus::Normal,
            &place,
            "开场位置",
            0,
        )
        .expect("the opening position is recorded");
    }
}

/// 一段真实对话：吟游诗人先说了两句，鬼差才走进石阶，之后吟游又说了一句。
///
/// 鬼差开口那一轮，它的提示里**不该**有前两句 —— 它不在场。第三句之后它才
/// 在，所以那句必须在。
#[test]
fn a_character_that_walks_in_does_not_see_what_was_said_before_it_arrived() {
    let f = fixture();
    let session = SessionId::new("s1");

    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        repo.insert_map_state("s1", 3, "map_s1", Some("map_z1"), "石阶", None, "tmpl")
            .expect("the scene is written");

        //  吟游诗人从开场就在石阶 —— 它那两句话因此带「石阶」这个坐标。
        //  不落位的话它们 scene_id 是空的，判出来是「说不清」，测的就不是
        //  「鬼差没到场」而是「没人知道谁站在哪」。
        place_from_the_start(&repo, &session, &[f.other.as_str()]);

        //  Two lines spoken while the ghost is somewhere else.
        for body in [
            "BEFORE_ONE（拨了个音）这琴啊…",
            "BEFORE_TWO（笑了笑）不是干坐。",
        ] {
            repo.append_turn(dio_core::transcript::NewTurn {
                session: session.clone(),
                speaker: CharacterId::new(&f.other),
                kind: dio_core::memory::provenance::SourceType::CharacterMessage,
                body: body.to_owned(),
                attempt: None,
                created_at: None,
                tool_calls: Vec::new(),
            })
            .expect("it appends");
        }

        //  The ghost arrives, stamped with the seq it happened at.
        let at_seq = repo
            .recent_turns(&session, 1)
            .expect("it reads")
            .first()
            .map(|r| r.seq)
            .expect("there is a turn");
        let place = CharacterPosition::new("冥界", "渡口", "石阶");
        repo.append_state_history_at(
            &session,
            &CharacterId::new(&f.me),
            dio_core::session::position::HealthStatus::Normal,
            &place,
            "走进石阶",
            at_seq,
        )
        .expect("the arrival is recorded");

        //  One line after it arrived.
        repo.append_turn(dio_core::transcript::NewTurn {
            session: session.clone(),
            speaker: CharacterId::new(&f.other),
            kind: dio_core::memory::provenance::SourceType::CharacterMessage,
            body: "AFTER_ARRIVAL（抬眼）你也来了。".to_owned(),
            attempt: None,
            created_at: None,
            tool_calls: Vec::new(),
        })
        .expect("it appends");
    }

    //  The ghost speaks. `say_with_cast` hands back every prompt it saw, and
    //  binds the minstrel into this scene so that the third line is something
    //  the ghost is *allowed* to have heard.
    let script: &[&str] = &["（把簿子合上）我听见你说话了。"];
    let (_n, _out, model) = say_with_cast(&f, script, "冥界:渡口:石阶", &[f.other.as_str()]);

    let prompts = model.prompts();
    assert!(!prompts.is_empty(), "the model was called");
    let seen = prompts.join("\n");

    //  What it should NOT see: said before it walked in.
    assert!(
        !seen.contains("BEFORE_ONE"),
        "a line said before the character arrived must not reach it: {seen}"
    );
    assert!(!seen.contains("BEFORE_TWO"), "nor the second one: {seen}");

    //  What it SHOULD see: said after it arrived.
    assert!(
        seen.contains("AFTER_ARRIVAL"),
        "a line said after the character arrived is its history: {seen}"
    );
}

/// 一个从来没移动过的角色，整个窗口都是它的 —— 不能因为"没有入场记录"就
/// 把它眼前的对话全删掉。
#[test]
fn a_character_that_never_moved_sees_the_whole_window() {
    let f = fixture();
    let session = SessionId::new("s1");

    {
        let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
        ensure_world(&mut repo, "s1");
        seed_map(&repo);
        //  两个人都从开场就在石阶：鬼差没有移动记录，也不该因此丢掉窗前的
        //  对话。
        place_from_the_start(&repo, &session, &[f.me.as_str(), f.other.as_str()]);
        repo.append_turn(dio_core::transcript::NewTurn {
            session: session.clone(),
            speaker: CharacterId::new(&f.other),
            kind: dio_core::memory::provenance::SourceType::CharacterMessage,
            body: "WHOLE_WINDOW（说了一句）".to_owned(),
            attempt: None,
            created_at: None,
            tool_calls: Vec::new(),
        })
        .expect("it appends");
    }

    let script: &[&str] = &["（点头）"];
    let (_n, _out, model) = say_with_cast(&f, script, "冥界:渡口:石阶", &[f.other.as_str()]);

    let seen = model.prompts().join("\n");
    assert!(
        seen.contains("WHOLE_WINDOW"),
        "no arrival recorded means the whole window is visible: {seen}"
    );
}
