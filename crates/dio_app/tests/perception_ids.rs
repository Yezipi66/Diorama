//! 感知工具返回带 id 的写法：清单第 7 项。
//!
//! # 这一层在做什么
//!
//! `perceive_nearby` 以前只返回纯文本（「种族：X | 状态：Y | 位置：Z |
//! 就在你面前，看得清」）。模型从中学不到**这个人是谁**，于是它在台词里
//! 只能写裸名字 —— 裸名字没有身份，改名之后不会跟着改，重名也分不开。
//!
//! 现在它返回 `{{id:名字}}` —— id 是身份，名字是快照。这是模型能拿到的
//! **唯一**一个「写在正文里的身份」，也是提示里唯一不附角色库映射的路。
//!
//! # 最重要的一档：看不见脸的人
//!
//! 同区域不同场景 ⇒ 「一个身影」⇒ **不给 id**。
//!
//! 理由：规格说「认得出的人给占位符，认不出的人不给 id」。一个身影就是
//! 认不出。给了 id 就等于凭空造了一个身份，而且模型会拿它去调
//! `observe_target` —— 那一档同样不给名字，于是模型拿到一个 id 却永远对
//! 不上脸。
//!
//! 代价是明确的（见报告）：同区域不同场景的人，模型连 id 都拿不到，也
//! 就没法单独观察他。

use std::path::PathBuf;

use dio_app::chat_tools::{execute_chat_tool, ChatToolContext};
use dio_app::tool_call::ToolCall;
use dio_core::session::{
    CharacterId, CharacterPosition, HealthStatus, LifecycleMode, SessionId, SessionKernel,
};
use dio_core::CharacterCard;
use dio_store::SqliteCharacterMemoryRepository;
use serde_json::json;

const PAINTER: &str = "char_00000001";
const HEALER: &str = "char_00000002";

fn card(name: &str, species: &str) -> CharacterCard {
    serde_json::from_value(json!({
        "schema_version": "v0",
        "character_id": PAINTER,
        "core": {
            "name": name,
            "species": species,
            "core_identity": "游方画师",
            "core_personality": ["沉静"],
            "core_principles": ["不伤人"],
            "role_anchors": ["画师"]
        }
    }))
    .expect("fixture card parses")
}

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    kernel: SessionKernel,
    session: SessionId,
    painter: CharacterId,
    _healer: CharacterId,
    roster: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db: PathBuf = dir.path().join("m.db");
        let mut repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
        //  地图上有长安酒馆的大厅与后院：这些测试判的是有地图时的距离。地图完全
        //  为空是一屋（`dio_core::session::scene_map`），那时谁都「就在你面前」。
        {
            use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};
            dio_core::transcript::TranscriptStore::ensure_session(
                &mut repo,
                &dio_core::session::SessionId::new("s1"),
                "世界1",
            )
            .unwrap();
            repo.insert_map_state("s1", LAYER_REALM, "r", None, "长安", None, "test")
                .unwrap();
            repo.insert_map_state("s1", LAYER_ZONE, "z", Some("r"), "酒馆", None, "test")
                .unwrap();
            for (id, name) in [("h", "大厅"), ("y", "后院")] {
                repo.insert_map_state("s1", LAYER_SCENE, id, Some("z"), name, None, "test")
                    .unwrap();
            }
        }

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
                .unwrap();
        }
        kernel
            .set_health(&painter, HealthStatus::Normal)
            .expect("painter health");
        kernel
            .set_health(&healer, HealthStatus::Injured)
            .expect("healer health");

        let roster = vec![
            (
                painter.clone(),
                card("画师", "人类"),
                hall,
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card("药师", "半兽人"),
                yard,
                HealthStatus::Injured,
            ),
        ];
        Self {
            _dir: dir,
            repo,
            kernel,
            session: SessionId::new("s1"),
            painter,
            _healer: healer,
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
            current_seq: 3,
            queue: None,
            cards_dir: "",
            settings: Self::test_settings(),

            card_request_available: &false,

            player: None,
        }
    }

    /// 把画师搬到某个位置，然后扫四周。
    fn scan_from(&mut self, pos: CharacterPosition) -> String {
        self.kernel
            .set_position(&self.painter, pos)
            .expect("the painter moves");
        let mut ctx = self.ctx();
        let (ok, text) = execute_chat_tool(&mut ctx, &call("perceive_nearby", json!({})));
        assert!(ok, "{text}");
        text
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        args: args.as_object().unwrap().clone(),
    }
}

// -----------------------------------------------------------------------
// 一、同场景：给 id + 名字
// -----------------------------------------------------------------------

/// 看得清脸 ⇒ 认得出人 ⇒ 给 `{{id:名字}}`。
///
/// 这是模型的**唯一**一条「写在正文里的身份」的来源：提示里不附角色库
/// 映射，占位符只出现在感知工具的返回里。
#[test]
fn a_person_in_the_same_scene_comes_with_an_id_and_a_name() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("长安", "酒馆", "后院"));

    assert!(
        nearby.contains("{{char_00000002:药师}}"),
        "a face you can see is a person you can name: {nearby}"
    );
    assert!(
        nearby.contains("看得清"),
        "the range is still reported: {nearby}"
    );
}

/// 参考写法是**唯一**的那一种：id 在前，名字在后。
///
/// 旧写法 `{{char:ID}}` 已经在清单 2 里彻底不读了，工具不能再教模型用旧写法。
#[test]
fn the_reference_uses_the_one_spelling() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("长安", "酒馆", "后院"));
    assert!(
        !nearby.contains("{{char:"),
        "the old spelling must never be shown to the model: {nearby}"
    );
    // 新写法就是 `{{char_XXXXXXXX:名字}}` —— 左边是 id，右边才是名字。
    assert!(
        nearby.contains("{{char_00000002:药师}}"),
        "id first, name beside it: {nearby}"
    );
    assert!(
        !nearby.contains("{{char_00000002:}}"),
        "a reference always carries a name: {nearby}"
    );
}

/// 工具**只**给名字，不给目标的内心。
///
/// 这是 debt-2 的边界测试：给了名字不等于给了卡。性格、原则、关系、
/// 内心状态一概不给。
#[test]
fn the_scan_gives_a_name_and_nothing_else_about_the_person() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("长安", "酒馆", "后院"));
    for secret in ["游方画师", "沉静", "不伤人", "画师"] {
        assert!(
            !nearby.contains(secret),
            "the scan leaked {secret}: {nearby}"
        );
    }
    // 名字给了，种族与状态照旧给。
    assert!(nearby.contains("半兽人"), "{nearby}");
    assert!(nearby.contains("受伤"), "{nearby}");
}

// -----------------------------------------------------------------------
// 二、看不见脸：不给 id
// -----------------------------------------------------------------------

/// 同区域不同场景 ⇒ 一个身影 ⇒ **不给 id**。
///
/// 规格说「认得出的人给占位符，认不出的人不给 id」。这一档就是认不出。
#[test]
fn a_silhouette_in_another_room_gets_no_id() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("长安", "酒馆", "大厅"));

    assert!(
        nearby.contains("一个身影"),
        "one scene away is a silhouette: {nearby}"
    );
    assert!(
        !nearby.contains("{{char_"),
        "a silhouette has no name, so it gets no id: {nearby}"
    );
    assert!(
        !nearby.contains("药师"),
        "a silhouette has no name at all: {nearby}"
    );
}

/// 更远 ⇒ 感知不到 ⇒ 连那一行都没有。
#[test]
fn someone_too_far_away_is_not_perceived_at_all() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("洛阳", "客栈", "大堂"));
    assert!(
        !nearby.contains("药师") && !nearby.contains("一个身影"),
        "out of range is out of range: {nearby}"
    );
}

/// 扫描**不含自己**。
#[test]
fn the_scan_does_not_include_the_observer() {
    let mut f = Fixture::new();
    let nearby = f.scan_from(CharacterPosition::new("长安", "酒馆", "后院"));
    assert!(
        !nearby.contains("{{char_00000001:画师}}"),
        "the observer is not around: {nearby}"
    );
}

// -----------------------------------------------------------------------
// 三、observe_target 的边界不变
// -----------------------------------------------------------------------

/// `observe_target` **不给名字** —— 它的边界不变。
///
/// 它问的是「这个人现在什么样」，不是「这是谁」。模型自己传的 id 已经
/// 说明了它知道谁；再回一个名字只会变成第二份真相。
#[test]
fn observe_target_still_gives_no_name() {
    let f = Fixture::new();
    let mut ctx = f.ctx();
    let (ok, text) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    assert!(ok, "{text}");
    assert!(
        !text.contains("药师"),
        "observe_target answers the body, not the identity: {text}"
    );
    assert!(text.contains("受伤"), "{text}");
}

/// 两个工具在**同一场景**下用同一套词描述同一个人。
///
/// 规格说「感知工具返回带 id 的写法」，但两个工具不能因此对同一个人给出
/// 两套互相矛盾的描述。
#[test]
fn the_two_tools_describe_the_same_person_the_same_way() {
    let mut f = Fixture::new();
    f.kernel
        .set_position(&f.painter, CharacterPosition::new("长安", "酒馆", "后院"))
        .expect("the painter is in the back yard");
    let mut ctx = f.ctx();
    let (_, nearby) = execute_chat_tool(&mut ctx, &call("perceive_nearby", json!({})));
    let (_, observed) = execute_chat_tool(
        &mut ctx,
        &call("observe_target", json!({"target_id": HEALER})),
    );
    for fragment in ["受伤", "半兽人", "看得清"] {
        assert!(
            nearby.contains(fragment) && observed.contains(fragment),
            "`{fragment}` must mean the same thing in both tools:\n{nearby}\n---\n{observed}"
        );
    }
}
