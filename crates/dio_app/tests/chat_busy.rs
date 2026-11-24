//! `@busy` 协议行：这一回合在不在被回答（#47）。
//!
//! 桌面端的发送按钮靠这一行画转圈。它必须满足两件事：
//!
//! 1. 用户说了一句话之后，**立刻**出现 `@busy 1` —— 从那以后到这一轮结束，
//!    按钮该转圈；
//! 2. 回到等输入时出现 `@busy 0` —— 包括命令、失败的回合、正常的回合，
//!    一条路径都不能漏，否则按钮会永远转下去。
//!
//! 测试驱动真实的 chat 循环，读它写到 stdout 的协议行。

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::session::CharacterId;
use dio_core::session::SessionId;
use dio_store::SqliteCharacterMemoryRepository;
use std::path::PathBuf;

struct ScriptedChat {
    script: std::sync::Mutex<std::collections::VecDeque<String>>,
}

impl ScriptedChat {
    fn new(script: &[&str]) -> Self {
        Self {
            script: std::sync::Mutex::new(script.iter().map(|s| (*s).to_owned()).collect()),
        }
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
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

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    me: String,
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
        "a ferryman's clerk",
    )
    .expect("cast card");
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
        cards,
        db,
        me: me.card.character_id.to_string(),
        user: user.card.character_id.to_string(),
    }
}

/// Run the conversation and hand back every line it printed.
fn run(f: &Fixture, script: &[&str]) -> String {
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
        dio_core::session::position::CharacterPosition::new("冥界", "渡口", "石阶"),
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
        format!("{}@冥界:渡口:石阶", f.me),
    ];
    let args = ChatArgs::parse(&args).expect("arguments parse");
    let _ = run_chat_multi_char(
        &args,
        &settings,
        &mut PipedLines::new(std::io::Cursor::new(script.join("\n"))),
        &mut out,
        &ScriptedChat::new(script),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        characters,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

fn busy_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|l| l.trim_start().starts_with("@busy"))
        .collect()
}

#[test]
fn a_round_marks_busy_and_then_marks_free_again() {
    let f = fixture();
    let out = run(&f, &["你好", "/quit"]);

    let lines = busy_lines(&out);
    assert!(
        lines.iter().any(|l| l.trim() == "@busy 1"),
        "the round marks busy: {lines:?}\n---\n{out}"
    );
    assert!(
        lines.iter().any(|l| l.trim() == "@busy 0"),
        "and marks free again: {lines:?}"
    );

    //  The order matters: busy is raised for the round and cleared after it,
    //  never the other way round.
    let first_on = lines.iter().position(|l| l.trim() == "@busy 1").unwrap();
    let first_off_after = lines
        .iter()
        .skip(first_on)
        .position(|l| l.trim() == "@busy 0")
        .expect("busy is cleared after it is raised");
    assert!(first_off_after > 0, "cleared after: {lines:?}");
}

#[test]
fn a_command_never_marks_busy() {
    //  A command is not a round: it answers immediately, from the loop, with
    //  nothing generating. If it marked busy the button would spin for work
    //  that finished before it started.
    let f = fixture();
    let out = run(&f, &["/status", "/quit"]);
    let lines = busy_lines(&out);
    assert!(
        !lines.iter().any(|l| l.trim() == "@busy 1"),
        "a command does not mark busy: {lines:?}\n---\n{out}"
    );
}

#[test]
fn busy_is_cleared_before_every_prompt() {
    //  Every path back to the prompt clears it — including a command, a
    //  failed round, and a normal one. A path that forgot would leave the
    //  button spinning forever, so the count is asserted rather than trusted.
    let f = fixture();
    let out = run(&f, &["你好", "/status", "又来一句", "/quit"]);
    let lines = busy_lines(&out);
    let on = lines.iter().filter(|l| l.trim() == "@busy 1").count();
    let off = lines.iter().filter(|l| l.trim() == "@busy 0").count();
    assert!(on >= 2, "two rounds marked busy: {lines:?}");
    assert!(
        off > on,
        "every prompt clears it, so there is at least one more `0` than rounds: {lines:?}"
    );
}

#[test]
fn the_user_gets_a_position_row_seeded_from_the_first_cast_member() {
    //  用户与角色同构（#72）：位置也入库。种子 = 第一位角色的位置 ——
    //  故事从哪里开始，用户就从哪里站着。重启不覆盖。
    let f = fixture();
    let out = run(&f, &["你好", "/quit"]);
    let _ = &out;

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let user = CharacterId::new(&f.user);
    let read = repo
        .load_character_state(&SessionId::new("s1"), &user)
        .expect("it reads")
        .expect("the user has a state row");

    //  (health, position)：健康 Normal，位置 = 第一位角色（也是唯一一位）的位置。
    let (health, position) = read;
    assert_eq!(health, dio_core::session::position::HealthStatus::Normal);
    assert_eq!(position.realm.as_str(), "冥界");
    assert_eq!(position.zone.as_str(), "渡口");
    assert_eq!(position.scene.as_str(), "石阶");
}

#[test]
fn the_user_can_be_moved_without_being_kernel_bound() {
    //  /move 收 user id：走纯仓库路径（user 不绑 kernel，绑定会牵动轮转/结算
    //  的候选面）。移动后位置行更新、历史留了一行。
    let f = fixture();
    let out = run(
        &f,
        &["你好", &format!("/move {} 冥界:渡口:岸边", f.user), "/quit"],
    );
    let _ = &out;

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    let user = CharacterId::new(&f.user);
    let (_, position) = repo
        .load_character_state(&SessionId::new("s1"), &user)
        .expect("it reads")
        .expect("the user has a state row");
    assert_eq!(
        position.scene.as_str(),
        "岸边",
        "the user moved: {position}"
    );
}
