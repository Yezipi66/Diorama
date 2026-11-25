//! 簇：一段「一个地方 + 一批人」的时间。
//!
//! # 定义
//!
//! 起点和终点都是**事件**——用户换地方、有人进入用户所在处、有人离开。不是
//! 长度，不是轮。一条消息属于且只属于一条簇；**同簇 ⇔ 互相听得见**。
//!
//! 簇没有长度上限：一对一经、不换场景，整场就是一条簇。所以「喂多少」是窗口
//! 的事，簇只回答「这一条归不归我」。
//!
//! # 为什么由事件推、而不手写一张成员表
//!
//! 成员表如果手写，每一次移动都要在同一事务里改两处（旧簇关掉、新簇加人）。
//! 两处就会有对不上的一天，而那时没人知道该信哪个。这里只在写入时记一条
//! 事实（`state_history`：从第几条起谁在哪），簇是从它**推**出来的；推错了
//! 可以重推，不会留下第二份需要同步的状态。
//!
//! # 为什么簇跟随用户
//!
//! MVP 里主线只有一条：用户在哪一处，那一处就是当前簇。角色不会在别处说话
//! ——候选池已经保证「听不见用户的人不会被选中」，所以每条消息本来就都落在
//! 用户所在的那一处。分饰多角、线上多人同时在线是另一码事。
//!
//! 用户不在任何一处（没有地图的会话）时，簇的路径是空串，成员是所有同样没有
//! 位置的人——即「一屋」，与判定层的口径一致。

use crate::session::CharacterId;
use std::collections::HashMap;

/// 一条「谁从第几条起在哪」。
///
/// `at_seq` 是**已经写入的**最新一条的 seq：这次变化对它不生效，从下一条开始。
/// 与 `memory::SceneTrail` 同一个约定，两处必须一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceEvent {
    pub at_seq: u64,
    pub character: CharacterId,
    /// `realm/zone/scene`，空串 = 不在任何一处。
    pub path: String,
    /// 这一刻能不能参与对话（`is_communicative`）：昏迷、死亡、睡着为 `false`。
    ///
    /// 它与位置一样是簇的边界成因：昏过去的人不再算「那处的人」，醒过来算
    /// 回来 —— 两次都换段。不能参与的人自然也没听见那段时间的话（判定层
    /// 按同一条事实挡掉）。
    pub active: bool,
}

/// 这一簇是**因为什么**开起来的——与上一簇相比变了什么。
///
/// 三种变化正是簇的所有边界成因：成员变了、场景变了、两者都变。第一种簇没有
/// 上一簇，记 `Start`。
///
/// 它有两个用处，都不是装饰：
/// - **拼接上下文时要按它决定插哪种标记**（只换地点 / 你不在的那段略过 /
///   有人进出），不必每次拿两段现算差异；
/// - **按它筛簇**：「只要场景没变的相邻段」之类的问题变成一个条件，而不是
///   一次全表重算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenedBy {
    /// 第一条簇，没有上一簇可比。
    Start,
    /// 人变了，地方没变。
    Cast,
    /// 地方变了，人没变。
    Scene,
    /// 两样都变了。
    Both,
}

impl OpenedBy {
    /// 两组占用之间变了什么。推导与写入路径都调它——两处只有一处可以改。
    #[must_use]
    pub fn between(from: (&str, &[CharacterId]), to: (&str, &[CharacterId])) -> Self {
        match (from.0 == to.0, from.1 == to.1) {
            //  没变就不该开新段；这个分支只是兜底，不承担语义。
            (true, true) => Self::Start,
            (true, false) => Self::Cast,
            (false, true) => Self::Scene,
            (false, false) => Self::Both,
        }
    }

    /// 存进 `clusters.opened_by` 的词。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Cast => "cast",
            Self::Scene => "scene",
            Self::Both => "both",
        }
    }
}

/// 一组占用相比另一组变了什么。
fn transition(from: &Occupancy, to: &Occupancy) -> OpenedBy {
    OpenedBy::between((&from.path, &from.active), (&to.path, &to.active))
}

/// 一段簇。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// 这一段的第一个 seq。
    pub since_seq: u64,
    /// 这一段的最后一个 seq。最后一段还没有终点，用 `None`。
    pub until_seq: Option<u64>,
    /// 用户当时所在的那一处。
    pub path: String,
    /// 当时在这一处、**能参与对话**的人（含用户）。排序稳定，便于比较。
    ///
    /// 簇的边界判定只看这个列表：「那处的人」指的是能开口/能听的人；
    /// 昏过去等于暂时离开这场对话，醒过来等于回来。
    pub active: Vec<CharacterId>,
    /// 当时在这一处、但不能参与的人（昏迷、死亡、睡着）。
    ///
    /// 只作记录，不参与边界比较 —— 昏迷变成死亡不该再切一段，房间没变。
    pub inactive: Vec<CharacterId>,
    /// 这一簇是**因为什么**开起来的。
    pub opened_by: OpenedBy,
}

impl Span {
    /// 这一条消息在不在这一段里。
    #[must_use]
    pub fn contains(&self, seq: u64) -> bool {
        seq >= self.since_seq && self.until_seq.map_or(true, |until| seq <= until)
    }
}

/// 每个 seq 上「用户在哪、那处有谁」的样子。
///
/// 只在它变化时才值得记一段——这正是簇的边界：事件改变了两者之一，就换段。
///
/// **比较只看 `path` 与 `active`**（手写 `PartialEq`）：`inactive` 是记录，
/// 不是边界成因。昏迷变死亡、睡着变昏迷，房间里能参与的人没变，不该再切一段。
#[derive(Debug, Clone)]
struct Occupancy {
    path: String,
    active: Vec<CharacterId>,
    inactive: Vec<CharacterId>,
}

impl PartialEq for Occupancy {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.active == other.active
    }
}

impl Eq for Occupancy {}

/// 某一刻的占用：用户在哪、那处有谁（能参与的与不能参与的分开列）。
///
/// 推导（`derive_spans`）和写入路径都用它 —— 两处必须同一句话，否则「回填出来
/// 的边界」和「运行时画的边界」会不一样，而那种不一致没有任何地方会报错。
///
/// `at_seq` 用严格小于：`PresenceEvent.at_seq` 说的是「变化发生在这一条之后」，
/// 所以第 `seq` 条看到的是 `at_seq < seq` 的最后一次。
#[must_use]
pub fn occupancy_at(
    events: &[PresenceEvent],
    user: Option<&CharacterId>,
    own_path: &str,
    seq: u64,
) -> (String, Vec<CharacterId>, Vec<CharacterId>) {
    let mut positions: HashMap<CharacterId, (String, bool)> = HashMap::new();
    for event in events.iter().filter(|event| event.at_seq < seq) {
        positions.insert(event.character.clone(), (event.path.clone(), event.active));
    }
    shape(&positions, user, own_path)
}

/// 「谁在哪、能不能参与」这张表在某一刻长什么样：路径 + 两档人。
///
/// 推导与写入路径共用这一份，两处只有一处可以改。
fn shape(
    positions: &HashMap<CharacterId, (String, bool)>,
    user: Option<&CharacterId>,
    own_path: &str,
) -> (String, Vec<CharacterId>, Vec<CharacterId>) {
    let path = match user {
        Some(user) => positions
            .get(user)
            .map(|(at, _)| at.clone())
            .unwrap_or_default(),
        //  没有用户（测试夹具、只有角色的会话）：这一条说在哪，这一段就在哪。
        None => own_path.to_string(),
    };
    let mut active: Vec<CharacterId> = Vec::new();
    let mut inactive: Vec<CharacterId> = Vec::new();
    for (character, (at, can_take_part)) in positions {
        if *at != path {
            continue;
        }
        //  用户永远算能参与：说话的是屏幕前的人，它的「昏迷」只是叙事。
        if character.is_user() || *can_take_part {
            active.push(character.clone());
        } else {
            inactive.push(character.clone());
        }
    }
    //  用户没落过位时仍算在场：它是说话的一方，不是旁观者。
    if let Some(user) = user {
        if !active.contains(user) && path.is_empty() && positions.get(user).is_none() {
            active.push(user.clone());
        }
    }
    active.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    inactive.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    (path, active, inactive)
}

/// 从「每条消息说在哪」和「谁从第几条起在哪」推出簇。
///
/// `turns` 按 seq 升序，元素是 `(seq, 这条消息的 scene_id)`；`events` 按
/// `at_seq` 升序。返回的段按时间排列，覆盖所有 turn，且互不重叠。
///
/// `follow` 是「这条线跟着谁走」：`None` 时退回「找会话里的用户」。
///
/// 没有用户（测试夹具、只有角色的会话）时，段的路径取**这条消息自己的场景**，
/// 成员取当时在那处的人——退化成「按场景分段」，仍然是可用的。
#[must_use]
pub fn derive_spans(
    turns: &[(u64, String)],
    events: &[PresenceEvent],
    follow: Option<&CharacterId>,
) -> Vec<Span> {
    //  簇跟着谁走，是**参数**而不是写死的「用户」。现在只有一条主线（玩家），
    //  将来分饰多角、线上跑团会有多条并行的线，那时传进来的是那条线的所有者，
    //  这里一行都不用改。
    let user = follow.cloned().or_else(|| {
        events
            .iter()
            .map(|event| event.character.clone())
            .find(|character| character.is_user())
    });

    let mut positions: HashMap<CharacterId, (String, bool)> = HashMap::new();
    let mut next_event = 0usize;
    let mut spans: Vec<Span> = Vec::new();
    let mut current: Option<Occupancy> = None;

    for (seq, own_path) in turns {
        //  先把这个 seq 之前发生的所有变化应用上。严格小于：`at_seq` 说的是
        //  「变化发生在这一条之后」。
        while next_event < events.len() && events[next_event].at_seq < *seq {
            let event = &events[next_event];
            positions.insert(event.character.clone(), (event.path.clone(), event.active));
            next_event += 1;
        }

        let (path, active, inactive) = shape(&positions, user.as_ref(), own_path);
        let occupancy = Occupancy {
            path,
            active,
            inactive,
        };
        match &mut spans.last_mut() {
            Some(last) if current.as_ref() == Some(&occupancy) => {
                last.until_seq = Some(*seq);
            }
            _ => {
                //  上一段到此为止。
                if let Some(last) = spans.last_mut() {
                    if last.until_seq.is_none() {
                        last.until_seq = Some(seq.saturating_sub(1));
                    }
                }
                let opened_by = match &current {
                    Some(previous) => transition(previous, &occupancy),
                    None => OpenedBy::Start,
                };
                spans.push(Span {
                    since_seq: *seq,
                    until_seq: None,
                    path: occupancy.path.clone(),
                    active: occupancy.active.clone(),
                    inactive: occupancy.inactive.clone(),
                    opened_by,
                });
                current = Some(occupancy);
            }
        }
    }
    //  推导出来的是**历史**：最后一段也有终点（最后一条消息）。库里那行如果
    //  还在继续，`until_seq` 会写 NULL —— 那是写入路径的事，不是这里的。
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    fn a() -> CharacterId {
        CharacterId::new("char_00000002")
    }

    fn b() -> CharacterId {
        CharacterId::new("char_00000003")
    }

    fn turns(seqs: &[u64]) -> Vec<(u64, String)> {
        seqs.iter()
            .map(|seq| (*seq, "冥界/渡口/石阶".to_string()))
            .collect()
    }

    fn event(at_seq: u64, character: CharacterId, path: &str) -> PresenceEvent {
        PresenceEvent {
            at_seq,
            character,
            path: path.to_string(),
            active: true,
        }
    }

    #[test]
    fn nothing_happens_one_span_covers_everything() {
        let events = vec![event(0, user(), "冥界/渡口/石阶")];
        let spans = derive_spans(&turns(&[1, 2, 3]), &events, None);
        assert_eq!(spans.len(), 1, "没有事件就没有新段：{spans:?}");
        assert_eq!(spans[0].since_seq, 1);
        assert_eq!(spans[0].until_seq, Some(3));
    }

    #[test]
    fn somebody_leaving_and_coming_back_makes_three_spans() {
        //  A 在第 2 条之后离开、第 4 条之后回来。
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event(0, a(), "冥界/渡口/石阶"),
            event(2, a(), "冥界/渡口/岸边"),
            event(4, a(), "冥界/渡口/石阶"),
        ];
        let spans = derive_spans(&turns(&[1, 2, 3, 4, 5]), &events, None);
        assert_eq!(spans.len(), 3, "{spans:?}");
        assert!(spans[0].active.contains(&a()), "第一段 A 在");
        assert!(!spans[1].active.contains(&a()), "第二段 A 不在");
        assert!(spans[2].active.contains(&a()), "第三段 A 又在了");
        //  段与段之间不留缝，也不重叠。
        assert_eq!(spans[1].since_seq, 3);
        assert_eq!(spans[2].since_seq, 5);
    }

    #[test]
    fn somebody_arriving_splits_the_span_at_the_event() {
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event(0, a(), "冥界/渡口/石阶"),
            //  B 在第 3 条之后走进来 —— 从第 4 条起它才在。
            event(3, b(), "冥界/渡口/石阶"),
        ];
        let spans = derive_spans(&turns(&[1, 2, 3, 4]), &events, None);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert!(!spans[0].active.contains(&b()), "进来之前那段没有 B");
        assert!(spans[1].active.contains(&b()), "进来之后有");
        assert_eq!(spans[1].since_seq, 4, "切在事件之后的第一条");
    }

    #[test]
    fn the_user_moving_is_an_event_too() {
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event(0, a(), "冥界/渡口/石阶"),
            event(2, user(), "冥界/渡口/岸边"),
        ];
        let spans = derive_spans(&turns(&[1, 2, 3]), &events, None);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(spans[0].path, "冥界/渡口/石阶");
        assert_eq!(spans[1].path, "冥界/渡口/岸边");
        assert!(
            !spans[1].active.contains(&a()),
            "A 留在石阶，不在用户的新处"
        );
    }

    #[test]
    fn the_follower_can_be_somebody_other_than_the_player() {
        //  分饰多角、线上跑团是后期的事，但「这条线跟着谁」现在就必须是参数：
        //  写死成「用户」，到那天要改簇的定义。
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event(0, a(), "冥界/渡口/岸边"),
        ];
        let spans = derive_spans(&turns(&[1, 2]), &events, Some(&a()));
        assert_eq!(spans[0].path, "冥界/渡口/岸边", "跟着 A 走，段就在岸边");
        assert!(spans[0].active.contains(&a()));

        let by_default = derive_spans(&turns(&[1, 2]), &events, None);
        assert_eq!(by_default[0].path, "冥界/渡口/石阶", "不传就跟用户");
    }

    #[test]
    fn a_span_knows_which_turns_are_in_it() {
        let spans = derive_spans(
            &turns(&[1, 2, 3]),
            &[event(0, user(), "冥界/渡口/石阶")],
            None,
        );
        assert!(spans[0].contains(1));
        assert!(spans[0].contains(3));
        assert!(!spans[0].contains(4));
    }

    fn event_asleep(at_seq: u64, character: CharacterId, path: &str) -> PresenceEvent {
        PresenceEvent {
            at_seq,
            character,
            path: path.to_string(),
            active: false,
        }
    }

    /// 昏过去 / 醒过来都是「那处的人变了」：换段，记 `cast`。
    /// 不能参与的人留在 `inactive` 里 —— 他还在那处，只是不在对话里。
    #[test]
    fn falling_out_of_the_conversation_opens_a_span_and_waking_up_closes_it() {
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event(0, a(), "冥界/渡口/石阶"),
            //  第 3 条起 A 昏着，第 5 条起醒了。
            event_asleep(2, a(), "冥界/渡口/石阶"),
            event(4, a(), "冥界/渡口/石阶"),
        ];
        let spans = derive_spans(&turns(&[1, 2, 3, 4, 5]), &events, None);
        assert_eq!(spans.len(), 3, "昏过去、醒过来各换一段：{spans:?}");
        assert!(spans[0].active.contains(&a()), "第一段 A 能参与");
        assert!(!spans[1].active.contains(&a()), "第二段 A 不参与");
        assert!(spans[1].inactive.contains(&a()), "但记在案：他还在那处");
        assert!(spans[2].active.contains(&a()), "第三段 A 回来了");
        assert_eq!(spans[1].opened_by, OpenedBy::Cast, "昏过去记「人变了」");
        assert_eq!(spans[2].opened_by, OpenedBy::Cast, "醒来也是「人变了」");
    }

    /// 两档都在 `inactive` 里时不再切段：昏迷变死亡，房间里能参与的人没变。
    #[test]
    fn a_deeper_state_within_the_inactive_list_does_not_open_a_span() {
        let events = vec![
            event(0, user(), "冥界/渡口/石阶"),
            event_asleep(0, a(), "冥界/渡口/石阶"),
            event_asleep(2, a(), "冥界/渡口/石阶"),
        ];
        let spans = derive_spans(&turns(&[1, 2, 3]), &events, None);
        assert_eq!(spans.len(), 1, "房间没变，不切段：{spans:?}");
        assert!(spans[0].inactive.contains(&a()));
    }
}
