//! e2e: map system — pending queue + approve/reject commands.

use std::path::PathBuf;
use std::sync::Mutex;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

struct ScriptedChat {
    _script: Mutex<Vec<String>>,
}

impl ScriptedChat {
    fn new(_script: &[&str]) -> Self {
        Self {
            _script: Mutex::new(Vec::new()),
        }
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new(String::new()))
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

struct Fixture {
    cards: PathBuf,
    db: PathBuf,
    a: String,
    b: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "human",
        "a painter",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();

    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Healer",
        "human",
        "a healer",
    )
    .expect("cast card B")
    .card
    .character_id
    .to_string();

    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    std::mem::forget(dir);
    Fixture {
        cards,
        db,
        a,
        b,
        me,
    }
}

fn run_map_test(script: &str) -> String {
    let f = fixture();
    let args = ChatArgs::parse(&[
        "--cards".to_string(),
        f.cards.display().to_string(),
        "--user".to_string(),
        f.me.clone(),
        "--store".to_string(),
        f.db.display().to_string(),
        "--characters".to_string(),
        format!("{}@长安:酒馆:大厅,{}@长安:酒馆:后院", f.a, f.b),
    ])
    .expect("args parse");

    let chat = ScriptedChat::new(&[]);
    let mut output = Vec::new();
    let mut source: PipedLines<&[u8]> = PipedLines::new(script.as_bytes());

    let _turns = run_chat_multi_char(
        &args,
        &dio_app::Settings::default(),
        &mut source,
        &mut output,
        &chat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        vec![],
    );

    String::from_utf8(output).unwrap_or_default()
}

#[test]
fn pending_empty_initially() {
    let out = run_map_test("/pending\n/quit\n");
    eprintln!("PENDING:\n{out}");
    assert!(
        out.contains("没有待审批的地图变更"),
        "should say no pending: {out}"
    );
}

#[test]
fn approve_usage_always_shows_id_hint() {
    // /approve without args should ALWAYS show the usage line, even if empty.
    let out = run_map_test("/approve\n/quit\n");
    eprintln!("APPROVE:\n{out}");
    assert!(
        out.contains("/approve <id>"),
        "should show usage hint: {out}"
    );
}

#[test]
fn reject_usage_always_shows_id_hint() {
    let out = run_map_test("/reject\n/quit\n");
    eprintln!("REJECT:\n{out}");
    assert!(
        out.contains("/reject <id>"),
        "should show usage hint: {out}"
    );
}

#[test]
fn approve_no_pending_says_so() {
    let out = run_map_test("/approve 999\n/quit\n");
    eprintln!("APPROVE999:\n{out}");
    // If no pending exists, the approve either says "no such id" or applies.
    // Either way, it should NOT crash and should produce a message.
    assert!(
        out.contains("没有") || out.contains("✓"),
        "should produce some message: {out}"
    );
}

#[test]
fn reject_no_pending_says_so() {
    let out = run_map_test("/reject 999\n/quit\n");
    eprintln!("REJECT999:\n{out}");
    assert!(
        out.contains("没有") || out.contains("✗"),
        "should produce some message: {out}"
    );
}

#[test]
fn invalid_id_rejected() {
    let out = run_map_test("/approve abc\n/quit\n");
    eprintln!("INVALID:\n{out}");
    assert!(out.contains("无效"), "should reject non-numeric: {out}");
}

// ---------------------------------------------------------------------------
// #60: 一个世界一张地图
//
// 上面几条测的是命令的用法提示；下面几条测的是 #60 的裁决本身：地图属于世界。
// v9 的表没有 session 列，所以「两个世界各写各的地图」在那时是做不到的 ——
// 第二个世界写 realm_1 会撞上第一个世界的行，被 `ON CONFLICT DO NOTHING` 静默
// 吞掉，然后读到别人的地图。
// ---------------------------------------------------------------------------

/// 新世界开局就有一块地（realm 层骨架）。
///
/// 断言走 store 而不是 stdout：骨架不是给用户看的一行字，它是 `map_states` 里
/// 真实存在的一行，读得出来才算写了。
#[test]
fn a_new_world_starts_with_a_realm() {
    let f = fixture();
    let args = ChatArgs::parse(&[
        "--cards".to_string(),
        f.cards.display().to_string(),
        "--user".to_string(),
        f.me.clone(),
        "--store".to_string(),
        f.db.display().to_string(),
        "--characters".to_string(),
        format!("{}@长安:酒馆:大厅,{}@长安:酒馆:后院", f.a, f.b),
    ])
    .expect("args parse");

    let chat = ScriptedChat::new(&[]);
    let mut output = Vec::new();
    let mut source: PipedLines<&[u8]> = PipedLines::new("/quit\n".as_bytes());
    let _ = run_chat_multi_char(
        &args,
        &dio_app::Settings::default(),
        &mut source,
        &mut output,
        &chat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        vec![],
    );

    // 这个世界是谁？不开 `--new` 时它自动挑/建，所以从 store 反查唯一的世界。
    let repo =
        dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("open store");
    let rows = dio_core::transcript::TranscriptStore::session_rows(&repo)
        .expect("session rows");
    assert_eq!(rows.len(), 1, "exactly one world was created: {rows:?}");
    let session = rows[0].0.as_str().to_string();

    let realms = repo
        .list_map_by_layer(&session, 1)
        .expect("list realms");
    assert_eq!(realms.len(), 1, "the new world has one realm: {realms:?}");
    assert_eq!(realms[0].source, "tmpl");
    assert_eq!(realms[0].parent_id, "");
    assert_eq!(realms[0].status, "active");
}

/// 两个世界各自的地图不串：A 的 realm 里没有 B 的 zone。
///
/// 用两个不同的 `--store` 之外还要两个不同的 session，所以这里直接对 store 造数
/// —— 但**两个世界都开过局**（`ensure_session` + 骨架都走了真实路径），断言读的是
/// 真实 `list_map_children`。
#[test]
fn two_worlds_maps_do_not_leak_into_each_other() {
    let f = fixture();

    // World A: open for real (goes through the seeding path).
    let mut repo =
        dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("open store");
    dio_core::transcript::TranscriptStore::ensure_session(
        &mut repo,
        &dio_core::session::SessionId::new("story_00000001"),
        "世界A",
    )
    .expect("ensure A");
    dio_core::transcript::TranscriptStore::ensure_session(
        &mut repo,
        &dio_core::session::SessionId::new("story_00000002"),
        "世界B",
    )
    .expect("ensure B");

    // Same ids in both worlds — that is the whole point.
    for (session, realm, zone) in [
        ("story_00000001", "江湖", "长安"),
        ("story_00000002", "赛博城", "霓虹街区"),
    ] {
        repo.insert_map_state(session, 1, "realm_1", None, realm, None, "tmpl")
            .expect("realm");
        repo.insert_map_state(session, 2, "zone_1", Some("realm_1"), zone, None, "tmpl")
            .expect("zone");
    }

    let a_zones = repo
        .list_map_children("story_00000001", "realm_1")
        .expect("A children");
    assert_eq!(a_zones.len(), 1);
    assert_eq!(a_zones[0].name, "长安");

    let b_zones = repo
        .list_map_children("story_00000002", "realm_1")
        .expect("B children");
    assert_eq!(b_zones.len(), 1);
    assert_eq!(b_zones[0].name, "霓虹街区");

    // And neither world sees the other's realm under a different id.
    assert!(repo
        .load_map_state("story_00000001", "realm_2")
        .expect("load")
        .is_none());
}
