use serde::{Deserialize, Serialize};

/// Health status of a character.
///
/// `Default` is `Normal`: a character nobody has reported on is not known to be
/// hurt, and `serde(default)` on [`crate::scope::CharacterState::health`] needs a
/// value for a state that carries none. Inventing `Injured` there would make
/// every unstated state an emergency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum HealthStatus {
    #[default]
    Normal,
    Injured,
    Unconscious,
    Dead,
    Sleeping,
    Absent,
}

impl std::fmt::Display for HealthStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Normal => write!(f, "正常"),
            Self::Injured => write!(f, "受伤"),
            Self::Unconscious => write!(f, "昏迷"),
            Self::Dead => write!(f, "死亡"),
            Self::Sleeping => write!(f, "沉睡"),
            Self::Absent => write!(f, "缺席"),
        }
    }
}

/// Characters that can speak (not dead/unconscious/sleeping/absent).
pub fn is_communicative(health: HealthStatus) -> bool {
    matches!(health, HealthStatus::Normal | HealthStatus::Injured)
}

/// Highest tier of the world hierarchy.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterPosition {
    pub realm: RealmId,
    pub zone: ZoneId,
    pub scene: SceneId,
    pub detail: Option<PositionDetail>,
}

impl CharacterPosition {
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

    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(PositionDetail::new(detail));
        self
    }

    pub fn shares_scene(&self, other: &Self) -> bool {
        self.realm == other.realm && self.zone == other.zone && self.scene == other.scene
    }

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

pub fn filter_witness_view(
    text: &str,
    speaker_pos: &CharacterPosition,
    observer_pos: &CharacterPosition,
) -> String {
    if speaker_pos.shares_scene(observer_pos) {
        return text.to_string();
    }

    let mut result = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        match chars[i] {
            '*' => {
                i += 1;
                while i < chars.len() && chars[i] != '*' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            '(' => {
                i += 1;
                while i < chars.len() && chars[i] != ')' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            '（' => {
                i += 1;
                while i < chars.len() && chars[i] != '）' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            c => {
                result.push(c);
                i += 1;
            }
        }
    }

    result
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
    fn health_status_display() {
        assert_eq!(format!("{}", HealthStatus::Normal), "正常");
        assert_eq!(format!("{}", HealthStatus::Injured), "受伤");
        assert_eq!(format!("{}", HealthStatus::Dead), "死亡");
    }

    #[test]
    fn is_communicative_filters_correctly() {
        assert!(is_communicative(HealthStatus::Normal));
        assert!(is_communicative(HealthStatus::Injured));
        assert!(!is_communicative(HealthStatus::Unconscious));
        assert!(!is_communicative(HealthStatus::Dead));
        assert!(!is_communicative(HealthStatus::Sleeping));
        assert!(!is_communicative(HealthStatus::Absent));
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
