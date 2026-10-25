//! #10 后端验收测试：昏迷/死亡/沉睡/缺席的角色不开口。
//!
//! **为什么这些测试存在**：`crates/dio_app/tests/multi_char_e2e.rs` 里有两条
//! 名字很像的测试（`heal_director_sync_removes_non_communicative` /
//! `heal_director_sync_adds_back_communicative`），它们在测试里自己重写了
//! 一遍过滤：
//!
//! ```text
//! // Simulate director initialization: filter communicative
//! let initial: Vec<CharacterId> = kernel.bound_characters()
//!     .filter(|id| kernel.binding(id).ok().map_or(true, |b| is_communicative(b.health)))
//! ```
//!
//! 注释里那两行 `Simulate` 就是它们自己招认的：没过 `chat.rs` 的 `can_speak`、
//! 没过 `MultiCharDirector`、没过 `/heal` 的命令分支。真实代码改坏了，这两条
//! 照样绿。
//!
//! **这里的做法**：每一条都经过 `run_chat_multi_char` 的真实入口 ——
//! 用户真的敲 `/heal <id> 昏迷`，命令真的走到 `chat.rs` 的分支里，
//! `kernel` 里的健康状态真的被改掉，然后断言：
//!
//! 1. **导演候选名单**：用一个会记录自己收到了什么的 `DirectorLlm` 替身，
//!    抓住 `llm.decide(&candidates, …)` 真实收到的那份名单 —— 就是
//!    `chat.rs` 里 `characters.iter().filter(|id| able_ids.contains(id))`
//!    构造出来的那一份。昏迷的角色不在里面。
//! 2. **轮转名单**：不配 director LLM，走 `decide_responder_from(&able_ids)`
//!    的规则路径，然后从 transcript 读回谁真的说了话。
//!
//! 两条都是真实代码的产物，没有一条断言是测试自己算的。

use std::sync::{Arc, Mutex};

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::character_card::CharacterCard;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;
use dio_core::transcript::TranscriptStore;

/// 一个名册成员：`run_chat_multi_char` 的 `characters` 参数形状。
type CastMember = (CharacterId, CharacterCard, CharacterPosition, HealthStatus);

// ─── 替身 ──────────────────────────────────────────────────────────────────

/// 台词替身：任何请求都回同一句。
///
/// 用真实形状的 `ChatRequest` / `ChatReply`，和
/// `visibility_recording_e2e.rs` 的 `ActionChat` 同一个形状。
struct ActionChat;

impl dio_llm::ChatModel for ActionChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new("（她抬手把灯芯挑亮了一点。）".to_owned()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "action".into(),
            model: "acceptance".into(),
        })
    }
}

/// 一次决策时导演看到的一份候选名单。
type CandidateSnapshot = Vec<(String, HealthStatus)>;

/// 记录导演真实收到什么的替身。
///
/// **这是本文件最关键的部分。** `chat.rs` 在问导演之前构造候选名单：
///
/// ```text
/// let candidates: Vec<_> = characters.iter()
///     .filter(|(id, _, _, _)| able_ids.contains(id))   // ← 要盯的那一行
///     .map(|(id, card, _, _)| (id.clone(), card.clone(), health, replies))
/// ```
///
/// 那份名单直接传给 `llm.decide(&candidates, …)`。所以抓住 `decide` 的
/// 第一个参数，就等于抓住了「导演 LLM 实际收到的可选人名单」——
/// 不需要把 `able_ids` 抽成 pub 函数，也不需要相信任何转述。
#[derive(Default)]
struct CapturingDirector {
    /// 每次 `decide` 被调用时收到的候选 `(id, health)`。
    candidates: Arc<Mutex<Vec<CandidateSnapshot>>>,
}

impl dio_app::director_llm::DirectorLlm for CapturingDirector {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Result<CharacterId, dio_app::director_llm::DirectorError> {
        self.candidates.lock().unwrap().push(
            candidates
                .iter()
                .map(|(id, _, health, _)| (id.as_str().to_string(), *health))
                .collect(),
        );
        // 永远点第一个：替身的任务是把名单带出来，不是做调度决定。
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(dio_app::director_llm::DirectorError::NoCandidates)
    }
}

/// State LLM 替身：让某个角色「自述」自己进入了某种状态。
///
/// 这是 issue 要求的第二条真实入口。`chat.rs` 在 `timing=after_reply`
/// 时把这份自述交给 `state_llm::apply_own_health_change`（`chat.rs:4495`），
/// 由它写 `kernel` 和 `repo`。所以这条路径不是测试自己调 `set_health`，
/// 是角色在对话里说自己不行了，然后代码去落账。
struct SelfReportingState {
    /// 每次被问时返回的自述：`(character, health)`。
    report: Option<(String, HealthStatus)>,
}

impl dio_app::state_llm::StateLlm for SelfReportingState {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
        Ok(self
            .report
            .clone()
            .map(|(who, health)| {
                vec![dio_app::state_llm::StateChange::SetHealth {
                    character: CharacterId::try_new(who).expect("a well-formed id"),
                    health,
                }]
            })
            .unwrap_or_default())
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, dio_app::state_llm::StateError> {
        // 自述不需要导演二次确认：这一层替身直接同意。
        Ok(true)
    }
}

// ─── 脚手架 ────────────────────────────────────────────────────────────────

struct Fixture {
    _dir: tempfile::TempDir,
    cards: std::path::PathBuf,
    db: std::path::PathBuf,
    a: String,
    b: String,
    me: String,
}

/// 三个人：甲、乙两个角色，加上键盘前的人。
///
/// 甲和乙必须**同场景**：不同场景会让可见性过滤先起作用，那时断言
/// 「乙没说话」分不清是场景挡住还是健康挡住。同场景把变量减到一个。
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "甲",
        "human",
        "a cast member who sits in the main hall",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();
    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "乙",
        "human",
        "a second cast member in the same hall",
    )
    .expect("cast card B")
    .card
    .character_id
    .to_string();
    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "旅人",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        a,
        b,
        me,
    }
}

/// `--characters` 的实参：两个角色都在同一个场景里。
///
/// 场景三元组用角色自己的 id 拼，保证唯一且不会和别的 fixture 撞上。
fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--characters".to_owned(),
        format!(
            "{a}@{a}:{a}:{a},{b}@{b}:{b}:{b}",
            a = f.a,
            b = f.b
        ),
    ])
    .expect("args parse")
}

/// 名册：两个角色，初始都正常。
fn roster(f: &Fixture) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    [f.a.as_str(), f.b.as_str()]
        .iter()
        .map(|raw| {
            let id = CharacterId::new(*raw);
            let key = id.as_str().to_owned();
            let card = library.get(&id).expect("card on disk").card.clone();
            (
                id,
                card,
                CharacterPosition::new(&key, &key, &key),
                HealthStatus::Normal,
            )
        })
        .collect()
}

/// 名册，但甲**开局就是昏迷的**。
///
/// 用来覆盖 `chat.rs:1842` 那层构造期过滤：开局昏迷时 `chat.rs:3079`
/// 那层还没跑过，构造期过滤是唯一的防线。
fn roster_with_a_comatose(f: &Fixture) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    [f.a.as_str(), f.b.as_str()]
        .iter()
        .map(|raw| {
            let id = CharacterId::new(*raw);
            let key = id.as_str().to_owned();
            let card = library.get(&id).expect("card on disk").card.clone();
            let health = if id.as_str() == f.a.as_str() {
                HealthStatus::Unconscious
            } else {
                HealthStatus::Normal
            };
            (
                id,
                card,
                CharacterPosition::new(&key, &key, &key),
                health,
            )
        })
        .collect()
}

/// 跑一场会话，返回 `(导演收到的每份候选名单, 输出文本)`。
///
/// `script` 是用户敲进去的行。`state_report` 给 State LLM 替身用。
fn play(
    f: &Fixture,
    script: &str,
    state_report: Option<(String, HealthStatus)>,
) -> (Vec<CandidateSnapshot>, String) {
    let director = CapturingDirector::default();
    let seen = Arc::clone(&director.candidates);
    let mut state = SelfReportingState {
        report: state_report,
    };
    let mut out: Vec<u8> = Vec::new();

    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        Some(Box::new(director)),
        Some(Box::new(state)),
        roster(f),
    );

    let candidates = seen.lock().unwrap().clone();

    let text = String::from_utf8_lossy(&out).into_owned();
    (candidates, text)
}

/// 无导演 LLM 的会话，但名册由调用方给（开局昏迷用）。
fn play_without_director_roster(f: &Fixture, script: &str, roster: Vec<CastMember>) -> String {
    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        roster,
    );
    String::from_utf8_lossy(&out).into_owned()
}

/// `play` 的变体：名册由调用方给（开局昏迷用）。
fn play_roster(
    f: &Fixture,
    script: &str,
    director: CapturingDirector,
    roster: Vec<CastMember>,
) -> (Vec<CandidateSnapshot>, String) {
    let mut out = Vec::new();
    let seen = Arc::clone(&director.candidates);
    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        Some(Box::new(director)),
        None,
        roster,
    );

    let candidates = seen.lock().unwrap().clone();

    let text = String::from_utf8_lossy(&out).into_owned();
    (candidates, text)
}

/// 跑一场**没有导演 LLM** 的会话，返回输出文本。
///
/// 无导演时走 `decide_responder_from(&able_ids)` 的规则路径 —— 这就是
/// 「无导演 / 导演降级时的规则路径」（验收标准第 2 条）。
fn play_without_director(f: &Fixture, script: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        roster(f),
    );
    String::from_utf8_lossy(&out).into_owned()
}

/// 这场会话里谁说了话，按 `(turn_id, speaker_id)` 读回。
fn speakers(f: &Fixture) -> Vec<(String, String)> {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let rows = store.session_rows().expect("session rows");
    let session = rows.first().expect("a session exists").0.clone();
    store
        .recent_turns(&session, 100)
        .expect("turns read")
        .into_iter()
        .rev()
        .map(|t| (t.id.as_str().to_string(), t.speaker.as_str().to_string()))
        .collect()
}

/// 健康状态的中文写法，喂给 `/heal` / `/set`。
fn zh(health: HealthStatus) -> &'static str {
    match health {
        HealthStatus::Unconscious => "昏迷",
        HealthStatus::Dead => "死亡",
        HealthStatus::Sleeping => "沉睡",
        HealthStatus::Absent => "缺席",
        HealthStatus::Normal => "正常",
        HealthStatus::Injured => "受伤",
        _ => "正常",
    }
}

// ─── 验收标准 1：导演候选名单 ───────────────────────────────────────────────

/// 四种非可交流状态，逐一验证「不在导演 LLM 的候选名单里」。
///
/// 这是 issue 表格的第一列。四种状态排在一个测试里而不是四个测试，
/// 因为每一轮的 `run_chat_multi_char` 要重开一个 fixture，而四种状态共用
/// 一套断言逻辑；分开写只会得到四份一样的脚手架。
#[test]
fn non_communicative_states_are_absent_from_the_directors_candidates() {
    for health in [
        HealthStatus::Unconscious,
        HealthStatus::Dead,
        HealthStatus::Sleeping,
        HealthStatus::Absent,
    ] {
        let f = fixture();
        let script = format!("/heal {} {}\n（她抬手。）\n/quit\n", f.a, zh(health));
        let (candidates, text) = play(&f, &script, None);

        // 先确认 `/heal` 真的被执行了 —— 否则「不在名单里」可能只是因为
        // 导演一次都没被问，那这条断言就是空的。
        assert!(
            text.contains(&format!("状态已更新为 {}", zh(health))),
            "/heal 没有生效，输出：\n{text}"
        );

        // 导演至少被问过一次（否则下面是空数组上的恒真断言）。
        let asked: Vec<&CandidateSnapshot> = candidates.iter().collect();
        assert!(
            !asked.is_empty(),
            "导演一次都没被问，候选名单抓不到：\n{text}"
        );

        for (i, snapshot) in asked.iter().enumerate() {
            let ids: Vec<&str> = snapshot.iter().map(|(id, _)| id.as_str()).collect();
            assert!(
                !ids.contains(&f.a.as_str()),
                "{:?} 状态的 {} 仍出现在第 {} 份导演候选名单里：{ids:?}\n输出：\n{text}",
                health,
                f.a,
                i + 1
            );
            // 另一个人必须在：否则这份名单是空的，「不在里面」退化成恒真。
            assert!(
                ids.contains(&f.b.as_str()),
                "健康的 {} 不在第 {} 份候选名单里，这份名单本身是空的：{ids:?}",
                f.b,
                i + 1
            );
        }
    }
}

/// 改回正常后，人回到导演候选名单里。
///
/// issue 表格第二行。一条脚本里先昏迷再治回来，两份名单都在替身里，
/// 可以直接对比前后。
#[test]
fn a_healed_character_returns_to_the_directors_candidates() {
    let f = fixture();
    let script = format!(
        "/heal {} 昏迷\n（她抬手。）\n/heal {} 正常\n（她又抬手。）\n/quit\n",
        f.a, f.a
    );
    let (candidates, text) = play(&f, &script, None);

    assert!(candidates.len() >= 2, "导演只被问了 {} 次：\n{text}", candidates.len());

    // 时序是确定的，按序号读，不按内容猜：
    //
    //   [0] 第一句台词 → 甲已昏迷，名单只有乙
    //   [1] 第二句台词 → 甲已治回正常，名单有甲和乙
    //   [2] 同一次回合内的再次提问 → 甲说过了，被「一次说完」排除
    //
    // 为什么不按内容筛「昏迷期间的名单」：治回正常后那份也含乙，
    // 「含乙」筛不出昏迷期，会把 [1] 也当成反例。
    assert!(
        candidates.len() >= 2,
        "导演只被问了 {} 次，等不到治回正常那一刻：\n{text}",
        candidates.len()
    );

    let coma: Vec<&str> = candidates[0].iter().map(|(id, _)| id.as_str()).collect();
    assert!(
        !coma.contains(&f.a.as_str()),
        "甲昏迷时出现在了候选名单里：{coma:?}\n输出：\n{text}"
    );
    assert!(
        coma.contains(&f.b.as_str()),
        "乙不在昏迷期名单里，这份名单本身是空的：{coma:?}\n输出：\n{text}"
    );

    let healed: Vec<&str> = candidates[1].iter().map(|(id, _)| id.as_str()).collect();
    assert!(
        healed.contains(&f.a.as_str()),
        "治回正常后 {} 没有回到候选名单里：{healed:?}\n输出：\n{text}",
        f.a
    );
}

/// 受伤不是非可交流状态 —— 受伤的角色照样能说话。
///
/// issue 表格第二行后半。这条挡的是「过滤写宽了，把受伤也一起挡掉」。
#[test]
fn an_injured_character_stays_in_the_directors_candidates() {
    let f = fixture();
    let script = format!("/heal {} 受伤\n（她抬手。）\n/quit\n", f.a);
    let (candidates, text) = play(&f, &script, None);

    assert!(text.contains("状态已更新为 受伤"), "/heal 没生效：\n{text}");
    assert!(!candidates.is_empty(), "导演一次都没被问：\n{text}");

    // 看**每一份**名单，而不是最后一份：最后一份可能是乙发言时的名单，
    // 那时甲已经在本回合说过话，`spoken_this_turn` 会把他排除 —— 那不是
    // 健康过滤，是「一次说完」规则。任何一份里出现过甲就够了。
    let any: Vec<Vec<&str>> = candidates
        .iter()
        .map(|snap| snap.iter().map(|(id, _)| id.as_str()).collect())
        .collect();
    assert!(
        any.iter().any(|ids| ids.contains(&f.a.as_str())),
        "受伤的 {} 从没出现在任何一份候选名单里，过滤写宽了：{any:?}\n输出：\n{text}",
        f.a
    );
}

// ─── 验收标准 2：轮转名单（无导演 / 降级路径） ──────────────────────────────

/// 无导演 LLM 时，规则路径也不会让昏迷的角色开口。
///
/// 这条走的是 `decide_responder_from(&able_ids)`（`chat.rs:3271`），
/// 也就是「无导演 / 导演降级时的规则路径」。断言方式是读 transcript：
/// 昏迷的那个角色一个字都没说过。
///
/// 为什么两条台词：一条台词只触发一次选人，衰减可能提前结束回合，
/// 那时 transcript 里没有任何角色发言 —— 那会让「没说话」恒真。
/// 两条台词各自至少保证一次选人。
#[test]
fn non_communicative_states_never_speak_on_the_rule_based_path() {
    for health in [
        HealthStatus::Unconscious,
        HealthStatus::Dead,
        HealthStatus::Sleeping,
        HealthStatus::Absent,
    ] {
        let f = fixture();
        let script = format!(
            "/heal {} {}\n（她抬手。）\n（灯芯抖了一下。）\n/quit\n",
            f.a,
            zh(health)
        );
        let text = play_without_director(&f, &script);

        assert!(
            text.contains(&format!("状态已更新为 {}", zh(health))),
            "/heal 没有生效，输出：\n{text}"
        );

        let spoke = speakers(&f);
        let by_a: Vec<&(String, String)> =
            spoke.iter().filter(|(_, s)| s == &f.a).collect();
        assert!(
            by_a.is_empty(),
            "{:?} 状态的 {} 在规则路径上开口了：{by_a:?}",
            health,
            f.a
        );

        // 对照组：另一个人必须真的说过话。否则「没说话」可能只是因为
        // 整个回合一个人都没开口，那断言就是空的。
        let by_b: Vec<&(String, String)> =
            spoke.iter().filter(|(_, s)| s == &f.b).collect();
        assert!(
            !by_b.is_empty(),
            "健康的 {} 也没说话，这场会话没有产生任何发言：{spoke:?}\n输出：\n{text}",
            f.b
        );
    }
}

/// 治回正常后，规则路径也重新让他开口。
#[test]
fn a_healed_character_speaks_again_on_the_rule_based_path() {
    let f = fixture();
    let script = format!(
        "/heal {} 昏迷\n（她抬手。）\n（灯芯抖了一下。）\n/heal {} 正常\n（她又抬手。）\n（灯芯又抖了一下。）\n/quit\n",
        f.a, f.a
    );
    let text = play_without_director(&f, &script);

    assert!(text.contains("状态已更新为 昏迷"), "第一次 /heal 没生效：\n{text}");
    assert!(text.contains("状态已更新为 正常"), "第二次 /heal 没生效：\n{text}");

    let spoke = speakers(&f);
    let by_a: Vec<&(String, String)> = spoke.iter().filter(|(_, s)| s == &f.a).collect();
    assert!(
        !by_a.is_empty(),
        "治回正常后 {} 仍然不开口：{spoke:?}",
        f.a
    );
}

// ─── 第二条真实入口：State LLM 自述落账 ────────────────────────────────────

/// 角色自述「我不行了」，落账后同样从候选名单里消失。
///
/// issue 要求「至少 `/heal` 与 State 落账两条」真实入口。这条不敲任何命令：
/// State LLM 替身返回一份自述，`chat.rs` 在 `timing=after_reply` 交给
/// `state_llm::apply_own_health_change` 落账 —— 真实代码路径，不是
/// 测试自己 `set_health`。
#[test]
fn a_self_reported_state_change_also_removes_the_character() {
    let f = fixture();
    let script = "（她抬手。）\n（灯芯抖了一下。）\n/quit\n";
    let (candidates, text) = play(
        &f,
        script,
        Some((f.b.clone(), HealthStatus::Unconscious)),
    );

    // 自述落账会有这行回显（`chat.rs:2880`，State LLM 结算路径）。
    assert!(
        text.contains("世界变化了") && text.contains("状态已更新"),
        "自述没有落账，输出：\n{text}"
    );
    assert!(!candidates.is_empty(), "导演一次都没被问：\n{text}");

    // 时序（实测三次都一样）：
    //
    //   [0] 甲第一句      → [甲, 乙]    两人都还没事
    //   [1] 甲说过了      → [乙]        甲被「一次说完」排除，不是病
    //   [2] 落账之后      → [甲]        乙自述昏迷，真的从名单消失
    //
    // 所以要看的是**最后一份**：落账一定发生在某个人发言之后，而此后
    // 再提问时名单里不该再有乙。中间的 [1] 含乙是「一次说完」的正常
    // 结果，不是反例 —— 这正是不能写成「乙不该出现在任何一份里」的原因。
    let last: Vec<&str> = candidates
        .last()
        .unwrap()
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        !last.contains(&f.b.as_str()),
        "自述昏迷后 {} 仍在落账后的候选名单里：{last:?}\n输出：\n{text}",
        f.b
    );
    // 对照组：甲必须在。否则「乙不在」退化成空名单上的恒真。
    assert!(
        last.contains(&f.a.as_str()),
        "健康的 {} 不在最后的名单里，这份名单本身是空的：{last:?}\n输出：\n{text}",
        f.a
    );
    // 落账前的名单里乙确实在 —— 证明这条断言测的是「消失」，不是「从来没在」。
    let first: Vec<&str> = candidates[0].iter().map(|(id, _)| id.as_str()).collect();
    assert!(
        first.contains(&f.b.as_str()),
        "落账前 {} 就不在名单里，这条测试证明不了任何事：{first:?}\n输出：\n{text}",
        f.b
    );
}

// ─── @ 点名绕过：既有契约，钉住它 ───────────────────────────────────────────

/// @ 点名可以点到昏迷的角色 —— 这是**既有契约，不是 bug**。
///
/// 依据 `docs/design/SCHEDULER-CONTRACT.md`，所有者已确认：点名是用户的
/// 显式指令，不是调度意见，所以故意不受健康过滤约束（`chat.rs:3109` 走
/// `decide_responder`，池子 = 全名册 `known`，而不是 `able_ids`）。
///
/// **为什么这条必须留下**：上面几条都在证明「健康过滤有效」，如果哪天有人
/// 「顺手」把 `decide_responder` 也改成带 `able_ids`，过滤确实更强了，
/// 但点名就废了。这条测试钉住那个绕过，让它不能被人无意删掉。
///
/// `multi_char.rs` 里已有一条同名的单元测试，但它是假的：名册里只有
/// `char_00000001`，注释自己写着 `// 渔翁 is NOT in the rotation (simulating
/// dead/absent)` —— 它模拟了缺席，没有真的设置健康状态。这里在集成层
/// 用真的 `/heal 昏迷` 再钉一次。
#[test]
fn a_mention_can_still_reach_a_comatose_character() {
    let f = fixture();
    // 先用 /heal 真的把甲弄昏迷，再 @ 他。
    //
    // 名字而不是 id：`parse_mentions` 解析的是用户在屏幕上看到的称呼。
    let script = format!(
        "/heal {} 昏迷\n@甲 你还好吗\n（她抬手。）\n/quit\n",
        f.a
    );
    let text = play_without_director(&f, &script);

    assert!(text.contains("状态已更新为 昏迷"), "/heal 没生效：\n{text}");

    let spoke = speakers(&f);
    let by_a: Vec<&(String, String)> = spoke.iter().filter(|(_, s)| s == &f.a).collect();
    assert!(
        !by_a.is_empty(),
        "@ 点名没能点到昏迷的 {} —— 点名绕过被删了？依据 docs/design/SCHEDULER-CONTRACT.md，这是既有契约。发言记录：{spoke:?}\n输出：\n{text}",
        f.a
    );
}

/// 开局就昏迷的角色，规则路径上从头到尾都不开口。
///
/// 这条专门盯着 `chat.rs:1842`（`MultiCharDirector::new` 的构造期过滤）。
/// 为什么值得单独一条：LLM 路径的名单来自 `chat.rs:3079` 的运行时过滤，
/// 构造期那层对它冗余；而**规则路径**的 `decide_responder`
/// （`multi_char.rs:289`）读的是 `self.characters`，也就是构造期名册本身 ——
/// 那一层是规则路径唯一的边界。
///
/// 变异验证：把 `chat.rs:1842` 的
/// `.filter(|(id, _, _, _)| can_speak(&kernel, id))` 摘掉，本测试失败，
/// 而其它 7 条照旧通过（实测）—— 证明这条补上了别人补不到的盲区。
#[test]
fn a_comatose_character_never_speaks_on_the_rule_based_path_from_the_start() {
    let f = fixture();
    let text = play_without_director_roster(
        &f,
        "（她抬手。）\n（她又抬手。）\n（她再抬手。）\n",
        roster_with_a_comatose(&f),
    );

    let spoke = speakers(&f);
    let by_a: Vec<&String> = spoke
        .iter()
        .filter(|(_, speaker)| speaker.as_str() == f.a.as_str())
        .map(|(turn, _)| turn)
        .collect();
    assert!(
        by_a.is_empty(),
        "开局昏迷的 {} 在规则路径上开口了：{by_a:?}\n输出：\n{text}",
        f.a
    );
    // 对照组：乙开口了。否则「甲没开口」退化成整场没人说话。
    let by_b: Vec<&String> = spoke
        .iter()
        .filter(|(_, speaker)| speaker.as_str() == f.b.as_str())
        .map(|(turn, _)| turn)
        .collect();
    assert!(
        !by_b.is_empty(),
        "健康的 {} 也没开口，整场是空的：{by_b:?}\n输出：\n{text}",
        f.b
    );
}
