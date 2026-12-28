//! 写记忆之前先找相似的旧条目：能更新就更新，不另开一条。
//!
//! 两条路，按顺序：
//!
//! 1. 模型自己说了「这条替换已记录记忆第 i 条」（`replaces`）—— 信它，只要编号在范围里。
//! 2. 模型没说，但新条与某条旧记忆字面上高度重合（字二元组的 Jaccard，或短条
//!    被长条包含的程度，≥ [`SIMILAR`]）—— 视为同一件事的新写法，更新那一条。
//!
//! 第二条是兜底：提取提示里的 Update 动作在 v7 为小模型拿掉过，小模型经常不给
//! 编号，靠字面重合把明显的重复接住。阈值宁高勿低 —— 把两件不同的事并成一条
//! 是丢信息，多留一条只是啰嗦。

use dio_core::memory::MemoryId;

/// 字面相似到可以当作同一条的门槛。
pub const SIMILAR: f64 = 0.6;

/// 去掉占位符外壳（`{{id:名字}}` → `名字`）与空白、标点，留下用来比较的字。
fn comparable(body: &str) -> Vec<char> {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let inner = &after[..end];
                let name = inner.split_once(':').map_or(inner, |(_, n)| n);
                out.push_str(name);
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_ascii_punctuation()
                && !"，。、！？；：「」『』（）—…“”‘’".contains(*c)
        })
        .collect()
}

fn bigrams(chars: &[char]) -> std::collections::HashSet<(char, char)> {
    chars.windows(2).map(|w| (w[0], w[1])).collect()
}

/// 两条记忆的字面相似度，0–1。
#[must_use]
pub fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (comparable(a), comparable(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (x, y) = (bigrams(&a), bigrams(&b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let inter = x.intersection(&y).count() as f64;
    let union = x.union(&y).count() as f64;
    let jaccard = inter / union;
    //  一条把另一条整个包进去（旧事 + 新进展）时 Jaccard 会被长度拉低；短的那条
    //  够长（≥ 6 个二元组）才看包含度，并打个折，免得「苏晚很累」这种短句吞掉一切。
    let shorter = x.len().min(y.len());
    let contained = if shorter >= 6 {
        inter / shorter as f64 * 0.75
    } else {
        0.0
    };
    jaccard.max(contained)
}

/// 这条新记忆该更新哪一条旧记忆；`None` = 新写一条。
///
/// `known` 是给模型看过的那一组（编号就是它在这里的下标）。
#[must_use]
pub fn update_target(
    body: &str,
    replaces: Option<usize>,
    known: &[(MemoryId, String)],
) -> Option<MemoryId> {
    if let Some(i) = replaces {
        if let Some((id, _)) = known.get(i) {
            return Some(id.clone());
        }
    }
    best_match(body, known, SIMILAR)
}

/// 最像的那一条，相似度不低于 `threshold` 时才算。
#[must_use]
pub fn best_match(body: &str, known: &[(MemoryId, String)], threshold: f64) -> Option<MemoryId> {
    known
        .iter()
        .map(|(id, old)| (id, similarity(body, old)))
        .filter(|(_, s)| *s >= threshold)
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(id, _)| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<(MemoryId, String)> {
        vec![
            (
                MemoryId::new("M-1"),
                "{{char_00000002:苏晚}}在雨夜收留了{{user_00000001:旅人}}。".into(),
            ),
            (
                MemoryId::new("M-2"),
                "{{char_00000002:苏晚}}讨厌下棋。".into(),
            ),
        ]
    }

    #[test]
    fn a_stated_replacement_wins() {
        assert_eq!(
            update_target("全新的事", Some(1), &known()),
            Some(MemoryId::new("M-2"))
        );
    }

    #[test]
    fn an_out_of_range_replacement_falls_back_to_similarity() {
        assert_eq!(update_target("全新的事", Some(9), &known()), None);
    }

    #[test]
    fn a_near_duplicate_updates_the_old_one() {
        let body = "{{char_00000002:苏晚}}在雨夜收留了{{user_00000001:旅人}}，还给了一碗热汤。";
        assert_eq!(
            update_target(body, None, &known()),
            Some(MemoryId::new("M-1"))
        );
    }

    #[test]
    fn a_different_fact_is_a_new_memory() {
        let body = "{{char_00000002:苏晚}}答应明天带{{user_00000001:旅人}}去集市。";
        assert_eq!(update_target(body, None, &known()), None);
    }

    #[test]
    fn placeholders_compare_by_name() {
        assert!(similarity("{{char_1:苏晚}}讨厌下棋", "苏晚讨厌下棋") > 0.99);
    }
}
