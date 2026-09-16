//! [`VectorKey`] -- the contract identity of one stored embedding.
//!
//! A `VectorKey` is a **32-byte logical value** (the SHA-256 of a canonical,
//! versioned, length-prefixed encoding) with a **64-character lowercase hex**
//! representation used as the persistence primary key.
//!
//! Its identity is `(revision_id, contract_id)` **only** (Owner ratification
//! R1). A stored embedding is a pure function of its content and its embedding
//! contract; the content is pinned by the immutable `RevisionId`, and the model
//! by the frozen `ContractId`. Session does not participate in the key. Future
//! Memory Migration identity semantics are outside this Slice-1 contract. Memory
//! and Character ownership and provenance remain authoritative in the existing
//! Memory/Revision store, never in the key.
//!
//! Encoding rules (same house style as [`crate::embedding::metadata`]):
//!
//! * a fixed domain-separation tag;
//! * an explicit `u16` big-endian schema version;
//! * a fixed field order (`revision_id`, then `contract_id`);
//! * every string as `u32`-big-endian-length-prefixed UTF-8;
//! * **no** memory body, **no** local path, **no** timestamp, **no** session.
//!
//! Identical inputs always yield an identical key; a change in either the
//! revision or the contract yields a different key. This module reuses the
//! frozen helpers `put_str` / `put_u16` from [`crate::embedding::metadata`]
//! rather than re-implementing the canonical encoding.

use std::fmt;

use dio_core::memory::RevisionId;
use sha2::{Digest, Sha256};

use crate::embedding::metadata::{put_str, put_u16, ContractId};

/// Fixed domain-separation tag prefixed to every `VectorKey` preimage.
pub const VECKEY_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_VECKEY/v1\x00";

/// `VectorKey` schema version. Bump on ANY encoding/field-order change.
pub const VECKEY_SCHEMA_VERSION: u16 = 1;

/// The 32-byte logical identity of one stored embedding.
///
/// The canonical text form (persistence key) is the 64-character lowercase hex
/// of these bytes; see [`VectorKey::to_hex`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VectorKey([u8; 32]);

impl VectorKey {
    /// Derive the key from its two identity components in the fixed field order
    /// `revision, contract`.
    pub fn derive(revision: &RevisionId, contract: &ContractId) -> Self {
        let mut buf = Vec::new();
        buf.extend_from_slice(VECKEY_DOMAIN_TAG);
        put_u16(&mut buf, VECKEY_SCHEMA_VERSION);
        put_str(&mut buf, revision.as_str());
        put_str(&mut buf, &contract.0);
        let digest = Sha256::digest(&buf);
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&digest);
        VectorKey(bytes)
    }

    /// Wrap 32 raw bytes as a `VectorKey` (e.g. read back from storage).
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        VectorKey(bytes)
    }

    /// The 32-byte logical value.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The 64-character lowercase hex representation (the persistence key).
    pub fn to_hex(&self) -> String {
        use fmt::Write as _;
        let mut s = String::with_capacity(64);
        for b in &self.0 {
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Parse a 64-character lowercase-hex representation back into a key.
    ///
    /// Returns `None` unless `s` is exactly 64 ASCII lowercase hex digits.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 64
            || !s
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
            let hi = (chunk[0] as char).to_digit(16)?;
            let lo = (chunk[1] as char).to_digit(16)?;
            bytes[i] = ((hi as u8) << 4) | (lo as u8);
        }
        Some(VectorKey(bytes))
    }
}

impl fmt::Debug for VectorKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VectorKey({})", self.to_hex())
    }
}

impl fmt::Display for VectorKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROZEN_CONTRACT_ID: &str =
        "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";

    fn key(revision: &str, contract: &str) -> VectorKey {
        VectorKey::derive(
            &RevisionId::new(revision),
            &ContractId(contract.to_string()),
        )
    }

    fn sample() -> VectorKey {
        key("rev-0001", FROZEN_CONTRACT_ID)
    }

    /// Golden 64-char lowercase hex over the fixed `(revision, contract)` identity:
    /// any change to the domain tag, schema version, field order, or length
    /// framing changes this string and fails CI.
    ///
    ///   old (HAREMCORE domain tag): bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de
    #[test]
    fn golden_vector_key_hex() {
        assert_eq!(
            sample().to_hex(),
            "2a76233b150bc634bf5ca583d1c2ca2268d07586ad14ea35676b49a48e82851f"
        );
    }

    #[test]
    fn derivation_is_deterministic() {
        assert_eq!(sample(), sample());
        assert_eq!(sample().to_hex().len(), 64);
    }

    #[test]
    fn hex_roundtrips_through_bytes() {
        let k = sample();
        assert_eq!(VectorKey::from_hex(&k.to_hex()), Some(k));
        assert_eq!(VectorKey::from_bytes(*k.as_bytes()), k);
    }

    #[test]
    fn from_hex_rejects_malformed() {
        assert_eq!(VectorKey::from_hex("abc"), None);
        assert_eq!(VectorKey::from_hex(&"g".repeat(64)), None);
        // uppercase is not the canonical lowercase representation
        assert_eq!(VectorKey::from_hex(&"A".repeat(64)), None);
    }

    #[test]
    fn changing_revision_changes_the_key() {
        assert_ne!(sample(), key("rev-0002", FROZEN_CONTRACT_ID));
    }

    #[test]
    fn changing_contract_changes_the_key() {
        assert_ne!(sample(), key("rev-0001", "different-contract"));
    }

    /// Length framing must prevent field-boundary collisions between the two
    /// adjacent string fields.
    #[test]
    fn length_prefix_prevents_boundary_collision() {
        // ("ab", "c...") vs ("a", "bc...") must differ.
        let a = key(
            "ab",
            "cUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUU",
        );
        let b = key(
            "a",
            "bcUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUU",
        );
        assert_ne!(a, b);
    }
}
