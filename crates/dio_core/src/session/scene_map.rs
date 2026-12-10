//! 这个世界的地图有没有内容 —— 「一屋」判据。
//!
//! # 为什么需要它
//!
//! 视角（谁听得见谁、谁看得见谁、谁能接话）全部建立在**地点**上：三级全等
//! 才算在场（[`super::position::is_audible`]）。地点的正本是地图
//! （`map_states`，界 / 域 / 场 / 处四层）：场景页画的就是它，角色的站位只是
//! 往节点上挂人。
//!
//! 地图完全为空时，用户眼里**根本没有地点**，这个世界就是一间屋子。可角色的
//! 站位列不一定是空的：状态结算会从叙事里给人编一个位置（「人间/长安/酒馆」）、
//! 卡模板自带位置、玩家被挪过……这些地点不在地图上，场景页上看不见，却照样
//! 拿去判「三级全等」—— 于是在一张空地图上，有人听不见玩家，有人谁也看不见，
//! 用户看不到任何理由（owner：「如果场景完全为空（无实际有意义的内容），就
//! 没有任何视角阻断了」）。
//!
//! # 判据
//!
//! **地图里没有一个存活节点带着实际内容**，这个世界就是一屋：
//!
//! - 只看存活节点（`status = 'active'`，空状态按存活算 —— 老行没写这一列）；
//!   封存的节点不在场景页上。
//! - 一个节点有内容 = 有真名字，**或者**写了描述。名字是空白、或者是占位词
//!   （步骤 3 之前加载器顶替空列用的字面量 `realm` / `zone` / `scene`，以及
//!   「未命名」「未知」这类没说出任何地方的词），且描述也是空白 —— 这个节点
//!   不是一个地点。
//! - **任何一层**有内容就算有地图，不只看「场」层：用户建了「仙界」「人界」
//!   两个界，就是说过这个世界有不同的地方；那时按原规则判（站位没落到地图上
//!   的人仍然是「不知道在哪」）。这里只接管「完全为空」这一种情形，是有意取
//!   的最窄读法。
//! - 角色站位**不参与**判定：空地图上的站位全是地图之外的地点，正是要被忽略
//!   的那部分。
//!
//! # 一屋里绕过什么、不绕过什么
//!
//! 绕过的是**一切按地点的闸**：说出时在不在场（`judge_turns` 的场景比较）、
//! 此刻在不在场（重答 / 接着说的候选池）、扫四周与观察的距离、可指代的人、
//! 发言前自检的「有没有别人在场」。
//!
//! 不绕过的是**与地点无关的闸**：私语名单与心声读者（随身关系、`#…#` 只有
//! 寄宿者读得到，见 [`crate::memory::privacy`]），隐身寄宿者对旁人不可感知
//! （[`super::CompanionBook::can_perceive`]），以及昏迷 / 沉睡 / 死亡时听不见
//! —— 那是身体状态，不是地点。

/// 占位名字：说出了一个词，但没说出任何地方。
///
/// 比较时去掉首尾空白、不分大小写。列表故意很短：只收系统自己写过的字面量和
/// 「没有名字」本身的说法；用户真取的名字（哪怕叫「默认」）都算数。
const PLACEHOLDER_NAMES: &[&str] = &["realm", "zone", "scene", "未命名", "未知", "unknown"];

/// 这个名字是不是一个真地点的名字。
#[must_use]
pub fn is_meaningful_place_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !PLACEHOLDER_NAMES
            .iter()
            .any(|placeholder| name.eq_ignore_ascii_case(placeholder))
}

/// 地图上的一个节点，判定只读这三格。
///
/// `dio_core` 不依赖存储层，所以这里不收 `MapState`，收它的三列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapNodeContent<'a> {
    pub name: &'a str,
    pub description: &'a str,
    /// `active` / `sealed` / ……；空串按存活算。
    pub status: &'a str,
}

impl MapNodeContent<'_> {
    /// 这个节点是不是一个有内容的地点。
    #[must_use]
    pub fn is_meaningful(&self) -> bool {
        let alive = self.status.trim().is_empty() || self.status.trim() == "active";
        alive && (is_meaningful_place_name(self.name) || !self.description.trim().is_empty())
    }
}

/// 这张地图是不是「完全为空」：一个有内容的节点都没有。
///
/// 为真时这个世界是一屋，所有按地点的视角闸都放行 —— 见模块文档。
#[must_use]
pub fn scene_map_is_empty<'a, I>(nodes: I) -> bool
where
    I: IntoIterator<Item = MapNodeContent<'a>>,
{
    !nodes.into_iter().any(|node| node.is_meaningful())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node<'a>(name: &'a str, description: &'a str, status: &'a str) -> MapNodeContent<'a> {
        MapNodeContent {
            name,
            description,
            status,
        }
    }

    #[test]
    fn no_nodes_at_all_is_an_empty_map() {
        assert!(scene_map_is_empty(std::iter::empty()));
    }

    #[test]
    fn blank_and_placeholder_nodes_are_still_an_empty_map() {
        assert!(scene_map_is_empty([
            node("", "", "active"),
            node("   ", "", "active"),
            node("realm", "", "active"),
            node("Zone", "", ""),
            node("scene", " ", "active"),
            node("未命名", "", "active"),
        ]));
    }

    #[test]
    fn a_sealed_node_does_not_count() {
        assert!(scene_map_is_empty([node("长安", "古都", "sealed")]));
    }

    #[test]
    fn one_real_name_on_any_layer_makes_a_map() {
        assert!(!scene_map_is_empty([
            node("", "", "active"),
            node("人界", "", "active")
        ]));
    }

    #[test]
    fn a_description_alone_makes_a_map() {
        assert!(!scene_map_is_empty([node("", "雾气笼罩的渡口", "active")]));
    }

    #[test]
    fn names_are_trimmed_and_real_names_count() {
        assert!(is_meaningful_place_name(" 酒馆 "));
        assert!(is_meaningful_place_name("默认"));
        assert!(!is_meaningful_place_name(" REALM "));
    }
}
