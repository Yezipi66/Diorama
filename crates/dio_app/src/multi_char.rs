//! Multi-character conversation support.

use std::collections::HashMap;

use dio_core::session::position::{filter_witness_view, CharacterPosition};
use dio_core::session::CharacterId;

/// Hard ceiling: characters may respond at most this many consecutive turns
/// before the director *must* hand the conversation back to the user.
const HARD_CAP: u32 = 8;

/// After each character turn (without user input), the probability that
/// *another* character turn is allowed decays by this factor.
/// Combined with the hard cap, this produces a "long tail" distribution:
/// turns 1-2 likely, turns 3-4 possible, turns 5+ increasingly rare.
const DECAY_FACTOR: f64 = 0.7;

/// Multi-character director state.
#[derive(Debug)]
pub struct MultiCharDirector {
    characters: Vec<CharacterId>,
    positions: HashMap<CharacterId, CharacterPosition>,
    /// Consecutive character turns since the last user input.
    consecutive_character_turns: u32,
}

impl MultiCharDirector {
    /// Create a new director with the given characters.
    pub fn new(characters: Vec<CharacterId>) -> Self {
        Self {
            characters,
            positions: HashMap::new(),
            consecutive_character_turns: 0,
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
    /// Returns `None` if characters have been talking too long without
    /// user input — the conversation goes back to the user.
    ///
    /// Decision logic (in order):
    /// 1. `@mention` → that character speaks (bypasses all checks)
    /// 2. Hard cap (`HARD_CAP` consecutive turns) → force user input
    /// 3. Decay probability → with probability `DECAY_FACTOR^n`, allow another
    ///    character turn; otherwise force user input
    /// 4. Round-robin → pick the next character after the last speaker
    pub fn decide_responder(
        &self,
        mentions: &[crate::director::Mention],
        known: &[(CharacterId, String)],
        rng: &mut impl rand::Rng,
    ) -> Option<CharacterId> {
        // ⭐ @mention always takes precedence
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

        // Hard ceiling: always force user input after HARD_CAP consecutive turns
        if self.consecutive_character_turns >= HARD_CAP {
            return None;
        }

        // Decay-based probability: each additional character turn makes the
        // next one less likely. Produces a long-tail distribution where
        // turns 1-2 are likely, turns 3-4 are possible, turns 5+ are rare.
        if self.consecutive_character_turns > 0 {
            let probability = DECAY_FACTOR.powi(self.consecutive_character_turns as i32);
            if rng.gen::<f64>() > probability {
                return None;
            }
        }

        // Round-robin: pick the next character after the last
        // (simplified — alternate between characters)
        let idx = if self.consecutive_character_turns as usize >= self.characters.len() {
            self.consecutive_character_turns as usize % self.characters.len()
        } else {
            self.consecutive_character_turns as usize
        };
        self.characters.get(idx).cloned()
    }

    /// Record that a character spoke (increments consecutive counter).
    pub fn record_speaker(&mut self, _character: &CharacterId) {
        self.consecutive_character_turns += 1;
    }

    /// Record that the user spoke (resets consecutive counter + decay).
    pub fn record_user_input(&mut self) {
        self.consecutive_character_turns = 0;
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
            consecutive_character_turns: self.consecutive_character_turns,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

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
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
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

        let text = "你好*看看四周*(挥了挥手)";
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

        let text = "你好*看看四周*(挥了挥手)";
        let filtered = d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"));
        assert_eq!(filtered, "你好*看看四周*(挥了挥手)");
    }

    #[test]
    fn hard_cap_forces_user_input() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        for _ in 0..10 {
            d.record_speaker(&cid("char_00000001"));
        }
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&[], &known, &mut rng);
        assert!(
            responder.is_none(),
            "Should require user input after hard cap"
        );
    }

    #[test]
    fn user_input_resets_consecutive_counter() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.record_speaker(&cid("char_00000001"));
        d.record_speaker(&cid("char_00000002"));
        d.record_user_input();
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&[], &known, &mut rng);
        assert!(
            responder.is_some(),
            "Should allow character response after user input"
        );
    }
}
