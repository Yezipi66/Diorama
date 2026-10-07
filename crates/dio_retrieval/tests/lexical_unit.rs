//! Unit tests for the deterministic Unicode-safe lexical baseline (B6c1 §6).
//!
//! These exercise the *strategy detail* only: normalization, n-gram size choice,
//! containment scoring, no-match behavior, and the integer/`u128` ordering — with
//! explicit Chinese coverage. No Store, no rendering.

use dio_retrieval::lexical::{prepare_query, score_desc, score_document};
use dio_retrieval::LexicalScoreEvidence;

fn ev(inter: u32, q_total: u32) -> LexicalScoreEvidence {
    LexicalScoreEvidence { inter, q_total }
}

#[test]
fn empty_query_matches_nothing_without_error() {
    let q = prepare_query("").expect("prepare");
    assert!(!q.is_matchable());
    assert_eq!(q.q_total, 0);
    assert!(score_document(&q, "任何文本").expect("score").is_none());
}

#[test]
fn whitespace_and_punctuation_only_query_is_unmatchable() {
    // NFKC + separator collapse leaves no gram content.
    let q = prepare_query("   ，。！  ").expect("prepare");
    assert!(!q.is_matchable());
    assert!(score_document(&q, "他喜欢喝茶").expect("score").is_none());
}

#[test]
fn single_character_query_uses_unigram_fallback() {
    let q = prepare_query("茶").expect("prepare");
    assert_eq!(q.n, 1);
    assert!(q.is_matchable());
    // Unigram "tea" is contained in the document.
    let s = score_document(&q, "他每天都喝茶")
        .expect("score")
        .expect("match");
    assert_eq!(s.inter, 1);
    assert_eq!(s.q_total, 1);
}

#[test]
fn multi_character_query_uses_bigrams() {
    let q = prepare_query("喝茶").expect("prepare");
    assert_eq!(q.n, 2);
    // Bigram "drink tea" appears in the document body.
    let s = score_document(&q, "他喜欢喝茶")
        .expect("score")
        .expect("match");
    assert_eq!(s.q_total, 1);
    assert_eq!(s.inter, 1);
}

#[test]
fn no_shared_bigram_is_no_match() {
    let q = prepare_query("苹果").expect("prepare");
    assert!(score_document(&q, "他喜欢喝茶").expect("score").is_none());
}

#[test]
fn grams_never_cross_a_separator() {
    // "drink,tea" fragments into two length-1 segments -> no bigrams -> no match,
    // even though both characters appear. Documented baseline limitation.
    let q = prepare_query("喝，茶").expect("prepare");
    assert!(!q.is_matchable());
}

#[test]
fn case_is_folded_for_latin() {
    let q = prepare_query("Tea").expect("prepare");
    let s = score_document(&q, "i love tea")
        .expect("score")
        .expect("match");
    // bigrams of "tea" = {te, ea}; both present in "tea".
    assert_eq!(s.q_total, 2);
    assert_eq!(s.inter, 2);
}

#[test]
fn containment_is_query_coverage_not_document_length() {
    // A longer document does not dilute the score; coverage is over the query.
    let q = prepare_query("喝茶").expect("prepare");
    let short = score_document(&q, "喝茶").unwrap().unwrap();
    let long = score_document(&q, "他今天下午在院子里慢慢地喝茶看书")
        .unwrap()
        .unwrap();
    assert_eq!(score_desc(&short, &long), std::cmp::Ordering::Equal);
}

#[test]
fn score_desc_orders_higher_coverage_first_via_integer_math() {
    let high = ev(2, 2); // full coverage
    let low = ev(1, 2); // half coverage
    assert_eq!(score_desc(&high, &low), std::cmp::Ordering::Less);
    assert_eq!(score_desc(&low, &high), std::cmp::Ordering::Greater);
    // Cross-multiplication, not f64: 1/3 vs 2/7 -> 7 vs 6 -> 1/3 higher.
    assert_eq!(score_desc(&ev(1, 3), &ev(2, 7)), std::cmp::Ordering::Less);
}
