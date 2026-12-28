//! 一条角色台词里，哪些字读出来、每一段带着什么语气。
//!
//! # 和界面同一套标记
//!
//! 界面（`frontend/src/narrative/parseNarrative.ts`）把一条台词切成「说出来的话」
//! 「括号段」「星号段」。读出来的只有第一种：
//!
//! | 形态 | 读不读 | 用途 |
//! |---|---|---|
//! | `（…）` / `(…)` | 不读 | 括号里是动作与神态，当作后面那几句的语气 |
//! | `*…*`（一段描写） | 不读 | 环境描写 |
//! | `*词*`（行内强调，短且不带标点） | 读，去掉星号 | 和界面一样只剥标记 |
//! | 其余 | 读 | 台词 |
//!
//! 没闭合的括号一直算到这条台词末尾：模型写漏了右括号时，后面多半还是动作，
//! 读出来比漏读更糟。
//!
//! 角色台词里的 `#` 不是心声（心声只在玩家发言里，见 `dio_core::memory::privacy`），
//! 所以这里原样当文字。
//!
//! # 切段
//!
//! 按句末标点切成句，同一语气下相邻的句子合并，直到一段接近 [`TARGET_CHARS`]。
//! 段太短每段都要付一次引擎的启动开销，太长第一声出来得慢。单句超过
//! [`MAX_CHARS`] 时在逗号处再切，找不到逗号才按字数硬切。

/// 一段尽量凑到的字数。
pub const TARGET_CHARS: usize = 60;
/// 一段的上限。
pub const MAX_CHARS: usize = 150;

/// 要读的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// 读出来的字。
    pub text: String,
    /// 这一段前面最近那个括号里的话（语气提示）；前面没有括号时为空。
    pub cue: String,
}

/// 把一条台词切成要读的若干段。整条都是动作或描写时返回空。
#[must_use]
pub fn segments(line: &str) -> Vec<Segment> {
    let mut runs: Vec<(String, String)> = Vec::new(); // (cue, spoken text)
    let mut cue = String::new();
    let mut spoken = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(close) = closing_bracket(c) {
            flush(&mut runs, &cue, &mut spoken);
            let end = chars[i + 1..]
                .iter()
                .position(|&x| x == close)
                .map(|p| i + 1 + p);
            let inner_end = end.unwrap_or(chars.len());
            cue = chars[i + 1..inner_end]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned();
            i = end.map_or(chars.len(), |e| e + 1);
            continue;
        }
        if c == '*' {
            if let Some(p) = chars[i + 1..].iter().position(|&x| x == '*') {
                let inner: String = chars[i + 1..i + 1 + p].iter().collect();
                if is_emphasis(&inner) {
                    spoken.push_str(&inner);
                } else {
                    flush(&mut runs, &cue, &mut spoken);
                }
                i += p + 2;
                continue;
            }
            // 落单的星号：只去掉记号。
            i += 1;
            continue;
        }
        spoken.push(c);
        i += 1;
    }
    flush(&mut runs, &cue, &mut spoken);

    let mut out: Vec<Segment> = Vec::new();
    for (cue, text) in runs {
        for sentence in sentences(&text) {
            match out.last_mut() {
                Some(last)
                    if last.cue == cue
                        && last.text.chars().count() + sentence.chars().count() <= TARGET_CHARS =>
                {
                    last.text.push_str(&sentence);
                }
                _ => out.push(Segment {
                    text: sentence,
                    cue: cue.clone(),
                }),
            }
        }
    }
    out
}

fn closing_bracket(c: char) -> Option<char> {
    match c {
        '（' => Some('）'),
        '(' => Some(')'),
        _ => None,
    }
}

/// 行内强调：短，且不带句读。一段带标点的星号是描写，不是强调。
fn is_emphasis(inner: &str) -> bool {
    let n = inner.chars().count();
    n > 0
        && n <= 6
        && !inner
            .chars()
            .any(|c| is_sentence_end(c) || "，,、；;：:".contains(c))
}

fn flush(runs: &mut Vec<(String, String)>, cue: &str, spoken: &mut String) {
    if spoken.trim().is_empty() {
        spoken.clear();
        return;
    }
    runs.push((cue.to_owned(), std::mem::take(spoken)));
}

fn is_sentence_end(c: char) -> bool {
    "。！？!?…\n".contains(c)
}

/// 切成句子，去掉首尾空白和段首的逗号、破折号这类残片；只剩标点的句子丢掉。
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        cur.push(c);
        if is_sentence_end(c) {
            // 连着的结束符（「？！」「……」「。」」）跟在同一句后面。
            while i + 1 < chars.len()
                && (is_sentence_end(chars[i + 1]) || "」』”’\"'".contains(chars[i + 1]))
            {
                i += 1;
                cur.push(chars[i]);
            }
            push_sentence(&mut out, &cur);
            cur.clear();
        }
        i += 1;
    }
    push_sentence(&mut out, &cur);
    out
}

fn push_sentence(out: &mut Vec<String>, raw: &str) {
    let s = raw
        .trim()
        .trim_start_matches(|c: char| "，,、；;：:—-~～".contains(c) || c.is_whitespace())
        .replace('\n', "")
        .trim()
        .to_owned();
    if !s.chars().any(char::is_alphanumeric) {
        return;
    }
    if s.chars().count() <= MAX_CHARS {
        out.push(s);
        return;
    }
    out.extend(hard_split(&s));
}

/// 超长的一句：在逗号处切，切完还超长的按字数切。
fn hard_split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        cur.push(c);
        let n = cur.chars().count();
        if (n >= TARGET_CHARS && "，,、；;：:".contains(c)) || n >= MAX_CHARS {
            out.push(std::mem::take(&mut cur));
        }
    }
    if cur.chars().any(char::is_alphanumeric) {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(line: &str) -> Vec<(String, String)> {
        segments(line)
            .into_iter()
            .map(|s| (s.text, s.cue))
            .collect()
    }

    #[test]
    fn brackets_are_cues_not_speech() {
        assert_eq!(
            texts("（倚在殿柱边，声音轻慢）散了，走吧。（侧头冲你一点头）跟紧我。"),
            vec![
                ("散了，走吧。".to_owned(), "倚在殿柱边，声音轻慢".to_owned()),
                ("跟紧我。".to_owned(), "侧头冲你一点头".to_owned()),
            ]
        );
    }

    #[test]
    fn same_cue_sentences_merge_up_to_the_target() {
        let segs = segments("（顿了顿）此为实言。他未举一爪。");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "此为实言。他未举一爪。");
    }

    #[test]
    fn star_description_is_skipped_but_short_emphasis_is_read() {
        assert_eq!(
            texts("*殿上诸席低语渐起，殿灯一排排亮着。*听见了吗？这是*真的*。"),
            vec![("听见了吗？这是真的。".to_owned(), String::new())]
        );
    }

    #[test]
    fn an_unclosed_bracket_swallows_the_rest() {
        assert_eq!(
            texts("既如此，便定了。（抬眼看向米迦勒"),
            vec![("既如此，便定了。".to_owned(), String::new())]
        );
    }

    #[test]
    fn action_only_lines_read_nothing() {
        assert!(segments("（合上簿册）").is_empty());
        assert!(segments("（沉默）……").is_empty());
    }

    #[test]
    fn leading_dash_fragments_are_trimmed() {
        assert_eq!(
            texts("跟紧我——别回头。"),
            vec![("跟紧我——别回头。".to_owned(), String::new())]
        );
        assert_eq!(texts("（笑）——好啊。")[0].0, "好啊。");
    }

    #[test]
    fn overlong_sentences_split_at_commas() {
        let long = "一".repeat(100) + "，" + &"二".repeat(100) + "。";
        let segs = segments(&long);
        assert_eq!(segs.len(), 2);
        assert!(segs.iter().all(|s| s.text.chars().count() <= MAX_CHARS));
    }
}
