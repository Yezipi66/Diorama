//! HTTP-backed state LLM using the same ChatModel trait.
//!
//! The state LLM decides when character/world state should evolve:
//! health transitions, position shifts, card mutations, scene transitions.

use dio_core::character_card::CharacterCard;
use dio_core::character_card::CharacterCore;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;
use dio_llm::{ChatModel, ChatRequest};

use crate::state_llm::{StateChange, StateError, StateLlm};

/// HTTP-backed state LLM.
pub struct HttpStateLlm<M: ChatModel> {
    model: M,
}

impl<M: ChatModel> HttpStateLlm<M> {
    /// Create a new HttpStateLlm from a ChatModel backend.
    pub fn new(model: M) -> Self {
        Self { model }
    }
}

/// Build the state evaluation prompt.
fn build_state_prompt(
    characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
    recent_turns: &[String],
) -> String {
    let mut prompt = String::new();

    prompt.push_str(
        "You are the state manager of an RPG world. Evaluate the conversation and decide if any character or world state should change.\n\n",
    );

    // Character roster
    prompt.push_str("## Characters\n");
    for (id, card, health, position) in characters {
        prompt.push_str(&format!(
            "- {} ({}): health={}, position={}\n",
            card.core.name,
            id.as_str(),
            health,
            position,
        ));
        if !card.core.core_personality.is_empty() {
            prompt.push_str(&format!(
                "  personality: {}\n",
                card.core.core_personality.join(", ")
            ));
        }
    }

    // Recent conversation
    if !recent_turns.is_empty() {
        prompt.push_str("\n## Recent conversation (newest first)\n");
        for turn in recent_turns.iter().rev().take(10) {
            prompt.push_str(&format!("{}\n", turn));
        }
    }

    // ⭐ BUG-12 fix: multiple-choice prompt. State changes are high-stakes
    // (killing a healthy character by mistake is the state-domain version of
    // "a wrong recall is far worse than no recall"). The LLM must pick one
    // of the enumerated values — no free-form health strings allowed.
    prompt.push_str(
        "\n## Decision required\n\
         Reply with EXACTLY ONE JSON object:\n\n\
         To change a character's health (choose ONE from the dropdown):\n\
         {\"type\": \"set_health\", \"character\": \"char_xxxx\", \"health\": \"<ONE OF: Normal | Injured | Unconscious | Dead | Sleeping | Absent>\"}\n\n\
         To change a character's position:\n\
         {\"type\": \"set_position\", \"character\": \"char_xxxx\", \"position\": \"realm:zone:scene:detail\"}\n\n\
         To describe a scene event:\n\
         {\"type\": \"scene_event\", \"description\": \"...\", \"affected\": [\"char_xxxx\"]}\n\n\
         If nothing should change:\n\
         {\"type\": \"none\"}\n\n\
         IMPORTANT: the `health` value MUST be one of the six options above. \
         Do NOT use synonyms like \"Healed\", \"Wounded\", \"Ok\", \"Fine\".\n",
    );

    prompt
}

/// Parse a JSON response into a StateChange.
fn parse_state_response(text: &str) -> Result<StateChange, StateError> {
    let text = text.trim();

    // Check for "none" response
    if text.contains("\"type\": \"none\"") || text.contains("\"none\"") {
        // Return a SceneEvent with empty affected as a "no-op" marker
        return Ok(StateChange::SceneEvent {
            description: "no change".into(),
            affected: Vec::new(),
        });
    }

    // Simple JSON parsing for state changes
    // In production, use serde_json; here we do minimal parsing
    if text.contains("\"set_health\"") {
        // Extract character and health
        let character = extract_json_string(text, "character").unwrap_or_default();
        let health_str = extract_json_string(text, "health").unwrap_or_default();
        // ⭐ BUG-12 fix: strict matching — unknown values must NOT be
        // silently mapped to Normal. A character's health is high-stakes
        // data; if the LLM returns "Healed" or "Wounded" instead of one
        // of the six valid options, reject it and let the caller know.
        let health = match health_str.trim().to_lowercase().as_str() {
            "normal" => HealthStatus::Normal,
            "injured" => HealthStatus::Injured,
            "unconscious" => HealthStatus::Unconscious,
            "dead" => HealthStatus::Dead,
            "sleeping" => HealthStatus::Sleeping,
            "absent" => HealthStatus::Absent,
            other => {
                return Err(StateError::InvalidResponse(format!(
                    "unknown health value '{}' — expected one of: Normal, Injured, Unconscious, Dead, Sleeping, Absent",
                    health_str.trim()
                )));
            }
        };
        Ok(StateChange::SetHealth {
            character: CharacterId::new(character),
            health,
        })
    } else if text.contains("\"set_position\"") {
        let character = extract_json_string(text, "character").unwrap_or_default();
        let position_str = extract_json_string(text, "position").unwrap_or_default();
        let parts: Vec<&str> = position_str.splitn(4, ':').collect();
        Ok(StateChange::SetPosition {
            character: CharacterId::new(character),
            realm: parts.first().unwrap_or(&"").to_string(),
            zone: parts.get(1).unwrap_or(&"").to_string(),
            scene: parts.get(2).unwrap_or(&"").to_string(),
            detail: parts.get(3).map(|s| s.to_string()),
        })
    } else if text.contains("\"scene_event\"") {
        let description = extract_json_string(text, "description").unwrap_or_default();
        Ok(StateChange::SceneEvent {
            description,
            affected: Vec::new(),
        })
    } else {
        Err(StateError::InvalidResponse(text.to_string()))
    }
}

/// Extract a string value from a simple JSON snippet.
fn extract_json_string<'a>(text: &'a str, key: &str) -> Option<String> {
    let key_pattern = format!("\"{}\"", key);
    let start = text.find(&key_pattern)? + key_pattern.len();
    let after_colon = text[start..].find(':')? + start + 1;
    let value_start = text[after_colon..].find('"')? + after_colon + 1;
    let value_end = text[value_start..].find('"')? + value_start;
    Some(text[value_start..value_end].to_string())
}

impl<M: ChatModel + Send + Sync> StateLlm for HttpStateLlm<M> {
    fn evaluate_state(
        &self,
        observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError> {
        if characters.is_empty() || visible_turns.is_empty() {
            return Ok(Vec::new());
        }

        // Only include the observer character's info (per-character perspective)
        let observer_info = characters.iter().find(|(id, _, _, _)| id == observer);
        let (_, observer_card, observer_health, observer_pos) = match observer_info {
            Some(info) => info,
            None => return Ok(Vec::new()),
        };

        let prompt = build_state_prompt(
            &[(
                observer.clone(),
                observer_card.clone(),
                *observer_health,
                observer_pos.clone(),
            )],
            visible_turns,
        );

        let rendered = dio_core::render::RenderedInput {
            segments: vec![dio_core::render::RenderedSegment {
                label: "state.evaluation".into(),
                text: prompt,
                speaker: None,
            }],
        };
        let request = ChatRequest::new(&rendered);

        let reply = self
            .model
            .reply(&request)
            .map_err(|e| StateError::LlmFailed(e.to_string()))?;

        let change = parse_state_response(&reply.text)?;

        // Return empty vec for no-op
        if matches!(change, StateChange::SceneEvent { description: ref d, affected: ref a } if d == "no change" && a.is_empty())
        {
            return Ok(Vec::new());
        }

        Ok(vec![change])
    }

    fn confirm_state_change(&self, _change: &StateChange) -> Result<bool, StateError> {
        // Auto-confirm for now; could add consistency checks later
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_llm::{ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};

    struct EchoModel {
        response: String,
    }

    impl ChatModel for EchoModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            Ok(ChatReply::new(self.response.clone()))
        }
        fn metadata(&self) -> &ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| ChatModelMetadata {
                provider: "echo".into(),
                model: "test".into(),
            })
        }
    }

    #[test]
    fn parse_set_health() {
        let json = r#"{"type": "set_health", "character": "char_00000001", "health": "Injured"}"#;
        let change = parse_state_response(json).unwrap();
        match change {
            StateChange::SetHealth { character, health } => {
                assert_eq!(character.as_str(), "char_00000001");
                assert_eq!(health, HealthStatus::Injured);
            }
            _ => panic!("expected SetHealth"),
        }
    }

    #[test]
    fn parse_set_health_unknown_variant_rejected() {
        // ⭐ BUG-12 regression test: "Healed" is NOT a valid health value.
        // The old code silently mapped it to Normal; the fix must reject it.
        let json = r#"{"type": "set_health", "character": "char_00000001", "health": "Healed"}"#;
        let result = parse_state_response(json);
        assert!(
            result.is_err(),
            "BUG-12 regression: unknown health value 'Healed' must be rejected, not silently mapped to Normal"
        );
        // Verify the error message mentions the offending value
        let err = result.unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Healed"),
            "error message should mention the unknown value, got: {msg}"
        );
    }

    #[test]
    fn parse_none() {
        let json = r#"{"type": "none"}"#;
        let change = parse_state_response(json).unwrap();
        assert!(matches!(
            change,
            StateChange::SceneEvent {
                description,
                affected
            } if description == "no change" && affected.is_empty()
        ));
    }

    #[test]
    fn http_state_llm_returns_change() {
        let model = EchoModel {
            response: r#"{"type": "set_health", "character": "char_00000001", "health": "Dead"}"#
                .into(),
        };
        let llm = HttpStateLlm::new(model);
        let result = llm.evaluate_state(
            &CharacterId::new("char_00000001"),
            &[(
                CharacterId::new("char_00000001"),
                CharacterCard {
                    schema_version: "v0".into(),
                    character_id: CharacterId::new("char_00000001"),
                    core: CharacterCore {
                        name: "test".into(),
                        species: "human".into(),
                        core_identity: "test_identity".into(),
                        core_personality: vec![],
                        core_principles: vec![],
                        role_anchors: vec![],
                    },
                    cold_start: None,
                    adaptive_interface: Default::default(),
                    extensions: Default::default(),
                },
                HealthStatus::Normal,
                "Earth:Paris:Cafe".into(),
            )],
            &["user: hello".into()],
        );
        let changes = result.unwrap();
        assert_eq!(changes.len(), 1);
    }
}
