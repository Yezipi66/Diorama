//! Multi-character conversation support.

use std::collections::HashMap;

use dio_core::session::position::{filter_witness_view, CharacterPosition};
use dio_core::session::CharacterId;

/// Multi-character director state.
#[derive(Debug)]
pub struct MultiCharDirector {
    characters: Vec<CharacterId>,
    positions: HashMap<CharacterId, CharacterPosition>,
    speaker_history: Vec<CharacterId>,
    interaction_threshold: f64,
}

impl MultiCharDirector {
    /// Create a new director with the given characters.
    pub fn new(characters: Vec<CharacterId>) -> Self {
        Self {
            characters,
            positions: HashMap::new(),
            speaker_history: Vec::new(),
            interaction_threshold: 0.3,
        }
    }

    /// Set a character's current position.
    pub fn set_position(&mut self, character: CharacterId, position: CharacterPosition) {
        self.positions.insert(character, position);
    }

    /// Get a character's current position.
    pub fn position(&self, character: &CharacterId) -> Option<&CharacterPosition> {
        self.positions.get(character)
    }

    /// Decide who should respond next.
    ///
    /// Returns `None` if the interaction limiter is triggered (too many
    /// character-to-character interactions without user input).
    pub fn decide_responder(
        &self,
        mentions: &[crate::director::Mention],
        known: &[(CharacterId, String)],
    ) -> Option<CharacterId> {
        // @mention always takes precedence
        if let Some(mention) = mentions.first() {
            let id = if mention.name.starts_with("char_") || mention.name.starts_with("user_") {
                CharacterId::new(&mention.name)
            } else {
                known
                    .iter()
                    .find(|(_, n)| n.eq_ignore_ascii_case(&mention.name))
                    .map(|(id, _)| id.clone())
                    .unwrap_or_else(|| CharacterId::new(format!("char_{}", mention.name)))
            };
            return Some(id);
        }

        // Check interaction limiter
        if self.speaker_history.len() > 3 {
            let total = self.speaker_history.len();
            let mut counts: HashMap<&CharacterId, usize> = HashMap::new();
            for id in &self.speaker_history {
                *counts.entry(id).or_default() += 1;
            }
            let max_count = counts.values().copied().max().unwrap_or(0);
            if max_count as f64 / total as f64 > self.interaction_threshold {
                return None;
            }
        }

        // Round-robin: pick next character after the last speaker
        self.speaker_history
            .last()
            .and_then(|last| {
                self.characters
                    .iter()
                    .find(|c| *c != last)
                    .cloned()
                    .or_else(|| self.characters.first().cloned())
            })
            .or_else(|| self.characters.first().cloned())
    }

    /// Record that a character spoke (for interaction counting).
    pub fn record_speaker(&mut self, character: &CharacterId) {
        self.speaker_history.push(character.clone());
        if self.speaker_history.len() > 100 {
            self.speaker_history.drain(0..50);
        }
    }

    /// Filter transcript text based on witness position.
    pub fn filter_transcript(
        &self,
        text: &str,
        speaker: &CharacterId,
        observer: &CharacterId,
    ) -> String {
        match (self.positions.get(speaker), self.positions.get(observer)) {
            (Some(s), Some(o)) => filter_witness_view(text, s, o),
            _ => text.to_string(),
        }
    }
}

impl Clone for MultiCharDirector {
    fn clone(&self) -> Self {
        Self {
            characters: self.characters.clone(),
            positions: self.positions.clone(),
            speaker_history: self.speaker_history.clone(),
            interaction_threshold: self.interaction_threshold,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cid(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    #[test]
    fn director_routes_by_mention() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("realm", "zone", "scene"),
        );

        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mentions = crate::director::parse_mentions("@渔翁 你好");
        let responder = d.decide_responder(&mentions, &known);
        assert_eq!(responder.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn witness_filter_strips_content_for_distant_observers() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene_a"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("other", "zone", "scene_b"),
        );

        let text = "你好*看看四周*（挥了挥手）";
        let filtered = d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"));
        assert_eq!(filtered, "你好");
    }

    #[test]
    fn witness_filter_keeps_content_for_same_scene() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("realm", "zone", "scene"),
        );

        let text = "你好*看看四周*（挥了挥手）";
        let filtered = d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"));
        assert_eq!(filtered, "你好*看看四周*（挥了挥手）");
    }

    #[test]
    fn interaction_limiter_triggers() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        for _ in 0..10 {
            d.record_speaker(&cid("char_00000001"));
        }
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let responder = d.decide_responder(&[], &known);
        assert!(
            responder.is_none(),
            "Should require user input due to high interaction rate"
        );
    }
}
