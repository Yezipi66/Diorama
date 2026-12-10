//! 追随、寄宿、现身：一个角色与玩家之间的「随身」关系。
//!
//! # 三个状态，一条从属关系
//!
//! * **追随**（follow）—— 角色始终和某个玩家待在同一个场景：玩家走到哪，
//!   它跟到哪。它仍然是一个看得见、听得见的普通在场者。
//! * **寄宿**（reside）—— 角色住进玩家身上（《斗破苍穹》里药老住在萧炎的
//!   戒指里）。它的视角约等于玩家的视角：玩家看见、听见的它都看见听见，玩家
//!   的心声（`#…#`）它也读得到。**没有现身时**，除了宿主（和同住在宿主身上
//!   的其他寄宿者），谁也看不见它、听不见它说话。
//! * **现身**（manifest）—— 寄宿者的一个开关：现身之后，它在宿主所在场景里
//!   像一个普通在场者一样可见可闻。
//!
//! 现身**从属于**寄宿：没有寄宿就谈不上现身（一个普通在场者本来就看得见），
//! 所以「没寄宿却现身」不是一个可以存的状态 —— [`CompanionState::set_manifested`]
//! 拒绝它，[`CompanionState::clear_residence`] 连带清掉现身。规矩写在类型上，
//! 而不是写在每个调用点：斜杠命令、设置页、角色自己的工具三条入口走同一套
//! 方法，不会有一条入口漏判。
//!
//! # 两个「可自行」开关
//!
//! `may_leave`（可自行离开）与 `may_manifest`（可自行现身）是**主人的设置**，
//! 不是角色的状态：它们决定角色能不能用自己的工具改上面那两件事。默认都关 ——
//! 一个跟着玩家的角色突然自己走掉，是主人没同意过的剧情。
//!
//! # 谁能知道这些状态
//!
//! 这些是**当事双方**的事（见 [`crate::scope::StateReadPolicy::PartiesOnly`]）：
//! 追随只有追随者本人与被追随的玩家知道，寄宿只有寄宿者本人与宿主知道。第三个
//! 角色可以看见「有人一直走在玩家身边」这个物理事实，但永远读不到「追随」这
//! 个标签。

use serde::{Deserialize, Serialize};

use super::CharacterId;

/// 一个角色的随身关系，按 `(session, character)` 存一份。
///
/// 默认值是「什么都没有」：不追随、不寄宿、不现身、两个开关都关。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompanionState {
    /// 正在追随的玩家；`None` = 不追随。
    #[serde(default)]
    pub follow: Option<CharacterId>,
    /// 寄宿的宿主（玩家）；`None` = 不寄宿。
    #[serde(default)]
    pub reside: Option<CharacterId>,
    /// 是否现身。只在寄宿时有意义；没寄宿时恒为 `false`。
    #[serde(default)]
    pub manifested: bool,
    /// 主人设置：可自行离开（结束追随）。
    #[serde(default)]
    pub may_leave: bool,
    /// 主人设置：可自行现身 / 隐去。
    #[serde(default)]
    pub may_manifest: bool,
}

/// 改状态时被拒的原因。文案是给人看的中文，同时也是给角色模型看的拒绝理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanionError {
    /// 没寄宿却要现身 / 隐去。
    ManifestWithoutResidence,
    /// 角色想自己离开，但主人没开「可自行离开」。
    LeaveNotAllowed,
    /// 角色想自己现身 / 隐去，但主人没开「可自行现身」。
    ManifestNotAllowed,
    /// 要离开，但本来就没在追随。
    NotFollowing,
}

impl std::fmt::Display for CompanionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ManifestWithoutResidence => write!(f, "现身需要先寄宿：没有寄宿就无所谓现身"),
            Self::LeaveNotAllowed => write!(f, "主人没有允许自行离开"),
            Self::ManifestNotAllowed => write!(f, "主人没有允许自行现身或隐去"),
            Self::NotFollowing => write!(f, "并没有在追随任何人"),
        }
    }
}

impl std::error::Error for CompanionError {}

impl CompanionState {
    /// 一切为空 —— 存储里可以不留这一行。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// 这个角色被「拴」在哪个玩家身边：寄宿优先，其次追随。
    ///
    /// 玩家移动时，所有锚在他身上的角色都跟着移动。寄宿者的位置就是宿主的
    /// 位置 —— 它住在宿主身上 —— 所以寄宿隐含「随行」，不需要另开一次追随。
    #[must_use]
    pub fn anchor(&self) -> Option<&CharacterId> {
        self.reside.as_ref().or(self.follow.as_ref())
    }

    /// 是否「隐身寄宿」：寄宿着、且没现身。
    ///
    /// 这是可见性规则要问的那一个问题：隐身寄宿者对宿主之外的人不存在 ——
    /// 看不见、听不见、扫四周扫不到、导演不会安排别人接它的话。
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.reside.is_some() && !self.manifested
    }

    /// 是否寄宿在 `host` 身上（不论现身与否）。
    #[must_use]
    pub fn resides_in(&self, host: &CharacterId) -> bool {
        self.reside.as_ref() == Some(host)
    }

    /// 开始追随 `user`（主人操作）。
    pub fn set_follow(&mut self, user: CharacterId) {
        self.follow = Some(user);
    }

    /// 停止追随（主人操作）。
    pub fn clear_follow(&mut self) {
        self.follow = None;
    }

    /// 寄宿到 `host` 身上（主人操作）。
    ///
    /// 换宿主时现身状态归零：在旧宿主那里现身，不等于在新宿主那里现身。
    pub fn set_residence(&mut self, host: CharacterId) {
        if self.reside.as_ref() != Some(&host) {
            self.manifested = false;
        }
        self.reside = Some(host);
    }

    /// 结束寄宿（主人操作）。**连带清掉现身** —— 现身从属于寄宿。
    pub fn clear_residence(&mut self) {
        self.reside = None;
        self.manifested = false;
    }

    /// 现身 / 隐去（主人操作）。没寄宿时拒绝。
    pub fn set_manifested(&mut self, manifested: bool) -> Result<(), CompanionError> {
        if self.reside.is_none() {
            return Err(CompanionError::ManifestWithoutResidence);
        }
        self.manifested = manifested;
        Ok(())
    }

    /// 角色**自己**决定离开（结束追随）。只在主人开了「可自行离开」时成立。
    pub fn leave_by_self(&mut self) -> Result<(), CompanionError> {
        if self.follow.is_none() {
            return Err(CompanionError::NotFollowing);
        }
        if !self.may_leave {
            return Err(CompanionError::LeaveNotAllowed);
        }
        self.follow = None;
        Ok(())
    }

    /// 角色**自己**决定现身 / 隐去。要寄宿着，且主人开了「可自行现身」。
    pub fn manifest_by_self(&mut self, manifested: bool) -> Result<(), CompanionError> {
        if self.reside.is_none() {
            return Err(CompanionError::ManifestWithoutResidence);
        }
        if !self.may_manifest {
            return Err(CompanionError::ManifestNotAllowed);
        }
        self.manifested = manifested;
        Ok(())
    }

    /// 存储读回来之后的规范化：没寄宿就不可能现身。
    ///
    /// 一行被外力改过的数据（手工改库、旧版本写入）不能让「没寄宿却现身」
    /// 溜进运行时 —— 那会让一个普通角色凭空多出一条「现身」的含义。
    #[must_use]
    pub fn normalized(mut self) -> Self {
        if self.reside.is_none() {
            self.manifested = false;
        }
        self
    }
}

/// 一个世界里所有角色的随身关系，按角色索引。
///
/// 每轮从存储读一次：设置页、斜杠命令、角色工具都直接写存储，读的一侧就
/// 不需要第二份缓存 —— 缓存是另一份可以和存储不一致的真相。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanionBook {
    states: std::collections::BTreeMap<CharacterId, CompanionState>,
}

impl CompanionBook {
    /// 从 `(角色, 状态)` 行建表；空状态不入表。
    #[must_use]
    pub fn new(rows: impl IntoIterator<Item = (CharacterId, CompanionState)>) -> Self {
        Self {
            states: rows
                .into_iter()
                .map(|(id, s)| (id, s.normalized()))
                .filter(|(_, s)| !s.is_empty())
                .collect(),
        }
    }

    /// 一个角色的状态；没有就是默认（什么都没有）。
    #[must_use]
    pub fn get(&self, id: &CharacterId) -> CompanionState {
        self.states.get(id).cloned().unwrap_or_default()
    }

    /// 是否隐身寄宿 —— 对宿主以外的人不存在。
    #[must_use]
    pub fn is_hidden(&self, id: &CharacterId) -> bool {
        self.states.get(id).is_some_and(CompanionState::is_hidden)
    }

    /// 锚在 `user` 身上的角色（追随者 + 寄宿者），按 id 排序。
    #[must_use]
    pub fn anchored_to(&self, user: &CharacterId) -> Vec<CharacterId> {
        self.states
            .iter()
            .filter(|(_, s)| s.anchor() == Some(user))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// 寄宿在 `host` 身上的角色（不论现身与否），按 id 排序。
    #[must_use]
    pub fn residents_of(&self, host: &CharacterId) -> Vec<CharacterId> {
        self.states
            .iter()
            .filter(|(_, s)| s.resides_in(host))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// `observer` 能不能感知到 `subject` 的**存在**（看见、听见、扫四周扫到）。
    ///
    /// 隐身寄宿者只对自己、宿主、同住在宿主身上的寄宿者存在；其余任何角色都
    /// 感知不到它。别的角色一律可感知（位置规则另判）。
    #[must_use]
    pub fn can_perceive(&self, observer: &CharacterId, subject: &CharacterId) -> bool {
        if observer == subject {
            return true;
        }
        let state = self.get(subject);
        if !state.is_hidden() {
            return true;
        }
        let host = state.reside.as_ref().expect("hidden implies residence");
        observer == host || self.get(observer).resides_in(host)
    }

    /// 一个隐身寄宿者说的话，谁能听见（宿主 + 同宿主的其他寄宿者）。
    /// 不是隐身寄宿者时 `None`（按场景规则，人人可闻）。
    #[must_use]
    pub fn private_audience(&self, speaker: &CharacterId) -> Option<Vec<CharacterId>> {
        let state = self.get(speaker);
        if !state.is_hidden() {
            return None;
        }
        let host = state.reside.clone().expect("hidden implies residence");
        let mut audience = vec![host.clone()];
        audience.extend(
            self.residents_of(&host)
                .into_iter()
                .filter(|id| id != speaker),
        );
        Some(audience)
    }

    /// 全部非空行，供显示与测试。
    pub fn iter(&self) -> impl Iterator<Item = (&CharacterId, &CompanionState)> {
        self.states.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    #[test]
    fn manifest_requires_residence() {
        let mut s = CompanionState::default();
        assert_eq!(
            s.set_manifested(true),
            Err(CompanionError::ManifestWithoutResidence)
        );
        assert!(!s.manifested);
        s.set_residence(id("user_00000001"));
        assert!(s.set_manifested(true).is_ok());
        assert!(s.manifested);
    }

    #[test]
    fn clearing_residence_clears_manifest() {
        let mut s = CompanionState::default();
        s.set_residence(id("user_00000001"));
        s.set_manifested(true).unwrap();
        s.clear_residence();
        assert!(!s.manifested);
        assert!(s.reside.is_none());
    }

    #[test]
    fn a_stored_manifest_without_residence_is_normalized_away() {
        let s = CompanionState {
            manifested: true,
            ..Default::default()
        }
        .normalized();
        assert!(!s.manifested);
        assert!(s.is_empty());
    }

    #[test]
    fn self_decisions_are_gated_by_the_owner_switches() {
        let mut s = CompanionState::default();
        s.set_follow(id("user_00000001"));
        assert_eq!(s.leave_by_self(), Err(CompanionError::LeaveNotAllowed));
        s.may_leave = true;
        assert!(s.leave_by_self().is_ok());
        assert!(s.follow.is_none());

        let mut r = CompanionState::default();
        assert_eq!(
            r.manifest_by_self(true),
            Err(CompanionError::ManifestWithoutResidence)
        );
        r.set_residence(id("user_00000001"));
        assert_eq!(
            r.manifest_by_self(true),
            Err(CompanionError::ManifestNotAllowed)
        );
        r.may_manifest = true;
        assert!(r.manifest_by_self(true).is_ok());
        assert!(r.manifested);
    }

    #[test]
    fn residence_anchors_like_follow() {
        let user = id("user_00000001");
        let book = CompanionBook::new([
            (id("char_00000001"), {
                let mut s = CompanionState::default();
                s.set_follow(user.clone());
                s
            }),
            (id("char_00000002"), {
                let mut s = CompanionState::default();
                s.set_residence(user.clone());
                s
            }),
            (id("char_00000003"), CompanionState::default()),
        ]);
        assert_eq!(
            book.anchored_to(&user),
            vec![id("char_00000001"), id("char_00000002")]
        );
    }

    #[test]
    fn a_hidden_resident_exists_only_for_its_host_and_co_residents() {
        let user = id("user_00000001");
        let mut hidden = CompanionState::default();
        hidden.set_residence(user.clone());
        let mut co = CompanionState::default();
        co.set_residence(user.clone());
        co.set_manifested(true).unwrap();
        let book = CompanionBook::new([(id("char_00000001"), hidden), (id("char_00000002"), co)]);
        let ghost = id("char_00000001");
        assert!(book.is_hidden(&ghost));
        assert!(book.can_perceive(&user, &ghost));
        assert!(book.can_perceive(&id("char_00000002"), &ghost));
        assert!(!book.can_perceive(&id("char_00000009"), &ghost));
        // 现身的那位人人可见。
        assert!(book.can_perceive(&id("char_00000009"), &id("char_00000002")));
        assert_eq!(
            book.private_audience(&ghost),
            Some(vec![user.clone(), id("char_00000002")])
        );
        assert_eq!(book.private_audience(&id("char_00000002")), None);
    }

    #[test]
    fn changing_host_resets_manifest() {
        let mut s = CompanionState::default();
        s.set_residence(id("user_00000001"));
        s.set_manifested(true).unwrap();
        s.set_residence(id("user_00000002"));
        assert!(!s.manifested);
    }
}
