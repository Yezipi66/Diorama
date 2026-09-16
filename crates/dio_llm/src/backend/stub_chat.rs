//! Deterministic **stub** conversation model.
//!
//! A test double for structural verification of the whole conversation path —
//! composer render, provider adapter, quota metering, transcript round-trip —
//! **without** a network, an API key, or an async runtime. It is **never** a
//! quality claim: its provider is `"stub"`, and no evaluation may treat a stub
//! reply as real-model evidence.
//!
//! This mirrors [`crate::backend::stub`] exactly, and for the same reason: the
//! default build must stay offline and `cargo test` must pass with no egress.
//!
//! ## Why the stub reply reports what it received
//!
//! A stub that answered with a fixed sentence would pass every wiring test
//! while the payload handed to it was empty, mis-ordered, or missing the user's
//! turn — the failure this whole cut exists to catch. So the reply is a
//! **description of the request**: how many messages arrived, and the last
//! user-authored text. If the loop is wired wrong, the printed reply says so
//! on the first turn instead of looking plausible forever.
//!
//! ## Determinism
//!
//! The reply is a pure function of the request. No clock, no randomness, no
//! hashing, no map iteration. Identical input always yields identical output,
//! independent of call order.

use crate::chat::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole};

/// Deterministic fault injection, mirroring [`crate::StubMode`] on the write
/// side so the caller's failure handling can be exercised without a provider.
///
/// Separate from `StubMode` on purpose: the two ports have different failure
/// vocabularies (there is no `UnknownCategory` in a conversation), and sharing
/// one enum would force each side to carry variants it can never produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StubChatMode {
    /// Normal deterministic replies.
    Healthy,
    /// Simulate a missing endpoint/credential.
    NotConfigured,
    /// Simulate a transport failure.
    Transport,
    /// Simulate a provider-side rejection.
    Rejected,
    /// Simulate an unparseable reply.
    MalformedReply,
    /// Simulate a provider that answered with nothing.
    EmptyReply,
}

/// Prefix every stub reply carries.
///
/// Present so that a reply which reached a transcript, a log, or a screenshot
/// can never be mistaken for model output. The same argument as `Backend`
/// labelling on the write side: a result that does not say where it came from
/// is not a result.
pub const STUB_REPLY_PREFIX: &str = "[stub]";

/// A deterministic stub [`ChatModel`].
#[derive(Debug, Clone)]
pub struct StubChatModel {
    metadata: ChatModelMetadata,
    mode: StubChatMode,
}

impl StubChatModel {
    /// A healthy stub.
    pub fn new() -> Self {
        Self::with_mode(StubChatMode::Healthy)
    }

    /// A stub in the given fault mode.
    pub fn with_mode(mode: StubChatMode) -> Self {
        Self {
            metadata: ChatModelMetadata {
                provider: "stub".to_owned(),
                model: "deterministic-echo".to_owned(),
            },
            mode,
        }
    }

    /// The fault mode this stub is in.
    pub fn mode(&self) -> StubChatMode {
        self.mode
    }

    fn fault(&self) -> Option<ChatModelError> {
        match self.mode {
            StubChatMode::Healthy => None,
            StubChatMode::NotConfigured => Some(ChatModelError::NotConfigured),
            StubChatMode::Transport => Some(ChatModelError::Transport("stub transport".into())),
            // No status: nothing went over a wire. See the write-side twin.
            StubChatMode::Rejected => Some(ChatModelError::Rejected {
                status: None,
                message: "stub rejection".into(),
            }),
            StubChatMode::MalformedReply => {
                Some(ChatModelError::MalformedReply("stub malformed".into()))
            }
            StubChatMode::EmptyReply => Some(ChatModelError::EmptyReply),
        }
    }
}

impl Default for StubChatModel {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatModel for StubChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        if let Some(e) = self.fault() {
            return Err(e);
        }

        let messages = request.messages();
        let heard = messages
            .iter()
            .rev()
            .find(|m| m.role == ChatRole::User)
            .map(|m| m.content.as_str());

        // Spelled out rather than left blank. "The stub saw no user message" is
        // a real finding about the wiring, and an empty string would read as a
        // broken stub instead of a broken caller.
        let text = match heard {
            Some(said) => format!(
                "{STUB_REPLY_PREFIX} {} 条消息;最后一句用户输入是「{}」。",
                messages.len(),
                said
            ),
            None => format!(
                "{STUB_REPLY_PREFIX} {} 条消息;其中没有任何用户输入。",
                messages.len()
            ),
        };

        Ok(ChatReply::new(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::render::{RenderedInput, RenderedSegment};

    fn render(segments: Vec<(&str, &str)>) -> RenderedInput {
        RenderedInput {
            segments: segments
                .into_iter()
                .map(|(label, text)| RenderedSegment {
                    label: label.to_owned(),
                    text: text.to_owned(),
                    speaker: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_healthy_stub_reports_what_it_heard() {
        let input = render(vec![
            ("system.handshake_protocol", "framing"),
            ("user.current_user_input", "在吗"),
        ]);
        let reply = StubChatModel::new()
            .reply(&ChatRequest::new(&input))
            .expect("healthy stub replies");
        assert!(reply.text.starts_with(STUB_REPLY_PREFIX), "{}", reply.text);
        assert!(reply.text.contains("在吗"), "{}", reply.text);
    }

    #[test]
    fn the_reply_is_a_pure_function_of_the_request() {
        let input = render(vec![("user.current_user_input", "同一句话")]);
        let model = StubChatModel::new();
        let first = model.reply(&ChatRequest::new(&input)).expect("first");
        let second = model.reply(&ChatRequest::new(&input)).expect("second");
        assert_eq!(first, second);
    }

    #[test]
    fn a_payload_with_no_user_turn_says_so() {
        let input = render(vec![("system.handshake_protocol", "framing only")]);
        let reply = StubChatModel::new()
            .reply(&ChatRequest::new(&input))
            .expect("healthy stub replies");
        assert!(reply.text.contains("没有任何用户输入"), "{}", reply.text);
    }

    #[test]
    fn every_fault_mode_produces_its_own_error() {
        let input = render(vec![("user.current_user_input", "x")]);
        let cases = [
            (StubChatMode::NotConfigured, ChatModelError::NotConfigured),
            (StubChatMode::EmptyReply, ChatModelError::EmptyReply),
        ];
        for (mode, expected) in cases {
            let got = StubChatModel::with_mode(mode)
                .reply(&ChatRequest::new(&input))
                .expect_err("a fault mode must fail");
            assert_eq!(got, expected);
        }
        for mode in [
            StubChatMode::Transport,
            StubChatMode::Rejected,
            StubChatMode::MalformedReply,
        ] {
            assert!(StubChatModel::with_mode(mode)
                .reply(&ChatRequest::new(&input))
                .is_err());
        }
    }

    #[test]
    fn the_stub_never_claims_to_be_a_real_provider() {
        assert_eq!(StubChatModel::new().metadata().provider, "stub");
    }
}
