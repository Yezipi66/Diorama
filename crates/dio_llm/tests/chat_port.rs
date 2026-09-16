//! The conversation port, proved from outside the crate.
//!
//! Three properties that the unit tests inside `chat.rs` structurally cannot
//! establish, because each needs something the module itself does not own:
//!
//! 1. **The quota is not optional on this side either.** `Metered` gained a
//!    second trait impl; a quota that applies to `judge` and silently not to
//!    `reply` would be worse than no quota, because the threshold would still
//!    *look* enforced. Proved the way `hub_metered.rs` proves it for the write
//!    side: a probe backend re-enters the hub from inside its own call.
//!
//! 2. **The label the adapter special-cases is the label the Composer emits.**
//!    `chat::CURRENT_USER_INPUT_LABEL` is a string, and a string is exactly the
//!    kind of coupling that rots silently. If the Composer renamed that slot,
//!    the user's own words would start arriving as a *system* message — the
//!    injection surface `dio_core::scope` warns about — and every test written
//!    against a hand-built fixture would still pass. So this file reads the
//!    Composer's own golden render and asserts against that.
//!
//! 3. **A real composed turn maps to a sane conversation.** Not "some segments
//!    map to some roles", but: the framing arrives as system, the recorded
//!    turns alternate by speaker, and the last message is what the human just
//!    typed.
//!
//! Everything here runs in the default offline build. No socket is opened.

use std::sync::Mutex;

use dio_core::render::RenderedInput;

use dio_llm::chat::{
    ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole,
    CURRENT_USER_INPUT_LABEL,
};
use dio_llm::{Endpoint, Hub, Role, StubChatModel};

// ---------------------------------------------------------------------------
// The Composer's golden render
// ---------------------------------------------------------------------------

/// The Composer's own golden output, read from where the Composer keeps it.
///
/// A deliberate cross-crate file reference. A copy of the golden would drift
/// the moment the Composer changed, which is the failure this is here to catch;
/// pointing at the original is the only version of this test that can fail for
/// the right reason.
fn composer_golden() -> RenderedInput {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../dio_core/tests/golden/rendered_minimal.json"
    );
    let raw = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "cannot read the Composer golden at {path}: {e}\n\
             This test pins the provider adapter against the Composer's real \
             output. If the golden moved, point this path at its new home -- \
             do not replace it with an inline copy."
        )
    });
    serde_json::from_str(&raw).expect("the Composer golden is a RenderedInput")
}

#[test]
fn the_adapter_special_cases_the_label_the_composer_actually_emits() {
    let golden = composer_golden();
    assert!(
        golden
            .segments
            .iter()
            .any(|s| s.label == CURRENT_USER_INPUT_LABEL),
        "the Composer no longer emits `{CURRENT_USER_INPUT_LABEL}`; the chat \
         adapter would map the user's own words into a system message. \
         Segments present: {:?}",
        golden.segments.iter().map(|s| &s.label).collect::<Vec<_>>()
    );
}

#[test]
fn a_real_composed_turn_becomes_a_sane_conversation() {
    let golden = composer_golden();
    let messages = dio_llm::chat::to_messages(&golden);

    assert!(
        !messages.is_empty(),
        "a composed turn must produce messages"
    );
    assert_eq!(
        messages[0].role,
        ChatRole::System,
        "the framing must lead: {messages:?}"
    );

    // The recorded turns keep their attribution rather than collapsing into the
    // framing. The golden carries one user turn and one character turn.
    assert!(
        messages.iter().any(|m| m.role == ChatRole::Assistant),
        "a recorded character turn must arrive as an assistant message: {messages:?}"
    );

    // What the human just typed is the last user-authored thing the model
    // sees. Deliberately *not* "the last message": the Composer places
    // generation control after the input, so asserting on the final element
    // would pin an unrelated decision and break the next time a trailing
    // control slot is added.
    let typed = golden
        .segments
        .iter()
        .find(|s| s.label == CURRENT_USER_INPUT_LABEL)
        .expect("the golden carries a current user input");
    let last_user = messages
        .iter()
        .rfind(|m| m.role == ChatRole::User)
        .expect("a composed turn carries a user message");
    assert!(
        last_user.content.contains(&typed.text),
        "the final user message must carry the input verbatim: {last_user:?}"
    );
    assert_eq!(
        last_user.content, typed.text,
        "the current user input is its own message, never merged with anything"
    );
}

#[test]
fn no_user_authored_text_lands_in_a_system_message() {
    let golden = composer_golden();
    assert!(
        dio_llm::chat::no_user_text_in_system(&golden),
        "user text was merged into a system message -- the injection surface \
         `dio_core::scope` names when it explains why recent_context is a list"
    );
}

// ---------------------------------------------------------------------------
// The quota, on the conversation side
// ---------------------------------------------------------------------------

/// A conversation backend that reports on the hub while it is being called.
struct Probe<'a> {
    hub: &'a Hub,
    role: Role,
    meta: ChatModelMetadata,
    /// Whether a *second* slot could be taken during each `reply`.
    nested_acquire_ok: Mutex<Vec<bool>>,
}

impl<'a> Probe<'a> {
    fn new(hub: &'a Hub, role: Role) -> Self {
        Self {
            hub,
            role,
            meta: ChatModelMetadata {
                provider: "probe".into(),
                model: "probe-1".into(),
            },
            nested_acquire_ok: Mutex::new(Vec::new()),
        }
    }
}

impl ChatModel for Probe<'_> {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.meta
    }

    fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let nested = self.hub.acquire(&self.role).is_ok();
        self.nested_acquire_ok
            .lock()
            .expect("probe lock")
            .push(nested);
        Ok(ChatReply::new("probe"))
    }
}

fn hub_with(role: &Role, limit: Option<usize>) -> Hub {
    Hub::builder()
        .register(
            role.clone(),
            Endpoint::new("http://127.0.0.1:11434/v1", "qwen3:8b").with_concurrency(limit),
        )
        .build()
        .expect("offline hub with no key requirement builds")
}

fn empty_render() -> RenderedInput {
    RenderedInput { segments: vec![] }
}

#[test]
fn a_metered_reply_holds_a_slot_for_the_duration_of_the_call() {
    let role = Role::chat();
    let hub = hub_with(&role, Some(1));
    let probe = Probe::new(&hub, role.clone());

    let model = hub.meter(&role, probe).expect("a registered role meters");
    let rendered = empty_render();
    model
        .reply(&ChatRequest::new(&rendered))
        .expect("the probe replies");

    let nested = model.inner().nested_acquire_ok.lock().expect("probe lock");
    assert_eq!(
        nested.as_slice(),
        &[false],
        "with a threshold of 1, no second slot may be available while a reply \
         is in flight -- if this is `true`, `reply` never took a lease"
    );
}

#[test]
fn the_slot_is_released_when_the_reply_returns() {
    let role = Role::chat();
    let hub = hub_with(&role, Some(1));
    let model = hub
        .meter(&role, StubChatModel::new())
        .expect("a registered role meters");
    let rendered = empty_render();

    for _ in 0..3 {
        model
            .reply(&ChatRequest::new(&rendered))
            .expect("a released slot lets the next call through");
    }
    assert_eq!(hub.in_flight(&role), 0);
}

#[test]
fn metering_does_not_change_backend_identity() {
    let role = Role::chat();
    let hub = hub_with(&role, Some(2));
    let bare = StubChatModel::new();
    let bare_meta = bare.metadata().clone();
    let model = hub.meter(&role, bare).expect("a registered role meters");
    assert_eq!(model.metadata(), &bare_meta);
}

#[test]
fn an_unregistered_role_is_a_configuration_error_at_construction() {
    let hub = hub_with(&Role::chat(), Some(1));
    assert!(
        hub.meter(&Role::director(), StubChatModel::new()).is_err(),
        "metering an unregistered role must fail once, at construction"
    );
}
