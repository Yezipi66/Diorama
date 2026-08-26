//! Category anchors: structural invariants only.
//!
//! # Why the vocabulary is not in this file
//!
//! This type enforces *shape* — at most [`MAX_CATEGORIES`], no empties, no
//! duplicates, no embedded whitespace. It deliberately does **not** know which
//! words are legal, because the closed vocabulary is a write-side policy that
//! belongs to `haremcore_llm`. Putting the word list here would make
//! `haremcore_core` depend on the write-side model crate, inverting the
//! dependency direction that keeps core free of I/O.
//!
//! Membership validation therefore happens once, at the write boundary, before a
//! `MemoryContent` is ever constructed. By the time categories are inside a
//! `Revision` they are immutable and already trusted.
//!
//! # Relationship to DP5
//!
//! DP5 forbids derived keywords from being written **into the body string**,
//! because the body is handed verbatim to the roleplay model and derived tokens
//! would corrupt the fiction. Categories obey that rule: they are a *sibling
//! field*, never spliced into `body`. `visible_text()` continues to return the
//! body alone, so the RP model's input stays byte-identical to what it was
//! before categories existed. Only the embedding path reads them.
//!
//! # Why they live on the immutable `Revision` (via `MemoryContent`)
//!
//! Categories change the embedded text, so they must change the vector identity.
//! `VectorKey` identity is `(revision_id, contract_id)`. Because content is
//! immutable, re-categorizing mints a **new** `RevisionId`, so the old vector is
//! invalidated automatically. Had categories lived in a mutable side-table,
//! editing them would leave `VectorKey` byte-identical and the system would
//! silently keep serving vectors built from the previous anchor.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Maximum categories per memory.
///
/// Measured on the 38-item corpus: 17 memories needed one category, 21 needed
/// two, **none needed three**. Three is headroom, not a target.
pub const MAX_CATEGORIES: usize = 3;

/// Why a category list was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CategoryError {
    /// More than [`MAX_CATEGORIES`] entries.
    TooMany { max: usize, actual: usize },
    /// An entry was empty.
    Empty,
    /// An entry contained whitespace, which would break anchor assembly and
    /// storage round-tripping, both of which are space-delimited.
    ContainsWhitespace(String),
    /// The same category appeared twice.
    Duplicate(String),
}

impl fmt::Display for CategoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CategoryError::TooMany { max, actual } => {
                write!(f, "too many categories: {actual} (max {max})")
            }
            CategoryError::Empty => write!(f, "category must not be empty"),
            CategoryError::ContainsWhitespace(w) => {
                write!(f, "category must not contain whitespace: {w:?}")
            }
            CategoryError::Duplicate(w) => write!(f, "duplicate category: {w:?}"),
        }
    }
}

impl std::error::Error for CategoryError {}

/// A validated, canonically-ordered set of category anchors.
///
/// **Empty is the default and is a first-class value**, not a missing value. A
/// writer that is unsure must produce none: a wrong category measured *worse*
/// than no category at all (hit@1 40.0% vs 43.3%, n=30).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Categories(Vec<String>);

impl Categories {
    /// The empty set — the correct value when the writer is unsure.
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    /// Build from words already in the caller's canonical order.
    ///
    /// The caller orders (the write side orders by vocabulary position). This
    /// constructor **rejects rather than silently repairs**, so a malformed
    /// model reply surfaces instead of being quietly normalized into something
    /// plausible.
    pub fn new<I, S>(words: I) -> Result<Self, CategoryError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let words: Vec<String> = words.into_iter().map(Into::into).collect();
        if words.len() > MAX_CATEGORIES {
            return Err(CategoryError::TooMany {
                max: MAX_CATEGORIES,
                actual: words.len(),
            });
        }
        for (i, w) in words.iter().enumerate() {
            if w.is_empty() {
                return Err(CategoryError::Empty);
            }
            if w.chars().any(char::is_whitespace) {
                return Err(CategoryError::ContainsWhitespace(w.clone()));
            }
            if words[..i].contains(w) {
                return Err(CategoryError::Duplicate(w.clone()));
            }
        }
        Ok(Self(words))
    }

    /// The categories, in canonical order.
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// Whether no category was assigned.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of assigned categories.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The space-delimited storage form, e.g. `"眷属 日常"`.
    ///
    /// The empty set serializes to the empty string, which is exactly the new
    /// column's default — so existing rows migrate to "no categories" with no
    /// backfill pass.
    pub fn to_storage(&self) -> String {
        self.0.join(" ")
    }

    /// Parse the space-delimited storage form. Total on all stored values: the
    /// empty string yields the empty set.
    pub fn from_storage(raw: &str) -> Result<Self, CategoryError> {
        if raw.trim().is_empty() {
            return Ok(Self::empty());
        }
        Self::new(raw.split_whitespace().map(str::to_owned))
    }

    /// The anchor prefix prepended to the body **for embedding only**, e.g.
    /// `"[眷属 日常] "`.
    ///
    /// The empty set produces an empty prefix, so an uncategorized memory embeds
    /// byte-identically to how it did before this feature existed — that is what
    /// makes the rollout safe.
    ///
    /// ⚠ This template is part of the embedding preprocessing identity. Editing
    /// the brackets or the separator **must** come with a
    /// `PREPROCESSING_SCHEMA_VERSION_V2` bump, or `VectorKey` stays
    /// byte-identical while the embedded text changes, and stale vectors are
    /// silently reused.
    pub fn anchor_prefix(&self) -> String {
        if self.0.is_empty() {
            return String::new();
        }
        format!("[{}] ", self.0.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_valid_and_round_trips() {
        let c = Categories::empty();
        assert!(c.is_empty());
        assert_eq!(c.to_storage(), "");
        assert_eq!(Categories::from_storage("").unwrap(), c);
    }

    #[test]
    fn empty_anchor_leaves_embedded_text_unchanged() {
        // Migration-safety property: an uncategorized memory must embed exactly
        // as it did before categories existed.
        assert_eq!(Categories::empty().anchor_prefix(), "");
    }

    #[test]
    fn storage_round_trips() {
        let c = Categories::new(["眷属", "日常"]).unwrap();
        assert_eq!(c.to_storage(), "眷属 日常");
        assert_eq!(Categories::from_storage("眷属 日常").unwrap(), c);
        assert_eq!(c.anchor_prefix(), "[眷属 日常] ");
    }

    #[test]
    fn rejects_rather_than_repairs() {
        assert!(matches!(
            Categories::new(["a", "b", "c", "d"]),
            Err(CategoryError::TooMany { .. })
        ));
        assert!(matches!(
            Categories::new(["体质", "体质"]),
            Err(CategoryError::Duplicate(_))
        ));
        assert!(matches!(
            Categories::new(["有 空格"]),
            Err(CategoryError::ContainsWhitespace(_))
        ));
        assert!(matches!(Categories::new([""]), Err(CategoryError::Empty)));
    }

    #[test]
    fn whitespace_only_storage_is_empty_not_an_error() {
        assert!(Categories::from_storage("   ").unwrap().is_empty());
    }
}
