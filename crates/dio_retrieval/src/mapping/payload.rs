//! Pure vector-payload codec (Persistence Slice 1) -- **bytes only, no I/O**.
//!
//! One payload holds exactly **one** vector (the document embedding of one
//! authoritative Revision body) together with its minimal immutable identity in
//! a contract-bound, checksummed form. The payload never contains Memory,
//! Character, Session, provenance, active/head, timestamp, or migration state.
//!
//! The header pins `layout_version`, `contract_id`, the immutable identity
//! (`contract_id`, `revision_id`, `content_sha256`) and `dimension` / `element_type` /
//! `element_count`; the whole payload ends with a SHA-256 integrity checksum. A
//! reader therefore can never silently misinterpret bytes across a
//! contract/dimension change -- a mismatch is a typed error that forces a
//! rebuild, and an orphaned payload can be re-associated during rebuild by its
//! embedded identity and `content_sha256`.
//!
//! Canonical layout (Owner ratification R1/R2):
//!
//! ```text
//! field            encoding
//! ---------------  ----------------------------------------------------------
//! domain_tag       b"DIORAMA/EMB_PAYLOAD/v1\x00"
//! layout_version   u16 big-endian = 1
//! contract_id      u32-big-endian-len-prefixed UTF-8 (hex ContractId)
//! revision_id      u32-big-endian-len-prefixed UTF-8
//! content_sha256   32 raw bytes (SHA-256 of the Revision content_body)
//! dimension        u32 big-endian
//! element_type     u16 big-endian (F32 = 1)
//! element_count    u32 big-endian
//! vector_bytes     element_count x IEEE-754 f32, big-endian bit pattern
//! checksum         32-byte SHA-256 over ALL preceding bytes (not itself)
//! ```
//!
//! Integers are big-endian; `f32` elements are the IEEE-754 bit pattern written
//! big-endian; both `content_sha256` and the trailing checksum are 32 raw bytes.
//! This module reuses the frozen house helpers `put_str` / `put_u16` from
//! [`crate::embedding::metadata`]; it stores the full vector only and implies no
//! threshold, top-k, ceiling, ANN index, token budget, or fusion.

use sha2::{Digest, Sha256};

use crate::embedding::metadata::{put_str, put_u16};

/// Fixed domain-separation tag prefixed to every payload encoding.
pub const PAYLOAD_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_PAYLOAD/v1\x00";

/// Bump on any post-freeze layout change.
///
/// `1` = first accepted layout, where `content_sha256` hashed the Revision
/// `content_body`.
///
/// `2` = `content_sha256` hashes the **exact text that was embedded**, i.e.
/// `MemoryContent::embedding_text()` — the category anchor included. The byte
/// layout is unchanged; only the meaning of that field moved.
///
/// The version still had to change, because the field is an *integrity* check.
/// Under v1 semantics, re-categorizing a memory would produce a different vector
/// while leaving `content_sha256` identical, so the check would pass on a vector
/// that no longer matched its input — silently validating stale data. Hashing
/// the embedded text restores the invariant that the hash covers exactly what
/// the vector was computed from.
///
/// For an uncategorized memory the two definitions coincide, since an empty
/// anchor prefix is the empty string.
pub const PAYLOAD_LAYOUT_VERSION: u16 = 2;

/// Stable `element_type` code for IEEE-754 `f32` (matches the metadata code).
pub const ELEMENT_TYPE_F32: u16 = 1;

/// Length in bytes of a raw SHA-256 value (`content_sha256` and the checksum).
pub const SHA256_LEN: usize = 32;

/// A decoded, fully validated vector payload.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorPayload {
    /// The contract the vector was produced under (hex `ContractId`).
    pub contract_id: String,
    /// The immutable Revision the embedding was produced from.
    pub revision_id: String,
    /// SHA-256 of the exact text that was embedded — the assembled
    /// `MemoryContent::embedding_text()` (category anchor + body), **not** the
    /// bare `content_body`.
    ///
    /// See [`PAYLOAD_LAYOUT_VERSION`] `2` for why this changed: the hash must
    /// cover exactly the input the vector was computed from, otherwise
    /// re-categorizing changes the vector without changing the hash.
    pub content_sha256: [u8; 32],
    /// The declared dimension (equals `element_count` and `vector.len()`).
    pub dimension: u32,
    /// The finite `f32` embedding, in order.
    pub vector: Vec<f32>,
}

/// A typed reason a payload could not be encoded or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PayloadError {
    /// An element was NaN or +/-Infinity (rejected on both encode and decode).
    NonFiniteElement,
    /// Fewer bytes than the mandatory trailing checksum.
    TooShort,
    /// Trailing SHA-256 checksum did not match the body.
    ChecksumMismatch,
    /// The leading domain-separation tag was wrong.
    BadDomainTag,
    /// Unsupported `layout_version`.
    UnsupportedLayoutVersion(u16),
    /// The embedded `contract_id` did not equal the expected contract.
    ContractMismatch,
    /// The embedded `dimension` did not equal the expected dimension.
    DimensionMismatch {
        /// Dimension the caller required.
        expected: u32,
        /// Dimension found in the header.
        found: u32,
    },
    /// Unsupported `element_type` code.
    UnsupportedElementType(u16),
    /// Header `element_count` did not equal `dimension`.
    ElementCountMismatch {
        /// Declared `dimension`.
        dimension: u32,
        /// Declared `element_count`.
        element_count: u32,
    },
    /// The body ended before all declared bytes were read.
    Truncated,
    /// More bytes than the declared elements consume.
    TrailingBytes,
    /// A length-prefixed string field was not valid UTF-8.
    InvalidUtf8,
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PayloadError::NonFiniteElement => write!(f, "payload has a non-finite f32 element"),
            PayloadError::TooShort => write!(f, "payload shorter than the mandatory checksum"),
            PayloadError::ChecksumMismatch => write!(f, "payload checksum mismatch"),
            PayloadError::BadDomainTag => write!(f, "payload domain tag mismatch"),
            PayloadError::UnsupportedLayoutVersion(v) => {
                write!(f, "unsupported payload layout version {v}")
            }
            PayloadError::ContractMismatch => write!(f, "payload contract_id mismatch"),
            PayloadError::DimensionMismatch { expected, found } => {
                write!(
                    f,
                    "payload dimension mismatch: expected {expected}, found {found}"
                )
            }
            PayloadError::UnsupportedElementType(v) => {
                write!(f, "unsupported payload element type {v}")
            }
            PayloadError::ElementCountMismatch {
                dimension,
                element_count,
            } => write!(
                f,
                "payload element_count {element_count} does not match dimension {dimension}"
            ),
            PayloadError::Truncated => write!(f, "payload body truncated"),
            PayloadError::TrailingBytes => write!(f, "payload has trailing bytes after the vector"),
            PayloadError::InvalidUtf8 => write!(f, "payload string field is not valid UTF-8"),
        }
    }
}

impl std::error::Error for PayloadError {}

/// Immutable identity + content binding carried by a payload.
///
/// Grouping keeps [`encode_payload`] readable and makes the minimal external
/// identity explicit at the call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadIdentity<'a> {
    /// Hex `ContractId` the vector was produced under.
    pub contract_id: &'a str,
    /// The immutable Revision the embedding was produced from.
    pub revision_id: &'a str,
    /// SHA-256 of the exact Revision `content_body`.
    pub content_sha256: &'a [u8; 32],
}

/// Encode one vector into the canonical payload bytes, appending the trailing
/// SHA-256 integrity checksum.
///
/// Rejects a `vector` whose length disagrees with `dimension`
/// ([`PayloadError::ElementCountMismatch`]) or that contains a non-finite element
/// ([`PayloadError::NonFiniteElement`]).
pub fn encode_payload(
    identity: &PayloadIdentity<'_>,
    dimension: u32,
    vector: &[f32],
) -> Result<Vec<u8>, PayloadError> {
    if vector.len() as u64 != u64::from(dimension) {
        return Err(PayloadError::ElementCountMismatch {
            dimension,
            element_count: vector.len() as u32,
        });
    }
    if vector.iter().any(|x| !x.is_finite()) {
        return Err(PayloadError::NonFiniteElement);
    }

    let mut body = Vec::new();
    body.extend_from_slice(PAYLOAD_DOMAIN_TAG);
    put_u16(&mut body, PAYLOAD_LAYOUT_VERSION);
    put_str(&mut body, identity.contract_id);
    put_str(&mut body, identity.revision_id);
    body.extend_from_slice(identity.content_sha256);
    body.extend_from_slice(&dimension.to_be_bytes());
    put_u16(&mut body, ELEMENT_TYPE_F32);
    body.extend_from_slice(&(vector.len() as u32).to_be_bytes());
    for &x in vector {
        body.extend_from_slice(&x.to_be_bytes());
    }
    let checksum = Sha256::digest(&body);
    body.extend_from_slice(&checksum);
    Ok(body)
}

/// Decode and fully validate a canonical payload against the expected contract
/// and dimension.
///
/// The checksum is verified **first**; only a byte-intact payload is parsed.
/// Every header field is checked, so a contract/dimension/element-type/count or
/// length mismatch -- and any non-finite element -- is a typed error, never a
/// silent misread. The immutable identity and `content_sha256` are returned for
/// the caller to cross-check against the source-of-truth record.
pub fn decode_payload(
    bytes: &[u8],
    expected_contract_id: &str,
    expected_dimension: u32,
) -> Result<VectorPayload, PayloadError> {
    if bytes.len() < SHA256_LEN {
        return Err(PayloadError::TooShort);
    }
    let split = bytes.len() - SHA256_LEN;
    let (body, checksum) = bytes.split_at(split);
    if Sha256::digest(body).as_slice() != checksum {
        return Err(PayloadError::ChecksumMismatch);
    }

    let mut r = Reader::new(body);
    if r.take(PAYLOAD_DOMAIN_TAG.len())? != PAYLOAD_DOMAIN_TAG {
        return Err(PayloadError::BadDomainTag);
    }
    let layout_version = r.u16()?;
    if layout_version != PAYLOAD_LAYOUT_VERSION {
        return Err(PayloadError::UnsupportedLayoutVersion(layout_version));
    }
    let contract_id = r.utf8_str()?;
    if contract_id != expected_contract_id {
        return Err(PayloadError::ContractMismatch);
    }
    let revision_id = r.utf8_str()?;
    let mut content_sha256 = [0u8; 32];
    content_sha256.copy_from_slice(r.take(SHA256_LEN)?);
    let dimension = r.u32()?;
    if dimension != expected_dimension {
        return Err(PayloadError::DimensionMismatch {
            expected: expected_dimension,
            found: dimension,
        });
    }
    let element_type = r.u16()?;
    if element_type != ELEMENT_TYPE_F32 {
        return Err(PayloadError::UnsupportedElementType(element_type));
    }
    let element_count = r.u32()?;
    if element_count != dimension {
        return Err(PayloadError::ElementCountMismatch {
            dimension,
            element_count,
        });
    }

    let need = (element_count as usize)
        .checked_mul(4)
        .ok_or(PayloadError::Truncated)?;
    if r.remaining() < need {
        return Err(PayloadError::Truncated);
    }
    if r.remaining() > need {
        return Err(PayloadError::TrailingBytes);
    }

    let mut vector = Vec::with_capacity(element_count as usize);
    for _ in 0..element_count {
        let x = r.f32()?;
        if !x.is_finite() {
            return Err(PayloadError::NonFiniteElement);
        }
        vector.push(x);
    }
    Ok(VectorPayload {
        contract_id,
        revision_id,
        content_sha256,
        dimension,
        vector,
    })
}

/// Minimal big-endian cursor over the payload body (checksum already stripped).
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], PayloadError> {
        let end = self.pos.checked_add(n).ok_or(PayloadError::Truncated)?;
        if end > self.buf.len() {
            return Err(PayloadError::Truncated);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, PayloadError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, PayloadError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32, PayloadError> {
        let b = self.take(4)?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn utf8_str(&mut self) -> Result<String, PayloadError> {
        let len = self.u32()? as usize;
        let b = self.take(len)?;
        String::from_utf8(b.to_vec()).map_err(|_| PayloadError::InvalidUtf8)
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::metadata::hex_sha256;

    const FROZEN_CONTRACT_ID: &str =
        "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";

    // SHA-256 of "Alice promised to return the borrowed book next week."
    const CONTENT_SHA256: [u8; 32] = [
        0x2c, 0x24, 0x63, 0x44, 0x62, 0x11, 0x60, 0x43, 0xdb, 0xee, 0xb6, 0x88, 0x45, 0x08, 0x9e,
        0xec, 0x6c, 0xb3, 0xe1, 0xf2, 0x17, 0xa3, 0x86, 0x5f, 0xae, 0x18, 0x90, 0x41, 0x42, 0x44,
        0xfc, 0xd9,
    ];

    fn identity() -> PayloadIdentity<'static> {
        PayloadIdentity {
            contract_id: FROZEN_CONTRACT_ID,
            revision_id: "rev-0001",
            content_sha256: &CONTENT_SHA256,
        }
    }

    fn dim4() -> Vec<f32> {
        vec![1.0, 0.0, 0.0, 0.0]
    }

    fn encode4() -> Vec<u8> {
        encode_payload(&identity(), 4, &dim4()).unwrap()
    }

    /// Golden bytes over a small fixed vector (no model needed): any layout or
    /// endianness drift changes this digest and fails CI.
    ///
    /// ⭐ Re-pinned when `PAYLOAD_LAYOUT_VERSION` went 1 -> 2 (2026-08-26,
    /// category anchors). The encoded length is unchanged — the version is a
    /// fixed-width `u16`, so only its value differs, which is exactly what a
    /// deliberate version bump should look like. A digest that moves *without*
    /// an accompanying length change AND an accompanying version bump means the
    /// encoding drifted by accident; do not re-pin in that case.
    ///
    ///   old (layout v1): 9afcfdc76c52000614ee59c5cc61eca70cb91d7a819c64ec3502b63a03d1f6eb
    ///
    ///   old (HAREMCORE domain tag): 4e6ccd6169d0dfe9788c8883daa954dbe573c1001a7ce43e3d69093821a5044c
    ///   at 197 bytes. Here BOTH the length and the digest moved, and the length
    ///   moved by exactly the -2 predicted from the shorter tag -- so this is a
    ///   tag change, not the accidental drift warned about above.
    #[test]
    fn golden_payload_dim4() {
        let bytes = encode4();
        assert_eq!(bytes.len(), 195);
        assert_eq!(
            hex_sha256(&bytes),
            "6ed139deed11875961e931b9a836991335aaaf0b4c710b184f365f3f72522340"
        );
    }

    #[test]
    fn trailing_checksum_matches_payload_body() {
        let bytes = encode4();
        let (body, checksum) = bytes.split_at(bytes.len() - SHA256_LEN);
        assert_eq!(Sha256::digest(body).as_slice(), checksum);
    }

    #[test]
    fn payload_bytes_do_not_contain_ownership_fixtures() {
        let bytes = encode4();
        for forbidden in [
            &b"mem-0001"[..],
            &b"character-alice"[..],
            &b"current-session"[..],
            &b"origin-session"[..],
        ] {
            assert!(!bytes
                .windows(forbidden.len())
                .any(|window| window == forbidden));
        }
    }

    /// Golden bytes at the frozen dimension 384, using the exact IEEE-754 f32 bit
    /// pattern of `1/sqrt(384)` so the pin is independent of `sqrt` rounding.
    ///
    /// ⭐ Re-pinned alongside [`golden_payload_dim4`] for
    /// `PAYLOAD_LAYOUT_VERSION` 1 -> 2; see that test for the re-pinning rule.
    ///
    ///   old (layout v1): 4ff29edfb37ba51d8e99911ddba7a5438e2ca36828ad9bf1d0a02294b17c5526
    ///
    ///   old (HAREMCORE domain tag): 840c1383c39d327a8092a83b25b01379c4851af1c54238b2b356f4220856fcd9
    ///   at 1717 bytes (same -2 length delta).
    #[test]
    fn golden_payload_dim384() {
        let val = f32::from_bits(0x3d51_05ec);
        let bytes = encode_payload(&identity(), 384, &vec![val; 384]).unwrap();
        assert_eq!(bytes.len(), 1715);
        assert_eq!(
            hex_sha256(&bytes),
            "41a2fdd9d6f1c94d6dafa753ab501b03f931629d997861de7d3be2eb81513833"
        );
    }

    #[test]
    fn roundtrip_preserves_identity_and_vector() {
        let vector = vec![1.0f32, -0.5, 0.25, 0.0];
        let bytes = encode_payload(&identity(), 4, &vector).unwrap();
        let decoded = decode_payload(&bytes, FROZEN_CONTRACT_ID, 4).unwrap();
        assert_eq!(decoded.contract_id, FROZEN_CONTRACT_ID);
        assert_eq!(decoded.revision_id, "rev-0001");
        assert_eq!(decoded.content_sha256, CONTENT_SHA256);
        assert_eq!(decoded.dimension, 4);
        assert_eq!(decoded.vector, vector);
    }

    #[test]
    fn empty_vector_roundtrips() {
        let bytes = encode_payload(&identity(), 0, &[]).unwrap();
        let decoded = decode_payload(&bytes, FROZEN_CONTRACT_ID, 0).unwrap();
        assert_eq!(decoded.dimension, 0);
        assert!(decoded.vector.is_empty());
    }

    #[test]
    fn encode_rejects_length_dimension_mismatch() {
        let err = encode_payload(&identity(), 3, &dim4()).unwrap_err();
        assert_eq!(
            err,
            PayloadError::ElementCountMismatch {
                dimension: 3,
                element_count: 4
            }
        );
    }

    #[test]
    fn encode_rejects_non_finite() {
        assert_eq!(
            encode_payload(&identity(), 2, &[1.0, f32::NAN]).unwrap_err(),
            PayloadError::NonFiniteElement
        );
        assert_eq!(
            encode_payload(&identity(), 2, &[1.0, f32::INFINITY]).unwrap_err(),
            PayloadError::NonFiniteElement
        );
    }

    #[test]
    fn decode_rejects_too_short() {
        let bytes = encode4();
        assert_eq!(
            decode_payload(&bytes[..10], FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::TooShort)
        );
    }

    #[test]
    fn decode_rejects_tampered_body() {
        let mut bytes = encode4();
        bytes[30] ^= 0x01;
        assert_eq!(
            decode_payload(&bytes, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::ChecksumMismatch)
        );
    }

    #[test]
    fn decode_rejects_tampered_checksum() {
        let mut bytes = encode4();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        assert_eq!(
            decode_payload(&bytes, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::ChecksumMismatch)
        );
    }

    #[test]
    fn decode_rejects_contract_mismatch() {
        let bytes = encode4();
        assert_eq!(
            decode_payload(&bytes, "not-the-frozen-contract", 4),
            Err(PayloadError::ContractMismatch)
        );
    }

    #[test]
    fn decode_rejects_dimension_mismatch() {
        let bytes = encode4();
        assert_eq!(
            decode_payload(&bytes, FROZEN_CONTRACT_ID, 8),
            Err(PayloadError::DimensionMismatch {
                expected: 8,
                found: 4
            })
        );
    }

    /// Re-checksum a body whose domain tag was corrupted, so the failure is the
    /// tag check rather than the checksum.
    #[test]
    fn decode_rejects_bad_domain_tag() {
        let mut body = encode4();
        body.truncate(body.len() - SHA256_LEN);
        body[0] = b'X';
        let checksum = Sha256::digest(&body);
        body.extend_from_slice(&checksum);
        assert_eq!(
            decode_payload(&body, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::BadDomainTag)
        );
    }

    /// Re-checksum a body with an extra trailing vector byte to hit the
    /// trailing-bytes check (element_count still says 4).
    #[test]
    fn decode_rejects_trailing_bytes() {
        let mut body = encode4();
        body.truncate(body.len() - SHA256_LEN);
        body.push(0x00);
        let checksum = Sha256::digest(&body);
        body.extend_from_slice(&checksum);
        assert_eq!(
            decode_payload(&body, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::TrailingBytes)
        );
    }

    /// Re-checksum a body with one vector byte removed to hit the truncation
    /// check (element_count still says 4).
    #[test]
    fn decode_rejects_truncated_vector() {
        let mut body = encode4();
        body.truncate(body.len() - SHA256_LEN - 1);
        let checksum = Sha256::digest(&body);
        body.extend_from_slice(&checksum);
        assert_eq!(
            decode_payload(&body, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::Truncated)
        );
    }

    /// Re-checksum a body whose single f32 element bits are +Infinity to hit the
    /// decode-side non-finite rejection.
    #[test]
    fn decode_rejects_non_finite_element() {
        let id = PayloadIdentity {
            content_sha256: &CONTENT_SHA256,
            ..identity()
        };
        let mut body = encode_payload(&id, 1, &[0.0]).unwrap();
        body.truncate(body.len() - SHA256_LEN);
        let n = body.len();
        body[n - 4..n].copy_from_slice(&f32::INFINITY.to_be_bytes());
        let checksum = Sha256::digest(&body);
        body.extend_from_slice(&checksum);
        assert_eq!(
            decode_payload(&body, FROZEN_CONTRACT_ID, 1),
            Err(PayloadError::NonFiniteElement)
        );
    }

    /// Re-checksum a body with an unknown layout version.
    #[test]
    fn decode_rejects_unknown_layout_version() {
        let mut body = encode4();
        body.truncate(body.len() - SHA256_LEN);
        // layout_version u16 immediately follows the 25-byte domain tag.
        body[PAYLOAD_DOMAIN_TAG.len()..PAYLOAD_DOMAIN_TAG.len() + 2]
            .copy_from_slice(&99u16.to_be_bytes());
        let checksum = Sha256::digest(&body);
        body.extend_from_slice(&checksum);
        assert_eq!(
            decode_payload(&body, FROZEN_CONTRACT_ID, 4),
            Err(PayloadError::UnsupportedLayoutVersion(99))
        );
    }
}
