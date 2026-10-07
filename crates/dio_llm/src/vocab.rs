//! The **closed** category vocabulary (Owner decision, 2026-08-26).
//!
//! Two properties make this table load-bearing, and both are lost the moment it
//! stops being closed:
//!
//! 1. **Two related memories land on the same word.** That is the entire reason
//!    categories help recall at all. Free generation gives every memory its own
//!    private near-synonym and the signal disappears.
//! 2. **The word list is shown to the writing model in full**, so the model
//!    picks *from* the table instead of inventing. Anything not in the table is
//!    rejected by [`crate::parse`] rather than silently stored.
//!
//! Orientation is **RP / western-fantasy RPG character-sheet fields**, not
//! modern-life miscellany. The fields are deliberately genre-portable: `身份`
//! is "rogue" in a fantasy setting and "night-shift clerk in a convenience
//! store" in a contemporary one — the *same* field. That portability is why the
//! table can stay this small.
//!
//! Empirical basis (n=38 evaluation corpus, re-tagged): every word is used at
//! least once, only one word is used exactly once, and **no memory needed three
//! categories** — 17 took one, 21 took two. [`MAX_CATEGORIES`] = 3 is therefore
//! a generous ceiling, not a target.
//!
//! Zero categories is a **valid, first-class answer**. Measured: mis-tagging
//! scored hit@1 40.0% versus 43.3% for no tag at all (n=30, one item = 3.33
//! points) — a wrong category is worse than no category, so an unsure model must
//! be able to return none.

/// Maximum categories per memory. See the module docs: measured need is 2.
pub const MAX_CATEGORIES: usize = 3;

/// Vocabulary revision. A plain monotonic counter — **not** semver. Bump
/// whenever [`VOCAB`] changes in any way; never decrement, never subdivide.
///
/// `1` is the 19-word character-sheet table (the "v1" of the benchmarks). The
/// superseded 43-word modern-life table is "v0" and predates this constant.
///
/// Its one job is **write-side provenance**: it rides along in
/// [`crate::writer::WriteModelMetadata`] so a stored memory can be traced back
/// to the table that produced its categories.
///
/// It is deliberately **not** part of the embedding preprocessing identity,
/// and adding it there would accomplish nothing. What gets embedded is the
/// category *words*, and those live in the immutable `Revision` — so editing
/// this table cannot alter an already-stored memory's embedded text, and there
/// is nothing to invalidate. Reordering is equally safe: canonical order is
/// applied once at the write boundary by [`crate::category::validate`] and then
/// stored, and `Categories::new` deliberately does not re-sort on read.
///
/// The thing that *does* live in the vector identity is the anchor assembly
/// template, via `DOCUMENT_ASSEMBLY_VERSION` in `dio_retrieval`. Edit the
/// brackets or the separator, and bump *that*.
pub const VOCAB_VERSION: u32 = 1;

/// `(word, gloss)` — the gloss is shown to the writing model, never stored and
/// never embedded.
pub const VOCAB: &[(&str, &str)] = &[
    // — Characters —
    ("身份", "职业、头衔、所属势力、社会位置"),
    ("亲缘", "血亲与家族成员"),
    ("关系", "与他人的往来、羁绊、如何结识"),
    ("相处", "希望被如何对待：沟通方式、安慰方式、边界"),
    // — States —
    ("体质", "健康、伤病、过敏体质、睡眠、感官"),
    ("情绪", "心境、情绪起伏、当下状态"),
    ("恐惧", "害怕的事物"),
    // — Abilities —
    ("技艺", "会做什么：手艺、技能、专长"),
    ("学识", "学业、知识、研究、修习"),
    // — Likes/Dislikes —
    ("喜好", "喜欢的事物：饮食、娱乐、音乐、气味"),
    ("禁忌", "绝对不能碰：忌口、过敏源、硬性回避"),
    ("雷区", "会触怒或引起强烈反感的言行"),
    // — Possessions —
    ("财物", "钱财、收入、装备、随身物品"),
    ("居所", "住处、据点、周边环境与路程"),
    ("眷属", "宠物、随从、坐骑、契约兽"),
    // — Events —
    ("经历", "过去发生过的事"),
    ("目标", "打算、计划、志向"),
    ("纪念", "生日、纪念日、重要日期"),
    ("日常", "习惯、作息、例行事务"),
];

/// Whether `word` is in the closed vocabulary.
pub fn is_known(word: &str) -> bool {
    VOCAB.iter().any(|(w, _)| *w == word)
}

/// Canonical ordering index, or `None` if unknown.
///
/// Category order is normalized to this table's order before storage so that
/// `["体质", "禁忌"]` and `["禁忌", "体质"]` cannot produce two different
/// embedded texts — and therefore cannot produce two different `VectorKey`s —
/// for the same semantic content.
pub fn rank(word: &str) -> Option<usize> {
    VOCAB.iter().position(|(w, _)| *w == word)
}

/// Every word, in canonical order.
pub fn words() -> impl Iterator<Item = &'static str> {
    VOCAB.iter().map(|(w, _)| *w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_has_no_duplicates() {
        for (i, (w, _)) in VOCAB.iter().enumerate() {
            assert_eq!(rank(w), Some(i), "duplicate or misordered word {w}");
        }
    }

    #[test]
    fn unknown_words_are_rejected() {
        assert!(is_known("体质"));
        assert!(!is_known("饮食禁忌"), "a v0 word must not survive as-is");
        assert!(!is_known(""));
    }
}
