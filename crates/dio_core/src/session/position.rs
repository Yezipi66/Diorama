use serde::{Deserialize, Serialize};

/// Health status of a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum HealthStatus {
    /// Fully functional.
    Normal,
    /// Injured but conscious — can participate in dialogue.
    Injured,
    /// Unconscious — cannot participate.
    Unconscious,
    /// Dead.
    Dead,
    /// Asleep — present but cannot interact until woken.
    Sleeping,
    /// Not in the current scene (alive but elsewhere).
    Absent,
}

/// Highest tier of the world hierarchy. Not tied to modern nations — can be
/// fantasy realms, planets, dimensions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RealmId(String);

impl RealmId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RealmId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Second tier: a city/town/dungeon/major landmark within a realm.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ZoneId(String);

impl ZoneId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ZoneId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Third tier: a specific scene within a zone (floor, building, room).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SceneId(String);

impl SceneId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SceneId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Fourth tier: user-custom detail ("under the bed", "behind the tapestry").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionDetail(String);

impl PositionDetail {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PositionDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A character's current position in the world.
///
/// Four-tier hierarchy: Realm → Zone → Scene → Detail (user-custom).
/// Only the first three tiers are matched for witness filtering; Detail is
/// free-form and not used for presence checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterPosition {
    pub realm: RealmId,
    pub zone: ZoneId,
    pub scene: SceneId,
    pub detail: Option<PositionDetail>,
}

impl CharacterPosition {
    /// Create a position without detail.
    pub fn new(
        realm: impl Into<String>,
        zone: impl Into<String>,
        scene: impl Into<String>,
    ) -> Self {
        Self {
            realm: RealmId::new(realm),
            zone: ZoneId::new(zone),
            scene: SceneId::new(scene),
            detail: None,
        }
    }

    /// Add a detail tier to the position.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(PositionDetail::new(detail));
        self
    }

    /// Whether two positions share the same realm, zone, and scene
    /// (close enough for full perceptual access).
    pub fn shares_scene(&self, other: &Self) -> bool {
        self.realm == other.realm && self.zone == other.zone && self.scene == other.scene
    }

    /// Whether two positions share at least realm and zone.
    pub fn shares_zone(&self, other: &Self) -> bool {
        self.realm == other.realm && self.zone == other.zone
    }
}

impl std::fmt::Display for CharacterPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.realm, self.zone, self.scene)?;
        if let Some(d) = &self.detail {
            write!(f, "/{}", d)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default() -> CharacterPosition {
        CharacterPosition::new("realm", "zone", "scene")
    }

    #[test]
    fn same_scene_matches() {
        let a = default();
        let b = default();
        assert!(a.shares_scene(&b));
    }

    #[test]
    fn different_scene_does_not_match() {
        let a = default();
        let b = CharacterPosition::new("realm", "zone", "other");
        assert!(!a.shares_scene(&b));
    }

    #[test]
    fn different_realm_does_not_match() {
        let a = default();
        let b = CharacterPosition::new("other", "zone", "scene");
        assert!(!a.shares_scene(&b));
    }

    #[test]
    fn shares_zone_matches_when_scene_differs() {
        let a = default();
        let b = CharacterPosition::new("realm", "zone", "other");
        assert!(a.shares_zone(&b));
    }

    #[test]
    fn display_includes_all_tiers() {
        let p = CharacterPosition::new("r", "z", "s").with_detail("bed");
        assert_eq!(p.to_string(), "r/z/s/bed");
    }

    #[test]
    fn display_without_detail() {
        let p = CharacterPosition::new("r", "z", "s");
        assert_eq!(p.to_string(), "r/z/s");
    }

    #[test]
    fn witness_filter_visible_when_same_scene() {
        let a = default();
        let b = default();
        let text = "你好*看看四周*（挥了挥手）";
        let filtered = filter_witness_view(text, &a, &b);
        assert_eq!(filtered, "你好*看看四周*（挥了挥手）");
    }

    #[test]
    fn witness_filter_hidden_when_different_scene() {
        let a = default();
        let b = CharacterPosition::new("other", "zone", "scene");
        let text = "你好*看看四周*（挥了挥手）";
        let filtered = filter_witness_view(text, &a, &b);
        assert_eq!(filtered, "你好");
    }

    #[test]
    fn witness_filter_hidden_when_different_zone() {
        let a = default();
        let b = CharacterPosition::new("realm", "other", "scene");
        let text = "你好*看看四周*（挥了挥手）";
        let filtered = filter_witness_view(text, &a, &b);
        assert_eq!(filtered, "你好");
    }
}

/// Filter text for witness visibility based on positions.
///
/// - Same scene (L1/L2/L3 match): full visibility, text unchanged
/// - Different scene: remove `*...*` (environment) and `()` / `（）` (actions/expressions)
///
/// `speaker_pos` is the position of whoever produced the text.
/// `observer_pos` is the position of the character receiving the text.
pub fn filter_witness_view(text: &str, speaker_pos: &CharacterPosition, observer_pos: &CharacterPosition) -> String {
    if speaker_pos.shares_scene(observer_pos) {
        return text.to_string();
    }

    // Observer is in a different scene — strip visual/perceptual content
    let mut result = String::new();
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '*' => {
                // Skip until closing *
                while let Some(next) = chars.next() {
                    if next == '*' {
                        break;
                    }
                }
            }
            '(' => {
                // Skip until closing )
                while let Some(next) = chars.next() {
                    if next == ')' {
                        break;
                    }
                }
            }
            '（' => {
                // Skip until closing ）
                while let Some(next) = chars.next() {
                    if next == '）' {
                        break;
                    }
                }
            }
            _ => result.push(c),
        }
    }

    result
}
