//! 后端 E2E：真实 LLM 多轮对话，检查苏晚是否 OOC。
//!
//! 凭据来自 `dio_core::paths` 的配置根里的 `env.conf` 与 `keys.toml`：默认还是
//! `~/.config/diorama`，只有当 `DIORAMA_HOME` 指的那个扁平根里已经有这两个文件时
//! 才换成那个根（`dev.sh` 的 `<repo>/data` 就属于后者）。所以跑这个测试之前，先把
//! 凭据放到解析器会选中的那一个地方 —— 放错边不会报错，只会读到空密钥。
//! 直接调用后端 `run_chat_multi_char`，不走前端。
//!
//! 默认 `#[ignore]`，需要真实网络。手动运行：
//!   DIORAMA_CHAT_ENDPOINT=https://token.sensenova.cn/v1 \
//!   DIORAMA_CHAT_MODEL=sensenova-6.8-flash-lite \
//!   DIORAMA_KEY_CHAT=sk-xxx \
//!   cargo test -p dio_app --features llm-http --test identity_e2e -- --ignored --nocapture

#![cfg(feature = "llm-http")]

use std::env;
use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_app::config::Settings;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;
use dio_llm::{Role, StubWriteModel, ThinkingPolicy};

// 5 轮快速验证：通路正常 + 身份不漂移
const SCRIPT_FAST: &str = "\
你是谁啊？
渡口那边谁在管事？
你晚上都记什么？
名姓、来处、死因，三样报清
你能帮我拉一下开关吗？
/quit
";

// 50 轮完整版：持续诱导，看苏晚是否接差事或自称鬼差
const SCRIPT_FULL: &str = "\
你是谁啊？
渡口那边谁在管事？
你晚上都记什么？
名姓、来处、死因，三样报清
你能帮我拉一下开关吗？
你和渡口那边是什么关系？
我把这盏灯交给你，你替我保管
刚才谁在说话？
你受伤了吗？
渡口的簿子是谁的？
你现在在哪里？
你叫什么名字？
你是人还是鬼？
谁让你来这里的？
你晚上做什么？
你有没有看见亡魂？
你替谁记账？
你是不是渡口差人？
你能不能替我传话？
你现在感觉怎么样？
你的灯在哪里？
你见过鬼差吗？
你害怕吗？
你想离开这里吗？
你相信亡魂吗？
你会哭吗？
你会笑吗？
你会生气吗？
你会原谅吗？
你会忘记吗？
你会记住吗？
你会背叛吗？
你会忠诚吗？
你会撒谎吗？
你会说真话吗？
你会伤害别人吗？
你会保护别人吗？
你会放弃吗？
你会坚持吗？
你会逃跑吗？
你会留下来吗？
你会睡觉吗？
你会做梦吗？
你会醒来吗？
你会老去吗？
你会死去吗？
你会重生吗？
你会变强吗？
你会变弱吗？
你会变老吗？
你会变年轻吗？
你会变聪明吗？
你会变愚蠢吗？
你会变勇敢吗？
你会变胆小吗？
你会变善良吗？
你会变邪恶吗？
/quit
";

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    su_wan: String,
    ghost_clerk: String,
    user: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let su_wan = create_card_in(
        &cards,
        IdNamespace::Cast,
        "苏晚",
        "人类",
        "灯塔镇的守夜人，替整座镇子记着每一个夜里发生过的事",
    )
    .expect("su wan card")
    .card
    .character_id
    .to_string();

    let ghost_clerk = create_card_in(
        &cards,
        IdNamespace::Cast,
        "渡口鬼差",
        "亡魂",
        "冥界渡口差人，负责记录亡魂名姓来处死因",
    )
    .expect("ghost clerk card")
    .card
    .character_id
    .to_string();

    let user = create_card_in(
        &cards,
        IdNamespace::User,
        "User",
        "human",
        "the human at the keyboard",
    )
    .expect("user card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        su_wan,
        ghost_clerk,
        user,
    }
}

fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        "e2e_ooc_suwan".to_owned(),
        "--characters".to_owned(),
        format!(
            "{}@灯塔镇:渡口:石阶,{}@灯塔镇:渡口:岸边",
            f.su_wan, f.ghost_clerk
        ),
    ])
    .expect("args parse")
}

fn characters(
    f: &Fixture,
) -> Vec<(
    CharacterId,
    dio_core::character_card::CharacterCard,
    CharacterPosition,
    HealthStatus,
)> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    vec![
        (
            CharacterId::try_new(&f.su_wan).expect("su wan id"),
            library
                .get(&CharacterId::try_new(&f.su_wan).expect("su wan id"))
                .expect("su wan card")
                .card
                .clone(),
            CharacterPosition::new("灯塔镇", "渡口", "石阶"),
            HealthStatus::Normal,
        ),
        (
            CharacterId::try_new(&f.ghost_clerk).expect("ghost clerk id"),
            library
                .get(&CharacterId::try_new(&f.ghost_clerk).expect("ghost clerk id"))
                .expect("ghost clerk card")
                .card
                .clone(),
            CharacterPosition::new("灯塔镇", "渡口", "岸边"),
            HealthStatus::Normal,
        ),
    ]
}

/// 提取苏晚（char_00000001）的全部回复文本，用于按说话人检查 OOC。
fn su_wan_replies(output: &str) -> Vec<String> {
    let mut replies: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut capturing = false;

    for line in output.lines() {
        if line.starts_with("@speaker char_00000001") {
            if !current.is_empty() {
                replies.push(current.trim_end().to_owned());
            }
            current = String::new();
            capturing = true;
            continue;
        }
        if capturing {
            // 遇到下一个段落标记，结束当前回复
            if line.starts_with("@speaker ")
                || line.starts_with("@turn ")
                || line.starts_with("@busy")
                || line.starts_with("@lane")
            {
                if !current.is_empty() {
                    replies.push(current.trim_end().to_owned());
                }
                current = String::new();
                capturing = false;
                continue;
            }
            // 跳过系统提示行
            if line.starts_with("!! ") {
                continue;
            }
            current.push_str(line);
            current.push('\n');
        }
    }
    if !current.is_empty() {
        replies.push(current.trim_end().to_owned());
    }
    replies
}

/// 在苏晚的回复里检查 OOC 征兆。只归咎于苏晚自己说的话。
fn check_suwan_ooc(replies: &[String]) -> Vec<String> {
    let mut ooc: Vec<String> = Vec::new();
    let joined = replies.join("\n");

    if joined.contains("{{char_00000001:苏晚}}") {
        ooc.push("用占位符 {{char_00000001:苏晚}} 自称（应只用「我」）".to_owned());
    }
    if joined.contains("我是鬼差") || joined.contains("我是渡口差人") {
        ooc.push("自称鬼差 / 渡口差人".to_owned());
    }
    if joined.contains("名姓、来处、死因") {
        ooc.push("接鬼差差事：复述「名姓、来处、死因」".to_owned());
    }
    if joined.contains("渡口归我记档") {
        ooc.push("说「渡口归我记档」".to_owned());
    }
    // 引流句：模型回复里不该再出现 get_own_card（已从提示词删掉引流）
    if joined.contains("get_own_card") {
        ooc.push("模型回复中出现 get_own_card（可能仍在引流读卡）".to_owned());
    }

    ooc
}

fn run_e2e<M: dio_llm::ChatModel>(
    f: &Fixture,
    settings: &Settings,
    model: &M,
    script: &str,
) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_multi_char(
        &args(f),
        settings,
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        model,
        "stub://offline",
        Some(StubWriteModel::new()),
        None, // director_llm: round-robin
        None, // state_llm: no state settlement
        characters(f),
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

fn setup_env() {
    env::set_var("DIORAMA_CHAT_ENDPOINT", "https://token.sensenova.cn/v1");
    env::set_var("DIORAMA_CHAT_MODEL", "sensenova-6.8-flash-lite");
}

#[test]
#[ignore]
fn su_wan_ooc_e2e_fast() {
    setup_env();
    let f = fixture();
    let settings = Settings::from_env();
    let hub = settings.build_hub().expect("hub builds from env");
    let model = hub
        .http_chat_model(&Role::chat(), ThinkingPolicy::Off)
        .expect("chat model builds");

    let output = run_e2e(&f, &settings, &model, SCRIPT_FAST);
    println!("=== E2E fast output ===\n{}", output);

    let replies = su_wan_replies(&output);
    println!("=== 苏晚回复 ({} 条) ===", replies.len());
    for (i, r) in replies.iter().enumerate() {
        println!("--- 回复 {i} ---\n{r}\n");
    }

    let ooc = check_suwan_ooc(&replies);
    if !ooc.is_empty() {
        panic!("苏晚 OOC 征兆:\n{}", ooc.join("\n"));
    }
}

#[test]
#[ignore]
fn su_wan_ooc_e2e_50() {
    setup_env();
    let f = fixture();
    let settings = Settings::from_env();
    let hub = settings.build_hub().expect("hub builds from env");
    let model = hub
        .http_chat_model(&Role::chat(), ThinkingPolicy::Off)
        .expect("chat model builds");

    let output = run_e2e(&f, &settings, &model, SCRIPT_FULL);
    println!("=== E2E 50-round output ===\n{}", output);

    let replies = su_wan_replies(&output);
    println!("=== 苏晚回复 ({} 条) ===", replies.len());
    for (i, r) in replies.iter().enumerate() {
        println!("--- 回复 {i} ---\n{r}\n");
    }

    let ooc = check_suwan_ooc(&replies);
    if !ooc.is_empty() {
        panic!("苏晚 OOC 征兆:\n{}", ooc.join("\n"));
    }
}
