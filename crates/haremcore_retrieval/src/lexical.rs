//! Unicode-safe, deterministic, model-free lexical matching (B6c1 §6).
//!
//! This is a **replaceable retrieval-strategy detail**, not the business
//! contract: it only decides *whether* a Memory matches and the deterministic
//! ordering *metric* among matches. It makes no semantic claim.
//!
//! ## Normalization (deterministic)
//!
//! 1. Unicode **NFKC** (`unicode-normalization`);
//! 2. Unicode **lowercase** (`str::to_lowercase`, std — full Unicode);
//! 3. every Unicode **whitespace** (`char::is_whitespace`, incl. U+3000) and
//!    Unicode **punctuation** (general category `P*`, incl. CJK `，。！？（）「」…`)
//!    is a **separator**; runs of separators collapse to a single boundary;
//! 4. grams are built **within a segment only** — never across a separator;
//! 5. everything else — letters, marks, numbers, and **symbols** (`S*`, e.g.
//!    currency/emoji) — is retained gram content;
//! 6. work on Unicode scalar values (`char`), never bytes;
//! 7. inputs are **never truncated** (no length ceiling).
//!
//! ## N-gram policy
//!
//! The gram size `n` is chosen from the **query**: character **bigrams** (`n =
//! 2`) normally; a **unigram** fallback (`n = 1`) **only** when the normalized
//! effective query is exactly one character. The same `n` is applied to the
//! document so the two gram sets are comparable. Unigrams are never mixed into
//! multi-character input (common CJK characters would create excessive noise).
//!
//! ## Score
//!
//! Query **containment**: `score = |query ∩ doc| / |query|`. Evidence counts are
//! derived from the **complete, untruncated** input and stored as fixed-width
//! `u32` via **checked** conversion (never lossy `as`); comparison uses widened
//! `u128` cross-multiplication, never `f64`. Zero intersection is **no match**.

use std::collections::BTreeSet;

use unicode_general_category::{get_general_category, GeneralCategory};
use unicode_normalization::UnicodeNormalization;

use crate::attribution::LexicalScoreEvidence;
use crate::error::RetrievalError;

/// Is `c` a segment separator: any Unicode whitespace or punctuation (`P*`)?
///
/// Symbols (`S*`) are deliberately **not** separators — they are retained as
/// gram content.
fn is_separator(c: char) -> bool {
    if c.is_whitespace() {
        return true;
    }
    matches!(
        get_general_category(c),
        GeneralCategory::ConnectorPunctuation
            | GeneralCategory::DashPunctuation
            | GeneralCategory::OpenPunctuation
            | GeneralCategory::ClosePunctuation
            | GeneralCategory::InitialPunctuation
            | GeneralCategory::FinalPunctuation
            | GeneralCategory::OtherPunctuation
    )
}

/// Normalize `text` into gram-content segments (NFKC → lowercase → split on
/// separators, empty segments dropped). Deterministic; never truncates.
fn normalize_segments(text: &str) -> Vec<Vec<char>> {
    let normalized: String = text.nfkc().collect::<String>().to_lowercase();
    let mut segments: Vec<Vec<char>> = Vec::new();
    let mut current: Vec<char> = Vec::new();
    for c in normalized.chars() {
        if is_separator(c) {
            if !current.is_empty() {
                segments.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

/// Total retained (gram-content) character count across all segments.
fn effective_char_count(segments: &[Vec<char>]) -> usize {
    segments.iter().map(|s| s.len()).sum()
}

/// Build the set of character `n`-grams within each segment (never across
/// separators). Segments shorter than `n` contribute nothing.
fn grams(segments: &[Vec<char>], n: usize) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    if n == 0 {
        return set;
    }
    for seg in segments {
        if seg.len() < n {
            continue;
        }
        for window in seg.windows(n) {
            set.insert(window.iter().collect::<String>());
        }
    }
    set
}

/// Checked `usize -> u32` for evidence counts derived from complete input.
///
/// Never lossy: an unrepresentable count returns an explicit typed failure
/// rather than wrapping/saturating (B6c1 §11 evidence constraint).
fn count_u32(len: usize, what: &'static str) -> Result<u32, RetrievalError> {
    u32::try_from(len).map_err(|_| RetrievalError::CountUnrepresentable { what })
}

/// A prepared query: its gram set plus the gram size chosen from it.
///
/// `q_total == 0` means the query yields no usable grams (empty, or fully
/// separator-fragmented) — a normal "match nothing" state, not an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryGrams {
    grams: BTreeSet<String>,
    /// The gram size (`1` or `2`) to apply to documents for comparability.
    pub n: usize,
    /// `|query grams|`, checked (evidence denominator).
    pub q_total: u32,
}

impl QueryGrams {
    /// Whether the query can match anything (`q_total > 0`).
    pub fn is_matchable(&self) -> bool {
        self.q_total > 0
    }
}

/// Prepare the query grams and gram size from the current user input.
pub fn prepare_query(current_user_input: &str) -> Result<QueryGrams, RetrievalError> {
    let segments = normalize_segments(current_user_input);
    let effective = effective_char_count(&segments);
    // n: 0 for an empty query, 1 for a single-character query, else 2.
    let n = match effective {
        0 => 0,
        1 => 1,
        _ => 2,
    };
    let grams = grams(&segments, n);
    let q_total = count_u32(grams.len(), "query_grams")?;
    Ok(QueryGrams { grams, n, q_total })
}

/// Score a document body against a prepared query via containment.
///
/// Returns `None` when there is no match (`inter == 0`, the match contract) or
/// when the query is unmatchable. Never truncates the document.
pub fn score_document(
    query: &QueryGrams,
    body: &str,
) -> Result<Option<LexicalScoreEvidence>, RetrievalError> {
    if !query.is_matchable() {
        return Ok(None);
    }
    let doc_segments = normalize_segments(body);
    let doc_grams = grams(&doc_segments, query.n);
    let inter = query.grams.intersection(&doc_grams).count();
    if inter == 0 {
        return Ok(None);
    }
    let inter = count_u32(inter, "intersection")?;
    Ok(Some(LexicalScoreEvidence {
        inter,
        q_total: query.q_total,
    }))
}

/// Compare two containment scores for **descending** score order.
///
/// `a` ranks before `b` when `a.inter / a.q_total > b.inter / b.q_total`, using
/// widened `u128` cross-multiplication (`a.inter * b.q_total` vs
/// `b.inter * a.q_total`) — never `f64`. Both `q_total` are `> 0` for real
/// matches. Returns [`std::cmp::Ordering`] where `Less` means `a` should come
/// first (higher score).
pub fn score_desc(a: &LexicalScoreEvidence, b: &LexicalScoreEvidence) -> std::cmp::Ordering {
    let lhs = a.inter as u128 * b.q_total as u128;
    let rhs = b.inter as u128 * a.q_total as u128;
    // Higher ratio first => reverse the natural ordering of the cross products.
    rhs.cmp(&lhs)
}
