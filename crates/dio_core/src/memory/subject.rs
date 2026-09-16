//! The subject a Memory is *about* — the one v4 field that lives on the
//! **memory layer**, not the version layer.
//!
//! # Why this is not the owning scope
//!
//! [`super::scope::CharacterMemoryScope`] already answers "whose memory library
//! is this in". `SubjectRef` answers a different question: "who is this memory
//! *about*". Inside one scope those diverge constantly — Su Wan's own habits,
//! her mother's deafness, the traveler's fear of thunder, and the cat's molting
//! all live in the same `CharacterMemoryScope`, and the scope separates none of
//! them.
//!
//! # Why it lives on `MemoryContent` and not on `Revision`
//!
//! The retrieval side never sees a `Revision`; it reads
//! [`super::head_source::ActiveMemoryHead`], which carries `content`. Putting
//! the subject on [`super::content::MemoryContent`] is therefore what makes it
//! come back *with* the recall, and what makes a future MCP "list what is known
//! about X" reachable in one hop. The other seven v4 fields are audit data with
//! no read-path consumer, so they stay on the version layer
//! ([`super::provenance::RevisionProvenance`]).
//!
//! It inherits the immutability of the enclosing `Revision`, exactly like
//! categories: re-attributing a memory mints a new `RevisionId`.
//!
//! # ⛔ It deliberately does NOT enter `embedding_text()`
//!
//! Measured, not assumed. A 20-probe bench (`scripts/bench/subject-ref/`,
//! 28 memories / 3 scopes / 9 subjects deliberately mixed inside single scopes)
//! ran four arms — no subject, raw id, rendered display name, and a *wrong*
//! subject drawn from the same scope — against `multilingual-e5-small` and
//! `bge-small-zh-v1.5`. Both models returned `NO_EFFECT` in the production
//! (scope-filtered) reading:
//!
//! | arm | A-class hit@1 (e5 / bge) | B-class hit@1 (e5 / bge) |
//! |---|---|---|
//! | no subject | 80.0% / 80.0% | 100.0% / 100.0% |
//! | raw id | 80.0% / 80.0% | **90.0% / 90.0%** |
//! | display name | 80.0% / 80.0% | 100.0% / 100.0% |
//! | **wrong** subject | 70.0% / 70.0% | 100.0% / 100.0% |
//!
//! Attaching the *correct* subject scored identically to attaching nothing;
//! only attaching a wrong one lost a notch. And the raw-id arm — which is what
//! this field actually holds — was the only arm that *lost* ground on the
//! B class, on both models: an opaque `char_00000002` is noise to a sentence
//! embedder.
//!
//! ⇒ `SubjectRef` is a **structured column only**. Because
//! [`super::content::MemoryContent::embedding_text`] is untouched,
//! `PREPROCESSING_SCHEMA_VERSION_V2` does not move and **v4 invalidates no
//! existing vector**.
//!
//! ⚠ Bench caveat, recorded so it is not mistaken for a stronger result than it
//! is: probe wording never contained a subject display string (that would be
//! literal-overlap cheating under `leakguard2`'s SELF criterion), so the
//! "player names the subject out loud" phrasing is **untested**. The B-class
//! baseline was also already at 100.0%, leaving that column no room to rise.
//!
//! # ⚠ Foreign key vs free text
//!
//! This type is **free text, not a foreign key**, and that is a decision with a
//! live cost. Su Wan's mother, the traveler's uncle, the cat Momo, and Lu Chi's
//! master have no character card and therefore no id to point at — and they are
//! precisely the subjects a scope cannot separate. A strict `char_xxx` foreign
//! key would force exactly those rows to NULL, leaving the column empty where it
//! is needed most.
//!
//! The cost of free text is that `"苏晚的母亲"` and `"母亲"` are two different
//! values, so a future MCP "by subject" query will fragment. That is accepted
//! deliberately: free text is the **superset**, so tightening into a real
//! reference table later is an additive migration, whereas the reverse is not.
//! When the value happens to name a real character it must be exactly that
//! `CharacterId` string, so the tightening path stays open.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Why a subject reference was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubjectRefError {
    /// The value was empty or whitespace-only.
    ///
    /// "No subject" is representable as `None`; a blank string is a *broken*
    /// value pretending to be a real one, and storing it would make the two
    /// indistinguishable at the column level.
    Blank,
    /// The value contained a newline, which would break the single-line storage
    /// column and any line-oriented dump of it.
    ContainsNewline,
}

impl fmt::Display for SubjectRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SubjectRefError::Blank => write!(f, "subject reference must not be blank"),
            SubjectRefError::ContainsNewline => {
                write!(f, "subject reference must not contain a newline")
            }
        }
    }
}

impl std::error::Error for SubjectRefError {}

/// A validated reference to the subject a Memory is about.
///
/// Free text by design (see module docs). Trimmed on construction so that
/// `" 苏晚 "` and `"苏晚"` cannot become two distinct subjects through
/// whitespace alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SubjectRef(String);

impl SubjectRef {
    /// Build a subject reference, rejecting blank and multi-line values.
    pub fn new(value: impl Into<String>) -> Result<Self, SubjectRefError> {
        let raw: String = value.into();
        if raw.contains('\n') || raw.contains('\r') {
            return Err(SubjectRefError::ContainsNewline);
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SubjectRefError::Blank);
        }
        Ok(SubjectRef(trimmed.to_string()))
    }

    /// The underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Decode the storage column: `""` means "no subject", not a broken value.
    ///
    /// Rows written before v4 hold the column default `''` and decode to
    /// `None` — the truthful answer about content written before subjects
    /// existed.
    pub fn from_storage(raw: &str) -> Result<Option<Self>, SubjectRefError> {
        if raw.is_empty() {
            return Ok(None);
        }
        SubjectRef::new(raw).map(Some)
    }

    /// Encode an optional subject for the storage column.
    pub fn to_storage(this: Option<&SubjectRef>) -> String {
        this.map(|s| s.0.clone()).unwrap_or_default()
    }
}

impl fmt::Display for SubjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_and_multiline_are_rejected() {
        assert_eq!(SubjectRef::new(""), Err(SubjectRefError::Blank));
        assert_eq!(SubjectRef::new("   "), Err(SubjectRefError::Blank));
        assert_eq!(
            SubjectRef::new("苏晚\n的母亲"),
            Err(SubjectRefError::ContainsNewline)
        );
    }

    #[test]
    fn value_is_trimmed_so_whitespace_cannot_fork_a_subject() {
        let a = SubjectRef::new(" 苏晚 ").expect("valid");
        let b = SubjectRef::new("苏晚").expect("valid");
        assert_eq!(a, b);
        assert_eq!(a.as_str(), "苏晚");
    }

    #[test]
    fn cardless_subjects_are_representable() {
        // The whole reason this is free text and not a foreign key.
        for s in ["苏晚的母亲", "旅人的叔叔", "苏晚的猫墨墨", "陆迟的师父"] {
            assert!(SubjectRef::new(s).is_ok(), "{s} must be representable");
        }
    }

    #[test]
    fn empty_column_round_trips_to_none_not_to_an_error() {
        assert_eq!(SubjectRef::from_storage(""), Ok(None));
        assert_eq!(SubjectRef::to_storage(None), "");
        let s = SubjectRef::new("char_00000002").expect("valid");
        assert_eq!(SubjectRef::to_storage(Some(&s)), "char_00000002");
        assert_eq!(SubjectRef::from_storage("char_00000002"), Ok(Some(s)));
    }
}
