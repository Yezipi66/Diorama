//! 一次说完：同一个角色在一个用户回合里只说一次（owner 裁决）。
//!
//! # 这个文件在防什么
//!
//! owner 在真机上看到鬼差连着三条回复、内容几乎逐字重复（`story_00000029`：
//! 一条用户发言 → 4 次导演决策 → 三次都点鬼差）。原因不在模型「笨」，而在没人
//! 拦它：导演拿到的是**会话累计**发言次数（`replies`），它没有「本回合」这个
//! 视角，提示词里也没有任何反重复的偏好。
//!
//! 规则由运行时兜底：本回合已经说过话的人不进候选；一个不剩就结束这个回合。
//! 这里用真实的 `run_chat_multi_char` 验两件事：
//!
//! - 一个**坚持点同一个人**的导演，不能让那个人在一个回合里说第二次
//!   （第二次点名被拒绝 → 重试 → 降级到 round-robin，交给还没说过话的人）；
//! - 一个守规矩的导演**看得见排除**：第二轮的候选名单里已经没有被排除的人。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_app::director_llm::{DirectorError, DirectorLlm};
use dio_core::character_card::CharacterCard;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;

/// 一个只会「（点头）」的对话模型：被验的是调度，不是文笔。
struct PlainChat;

impl dio_llm::ChatModel for PlainChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new("（点头）".to_owned()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "plain".into(),
            model: "e2e".into(),
        })
    }
}

type Seen = Arc<Mutex<Vec<Vec<String>>>>;

fn record(seen: &Seen, candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)]) {
    seen.lock().unwrap().push(
        candidates
            .iter()
            .map(|(id, _, _, _)| id.as_str().to_string())
            .collect(),
    );
}

/// 坚持点同一个人：每一次被问都回答同一个 id。
struct InsistsOn {
    id: CharacterId,
    seen: Seen,
}

impl DirectorLlm for InsistsOn {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Result<CharacterId, DirectorError> {
        record(&self.seen, candidates);
        Ok(self.id.clone())
    }
}

/// 守规矩的导演：点候选名单里的第一个人（名单本身已经排除过本回合说过话的人）。
struct FirstCandidate {
    seen: Seen,
}

impl DirectorLlm for FirstCandidate {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Result<CharacterId, DirectorError> {
        record(&self.seen, candidates);
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(DirectorError::NoCandidates)
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: std::path::PathBuf,
    db: std::path::PathBuf,
    a: String,
    b: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let make = |namespace, name: &str, identity: &str| {
        dio_app::cards::create_card_in(&cards, namespace, name, "human", identity)
            .expect("card")
            .card
            .character_id
            .to_string()
    };

    let a = make(
        dio_app::cards::IdNamespace::Cast,
        "Keeper",
        "keeps the ferry",
    );
    let b = make(
        dio_app::cards::IdNamespace::Cast,
        "Singer",
        "sings at the ferry",
    );
    let me = make(
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "at the keyboard",
    );

    Fixture {
        _dir: dir,
        cards,
        db,
        a,
        b,
        me,
    }
}

/// 跑一个用户回合。`script` 是一行用户输入 + `/quit`。
///
/// 衰减是**概率**（默认 q=0.7：每多一轮有 30% 概率提前收尾），直接跑会让测试
/// 时好时坏。这里把它设成 1.0 —— 一直继续，直到「全场都说过了」那条规则收尾，
/// 而那正是被验的东西。
fn play(f: &Fixture, director: Box<dyn DirectorLlm>, script: &str, session: &str) -> String {
    std::env::set_var("DIORAMA_DECAY_FACTOR", "1.0");
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    let members: Vec<_> = [f.a.as_str(), f.b.as_str()]
        .iter()
        .map(|id| {
            let id = CharacterId::new(*id);
            let card = library.get(&id).expect("card on disk").card.clone();
            (
                id,
                card,
                CharacterPosition::new("长安", "渡口", "石阶"),
                HealthStatus::Normal,
            )
        })
        .collect();

    let settings = dio_app::Settings {
        // 重试不要真的睡：被验的是「同一个人不会被点第二次」，不是退避曲线。
        director_max_retries: 3,
        director_retry_base_delay: Duration::from_millis(1),
        ..dio_app::Settings::default()
    };
    let args = ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        session.to_owned(),
        "--characters".to_owned(),
        format!("{}@长安:渡口:石阶,{}@长安:渡口:石阶", f.a, f.b),
    ])
    .expect("args parse");

    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args,
        &settings,
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &PlainChat,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        Some(director),
        None,
        members,
    );
    String::from_utf8(out).expect("utf-8")
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// 一个坚持点同一个人的导演，不能让那个人在一个回合里说第二次。
#[test]
fn a_character_speaks_at_most_once_per_user_turn() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let out = play(
        &f,
        Box::new(InsistsOn {
            id: CharacterId::new(f.a.clone()),
            seen: seen.clone(),
        }),
        "这是哪？\n/quit\n",
        "one_turn",
    );

    assert_eq!(
        count(&out, &format!("@speaker {}", f.a)),
        1,
        "被坚持点名的角色只能发一次言：\n{out}"
    );
    assert_eq!(
        count(&out, &format!("@speaker {}", f.b)),
        1,
        "另一个人拿到了这个回合的一次发言：\n{out}"
    );
    assert!(
        out.contains("has already spoken in this turn"),
        "第二次点名必须被拒绝，理由要留在输出里：\n{out}"
    );
    assert!(
        out.contains("本地降级") || out.contains("降级 round-robin"),
        "拒绝之后要降级到 round-robin，而不是把回合丢了：\n{out}"
    );

    // 第二轮（或第三轮）问过的候选名单里，都不该再有已经说过话的人。
    let seen = seen.lock().unwrap();
    assert!(seen.len() >= 2, "至少要问两轮：{seen:?}");
    for (i, roster) in seen.iter().enumerate().skip(1) {
        assert!(
            !roster.contains(&f.a),
            "第 {} 次提问时 {} 已经被排除，名单却是 {roster:?}",
            i + 1,
            f.a
        );
    }
}

/// 守规矩的导演看得见排除：第二轮的候选名单里已经没有第一个说话者。
#[test]
fn the_next_question_does_not_offer_the_one_who_spoke() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let out = play(
        &f,
        Box::new(FirstCandidate { seen: seen.clone() }),
        "这是哪？\n/quit\n",
        "first_candidate",
    );

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        2,
        "两个角色各说一次，然后回合结束（不再问第三次）：{seen:?}"
    );
    assert_eq!(seen[0].len(), 2, "第一轮两个候选都在：{seen:?}");
    assert_eq!(seen[1].len(), 1, "第二轮只剩没说过话的那个：{seen:?}");
    assert!(!seen[1].contains(&f.a), "说过话的人不再进候选：{seen:?}");

    assert_eq!(count(&out, &format!("@speaker {}", f.a)), 1, "{out}");
    assert_eq!(count(&out, &format!("@speaker {}", f.b)), 1, "{out}");
}
