//! A per-session card instance: one session's full working copy of a character
//! card, decoupled from the global revision chain.
//!
//! The chain ([`crate::card_revision`]) is the character's one shared history;
//! an instance is what a single session is actually talking to. Two sessions
//! with the same character can hold different instances, and an instance can
//! move while the chain stands still — which is why the version label is
//! *derived* here rather than stored beside the content, where the two could
//! disagree.

use serde::{Deserialize, Serialize};

use crate::card_field::card_content_hash;
use crate::card_revision::CardRevision;
use crate::character_card::CharacterCard;

/// One session's snapshot of a character card.
///
/// Only `PartialEq` is derived, not `Eq`: [`CharacterCard`] is not `Eq` (its
/// extensions may hold a `serde_json::Value`).
///
/// `base_version` is a claim about provenance, not about content: it names the
/// chain version this instance was taken from or last rebased onto. The content
/// can move after that without the base moving, and the gap between the two is
/// exactly what [`Self::tag`] reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardInstance {
    /// The chain version this instance was taken from / rebased onto.
    pub base_version: u64,
    /// The full card as this session holds it.
    pub card: CharacterCard,
    /// Content hash of [`Self::card`].
    ///
    /// Computed at construction and recomputed on every card replacement, so
    /// "does this instance still match its base version" is a hash comparison
    /// rather than a field-by-field diff. A reader loading a stored instance
    /// recomputes it from the card instead of trusting a stored copy that could
    /// disagree with the content it claims to describe.
    pub content_hash: String,
}

impl CardInstance {
    /// Take a snapshot of `card` against chain version `base_version`.
    #[must_use]
    pub fn new(base_version: u64, card: CharacterCard) -> Self {
        let content_hash = card_content_hash(&card);
        Self {
            base_version,
            card,
            content_hash,
        }
    }

    /// The derived version label, given the chain revision recorded at
    /// [`Self::base_version`].
    ///
    /// Pure: the answer is a comparison of two hashes, with no store and no
    /// kernel in the picture. Content equal to the recorded base reads as that
    /// version; content that differs — or a base version with no recorded
    /// revision at all — reads as [`InstanceTag::Detached`]. A missing revision
    /// is detached rather than an error because the honest answer to "which
    /// version is this" is "none that the chain can vouch for", and inventing a
    /// version number for content nobody recorded would be the one lie this
    /// label exists to prevent.
    #[must_use]
    pub fn tag(&self, recorded: Option<&CardRevision>) -> InstanceTag {
        match recorded {
            Some(rev) if rev.content_hash == self.content_hash => {
                InstanceTag::Version(self.base_version)
            }
            _ => InstanceTag::Detached,
        }
    }
}

/// What an instance's content says about its version, derived rather than
/// stored — see [`CardInstance::tag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceTag {
    /// The content still matches the recorded revision at the base version.
    Version(u64),
    /// The content has moved off its base, or the base was never recorded.
    Detached,
}
