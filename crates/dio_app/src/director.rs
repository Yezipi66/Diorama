//! Director system: decides which character responds to user input.

use std::collections::HashMap;

use dio_core::session::CharacterId;

/// A parsed mention from user input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// Raw name after `@`. Can be display name ("药师") or char ID ("char_00000123").
    pub name: String,
    /// The raw text that was matched (e.g., "@药师" or "@char_00000123").
    pub raw: String,
}

/// Parse `@mentions` from user input.
pub fn parse_mentions(input: &str) -> Vec<Mention> {
    let mut mentions = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '@' && (i == 0 || chars[i - 1].is_whitespace()) {
            let start_byte = input
                .char_indices()
                .nth(i)
                .map(|(b, _)| b)
                .unwrap_or(input.len());
            i += 1;
            let mut name = String::new();
            while i < chars.len() {
                let c = chars[i];
                // ⭐ 只接受：ASCII 字母数字、下划线、CJK 统一汉字区
                // 排除中文标点（如全角逗号 U+FF0C）和其他非字符
                if c.is_ascii_alphanumeric() || c == '_' || ('\u{4e00}'..='\u{9fff}').contains(&c) {
                    name.push(c);
                    i += 1;
                } else {
                    break;
                }
            }
            if !name.is_empty() {
                let end_byte = input
                    .char_indices()
                    .nth(i)
                    .map(|(b, _)| b)
                    .unwrap_or(input.len());
                mentions.push(Mention {
                    name,
                    raw: input[start_byte..end_byte].to_string(),
                });
            }
        } else {
            i += 1;
        }
    }
    mentions
}

/// Director decision for who responds next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectorDecision {
    /// Specific character responds (from @mention or round-robin).
    CharacterResponse {
        /// The character that should respond.
        character: CharacterId,
    },
    /// Force user input (interaction limiter triggered).
    RequireUserInput {
        /// The reason why user input is required.
        reason: String,
    },
}

/// Director state: tracks round-robin position and interaction counts.
#[derive(Debug, Clone)]
pub struct DirectorState {
    /// Characters in round-robin order.
    rotation: Vec<CharacterId>,
    /// Current position in rotation.
    current_index: usize,
    /// Recent character-to-character interaction counts.
    interaction_counts: HashMap<CharacterId, u32>,
    /// Total turns since last user input.
    turns_since_user_input: u32,
    /// Threshold for interaction limiter (0.0 - 1.0).
    interaction_threshold: f64,
}

impl DirectorState {
    /// Create a new director with the given characters.
    pub fn new(characters: Vec<CharacterId>) -> Self {
        Self {
            rotation: characters,
            current_index: 0,
            interaction_counts: HashMap::new(),
            turns_since_user_input: 0,
            interaction_threshold: 0.3,
        }
    }

    /// Set the interaction threshold (default 0.3 = 30%).
    #[must_use]
    pub fn with_threshold(mut self, threshold: f64) -> Self {
        self.interaction_threshold = threshold.clamp(0.0, 1.0);
        self
    }

    /// Decide who responds next.
    pub fn decide(
        &self,
        mentions: &[Mention],
        known_characters: &[(CharacterId, String)],
    ) -> DirectorDecision {
        if let Some(mention) = mentions.first() {
            let character =
                if mention.name.starts_with("char_") || mention.name.starts_with("user_") {
                    CharacterId::new(&mention.name)
                } else {
                    known_characters
                        .iter()
                        .find(|(_, n)| n.eq_ignore_ascii_case(&mention.name))
                        .map(|(id, _)| id.clone())
                        .unwrap_or_else(|| CharacterId::new(format!("char_{}", mention.name)))
                };
            return DirectorDecision::CharacterResponse { character };
        }

        if self.turns_since_user_input > 3 {
            let total: u32 = self.interaction_counts.values().sum();
            if total > 0 {
                let max = self.interaction_counts.values().max().copied().unwrap_or(0);
                if max as f64 / total as f64 > self.interaction_threshold {
                    return DirectorDecision::RequireUserInput {
                        reason: "角色互动频率过高".into(),
                    };
                }
            }
        }

        if self.rotation.is_empty() {
            return DirectorDecision::RequireUserInput {
                reason: "没有可互动的角色".into(),
            };
        }

        DirectorDecision::CharacterResponse {
            character: self.rotation[self.current_index].clone(),
        }
    }

    /// Record that a character responded (advances round-robin + counter).
    pub fn record_response(&mut self, character: &CharacterId) {
        self.turns_since_user_input += 1;
        *self
            .interaction_counts
            .entry(character.clone())
            .or_insert(0) += 1;
        if let Some(pos) = self.rotation.iter().position(|c| c == character) {
            self.current_index = (pos + 1) % self.rotation.len();
        }
    }

    /// Record user input (resets turn counter).
    pub fn record_user_input(&mut self) {
        self.turns_since_user_input = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cid(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    #[test]
    fn parse_mentions_finds_single() {
        let m = parse_mentions("@药师你好");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "药师你好");
    }

    #[test]
    fn parse_mentions_stops_at_space() {
        let m = parse_mentions("@药师 你好");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "药师");
    }

    #[test]
    fn parse_mentions_finds_char_id() {
        let m = parse_mentions("@char_00000123 你好");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "char_00000123");
    }

    #[test]
    fn parse_mentions_finds_multiple() {
        let m = parse_mentions("@药师 @渔翁 你们好");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].name, "药师");
        assert_eq!(m[1].name, "渔翁");
    }

    #[test]
    fn parse_mentions_ignores_at_in_word() {
        let m = parse_mentions("user@药师");
        assert_eq!(m.len(), 0);
    }

    #[test]
    fn director_round_robin() {
        let chars = vec![
            cid("char_00000001"),
            cid("char_00000002"),
            cid("char_00000003"),
        ];
        let known = vec![
            (cid("char_00000001"), "药师".into()),
            (cid("char_00000002"), "渔翁".into()),
            (cid("char_00000003"), "画师".into()),
        ];
        let mut d = DirectorState::new(chars);
        assert!(
            matches!(d.decide(&[], &known), DirectorDecision::CharacterResponse { character } if character.as_str() == "char_00000001")
        );
        d.record_response(&cid("char_00000001"));
        assert!(
            matches!(d.decide(&[], &known), DirectorDecision::CharacterResponse { character } if character.as_str() == "char_00000002")
        );
    }

    #[test]
    fn director_mention_overrides_by_name() {
        let chars = vec![cid("char_00000001"), cid("char_00000002")];
        let known = vec![
            (cid("char_00000001"), "药师".into()),
            (cid("char_00000002"), "渔翁".into()),
        ];
        let d = DirectorState::new(chars);
        let mentions = parse_mentions("@渔翁 你好");
        assert!(
            matches!(d.decide(&mentions, &known), DirectorDecision::CharacterResponse { character } if character.as_str() == "char_00000002")
        );
    }

    #[test]
    fn director_mention_overrides_by_char_id() {
        let chars = vec![cid("char_00000001"), cid("char_00000002")];
        let known = vec![
            (cid("char_00000001"), "药师".into()),
            (cid("char_00000002"), "渔翁".into()),
        ];
        let d = DirectorState::new(chars);
        let mentions = parse_mentions("@char_00000002 你好");
        assert!(
            matches!(d.decide(&mentions, &known), DirectorDecision::CharacterResponse { character } if character.as_str() == "char_00000002")
        );
    }

    #[test]
    fn director_interaction_limiter() {
        let chars = vec![cid("char_00000001"), cid("char_00000002")];
        let known = vec![
            (cid("char_00000001"), "药师".into()),
            (cid("char_00000002"), "渔翁".into()),
        ];
        let mut d = DirectorState::new(chars).with_threshold(0.3);
        for _ in 0..10 {
            d.record_response(&cid("char_00000001"));
        }
        assert!(matches!(
            d.decide(&[], &known),
            DirectorDecision::RequireUserInput { .. }
        ));
    }

    #[test]
    fn record_user_input_resets() {
        let chars = vec![cid("char_00000001")];
        let known = vec![(cid("char_00000001"), "药师".into())];
        let mut d = DirectorState::new(chars);
        for _ in 0..10 {
            d.record_response(&cid("char_00000001"));
        }
        d.record_user_input();
        assert!(matches!(
            d.decide(&[], &known),
            DirectorDecision::CharacterResponse { .. }
        ));
    }
}
