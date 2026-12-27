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
}

impl std::fmt::Display for HealthStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Normal => write!(f, "正常"),
            Self::Injured => write!(f, "受伤"),
            Self::Unconscious => write!(f, "昏迷"),
            Self::Dead => write!(f, "死亡"),
            Self::Sleeping => write!(f, "沉睡"),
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

    /// Whether the three tiers actually name a place.
    ///
    /// `--characters id` with no `@realm:zone:scene`, a card that never says
    /// where its character stands, a `character_states` row written before
    /// anyone moved: all three leave the tiers empty, and empty is the answer
    /// "we do not know where they are". It is not a place. Until 步骤 3 the
    /// sqlite loaders turned those empty columns into the literals
    /// `realm`/`zone`/`scene`, so an unknown character was reported as standing
    /// in a place that is the same for every unknown character in every world —
    /// which made them mutually audible, and printed `Position: realm/zone/scene`
    /// in the prompt as a fact the system never had.
    ///
    /// A partially-known position counts as unknown: a character placed at a
    /// realm and a zone, but at no scene, is not standing somewhere a voice can
    /// reach.
    #[must_use]
    pub fn is_placed(&self) -> bool {
        !self.realm.as_str().is_empty()
            && !self.zone.as_str().is_empty()
            && !self.scene.as_str().is_empty()
    }

    /// The place as `realm/zone/scene`, or `""` when this is not a place.
    ///
    /// The same string `turns.scene_id` freezes and the same one
    /// `character_states`' three columns render to, so a comparison between
    /// them is one string equality rather than three. `Display` is not reused
    /// because it prints the tiers even when they are empty (`//`), and a place
    /// made of nothing must not read as agreement — see [`Self::shares_scene`].
    #[must_use]
    pub fn scene_path(&self) -> String {
        if !self.is_placed() {
            return String::new();
        }
        format!("{}/{}/{}", self.realm, self.zone, self.scene)
    }

    /// Whether two positions name the same scene.
    ///
    /// Two characters nobody can place do **not** share a scene: `""` equals
    /// `""`, but a place made of nothing is not a place, and "they are both
    /// nowhere" is not a fact about the world that a prompt may state.
    ///
    /// 第四级（处）默认隔音（所有者 2026-12-27）：同一场景里，站在不同的处、
    /// 或一个在处一个不在，都不算同一间屋；处打开了「与上层互通」就并回它的
    /// 场景（[`set_open_places`]）。比的是 [`Self::hearing_path`]。
    pub fn shares_scene(&self, other: &Self) -> bool {
        self.is_placed()
            && other.is_placed()
            && self.realm == other.realm
            && self.zone == other.zone
            && self.scene == other.scene
            && self.hearing_detail() == other.hearing_detail()
    }

    /// 完全同一个位置，四级都算、不看隔音开关。追随用它：玩家进了处，追随者
    /// 跟进处，哪怕那处与上层互通。
    pub fn same_spot(&self, other: &Self) -> bool {
        self.is_placed()
            && other.is_placed()
            && self.realm == other.realm
            && self.zone == other.zone
            && self.scene == other.scene
            && self.detail_name() == other.detail_name()
    }

    /// 处的名字；空白与没有同一件事。
    fn detail_name(&self) -> Option<&str> {
        self.detail
            .as_ref()
            .map(|d| d.as_str().trim())
            .filter(|d| !d.is_empty())
    }

    /// 听觉上的处：隔音的处是它自己，打开了「与上层互通」或没有处 = `None`。
    fn hearing_detail(&self) -> Option<&str> {
        let detail = self.detail_name()?;
        let key = format!("{}/{}", self.scene_path(), detail);
        if open_places().contains(&key) {
            None
        } else {
            Some(detail)
        }
    }

    /// 听觉上的「哪间屋」：三级路径，处隔音时再加第四段。与 `turns.scene_id`
    /// 冻结的、`scene_trail` 读出的是同一口径，比较是一次字符串相等。
    #[must_use]
    pub fn hearing_path(&self) -> String {
        let scene = self.scene_path();
        match (scene.is_empty(), self.hearing_detail()) {
            (false, Some(detail)) => format!("{scene}/{detail}"),
            _ => scene,
        }
    }

    pub fn shares_zone(&self, other: &Self) -> bool {
        self.is_placed()
            && other.is_placed()
            && self.realm == other.realm
            && self.zone == other.zone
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

/// 打开了「与上层互通」的处，按 `界/域/场/处` 名字路径。
///
/// 进程级的一份：判据（[`CharacterPosition::shares_scene`]）是纯函数、到处都在
/// 调，把开关一路穿参下去要改几十处签名。正本在存储层（`place_acoustics`），
/// 对话循环每轮开始、桌面端读视角前各刷新一次。空 = 所有处都隔音。
static OPEN_PLACES: std::sync::RwLock<Option<std::collections::HashSet<String>>> =
    std::sync::RwLock::new(None);

fn open_places() -> std::collections::HashSet<String> {
    OPEN_PLACES
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// 换上这个世界打开了「与上层互通」的处。
pub fn set_open_places(paths: impl IntoIterator<Item = String>) {
    if let Ok(mut g) = OPEN_PLACES.write() {
        *g = Some(paths.into_iter().collect());
    }
}

/// Whether an observer can hear a speaker at all — the presence rule (#45).
///
/// 声音的边界就是场景的边界：realm、zone、scene **三级全等**才算在场，任何一级
/// 不同都不。所有者 2026-11-06：「三级场景以内的才能听到」。这里用一个函数
/// 而不是各调用点各自比两次，是因为这条规矩一旦被复制三份，就已经有三份可以
/// 各自漂移 —— 步骤 2 之前它们确实漂移了。
///
/// # 取不到位置 = 不在场
///
/// 两个 `Option` 不是"也许有位置"的推脱，是会话的真实状态：说话人根本没绑定
/// 在这个会话里（角色被删了，而它说过的行还在转录里），或者位置这一列写在还没
/// 有位置的版本里。把"我们不知道它站在哪"读成"它听得见"，就是这道泄漏：那句
/// 话原样进了每个人的提示，连带场景都不给的那条规矩一起绕过。
///
/// `Some(未落地)` 走的是同一条判据 —— [`CharacterPosition::is_placed`] 之下，
/// 三级里有空串的位子不是位子，`shares_scene` 对它一律返回 `false`。所以"绑定
/// 过，但没人说过它站在哪"和"根本没绑定"在听觉上没有区别。
///
/// 所以未知 = 沉默。方向是有意选的：什么都没听到的角色还能说"我不知道"
/// （#45 的「不知道就不假装知道」），被塞了一句秘密的角色没法把它退回去。
#[must_use]
pub fn is_audible(
    speaker_pos: Option<&CharacterPosition>,
    observer_pos: Option<&CharacterPosition>,
) -> bool {
    matches!((speaker_pos, observer_pos), (Some(s), Some(o)) if s.shares_scene(o))
}

/// 此刻听得见吗 —— 「现在」这一半的判据。
///
/// 判定历史用的是一条记录自己的场景（`memory::judge_turns`）：那问的是「那会
/// 儿在不在同一处」。这里问的是「现在能不能接话」，所以两侧都取当前位置。
///
/// 三支，和判定层同一套：
/// - 两侧都落了地：三级全等；
/// - 两侧都没落地：**一屋**。没有地图的会话里所有人本来就在一起；判成听不见
///   会让谁都接不了话，整个对话就锁死了；
/// - 只有一侧落地：听不见。说不出自己在哪的人不能冒充在场。
#[must_use]
pub fn hears_now(
    speaker_pos: Option<&CharacterPosition>,
    listener_pos: Option<&CharacterPosition>,
) -> bool {
    match (speaker_pos, listener_pos) {
        (Some(s), Some(l)) => s.shares_scene(l),
        (None, None) => true,
        _ => false,
    }
}

/// Whether an observer can hear a speaker at all — the presence rule (#45).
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
    fn hears_now_is_the_same_rule_judged_at_the_present_moment() {
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        //  两侧都落了地：三级全等才听得见。
        assert!(hears_now(Some(&hall), Some(&hall)));
        assert!(!hears_now(Some(&hall), Some(&yard)));
        //  两侧都没落地：一屋。没有地图的会话里所有人本来就在一起，判成听不见
        //  会让谁都接不了话。
        assert!(hears_now(None, None));
        //  只有一侧落地：听不见。说不出自己在哪的人不能冒充在场。
        assert!(!hears_now(Some(&hall), None));
        assert!(!hears_now(None, Some(&yard)));
        //  有行但三级是空的，等于没落地 —— `shares_scene` 自己不认。
        let unplaced = CharacterPosition::new("", "", "");
        assert!(!hears_now(Some(&hall), Some(&unplaced)));
    }

    #[test]
    fn is_communicative_filters_correctly() {
        assert!(is_communicative(HealthStatus::Normal));
        assert!(is_communicative(HealthStatus::Injured));
        assert!(!is_communicative(HealthStatus::Unconscious));
        assert!(!is_communicative(HealthStatus::Dead));
        assert!(!is_communicative(HealthStatus::Sleeping));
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

    // ─── 在场判断（步骤 2）───────────────────────────────────────────────────

    /// 三级全等才听得到：同一 realm、同一 zone、**不同 scene** 已经算不在场。
    #[test]
    fn a_scene_apart_is_out_of_earshot() {
        let here = CharacterPosition::new("冥界", "渡口", "石阶");
        let there = CharacterPosition::new("冥界", "渡口", "岸边");
        assert!(is_audible(Some(&here), Some(&here)));
        assert!(!is_audible(Some(&there), Some(&here)));
    }

    /// 取不到位置 = 不在场。两侧各试一次：说话人站不出自己在哪，观察者同样
    /// 收不到；反过来（观察者位置未知）也不能变成"什么都听得见"。
    #[test]
    fn an_unresolvable_position_is_absence_not_presence() {
        let here = CharacterPosition::new("冥界", "渡口", "石阶");
        assert!(!is_audible(None, Some(&here)), "a speaker nobody can place");
        assert!(
            !is_audible(Some(&here), None),
            "an observer nobody can place"
        );
        assert!(!is_audible(None, None), "neither of them can be placed");
    }

    // ─── 空三级不是位子（步骤 3）─────────────────────────────────────────────

    /// 空串就是"不知道它在哪"的答案本身，而它不是一个地方。半空的也不算：
    /// 说得出界、说得出域、说不出景，仍然说不出它站在哪。
    #[test]
    fn an_unplaced_position_is_not_a_place() {
        assert!(!CharacterPosition::new("", "", "").is_placed());
        assert!(
            !CharacterPosition::new("冥界", "渡口", "").is_placed(),
            "a missing scene is still no place"
        );
        assert!(CharacterPosition::new("冥界", "渡口", "石阶").is_placed());
    }

    /// 两个都说不出自己站在哪的角色**不**算在同一场景里。
    ///
    /// 这是 `"" == ""` 的一次比较，所以判据必须先看位子存不存在：否则"谁都没
    /// 位置"会变成"所有人都在同一个场景"，听觉、`self_check` 的"有没有别人在
    /// 场"、`observe_target` 的距离措辞都跟着一起谎报。步骤 3 之前 sqlite 加载
    /// 器用字面量 `realm/zone/scene` 顶替空列，走的是同一条漏口的另一头。
    #[test]
    fn two_characters_nobody_can_place_are_not_together() {
        let a = CharacterPosition::new("", "", "");
        let b = CharacterPosition::new("", "", "");
        assert!(!a.shares_scene(&b), "nowhere and nowhere is not a scene");
        assert!(!a.shares_zone(&b), "nowhere and nowhere is not a zone");
        assert!(
            !is_audible(Some(&a), Some(&b)),
            "and so neither hears the other"
        );
    }
}

#[cfg(test)]
mod detail_acoustics_tests {
    use super::*;

    fn hall() -> CharacterPosition {
        CharacterPosition::new("隔音测试界", "域", "殿")
    }

    #[test]
    fn a_detail_is_its_own_room_unless_opened() {
        let main = hall();
        let side = hall().with_detail("殿侧");
        let other = hall().with_detail("后堂");
        assert!(!main.shares_scene(&side), "parent and detail are apart");
        assert!(!side.shares_scene(&other), "two details are apart");
        assert!(
            side.shares_scene(&hall().with_detail("殿侧")),
            "same detail hears"
        );
        assert_eq!(side.hearing_path(), "隔音测试界/域/殿/殿侧");

        set_open_places(["隔音测试界/域/殿/殿侧".to_owned()]);
        assert!(main.shares_scene(&side), "opened detail joins its scene");
        assert_eq!(side.hearing_path(), "隔音测试界/域/殿");
        assert!(!other.shares_scene(&side), "a closed detail stays apart");
        assert!(
            !side.same_spot(&main),
            "following still goes into the detail"
        );
        set_open_places(Vec::<String>::new());
    }
}
