//! Director LLM: asks a language model to decide which character responds.
//!
//! This is an optional decision layer on top of the round-robin scheduler.
//! When configured, the director LLM receives a compact scene summary and
//! picks the most appropriate character to respond next.

use dio_core::character_card::CharacterCard;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;
use dio_llm::{ChatModel, ChatRequest};

/// A director LLM decides which character responds next.
///
/// This is an optional decision layer on top of the round-robin scheduler.
/// When configured, the director LLM receives a compact scene summary and
/// picks the most appropriate character to respond next.
pub trait DirectorLlm: Send + Sync {
    /// Given the current scene context and candidate characters, decide who responds.
    ///
    /// Returns `Err` on any failure — the caller should fall back to round-robin.
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
    ) -> Result<CharacterId, DirectorError>;
}

/// Errors that can occur during the director's decision process.
#[derive(Debug, Clone)]
pub enum DirectorError {
    /// LLM call failed (transport, timeout, etc.)
    LlmFailed(String),
    /// LLM response could not be parsed or is not a valid character ID
    InvalidResponse(String),
    /// No candidates available to choose from
    NoCandidates,
}

impl std::fmt::Display for DirectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DirectorError::LlmFailed(msg) => write!(f, "LLM call failed: {}", msg),
            DirectorError::InvalidResponse(msg) => {
                write!(f, "invalid character id in response: {}", msg)
            }
            DirectorError::NoCandidates => write!(f, "no candidates available"),
        }
    }
}

impl std::error::Error for DirectorError {}

/// Stub director that always picks the first candidate (for testing/offline).
pub struct StubDirectorLlm;

impl DirectorLlm for StubDirectorLlm {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        _recent_turns: &[String],
        _user_input: &str,
    ) -> Result<CharacterId, DirectorError> {
        candidates
            .first()
            .map(|(id, _, _, _)| id.clone())
            .ok_or(DirectorError::NoCandidates)
    }
}

/// Build the director decision prompt.
fn build_director_prompt(
    candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
    recent_turns: &[String],
    user_input: &str,
) -> String {
    let mut prompt = String::new();

    prompt.push_str(
        "You are the director of an RPG scene. Decide which character should respond next.\n\n",
    );

    // Character roster
    prompt.push_str("## Characters in scene\n");
    for (id, card, health, relation_depth) in candidates {
        prompt.push_str(&format!(
            "- {} ({}): health={}, depth={}\n",
            id.as_str(),
            card.core.name,
            health,
            relation_depth,
        ));
        if !card.core.core_personality.is_empty() {
            prompt.push_str(&format!(
                "  personality: {}\n",
                card.core.core_personality.join(", ")
            ));
        }
    }

    // Recent conversation context
    if !recent_turns.is_empty() {
        prompt.push_str("\n## Recent conversation (oldest first)\n");
        for turn in recent_turns.iter().rev().take(5) {
            prompt.push_str(&format!("{}\n", turn));
        }
    }

    // User input
    prompt.push_str(&format!("\n## User input\n\"{}\"\n", user_input));

    prompt.push_str(
        "\nWhich character should respond? Reply ONLY with their ID (e.g., char_00000001).\n",
    );

    prompt
}

/// HTTP-backed director LLM using the same ChatModel trait.
pub struct HttpDirectorLlm<M: ChatModel> {
    model: M,
}

impl<M: ChatModel> HttpDirectorLlm<M> {
    /// Create a new HttpDirectorLlm from a ChatModel backend.
    pub fn new(model: M) -> Self {
        Self { model }
    }
}

impl<M: ChatModel + Send + Sync> DirectorLlm for HttpDirectorLlm<M> {
    fn decide(
        &self,
        candidates: &[(CharacterId, CharacterCard, HealthStatus, u32)],
        recent_turns: &[String],
        user_input: &str,
    ) -> Result<CharacterId, DirectorError> {
        if candidates.is_empty() {
            return Err(DirectorError::NoCandidates);
        }

        let prompt = build_director_prompt(candidates, recent_turns, user_input);

        // Build a RenderedInput with the director prompt as a single segment
        let rendered = dio_core::render::RenderedInput {
            segments: vec![dio_core::render::RenderedSegment {
                label: "director.decision".into(),
                text: prompt,
                speaker: None,
            }],
        };
        let request = ChatRequest::new(&rendered);

        let reply = self
            .model
            .reply(&request)
            .map_err(|e| DirectorError::LlmFailed(e.to_string()))?;

        let text = reply.text.trim();

        // Try to parse as character ID
        let id = CharacterId::try_new(text)
            .map_err(|_| DirectorError::InvalidResponse(text.to_string()))?;

        // Verify the ID is in candidates
        if !candidates.iter().any(|(cid, _, _, _)| cid == &id) {
            return Err(DirectorError::InvalidResponse(text.to_string()));
        }

        Ok(id)
    }
}

// Re-export for convenience
pub use dio_llm::ChatModel as _ChatModel;

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::character_card::{CharacterCard, CharacterCore};
    use dio_llm::{ChatModel, ChatModelError, ChatReply, ChatRequest};

    struct EchoModel {
        response: String,
    }

    impl ChatModel for EchoModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            Ok(ChatReply::new(self.response.clone()))
        }
        fn metadata(&self) -> &dio_llm::ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| dio_llm::ChatModelMetadata {
                provider: "echo".into(),
                model: "test".into(),
            })
        }
    }

    #[test]
    fn director_prompt_includes_characters() {
        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "A painter".into(),
                core_personality: vec!["quiet".into()],
                core_principles: vec![],
                role_anchors: vec![],
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            2,
        )];

        let prompt = build_director_prompt(&candidates, &[], "hello");
        assert!(prompt.contains("画师"));
        assert!(prompt.contains("char_00000001"));
        assert!(prompt.contains("hello"));
    }

    #[test]
    fn http_director_parses_response() {
        let model = EchoModel {
            response: "char_00000002".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card1 = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let card2 = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000002"),
            core: CharacterCore {
                name: "药师".into(),
                species: "human".into(),
                core_identity: "herbalist".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![
            (
                CharacterId::new("char_00000001"),
                card1,
                HealthStatus::Normal,
                0,
            ),
            (
                CharacterId::new("char_00000002"),
                card2,
                HealthStatus::Normal,
                1,
            ),
        ];

        let result = director.decide(&candidates, &[], "hello");
        assert!(result.is_ok());
        assert_eq!(result.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn http_director_rejects_invalid_id() {
        let model = EchoModel {
            response: "invalid_id".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            0,
        )];

        let result = director.decide(&candidates, &[], "hello");
        assert!(result.is_err());
    }

    #[test]
    fn http_director_rejects_unknown_character() {
        let model = EchoModel {
            response: "char_99999999".into(),
        };
        let director = HttpDirectorLlm::new(model);

        let card = CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "painter".into(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };

        let candidates = vec![(
            CharacterId::new("char_00000001"),
            card,
            HealthStatus::Normal,
            0,
        )];

        let result = director.decide(&candidates, &[], "hello");
        assert!(result.is_err());
    }
}
