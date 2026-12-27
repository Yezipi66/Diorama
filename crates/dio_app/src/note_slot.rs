//! 「【记】」一栏：角色在每条回复末尾顺手写下这一轮要带到以后的东西。
//!
//! # 为什么不是工具
//!
//! 2026-12-26 真实模型实测（deepseek-v4.1-flash-1214、intern-s2）：演戏中途
//! 主动停下来调写入工具，几乎从不发生 —— 12 句输入、38 条回复，写入 0 次；
//! 同一轮单独抽样，文字协议 0/6，模型自带工具调用 2/11。台词是必做的，工具
//! 是可选的，可选的就被省掉了。
//!
//! 把「要不要调」换成「填一栏」之后：这一栏放在请求最末尾、并且角色自己以前
//! 的回复里也带着这一栏（没有就是「【记】无」），抽样 16/21 填了，内容写得对。
//! 埋在开头那一大段系统提示里则是 0/20 —— 位置与历史是两个关键。
//!
//! # 判断标准，不列情形
//!
//! 所有者 2026-12-26：提示里不许列「被帮了、被骗了…就记」这种情形，模型会把
//! 列出来的当成全部，而需要记的情况列不完。这里只给标准（以后的你会不会想
//! 知道；看法、心情跟状态里写的还一不一样），外加一句底数：大多数时候什么都
//! 不用带。三种写法（事、看法、心情）是**栏目**，不是触发条件。
//!
//! # 记多了怎么办
//!
//! 运行时把关，不靠模型自觉：每条回复最多收 [`MAX_NOTES_PER_REPLY`] 句；和这个
//! 角色已有记忆太像的丢掉（[`is_near_duplicate`]）；看法、心情跟现在一样就不改。

/// 一栏的开头。全角方括号，台词里不会自然出现。
pub const NOTE_MARK: &str = "【记】";

/// 历史里没有内容的那一栏，原样补在角色以前的回复后面。
pub const EMPTY_NOTE_LINE: &str = "【记】无";

/// 请求最末尾的那一段。放在发言者锚定之后：它是模型读到的最后一句。
pub const NOTE_SLOT_TEXT: &str = "说完台词，另起一行写「【记】」，后面写这一轮要带到以后的东西，一样一句，用「；」隔开：以后的你还会想知道的事，直接写；你对某个人（包括玩家）的看法变了，写成「看法·对方：……」；你的心情变了，写成「心情：……」。大多数时候什么都不用带，就只写「【记】无」。这一行只有运行时看得到，别人看不到。";

/// 每条回复最多收几句。多出来的丢掉：一轮里真值得带走的事不会有那么多。
pub const MAX_NOTES_PER_REPLY: usize = 3;

/// 记忆去重的门槛（字的二元组 Jaccard）。实测里同一件事换个说法大约在
/// 0.3–0.5 之间，两件不同的事多在 0.1 以下。
pub const DUPLICATE_THRESHOLD: f64 = 0.3;

/// 一栏里的一句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// 一件以后还会想知道的事，进记忆。
    Memory(String),
    /// 对某人的看法：`who` 是模型写的对方（占位符、名字、`玩家` 都可能）。
    View {
        /// 对方，按模型原样写下。
        who: String,
        /// 看法本身。
        summary: String,
    },
    /// 此刻的心情。
    Mood(String),
}

/// 把回复拆成台词与一栏。没有一栏就原样返回、栏为空。
///
/// 「【记】」之后到结尾都算这一栏（模型偶尔会换行续写）；之前的是台词。
/// 「无」以及空白算没有。
pub fn split(reply: &str) -> (String, Vec<Note>) {
    let Some(at) = reply.find(NOTE_MARK) else {
        return (reply.to_owned(), Vec::new());
    };
    let speech = reply[..at].trim_end().to_owned();
    let rest = reply[at + NOTE_MARK.len()..].replace(NOTE_MARK, "；");
    let notes = rest
        .split(['；', ';', '\n'])
        .map(|s| s.trim().trim_matches(['。', ' ']).trim())
        .filter(|s| !s.is_empty() && *s != "无" && *s != "没有")
        .map(parse_one)
        .take(MAX_NOTES_PER_REPLY)
        .collect();
    (speech, notes)
}

fn parse_one(item: &str) -> Note {
    let colon = |s: &str| s.find(['：', ':']);
    if let Some(rest) = item.strip_prefix("心情") {
        let body = rest.trim_start_matches(['：', ':', ' ']).trim();
        if !body.is_empty() {
            return Note::Mood(body.to_owned());
        }
    }
    if let Some(rest) = item.strip_prefix("看法") {
        let rest = rest.trim_start_matches(['·', '・', '.', ' ', '对']);
        //  对方写成占位符时，冒号要在 `}}` 之后找：占位符里自己就有一个冒号。
        let skip = if rest.starts_with("{{") {
            rest.find("}}").map_or(0, |e| e + 2)
        } else {
            0
        };
        if let Some(c) = colon(&rest[skip..]).map(|c| c + skip) {
            let who = rest[..c].trim();
            let sep = rest[c..].chars().next().map_or(1, char::len_utf8);
            let summary = rest[c + sep..].trim();
            if !who.is_empty() && !summary.is_empty() {
                return Note::View {
                    who: who.to_owned(),
                    summary: summary.to_owned(),
                };
            }
        }
    }
    Note::Memory(item.to_owned())
}

/// 模型写的「对方」里抠出一个 id：占位符 `{{char_x:名}}` / `{{user_x:名}}`
/// 直接取 id，否则按名字（或 `玩家`/`player`）在 `people` 里找。
pub fn resolve_who<'a>(
    who: &str,
    people: impl IntoIterator<Item = (&'a str, &'a str)>,
    player: Option<&'a str>,
) -> Option<String> {
    let w = who.trim();
    if let Some(inner) = w.strip_prefix("{{").and_then(|s| s.split("}}").next()) {
        let id = inner.split([':', '：']).next().unwrap_or("").trim();
        if id.starts_with("char_") || id.starts_with("user_") {
            return Some(id.to_owned());
        }
    }
    let lower = w.to_ascii_lowercase();
    if w == "玩家" || lower == "player" || lower == "user" {
        return player.map(str::to_owned);
    }
    people
        .into_iter()
        .find(|(id, name)| *id == w || (!name.is_empty() && *name == w))
        .map(|(id, _)| id.to_owned())
}

/// 两句是不是同一件事换个说法。
pub fn is_near_duplicate(a: &str, b: &str) -> bool {
    jaccard(a, b) >= DUPLICATE_THRESHOLD
}

fn bigrams(s: &str) -> std::collections::HashSet<(char, char)> {
    let chars: Vec<char> = s
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_ascii_punctuation()
                && !"，。；：、！？「」（）".contains(*c)
        })
        .collect();
    chars.windows(2).map(|w| (w[0], w[1])).collect()
}

fn jaccard(a: &str, b: &str) -> f64 {
    let (x, y) = (bigrams(a), bigrams(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let inter = x.intersection(&y).count() as f64;
    inter / x.union(&y).count() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_slot_leaves_the_reply_alone() {
        let (s, n) = split("（抬眼）你说。");
        assert_eq!(s, "（抬眼）你说。");
        assert!(n.is_empty());
    }

    #[test]
    fn empty_slot_is_stripped_and_carries_nothing() {
        let (s, n) = split("（抬眼）你说。\n\n【记】无");
        assert_eq!(s, "（抬眼）你说。");
        assert!(n.is_empty());
    }

    #[test]
    fn the_three_kinds_are_told_apart() {
        let (s, n) = split(
            "（接过羽毛）这一件也入簿。\n\n【记】墨隐交给我一片黑羽；看法·{{user_00000001:墨隐}}：更信他了；心情：沉着里压着怒意",
        );
        assert_eq!(s, "（接过羽毛）这一件也入簿。");
        assert_eq!(n[0], Note::Memory("墨隐交给我一片黑羽".into()));
        assert_eq!(
            n[1],
            Note::View {
                who: "{{user_00000001:墨隐}}".into(),
                summary: "更信他了".into()
            }
        );
        assert_eq!(n[2], Note::Mood("沉着里压着怒意".into()));
    }

    #[test]
    fn at_most_three_notes_are_kept() {
        let (_, n) = split("x\n【记】一；二；三；四；五");
        assert_eq!(n.len(), MAX_NOTES_PER_REPLY);
    }

    #[test]
    fn who_resolves_from_placeholder_name_or_player() {
        let people = [("char_00000002", "乌列")];
        assert_eq!(
            resolve_who("{{user_00000001:墨隐}}", people, Some("user_00000001")).as_deref(),
            Some("user_00000001")
        );
        assert_eq!(
            resolve_who("乌列", people, None).as_deref(),
            Some("char_00000002")
        );
        assert_eq!(
            resolve_who("玩家", people, Some("user_00000001")).as_deref(),
            Some("user_00000001")
        );
        assert_eq!(resolve_who("长老", people, None), None);
    }

    #[test]
    fn the_same_event_retold_is_a_duplicate_and_a_new_one_is_not() {
        let a = "墨隐说自己在人间被一个黑衣人推下悬崖，醒来便在天界";
        let b = "墨隐自述在人间被一名黑衣人推下悬崖，醒来便在殿前";
        let c = "墨隐交给我一片从黑衣人身上扯下的黑羽";
        assert!(is_near_duplicate(a, b), "{}", jaccard(a, b));
        assert!(!is_near_duplicate(a, c), "{}", jaccard(a, c));
    }
}
