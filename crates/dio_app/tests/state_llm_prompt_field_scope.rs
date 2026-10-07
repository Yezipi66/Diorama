//! State LLM's prompt must not contain SelfOnly fields.
//!
//! Fields marked SelfOnly by `read_policy()` in `scope.rs:247-263` for Chat LLM
//! （personality、core_identity、principles、role_anchors、long_term_goals、
//! (relationships, emotional_state), State LLM should also not see — it is an omniscient judge,
//! but what it knows is "objective world facts" (who is where, who is healthy), not "character inner thoughts".
//!
//! # Why these tests hit the real prompt
//!
//! They use a spy [`ChatModel`] to capture the [`ChatRequest`] actually assembled at runtime,
//! rather than replicating prompt assembly logic in the test. The replicated copy does not change with source:
//! when source adds personality back, the copy still "passes", and the test is wasted. Capturing the real request
//! makes "personality not in prompt" an observation, not an inference from the call site.

use std::sync::{Arc, Mutex};

use dio_app::state_llm::StateLlm;
use dio_app::state_llm_http::HttpStateLlm;
use dio_core::character_card::CharacterCard;
use dio_core::render::RenderedInput;
use dio_core::session::{CharacterId, HealthStatus};
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};

/// Capture what each `reply` receives, then return a "no change" verdict.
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
        // No tool call → parse directly as final verdict. `{"type": "none"}` is a valid verdict.
        Ok(ChatReply::new(r#"{"type": "none"}"#))
    }
}

/// A card with all interior fields non-empty: name/species/health/position are addressable,
/// observable facts; core_* are inner thoughts only the character (and Composer) should know.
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

/// Run a real state LLM evaluation, return the complete prompt text actually sent to the model
/// (system + user segments joined, assert across segments to avoid missing any exit).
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

    // Neither field name nor field content should appear — only checking the name would miss "content leaked via a different key".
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
    // scope.rs:247-263 also marks core_identity / principles / role_anchors /
    // long_term_goals as SelfOnly. They are not rendered today; this test pins
    // "not today" as "not allowed in the future either".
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
    // The judge must still be able to complete state maintenance: must recognize who (name/id),
    // to know whose state to change (health/position).
    let prompt = captured_state_prompt();

    assert!(
        prompt.contains("狐妖"),
        "必须保留 name（prompt 寻址需要）：\n{prompt}"
    );
    assert!(prompt.contains("char_00000113"), "必须保留 id：\n{prompt}");
    // HealthStatus's Display renders in Chinese (position.rs:21-28),
    // the real prompt prints this form, not "Injured".
    assert!(
        prompt.contains("受伤"),
        "必须保留 health（Injured → 受伤）：\n{prompt}"
    );
    assert!(
        prompt.contains("城东/客栈"),
        "必须保留 position：\n{prompt}"
    );
}
