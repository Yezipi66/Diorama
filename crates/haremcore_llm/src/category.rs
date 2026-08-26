//! Vocabulary-aware category construction.
//!
//! `haremcore_core::memory::Categories` enforces *shape*. This module adds the
//! second half — *membership* in the closed vocabulary — and does it exactly
//! once, at the write boundary. Downstream code never re-checks, because
//! anything that reached a `Revision` came through here.

pub use haremcore_core::memory::{Categories, CategoryError, MAX_CATEGORIES};

use crate::vocab;
use crate::writer::WriteModelError;

/// Validate raw model-produced words into [`Categories`].
///
/// Applies, in order:
/// 1. trim + drop empties (models routinely emit `""` or stray whitespace);
/// 2. de-duplicate, keeping first occurrence;
/// 3. reject any word outside the closed vocabulary;
/// 4. reject more than [`MAX_CATEGORIES`];
/// 5. sort into **canonical vocabulary order**.
///
/// Step 5 is what makes the anchor deterministic: `["禁忌","体质"]` and
/// `["体质","禁忌"]` must produce the same embedded text, otherwise the same
/// semantic content would yield two different vectors.
///
/// Steps 3 and 4 **reject** instead of truncating or dropping. Silently
/// discarding an unknown word would hide vocabulary drift, which is precisely
/// the failure the closed vocabulary exists to prevent.
pub fn validate<I, S>(words: I) -> Result<Categories, WriteModelError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut cleaned: Vec<String> = Vec::new();
    for w in words {
        let w = w.as_ref().trim();
        if w.is_empty() {
            continue;
        }
        if !vocab::is_known(w) {
            return Err(WriteModelError::UnknownCategory(w.to_owned()));
        }
        let owned = w.to_owned();
        if !cleaned.contains(&owned) {
            cleaned.push(owned);
        }
    }

    if cleaned.len() > MAX_CATEGORIES {
        return Err(WriteModelError::TooManyCategories {
            max: MAX_CATEGORIES,
            actual: cleaned.len(),
        });
    }

    // Canonical order — see the doc comment.
    cleaned.sort_by_key(|w| vocab::rank(w).unwrap_or(usize::MAX));

    Categories::new(cleaned).map_err(|e| WriteModelError::MalformedReply(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_ok_not_an_error() {
        let empty: [&str; 0] = [];
        assert!(validate(empty).unwrap().is_empty());
    }

    #[test]
    fn whitespace_and_blanks_are_dropped() {
        assert!(validate(["", "  ", "\n"]).unwrap().is_empty());
        assert_eq!(validate(["  体质  "]).unwrap().as_slice(), ["体质"]);
    }

    #[test]
    fn order_is_canonical_not_input_order() {
        // 体质 precedes 禁忌 in the vocabulary, so both inputs must agree.
        let a = validate(["禁忌", "体质"]).unwrap();
        let b = validate(["体质", "禁忌"]).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.as_slice(), ["体质", "禁忌"]);
    }

    #[test]
    fn duplicates_collapse() {
        assert_eq!(validate(["体质", "体质"]).unwrap().as_slice(), ["体质"]);
    }

    #[test]
    fn unknown_word_is_rejected_not_dropped() {
        assert!(matches!(
            validate(["体质", "宠物"]),
            Err(WriteModelError::UnknownCategory(w)) if w == "宠物"
        ));
    }

    #[test]
    fn too_many_is_rejected_not_truncated() {
        assert!(matches!(
            validate(["身份", "亲缘", "关系", "相处"]),
            Err(WriteModelError::TooManyCategories { max: 3, actual: 4 })
        ));
    }
}
