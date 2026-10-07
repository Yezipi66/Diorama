//! ⭐ State LLM 的 prompt 不得包含 SelfOnly 字段。
//!
//! Chat LLM 被 `scope.rs:247-263` 的 `read_policy()` 标为 SelfOnly 的字段
//! （personality、core_identity、principles、role_anchors、long_term_goals、
//! relationships、emotional_state），State LLM 也不该看到——它是全知裁判，
//! 但全知的是"客观世界事实"（谁在哪、谁健康如何），不是"角色内心"。
//!
//! # 为什么这些测试打在真实 prompt 上
//!
//! 它们用一个 spy [`ChatModel`] 捕获运行时真正组装出来的 [`ChatRequest`]，
//! 而不是在测试里复刻一份 prompt 拼接逻辑。复刻的副本不会随源码一起改：
//! 源码重新加回 personality 时副本依旧"通过"，测试就白写了。捕获真实请求
//! 让"personality 不在 prompt 里"成为一次观察，而不是从调用点反推的推断。

use std::sync::{Arc, Mutex};

use dio_app::state_llm::StateLlm;
use dio_app::state_llm_http::HttpStateLlm;
use dio_core::character_card::CharacterCard;
use dio_core::render::RenderedInput;
use dio_core::session::{CharacterId, HealthStatus};
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};

/// 捕获每次 `reply` 拿到的组装结果，然后回一个"无变更"判决。
struct SpyChatModel {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Vec<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.captured.lock().unwrap().push(request.rendered.clone());
        // 无工具调用 → 直接作为最终判决解析。`{"type": "none"}` 是合法判决。
        Ok(ChatReply::new(r#"{"type": "none"}"#))
    }
}

/// 一张 interior 字段全部非空的卡：name/species/health/position 是可寻址、
/// 可观察的事实，core_* 是只有角色本人（以及 Composer）该知道的内心。
fn card_with_interior() -> CharacterCard {
    serde_json::from_value(serde_json::json!({
        "schema_version": "v0",
        "character_id": "char_00000113",
        "core": {
            "name": "狐妖",
            "species": "狐",
            "core_identity": "青丘遗脉",
            "core_personality": ["妩媚", "狡黠"],
            "core_principles": ["绝不背弃青丘"],
            "role_anchors": ["客栈老板娘"],
            "long_term_goals": ["寻回九尾"],
            "gender": "female"
        }
    }))
    .expect("card fixture must parse")
}

/// 跑一次真实的 state LLM 评估，返回它真正发给模型的完整 prompt 文本
/// （system + user 两段拼在一起，跨段断言以免漏掉任何出口）。
fn captured_state_prompt() -> String {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".into(),
            model: "test".into(),
        },
        captured: Arc::clone(&captured),
    };
    let llm = HttpStateLlm::new(model);

    let characters = vec![(
        CharacterId::new("char_00000113"),
        card_with_interior(),
        HealthStatus::Injured,
        "城东/客栈".to_string(),
    )];
    let turns = vec!["狐妖: 客官里边请。".to_string()];

    llm.evaluate_state(&CharacterId::new("char_00000113"), &characters, &turns)
        .expect("state evaluation must succeed against the spy model");

    let requests = captured.lock().unwrap();
    assert_eq!(requests.len(), 1, "state LLM 应当只发一次请求");
    requests[0]
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn state_prompt_has_no_personality() {
    let prompt = captured_state_prompt();

    // ⭐ 字段名与字段内容都不得出现——只查名字会漏掉"内容换了个键漏出去"。
    assert!(
        !prompt.contains("personality"),
        "⭐ State LLM 的 prompt 不得含 personality 字段：\n{prompt}"
    );
    assert!(
        !prompt.contains("妩媚") && !prompt.contains("狡黠"),
        "⭐ core_personality 的内容不得泄漏进 State LLM prompt：\n{prompt}"
    );
}

#[test]
fn state_prompt_drops_every_self_only_interior() {
    // scope.rs:247-263 把 core_identity / principles / role_anchors /
    // long_term_goals 也一并标为 SelfOnly。它们今天没有被渲染，这个测试把
    // "今天没有"钉成"以后也不许有"。
    let prompt = captured_state_prompt();

    for (field, value) in [
        ("core_identity", "青丘遗脉"),
        ("core_principles", "绝不背弃青丘"),
        ("role_anchors", "客栈老板娘"),
        ("long_term_goals", "寻回九尾"),
    ] {
        assert!(
            !prompt.contains(value),
            "⭐ SelfOnly 字段 {field} 的值泄漏进 State LLM prompt：\n{prompt}"
        );
    }
}

#[test]
fn state_prompt_keeps_addressable_and_observable_fields() {
    // 判断器仍要能完成状态维护：得认得出是谁（name/id），
    // 才知道改谁的状态（health/position）。
    let prompt = captured_state_prompt();

    assert!(
        prompt.contains("狐妖"),
        "必须保留 name（prompt 寻址需要）：\n{prompt}"
    );
    assert!(prompt.contains("char_00000113"), "必须保留 id：\n{prompt}");
    // HealthStatus 的 Display 渲染中文（position.rs:21-28），
    // 真实 prompt 打印的就是这个形式，而不是 "Injured"。
    assert!(
        prompt.contains("受伤"),
        "必须保留 health（Injured → 受伤）：\n{prompt}"
    );
    assert!(
        prompt.contains("城东/客栈"),
        "必须保留 position：\n{prompt}"
    );
}
