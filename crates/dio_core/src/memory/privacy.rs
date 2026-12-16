//! 心声与私语：一条发言**谁能听见**、以及**谁能读到其中的心声**。
//!
//! 场景规则（[`super::visibility`]）回答的是「那一刻在不在同一处」。这里回答
//! 场景之外的两个问题，两者都冻结在写入那一刻，和 `turns.scene_id` 一个道理 ——
//! 一个后来才寄宿的人不能读到它寄宿之前的心声，一个后来才现身的人，它隐身时
//! 说过的话也不会因此变成人人听过。
//!
//! # 私语（audience）
//!
//! 隐身寄宿者说的话只有宿主（以及同住在宿主身上的寄宿者）听得见，像传音。
//! 写入时记下这份名单；名单之外的角色即使和它同处一室，这条也判为
//! [`super::Verdict::Dropped`]。
//!
//! # 心声（inner voice）
//!
//! 玩家输入里用 `#…#`（或全角 `＃…＃`）包起来的是心声。**原文照存**在
//! `turns.body` 里 —— 转录是证据，界面要按原样把心声画出来 —— 但除了这条
//! 发言写入时的寄宿者，谁的视角里都没有那一段：[`TurnPrivacy::perceive`]
//! 把它从别人看到的正文里剥掉。整句都是心声时，别人那里这句话**整条不存在**
//! （剥完是空串，空串不是一句话）。
//!
//! 默认方向是安全的那一侧：一条带 `#…#` 的玩家发言，如果查不到记录（旧数据、
//! 记录失败），就当作没有任何读者 —— 心声对所有人剥掉。读者名单只会**放行**，
//! 不会因为缺一行而泄漏。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::memory::SourceType;
use crate::session::CharacterId;
use crate::transcript::TurnRecord;

/// 心声的定界符：半角与全角井号都算。成对才算，单个井号原样保留。
fn is_delimiter(c: char) -> bool {
    c == '#' || c == '＃'
}

/// 把一段文字切成 `(是否心声, 片段)`，按原顺序。
///
/// 只认**成对**的井号：`#…#` 之间是心声；落单的最后一个井号连同后面的文字
/// 原样当普通文字。空心声（`##`）也是心声 —— 写的人显然想用这个记号。
#[must_use]
pub fn inner_voice_parts(text: &str) -> Vec<(bool, String)> {
    let mut parts: Vec<(bool, String)> = Vec::new();
    let mut plain = String::new();
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if is_delimiter(c) {
            // 找下一个定界符；没有就是落单，原样保留。
            let rest = &text[at + c.len_utf8()..];
            if let Some(end) = rest.find(is_delimiter) {
                if !plain.is_empty() {
                    parts.push((false, std::mem::take(&mut plain)));
                }
                parts.push((true, rest[..end].to_string()));
                // 跳过心声内容与收尾的定界符。
                let close_len = rest[end..].chars().next().map_or(1, char::len_utf8);
                let skip_to = at + c.len_utf8() + end + close_len;
                while let Some((next_at, _)) = chars.peek() {
                    if *next_at < skip_to {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        plain.push(c);
    }
    if !plain.is_empty() {
        parts.push((false, plain));
    }
    parts
}

/// 这段文字里有没有心声。
#[must_use]
pub fn has_inner_voice(text: &str) -> bool {
    inner_voice_parts(text).iter().any(|(inner, _)| *inner)
}

/// 剥掉心声之后别人听得到的部分。
///
/// 去掉心声留下的空白会合并成一个空格，首尾修剪 —— 「你好 #好紧张# 请坐」
/// 在别人那里是「你好 请坐」，而不是中间多出一个洞。整句都是心声时返回空串。
#[must_use]
pub fn strip_inner_voice(text: &str) -> String {
    let mut out = String::new();
    for (inner, part) in inner_voice_parts(text) {
        if inner {
            // 心声的位置留一个分隔，下面统一合并。
            out.push(' ');
        } else {
            out.push_str(&part);
        }
    }
    // 合并连续空格（不动换行），再修剪首尾。
    let mut collapsed = String::with_capacity(out.len());
    let mut last_space = false;
    for c in out.chars() {
        if c == ' ' {
            if !last_space {
                collapsed.push(c);
            }
            last_space = true;
        } else {
            collapsed.push(c);
            last_space = false;
        }
    }
    collapsed.trim().to_string()
}

/// 一条发言的私密记录。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivacyRow {
    /// `None` = 按场景规则人人可闻；`Some(名单)` = 只有名单上的人（与说话人
    /// 自己）听得见。名单可以是空的：整句心声、又没有寄宿者时，谁都听不见。
    pub audience: Option<Vec<CharacterId>>,
    /// 能读到这条里心声的人（写入时的寄宿者）。说话人自己永远能读。
    pub inner_readers: Vec<CharacterId>,
}

/// 一个世界里所有带私密记录的发言，按 turn id 索引。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnPrivacy {
    rows: BTreeMap<String, PrivacyRow>,
    /// 说话人「不知道自己说过」的发言：用户手改时把这句话改记到一个当时不在场的
    /// 角色名下。簇与场景不变，说话人不因此获得这句话 —— 听不听得见照场景规则判。
    unowned: BTreeSet<String>,
}

impl TurnPrivacy {
    /// 从 `(turn id, 记录)` 建表。
    #[must_use]
    pub fn new(rows: impl IntoIterator<Item = (String, PrivacyRow)>) -> Self {
        Self {
            rows: rows.into_iter().collect(),
            unowned: BTreeSet::new(),
        }
    }

    /// 附上「说话人不知情」的发言 id（见 [`Self::speaker_owns`]）。
    #[must_use]
    pub fn with_unowned(mut self, turns: impl IntoIterator<Item = String>) -> Self {
        self.unowned.extend(turns);
        self
    }

    /// 说话人是否「知道自己说过」这句。手改改记到不在场角色名下的发言为 `false`。
    #[must_use]
    pub fn speaker_owns(&self, turn: &TurnRecord) -> bool {
        !self.unowned.contains(turn.id.as_str())
    }

    /// 一条发言的记录，没有就是 `None`（公开、无心声读者）。
    #[must_use]
    pub fn row(&self, turn_id: &str) -> Option<&PrivacyRow> {
        self.rows.get(turn_id)
    }

    /// `who` 听不听得见这条（场景规则另判；这里只管私语名单）。
    #[must_use]
    pub fn may_hear(&self, turn: &TurnRecord, who: &CharacterId) -> bool {
        if &turn.speaker == who && self.speaker_owns(turn) {
            return true;
        }
        match self
            .rows
            .get(turn.id.as_str())
            .and_then(|r| r.audience.as_ref())
        {
            None => true,
            Some(audience) => audience.contains(who),
        }
    }

    /// `who` 能不能读到这条里的心声。
    #[must_use]
    pub fn may_read_inner(&self, turn: &TurnRecord, who: &CharacterId) -> bool {
        &turn.speaker == who
            || self
                .rows
                .get(turn.id.as_str())
                .is_some_and(|r| r.inner_readers.contains(who))
    }

    /// `who` 眼里这条发言的正文：读不到心声的人拿到剥掉心声的版本。
    ///
    /// 只有玩家发言带心声；角色台词里的井号不是这个记号，原样保留。
    #[must_use]
    pub fn body_for<'a>(&self, turn: &'a TurnRecord, who: &CharacterId) -> Cow<'a, str> {
        if turn.kind != SourceType::UserMessage
            || !has_inner_voice(&turn.body)
            || self.may_read_inner(turn, who)
        {
            return Cow::Borrowed(turn.body.as_str());
        }
        Cow::Owned(strip_inner_voice(&turn.body))
    }

    /// `who` 的视角：去掉听不见的私语，剥掉读不到的心声；整句只剩心声的
    /// 发言（剥完为空）整条去掉。
    #[must_use]
    pub fn perceive(&self, who: &CharacterId, turns: Vec<TurnRecord>) -> Vec<TurnRecord> {
        turns
            .into_iter()
            .filter(|t| self.may_hear(t, who))
            .filter_map(|mut t| {
                let body = self.body_for(&t, who);
                if let Cow::Owned(stripped) = body {
                    if stripped.is_empty() {
                        return None;
                    }
                    t.body = stripped;
                }
                Some(t)
            })
            .collect()
    }

    /// 旁观者的视角：不是任何一个角色，而是「这件事公开地发生了什么」。
    ///
    /// 给导演这类站在幕后的读者：私语整条去掉（导演不该安排别人接一句别人
    /// 听不见的话），心声全部剥掉（没有任何旁观者读得到心声）。
    #[must_use]
    pub fn public_view(&self, turns: Vec<TurnRecord>) -> Vec<TurnRecord> {
        turns
            .into_iter()
            .filter(|t| {
                self.rows
                    .get(t.id.as_str())
                    .and_then(|r| r.audience.as_ref())
                    .is_none()
            })
            .filter_map(|mut t| {
                if t.kind == SourceType::UserMessage && has_inner_voice(&t.body) {
                    t.body = strip_inner_voice(&t.body);
                    if t.body.is_empty() {
                        return None;
                    }
                }
                Some(t)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionId;
    use crate::transcript::TurnId;

    const USER: &str = "user_00000001";
    const GHOST: &str = "char_00000001";
    const OTHER: &str = "char_00000002";

    fn turn(id: &str, speaker: &str, body: &str) -> TurnRecord {
        TurnRecord {
            id: TurnId::new(id),
            session: SessionId::new("s1"),
            speaker: CharacterId::new(speaker),
            kind: if speaker.starts_with("user_") {
                SourceType::UserMessage
            } else {
                SourceType::CharacterMessage
            },
            body: body.to_string(),
            attempt: None,
            seq: 1,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: Vec::new(),
            scene_id: "w/z/s".into(),
            user_round: 1,
            actor_round: 1,
        }
    }

    fn c(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    #[test]
    fn inner_voice_is_found_between_paired_hashes() {
        assert!(has_inner_voice("你好 #他好可疑# 请坐"));
        assert!(has_inner_voice("＃全角也算＃"));
        assert!(!has_inner_voice("编号 #1"), "落单的井号不是心声");
        assert_eq!(strip_inner_voice("你好 #他好可疑# 请坐"), "你好 请坐");
        assert_eq!(strip_inner_voice("#只有心声#"), "");
        assert_eq!(strip_inner_voice("编号 #1"), "编号 #1");
        let parts = inner_voice_parts("a#b#c");
        assert_eq!(
            parts,
            vec![
                (false, "a".to_string()),
                (true, "b".to_string()),
                (false, "c".to_string())
            ]
        );
    }

    #[test]
    fn others_never_read_the_inner_voice_but_the_resident_does() {
        let line = turn("T-1", USER, "请坐。#这人不对劲#");
        let privacy = TurnPrivacy::new([(
            "T-1".to_string(),
            PrivacyRow {
                audience: None,
                inner_readers: vec![c(GHOST)],
            },
        )]);
        assert_eq!(privacy.body_for(&line, &c(GHOST)), "请坐。#这人不对劲#");
        assert_eq!(privacy.body_for(&line, &c(OTHER)), "请坐。");
        let seen = privacy.perceive(&c(OTHER), vec![line.clone()]);
        assert_eq!(seen[0].body, "请坐。");
        assert!(!seen[0].body.contains("不对劲"));
    }

    #[test]
    fn a_line_without_a_record_reads_as_having_no_inner_readers() {
        let line = turn("T-1", USER, "嗯。#其实很怕#");
        let privacy = TurnPrivacy::default();
        assert_eq!(privacy.body_for(&line, &c(GHOST)), "嗯。");
        // 说话人自己当然读得到。
        assert_eq!(privacy.body_for(&line, &c(USER)), "嗯。#其实很怕#");
    }

    #[test]
    fn a_line_that_is_only_inner_voice_does_not_exist_for_others() {
        let line = turn("T-1", USER, "#你在吗#");
        let privacy = TurnPrivacy::new([(
            "T-1".to_string(),
            PrivacyRow {
                audience: Some(vec![c(GHOST)]),
                inner_readers: vec![c(GHOST)],
            },
        )]);
        assert!(privacy.perceive(&c(OTHER), vec![line.clone()]).is_empty());
        assert_eq!(privacy.perceive(&c(GHOST), vec![line])[0].body, "#你在吗#");
    }

    #[test]
    fn a_private_line_is_heard_only_by_its_audience() {
        let line = turn("T-2", GHOST, "小子，别信他。");
        let privacy = TurnPrivacy::new([(
            "T-2".to_string(),
            PrivacyRow {
                audience: Some(vec![c(USER)]),
                inner_readers: Vec::new(),
            },
        )]);
        assert!(privacy.may_hear(&line, &c(USER)));
        assert!(privacy.may_hear(&line, &c(GHOST)), "自己的话自己听得见");
        assert!(!privacy.may_hear(&line, &c(OTHER)));
        assert!(privacy.perceive(&c(OTHER), vec![line]).is_empty());
    }

    #[test]
    fn the_public_view_has_no_private_lines_and_no_inner_voice() {
        let lines = vec![
            turn("T-1", USER, "请坐。#这人不对劲#"),
            turn("T-2", GHOST, "小子，别信他。"),
            turn("T-3", USER, "#药老？#"),
        ];
        let privacy = TurnPrivacy::new([(
            "T-2".to_string(),
            PrivacyRow {
                audience: Some(vec![c(USER)]),
                inner_readers: Vec::new(),
            },
        )]);
        let public = privacy.public_view(lines);
        assert_eq!(public.len(), 1);
        assert_eq!(public[0].body, "请坐。");
    }

    #[test]
    fn hashes_in_character_lines_are_left_alone() {
        let line = turn("T-3", OTHER, "第#3#号房");
        assert_eq!(
            TurnPrivacy::default().body_for(&line, &c(GHOST)),
            "第#3#号房"
        );
    }
}
