//! 一次说完 + 健康过滤：本回合能说话的人 = **可交流 ∩ 本回合还没说过话**。
//!
//! # 这个文件在防什么
//!
//! owner 在真机上看到鬼差连着三条回复、内容几乎逐字重复（`story_00000029`）。
//! 规则是「同一用户回合内，一个角色只说一次」。Hark 复核第一版实现时发现两个
//! 真问题（#9）—— 它们都是**同一个集合被各算各的**：
//!
//! 1. 降级分支从**全名册**里挑人：A、B 说完后名单只剩昏迷的 C，候选为空 →
//!    重试白等几秒 → 降级 round-robin 恰好挑中 C，**昏迷的人开口**；
//! 2. 无导演 LLM 时规则根本没生效：`decide_responder` 的 roster 参数只用于解析
//!    `@` 点名，选人用的是它自己的表 → 同一个人可以被再点一次。
//!
//! 这个文件用真实的 `run_chat_multi_char` 盯三件事：
//! - 守规矩的导演：能说话的人各一次，昏迷者 0 次，且**不出现**空候选/重试输出；
//! - 导演持续失败（走降级）：昏迷者 0 次；
//! - 没有导演 LLM（`Natural` 与 `Auto` 两种策略）：每人最多一次，昏迷者 0 次。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_app::config::ReplyStrategy;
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

/// 按顺序吐预设回复的模型：用来造「这一轮模型没产出台词」的形状。
///
/// 队列空了就回一句中性的台词 —— 被测的是调度，不是脚本的长度。
struct ScriptedChat {
    replies: Mutex<std::collections::VecDeque<String>>,
}

impl ScriptedChat {
    fn new(lines: &[&str]) -> Self {
        Self {
            replies: Mutex::new(lines.iter().map(|line| (*line).to_owned()).collect()),
        }
    }
}

impl dio_llm::ChatModel for ScriptedChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        let text = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| "（备用）".to_owned());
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
        _card_gen: Option<dio_app::director_llm::CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        record(&self.seen, candidates);
        Ok(self.id.clone())
    }
}

/// 守规矩的导演：点候选里第一个本回合还没说过话的人；人人都说过了就交回玩家。
///
/// 2026-12-26 起有导演时由导演掌握话筒：运行时只拦「刚说完的那一位」，说过
/// 的人可以再被点（A→B→A），什么时候停由导演决定（交回玩家）。这个替身用
/// `set_turn_order` 看本回合谁说过，模拟一个「人人各说一次就交回」的导演。
struct FirstCandidate {
    seen: Seen,
    order: Mutex<Vec<String>>,
}

impl FirstCandidate {
    fn new(seen: Seen) -> Self {
        FirstCandidate {
            seen,
            order: Mutex::new(Vec::new()),
        }
    }
}

impl DirectorLlm for FirstCandidate {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
        _card_gen: Option<dio_app::director_llm::CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        record(&self.seen, candidates);
        if candidates.is_empty() {
            return Err(DirectorError::NoCandidates);
        }
        let order = self.order.lock().unwrap();
        candidates
            .iter()
            .find(|(id, ..)| !order.iter().any(|o| o == id.as_str()))
            .map(|(id, _, _, _)| id.clone())
            .ok_or(DirectorError::PlayerTurn)
    }

    fn set_turn_order(&self, order: &[(CharacterId, String)], owns_turn: bool) {
        *self.order.lock().unwrap() = if owns_turn {
            order
                .iter()
                .map(|(id, _)| id.as_str().to_string())
                .collect()
        } else {
            Vec::new()
        };
    }
}

/// 一直失败的导演：把回合推到降级路径（那条老债）。
struct AlwaysFails {
    seen: Seen,
}

impl DirectorLlm for AlwaysFails {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
        _card_gen: Option<dio_app::director_llm::CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        record(&self.seen, candidates);
        Err(DirectorError::LlmFailed("stub: offline".to_owned()))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: std::path::PathBuf,
    db: std::path::PathBuf,
    a: String,
    b: String,
    c: String,
    me: String,
}

impl Fixture {
    fn ids(&self) -> [&str; 3] {
        [self.a.as_str(), self.b.as_str(), self.c.as_str()]
    }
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
    let c = make(
        dio_app::cards::IdNamespace::Cast,
        "Sleeper",
        "lies unconscious at the ferry",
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
        c,
        me,
    }
}

/// 跑一个用户回合。`script` 是一行用户输入 + `/quit`；`healths` 是 a、b、c 的
/// 健康状态。
///
/// 衰减是**概率**（默认 q=0.7：每多一轮有 30% 概率提前收尾），直接跑会让测试
/// 时好时坏。这里把它设成 1.0 —— 一直继续，直到「本回合能说话的人」空了才收尾，
/// 而那正是被验的东西。
///
/// 设法是往 `Settings` 里写一个数，而不是 `set_var`。那个变量是进程全局的，
/// 而且 `env.conf` 里的同名行**优先于**进程环境，所以任何一台存过设置的机器都会
/// 把这里的 1.0 压掉，测试重新变成掷硬币。导演现在由调用方把节奏交进去。
fn play(
    f: &Fixture,
    director: Option<Box<dyn DirectorLlm>>,
    strategy: ReplyStrategy,
    healths: [HealthStatus; 3],
    script: &str,
    session: &str,
    economy: bool,
) -> String {
    play_with_model(
        f, &PlainChat, director, strategy, healths, script, session, economy,
    )
}

/// `economy = true` 打开 director 省话模式（每轮只有第一次选人问 LLM）。
fn play_economy(
    f: &Fixture,
    director: Option<Box<dyn DirectorLlm>>,
    strategy: ReplyStrategy,
    healths: [HealthStatus; 3],
    script: &str,
    session: &str,
    economy: bool,
) -> String {
    play_with_model(
        f, &PlainChat, director, strategy, healths, script, session, economy,
    )
}

#[allow(clippy::too_many_arguments)] // 测试夹具：每个参数都是一个被验的维度
fn play_with_model<M: dio_llm::ChatModel>(
    f: &Fixture,
    model: &M,
    director: Option<Box<dyn DirectorLlm>>,
    strategy: ReplyStrategy,
    healths: [HealthStatus; 3],
    script: &str,
    session: &str,
    economy: bool,
) -> String {
    let settings = dio_app::Settings {
        // 重试不要真的睡：被验的是「谁被选中」，不是退避曲线。
        director_max_retries: 3,
        director_retry_base_delay: Duration::from_millis(1),
        director_economy_mode: economy,
        reply_strategy: strategy,
        // 见 `play` 的说明：q=1.0 关掉概率收尾，让回合只由「还能说话的人」结束。
        decay_factor: 1.0,
        ..dio_app::Settings::default()
    };
    play_with_settings(f, model, director, healths, script, session, &settings)
}

fn play_with_settings<M: dio_llm::ChatModel>(
    f: &Fixture,
    model: &M,
    director: Option<Box<dyn DirectorLlm>>,
    healths: [HealthStatus; 3],
    script: &str,
    session: &str,
    settings: &dio_app::Settings,
) -> String {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    let members: Vec<_> = f
        .ids()
        .iter()
        .zip(healths.iter())
        .map(|(id, health)| {
            let id = CharacterId::new(*id);
            let card = library.get(&id).expect("card on disk").card.clone();
            (
                id,
                card,
                CharacterPosition::new("长安", "渡口", "石阶"),
                *health,
            )
        })
        .collect();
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
        format!(
            "{}@长安:渡口:石阶,{}@长安:渡口:石阶,{}@长安:渡口:石阶",
            f.a, f.b, f.c
        ),
    ])
    .expect("args parse");

    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args,
        settings,
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        model,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        director,
        None,
        members,
    );
    String::from_utf8(out).expect("utf-8")
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// 每个角色在这个回合里各自说了几次。
fn speakers(out: &str, ids: &[&str]) -> Vec<usize> {
    ids.iter()
        .map(|id| count(out, &format!("@speaker {id}")))
        .collect()
}

/// 昏迷者 0 次，能说话的人各最多 1 次。
fn assert_each_speaks_at_most_once(out: &str, f: &Fixture, healths: [HealthStatus; 3]) {
    for (id, health) in f.ids().iter().zip(healths.iter()) {
        let n = count(out, &format!("@speaker {id}"));
        if *health == HealthStatus::Unconscious {
            assert_eq!(n, 0, "昏迷的 {id} 不能发言：\n{out}");
        } else {
            assert!(n <= 1, "{id} 在一个回合里说了 {n} 次：\n{out}");
        }
    }
}

/// 守规矩的导演：能说话的人各一次，昏迷者 0 次，而且**不该出现**空候选/重试。
#[test]
fn an_unconscious_character_is_never_called_on() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Unconscious,
    ];
    let out = play(
        &f,
        Some(Box::new(FirstCandidate::new(seen.clone()))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "unconscious_normal_director",
        false,
    );

    assert_each_speaks_at_most_once(&out, &f, healths);
    assert_eq!(
        speakers(&out, &[&f.a, &f.b]),
        vec![1, 1],
        "两个能说话的人各说一次：\n{out}"
    );
    // Hark 阻塞 1 的正面要求：候选永远不该为空 —— 于是也不该出现重试/降级。
    assert!(!out.contains("NoCandidates"), "候选不能为空：\n{out}");
    assert!(
        !out.contains("导演 LLM 失败") && !out.contains("降级 round-robin"),
        "守规矩的导演不该被重试/降级：\n{out}"
    );
    // 每一次提问的名单里都不该出现昏迷者。
    for (i, roster) in seen.lock().unwrap().iter().enumerate() {
        assert!(
            !roster.contains(&f.c),
            "第 {} 次提问把昏迷者列进了候选：{roster:?}",
            i + 1
        );
    }
}

/// 导演持续失败 → 降级 round-robin 也必须从「能说话的人」里挑（Hark 阻塞 1）。
#[test]
fn the_degrade_path_never_picks_an_unconscious_character() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Unconscious,
    ];
    let out = play(
        &f,
        Some(Box::new(AlwaysFails { seen })),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "unconscious_degraded",
        false,
    );

    assert_each_speaks_at_most_once(&out, &f, healths);
    assert!(
        out.contains("降级 round-robin"),
        "这条测试要走的就是降级路径：\n{out}"
    );

    //  所有者 2026-10-26 真机看到的：导演重试的每一句都被 Tauri 读线程当成
    //  上一条回复的**续行**，粘进了角色台词里。
    //
    //  两条规矩：重试闲聊是运维诊断，走 stderr，不该出现在 stdout 上；而
    //  「降级」是行为变化，玩家该知道，但必须是 `@note` —— 不带前缀就会被
    //  粘进台词，读起来像角色说了句警告。
    assert!(
        !out.contains("导演 LLM 失败"),
        "重试闲聊不该出现在协议通道上（它会粘进台词）：\n{out}"
    );
    assert!(!out.contains("导演 LLM 恢复"), "恢复提示同理：\n{out}");
    assert!(
        out.lines()
            .filter(|l| l.contains("降级 round-robin"))
            .all(|l| l.trim_start().starts_with("@note ")),
        "降级那句必须以 @note 出现，否则会粘进台词：\n{out}"
    );

    //  ── 心跳区（#71）：导演这条 lane 的四种状态，全在这一场里走过 ──
    //
    //  AlwaysFails 的时序是：working → 失败 → retrying → 失败 → retrying →
    //  失败到上限 → parked。桌面端右下角画的就是这几行。
    assert!(
        out.contains("@lane director working"),
        "每次尝试之前都该亮黄：\n{out}"
    );
    assert!(
        out.contains("@lane director retrying 1/3"),
        "第一次失败后该报退避中：\n{out}"
    );
    assert!(
        out.contains("@lane director retrying 2/3"),
        "第二次失败后同理：\n{out}"
    );
    assert!(
        out.contains("@lane director parked 3"),
        "失败到上限该报搁置：\n{out}"
    );
    //  永远没有 ok：这个导演一次都没成功过。
    assert!(
        !out.contains("@lane director ok"),
        "AlwaysFails 不该报成功：\n{out}"
    );
}

/// 没有导演 LLM 时规则也要生效（Hark 阻塞 2），Natural 与 Auto 各一遍。
#[test]
fn the_rule_based_path_never_picks_an_unconscious_character() {
    for strategy in [ReplyStrategy::Natural, ReplyStrategy::Auto] {
        let f = fixture();
        let healths = [
            HealthStatus::Normal,
            HealthStatus::Normal,
            HealthStatus::Unconscious,
        ];
        let out = play(
            &f,
            None,
            strategy,
            healths,
            "这是哪？\n/quit\n",
            &format!("rule_based_{strategy:?}"),
            false,
        );

        assert_each_speaks_at_most_once(&out, &f, healths);
        assert_eq!(
            speakers(&out, &[&f.a, &f.b]),
            vec![1, 1],
            "{strategy:?}：两个能说话的人各说一次：\n{out}"
        );
    }
}

/// 一场全是昏迷者的场景：没有人发言，也不去问一个空名单。
#[test]
fn a_scene_with_nobody_able_to_speak_produces_no_reply() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let healths = [
        HealthStatus::Unconscious,
        HealthStatus::Unconscious,
        HealthStatus::Unconscious,
    ];
    let out = play(
        &f,
        Some(Box::new(FirstCandidate::new(seen.clone()))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "nobody_able",
        false,
    );

    assert_each_speaks_at_most_once(&out, &f, healths);
    assert!(
        seen.lock().unwrap().is_empty(),
        "没人能说话就不该去问导演：{seen:?}"
    );
}

/// 一个坚持点同一个人的导演，不能让那个人在一个回合里说第二次。
#[test]
fn a_character_speaks_at_most_once_per_user_turn() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Normal,
    ];
    let out = play(
        &f,
        Some(Box::new(InsistsOn {
            id: CharacterId::new(f.a.clone()),
            seen: seen.clone(),
        })),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "one_turn",
        false,
    );

    assert_eq!(
        count(&out, &format!("@speaker {}", f.a)),
        1,
        "被坚持点名的角色只能发一次言：\n{out}"
    );
    //  2026-12-26：导演掌握话筒时，点了刚说完的人 = 无效答复 = 交回玩家
    //  （所有者：「无效输出就是轮到玩家，不是重试三次再轮转」）。
    assert_eq!(
        count(&out, &format!("@speaker {}", f.b)),
        0,
        "无效答复之后不再轮转塞人：\n{out}"
    );
    assert!(
        out.contains("@lane director ok 玩家"),
        "无效答复交回玩家：\n{out}"
    );
    assert!(!out.contains("降级 round-robin"), "不再降级轮转：\n{out}");
    assert!(!out.contains("retrying"), "无效答复不重试：\n{out}");

    // 第二轮起的候选名单里，都不该再有已经说过话的人。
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

/// 守规矩的导演看得见排除：每一轮的候选名单都在缩短。
#[test]
fn the_next_question_does_not_offer_the_one_who_spoke() {
    let f = fixture();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Normal,
    ];
    let out = play(
        &f,
        Some(Box::new(FirstCandidate::new(seen.clone()))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "first_candidate",
        false,
    );

    let seen = seen.lock().unwrap();
    //  2026-12-26：候选只拦刚说完的那一位。三人各说一次，第四次问导演时
    //  它交回玩家：一共问四次。
    assert_eq!(seen.len(), 4, "三次点人 + 一次交回玩家：{seen:?}");
    assert_eq!(seen[0].len(), 3, "第一轮三个候选都在：{seen:?}");
    assert!(
        !seen[1].contains(&f.a),
        "刚说完的人不在下一次候选里：{seen:?}"
    );
    assert!(
        seen[2].contains(&f.a),
        "隔一位之后可以再被点（A→B→A）：{seen:?}"
    );
    assert!(
        !seen[2].contains(&f.b),
        "刚说完的人不在下一次候选里：{seen:?}"
    );
    assert!(
        out.contains("@lane director ok 玩家"),
        "人人说过之后交回玩家：\n{out}"
    );

    assert_eq!(speakers(&out, &f.ids()), vec![1, 1, 1], "{out}");
}

/// 模型没有产出台词的那一次（`timing=now` 丢掉了回复）：**不算「说过话」** ——
/// 那个人本回合还能被再点到，也不会因此占掉一次发言。
///
/// 这是有意的行为：owner 在真机上跑过一轮（3 角色 / 1 句输入），第一次决策时
/// 模型没产出台词，那个人当时没被划掉，第 4 次决策又拿到了机会并把台词说成了。
/// 代价是极端情况下同一个人可能被点到多次（撞 `hard_cap` 才停），换来的是
/// 「机器失败不吞掉某个人的台词」。
#[test]
fn a_dropped_reply_does_not_consume_the_characters_turn() {
    let f = fixture();
    let model = ScriptedChat::new(&[
        // 第一次：改自己状态并 timing=now —— 回复被丢弃，不落库
        "{\"tool\": \"set_own_state\", \"args\": {\"status\": \"injured\", \"reason\": \"旧伤\", \"timing\": \"now\"}}",
        "（甲的台词）",
        "（乙的台词）",
        "（甲的台词）",
        "（乙的台词）",
    ]);
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Unconscious,
    ];
    let out = play_with_model(
        &f,
        &model,
        Some(Box::new(FirstCandidate::new(Arc::new(Mutex::new(
            Vec::new(),
        ))))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "dropped_reply",
        false,
    );
    // 落库的回复只有两条：两个能说话的人各一条。
    assert_eq!(count(&out, "@turn "), 2, "落库的回复数：\n{out}");
    // 被丢掉的那次留下了 @speaker，但没有 @turn —— 它没被算成一次发言。
    assert!(
        count(&out, "@speaker ") >= 3,
        "被丢掉的那次应该被再点一次：\n{out}"
    );
    // 甲的第一次尝试被丢弃、第二次成功；乙只被点到一次。
    assert_eq!(
        speakers(&out, &[&f.a, &f.b]),
        vec![2, 1],
        "被丢弃的角色留在池子里、后面又说成了一次：\n{out}"
    );
}

/// 省话模式（owner 2026-12-09 裁决为可选，默认关闭）：一个用户回合内，
/// director LLM 只在**第一次**选人时被问；后续选人由本地 round-robin 接棒，
/// 三个角色仍各说一次。对照默认路径（关）每次选人都问 LLM。
#[test]
fn director_economy_mode_asks_the_llm_once_per_turn() {
    let f = fixture();
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Normal,
        HealthStatus::Normal,
    ];

    // 开：LLM 只被问一次。
    let seen_on: Seen = Arc::new(Mutex::new(Vec::new()));
    let out_on = play_economy(
        &f,
        Some(Box::new(FirstCandidate::new(seen_on.clone()))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "economy_on",
        true,
    );
    assert_eq!(
        seen_on.lock().unwrap().len(),
        1,
        "省话模式下 director LLM 一轮只被问一次：\n{out_on}"
    );
    assert_eq!(
        speakers(&out_on, &f.ids()),
        vec![1, 1, 1],
        "省话模式不减发言：三个角色仍各说一次：\n{out_on}"
    );

    // 关（默认）：每次选人都问 LLM —— 行为与改动前一致。
    let seen_off: Seen = Arc::new(Mutex::new(Vec::new()));
    let out_off = play_economy(
        &f,
        Some(Box::new(FirstCandidate::new(seen_off.clone()))),
        ReplyStrategy::Natural,
        healths,
        "这是哪？\n/quit\n",
        "economy_off",
        false,
    );
    //  第三次选人只剩一个候选、且本回合第一次选人已问过：不再问（单候选短路，
    //  2026-12-17）。前两次照旧问。
    assert_eq!(
        seen_off.lock().unwrap().len(),
        4,
        "默认路径由导演掌握话筒：三次点人 + 一次交回玩家：{seen:?}",
        seen = seen_off.lock().unwrap()
    );
    assert_eq!(speakers(&out_off, &f.ids()), vec![1, 1, 1], "{out_off}");
}

fn single_candidate_settings(card_tool: bool) -> dio_app::Settings {
    dio_app::Settings {
        director_max_retries: 3,
        director_retry_base_delay: Duration::from_millis(1),
        reply_strategy: ReplyStrategy::Natural,
        decay_factor: 1.0,
        card_tool_enabled: card_tool,
        ..dio_app::Settings::default()
    }
}

/// 单候选短路（2026-12-17）：只剩一个能开口的人时，「谁接话」没有可问的。
///
/// - 建角色的工具关着：一次都不问导演，那个人照样开口；
/// - 工具开着：本回合第一次选人仍要问（导演可能要加新人），之后不再问。
#[test]
fn a_single_candidate_skips_the_director_unless_a_newcomer_could_be_asked_for() {
    let f = fixture();
    // 只有 a 能开口：b、c 都昏迷。
    let healths = [
        HealthStatus::Normal,
        HealthStatus::Unconscious,
        HealthStatus::Unconscious,
    ];

    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let out = play_with_settings(
        &f,
        &PlainChat,
        Some(Box::new(FirstCandidate::new(seen.clone()))),
        healths,
        "这是哪？\n/quit\n",
        "single_no_tool",
        &single_candidate_settings(false),
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "没有建角色的工具、只有一个候选：不该问导演：{seen:?}",
        seen = seen.lock().unwrap()
    );
    assert_eq!(speakers(&out, &f.ids()), vec![1, 0, 0], "{out}");

    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let out = play_with_settings(
        &f,
        &PlainChat,
        Some(Box::new(FirstCandidate::new(seen.clone()))),
        healths,
        "这是哪？\n/quit\n",
        "single_with_tool",
        &single_candidate_settings(true),
    );
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "工具开着：第一次选人仍问导演（可能要加新人）：{seen:?}",
        seen = seen.lock().unwrap()
    );
    assert_eq!(speakers(&out, &f.ids()), vec![1, 0, 0], "{out}");
}
