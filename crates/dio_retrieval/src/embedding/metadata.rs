//! Embedding metadata, versioned config descriptor, and stable fingerprints
//! (B6c2-α §3, O-3, authorization C-2).
//!
//! Identity is **content-based**, never path-based. Two backends are
//! contract-compatible iff their [`EmbeddingMetadata::contract_key`] tuples are
//! equal; B6c2-β's persistent index records this tuple and must rebuild on any
//! difference.
//!
//! ## Canonical encoding (C-2)
//!
//! [`EmbeddingConfigDescriptorV1`] serializes to a **versioned, fixed-field-order,
//! length-prefixed binary** form via [`EmbeddingConfigDescriptorV1::canonical_bytes`]:
//!
//! - begins with a fixed domain-separation tag [`CONFIG_DOMAIN_TAG`];
//! - includes the descriptor schema version;
//! - strings: UTF-8 with a fixed-width `u32` **big-endian** length prefix;
//! - enums: explicit, documented stable `u16` values (never Rust discriminants);
//! - `Option`: a single presence byte (`0`/`1`) then the value if present;
//! - `bool`: `0`/`1`;
//! - all integers: **big-endian**;
//! - no JSON, no unordered map, no `Debug`, no platform layout, no path.
//!
//! [`ConfigId`] is the **SHA-256** of those canonical bytes. Any future encoding
//! change requires a **new descriptor schema version**.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use dio_core::memory::MemoryContent;

/// Fixed domain-separation tag prefixed to every canonical descriptor encoding.
pub const CONFIG_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_CFG/v1\x00";

/// Current descriptor schema version. Bump on ANY encoding/field change (C-2).
pub const DESCRIPTOR_SCHEMA_VERSION: u16 = 1;

/// Which concrete backend produced an embedding.
///
/// Stable encoded values are documented and never rely on Rust discriminants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// Deterministic dev/CI test double. **Never** a semantic claim (JI-8).
    Stub,
    /// ONNX Runtime backend (spike candidate; feature `semantic-onnx`).
    Onnx,
    /// Candle backend (alternative spike candidate).
    Candle,
}

// `BackendKind` deliberately has **no** stable wire code. The reserved-for-a-
// future-beta-contract code was removed when the beta contract
// ([`super::contract_v2`]) decided that a backend *name* must never enter
// identity: two implementations that satisfy the same registered
// `OutputCompatibilityProfile` may intentionally share one identity. Leaving a
// dead `code()` behind would have been misinformation about a decision that has
// since been made in the opposite direction. `BackendKind` remains a diagnostic
// label carried in `EmbeddingMetadata` and in contract provenance.

/// Token pooling strategy (output-affecting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pooling {
    Mean,
    Cls,
    LastToken,
}

impl Pooling {
    pub(crate) fn code(self) -> u16 {
        match self {
            Pooling::Mean => 1,
            Pooling::Cls => 2,
            Pooling::LastToken => 3,
        }
    }
}

/// Output vector normalization (output-affecting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Normalization {
    None,
    L2,
}

impl Normalization {
    pub(crate) fn code(self) -> u16 {
        match self {
            Normalization::None => 0,
            Normalization::L2 => 1,
        }
    }
}

/// Model-native maximum sequence handling (recorded honestly as model behavior,
/// **not** a Diorama product limit — but never hidden; §3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaxSequencePolicy {
    /// Whatever the model/tokenizer natively enforces (recorded as model behavior).
    ModelNative,
    /// A fixed maximum token count the backend applies.
    Fixed(u32),
}

/// Truncation behavior when input exceeds the model's sequence limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TruncationBehavior {
    None,
    ModelDefault,
    RightTruncate,
}

impl TruncationBehavior {
    pub(crate) fn code(self) -> u16 {
        match self {
            TruncationBehavior::None => 0,
            TruncationBehavior::ModelDefault => 1,
            TruncationBehavior::RightTruncate => 2,
        }
    }
}

/// Padding behavior, encoded only because it can be output-affecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaddingBehavior {
    None,
    FixedLength,
    LongestInBatch,
}

impl PaddingBehavior {
    pub(crate) fn code(self) -> u16 {
        match self {
            PaddingBehavior::None => 0,
            PaddingBehavior::FixedLength => 1,
            PaddingBehavior::LongestInBatch => 2,
        }
    }
}

/// Output element type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputElement {
    F32,
}

impl OutputElement {
    pub(crate) fn code(self) -> u16 {
        match self {
            OutputElement::F32 => 1,
        }
    }
}

/// The versioned descriptor of **every output-affecting setting** (C-2).
///
/// Field set and order are fixed; changing either requires bumping
/// [`DESCRIPTOR_SCHEMA_VERSION`]. `backend_options` is canonicalized by sorting
/// on key before encoding, so caller ordering never affects [`ConfigId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingConfigDescriptorV1 {
    pub pooling: Pooling,
    pub normalization: Normalization,
    pub query_prefix: String,
    pub document_prefix: String,
    pub tokenizer_id: String,
    pub tokenizer_revision: String,
    pub tokenizer_artifact_id: String,
    pub max_sequence: MaxSequencePolicy,
    pub truncation: TruncationBehavior,
    pub padding: PaddingBehavior,
    pub output_element: OutputElement,
    /// Backend-specific output-affecting options, canonicalized by sorted key.
    pub backend_options: Vec<(String, String)>,
}

/// Append a `u32` big-endian length prefix + UTF-8 bytes for `s`.
pub(crate) fn put_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

/// Append a stable `u16` big-endian enum code.
pub(crate) fn put_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

impl EmbeddingConfigDescriptorV1 {
    /// The canonical, versioned, length-prefixed binary encoding (C-2).
    ///
    /// Deterministic and platform-independent: fixed field order, big-endian
    /// integers, explicit enum codes, sorted `backend_options`. This is the exact
    /// byte string hashed into [`ConfigId`].
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(CONFIG_DOMAIN_TAG);
        put_u16(&mut buf, DESCRIPTOR_SCHEMA_VERSION);

        put_u16(&mut buf, self.pooling.code());
        put_u16(&mut buf, self.normalization.code());
        put_str(&mut buf, &self.query_prefix);
        put_str(&mut buf, &self.document_prefix);
        put_str(&mut buf, &self.tokenizer_id);
        put_str(&mut buf, &self.tokenizer_revision);
        put_str(&mut buf, &self.tokenizer_artifact_id);

        // max_sequence: presence-style tag then optional u32.
        match self.max_sequence {
            MaxSequencePolicy::ModelNative => put_u16(&mut buf, 0),
            MaxSequencePolicy::Fixed(n) => {
                put_u16(&mut buf, 1);
                buf.extend_from_slice(&n.to_be_bytes());
            }
        }

        put_u16(&mut buf, self.truncation.code());
        put_u16(&mut buf, self.padding.code());
        put_u16(&mut buf, self.output_element.code());

        // backend_options: canonicalize by sorted (key, value); u32 count prefix.
        let mut opts = self.backend_options.clone();
        opts.sort();
        buf.extend_from_slice(&(opts.len() as u32).to_be_bytes());
        for (k, v) in &opts {
            put_str(&mut buf, k);
            put_str(&mut buf, v);
        }

        buf
    }

    /// The SHA-256 [`ConfigId`] over [`Self::canonical_bytes`].
    pub fn config_id(&self) -> ConfigId {
        ConfigId(hex_sha256(&self.canonical_bytes()))
    }
}

/// A stable configuration fingerprint: hex SHA-256 of the canonical descriptor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfigId(pub String);

/// A stable content fingerprint over all output-affecting artifact files
/// (weights + tokenizer/config), combined by sorted logical name (§3.4).
///
/// Path is only *how* the files are located; the per-file content hashes are the
/// identity. Never a filesystem path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArtifactFingerprint(pub String);

impl ArtifactFingerprint {
    /// Combine `(logical_name, content_sha256_hex)` pairs into one stable
    /// fingerprint, sorted by logical name so file discovery order is irrelevant.
    ///
    /// `logical_name` is a content-role label (e.g. `"model.onnx"`,
    /// `"tokenizer.json"`), **not** an absolute path.
    pub fn from_files(files: &[(String, String)]) -> Self {
        let mut sorted = files.to_vec();
        sorted.sort();
        let mut buf = Vec::new();
        buf.extend_from_slice(b"DIORAMA/EMB_ARTIFACT/v1\x00");
        buf.extend_from_slice(&(sorted.len() as u32).to_be_bytes());
        for (name, hash) in &sorted {
            put_str(&mut buf, name);
            put_str(&mut buf, hash);
        }
        ArtifactFingerprint(hex_sha256(&buf))
    }
}

/// Machine-checkable identity + configuration of an embedding backend (O-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingMetadata {
    pub backend_kind: BackendKind,
    pub model_id: String,
    pub model_revision: String,
    pub artifact_fingerprint: ArtifactFingerprint,
    pub config: EmbeddingConfigDescriptorV1,
    pub config_id: ConfigId,
    pub dimension: u32,
}

/// The identity tuple two backends compare for contract compatibility.
///
/// Deliberately excludes `backend_kind` and the full `config` struct: identity
/// is `(model_id, model_revision, artifact_fingerprint, config_id, dimension)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContractKey {
    pub model_id: String,
    pub model_revision: String,
    pub artifact_fingerprint: ArtifactFingerprint,
    pub config_id: ConfigId,
    pub dimension: u32,
}

/// Fixed domain-separation tag for the canonical [`ContractId`] encoding (Part D).
pub const CONTRACT_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_CONTRACT/v1\x00";

/// [`ContractId`] schema version for the **v1** encoding.
///
/// Frozen at `1`. The current schema version is
/// [`super::contract_v2::CONTRACT_SCHEMA_VERSION_V2`]; this constant is retained
/// only so the historical v1 freeze tests keep pinning the original bytes. New
/// production identities are derived from
/// [`super::contract_v2::EffectiveEmbeddingContractV2`].
pub const CONTRACT_SCHEMA_VERSION: u16 = 1;

/// A single stable scalar identifier for an entire [`ContractKey`].
///
/// Persistence (`semantic_mapping`, vector payloads) references this one scalar
/// instead of the five-field tuple. It is the **SHA-256** of the canonical
/// [`ContractKey`] bytes; any encoding change bumps [`CONTRACT_SCHEMA_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContractId(pub String);

impl ContractKey {
    /// Canonical, versioned, length-prefixed bytes of this contract identity.
    ///
    /// Same house encoding as [`EmbeddingConfigDescriptorV1::canonical_bytes`]:
    /// fixed domain tag, big-endian ints, `u32`-length-prefixed UTF-8 strings.
    /// The two fingerprint fields are already hex SHA-256 strings.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(CONTRACT_DOMAIN_TAG);
        put_u16(&mut buf, CONTRACT_SCHEMA_VERSION);
        put_str(&mut buf, &self.model_id);
        put_str(&mut buf, &self.model_revision);
        put_str(&mut buf, &self.artifact_fingerprint.0);
        put_str(&mut buf, &self.config_id.0);
        buf.extend_from_slice(&self.dimension.to_be_bytes());
        buf
    }

    /// The stable [`ContractId`] scalar (SHA-256 over [`Self::canonical_bytes`]).
    pub fn contract_id(&self) -> ContractId {
        ContractId(hex_sha256(&self.canonical_bytes()))
    }
}

impl EmbeddingMetadata {
    /// Assemble metadata, deriving `config_id` from `config` (C-2). This is the
    /// only supported constructor so `config_id` can never drift from `config`.
    pub fn new(
        backend_kind: BackendKind,
        model_id: impl Into<String>,
        model_revision: impl Into<String>,
        artifact_fingerprint: ArtifactFingerprint,
        config: EmbeddingConfigDescriptorV1,
        dimension: u32,
    ) -> Self {
        let config_id = config.config_id();
        Self {
            backend_kind,
            model_id: model_id.into(),
            model_revision: model_revision.into(),
            artifact_fingerprint,
            config,
            config_id,
            dimension,
        }
    }

    /// The contract identity tuple (path-free, content-based).
    pub fn contract_key(&self) -> ContractKey {
        ContractKey {
            model_id: self.model_id.clone(),
            model_revision: self.model_revision.clone(),
            artifact_fingerprint: self.artifact_fingerprint.clone(),
            config_id: self.config_id.clone(),
            dimension: self.dimension,
        }
    }

    /// Whether this backend satisfies a required contract (β index reuse gate).
    pub fn is_compatible_with(&self, required: &ContractKey) -> bool {
        &self.contract_key() == required
    }

    /// Convenience: the stable [`ContractId`] scalar of this backend's contract.
    pub fn contract_id(&self) -> ContractId {
        self.contract_key().contract_id()
    }
}

/// Hex SHA-256 of `bytes`.
pub fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Hex SHA-256 of a `MemoryContent` body — convenience for fingerprinting
/// document text in developer tooling (never model-visible).
pub fn content_body_sha256(content: &MemoryContent) -> String {
    hex_sha256(content.body.as_bytes())
}

#[cfg(test)]
mod freeze_tests {
    //! B6c2-β contract-freeze guards: pin the frozen fingerprints in CI so any
    //! change to the canonical encoding or the frozen inputs fails the build.
    use super::*;

    ///   old (HAREMCORE domain tag): aa523705556811ad95adc956fa18fc0f5e60d725ee3a3f1a1aa101a9d5e83dec
    #[test]
    fn frozen_artifact_fingerprint_matches() {
        let af = ArtifactFingerprint::from_files(&[
            (
                "model.onnx".to_string(),
                "ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665".to_string(),
            ),
            (
                "tokenizer.json".to_string(),
                "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39".to_string(),
            ),
            (
                "config.json".to_string(),
                "bbb7c1333fc4b3e27fbc9cd5d2070aabcc1d4dfb99917c3633e772f97545a6b6".to_string(),
            ),
        ]);
        assert_eq!(
            af.0,
            "cf363d311480c1423ab6a3b94e6f3a7b9ea997e881393f285dd4af8b3f61c376"
        );
    }

    ///   old (HAREMCORE domain tag): d3d6c8ee12b7e7dbf0c1ff842c79c19cf834df7807779d4a0a1ba3465294e5b9
    #[test]
    fn frozen_config_id_matches() {
        let cfg = EmbeddingConfigDescriptorV1 {
            pooling: Pooling::Mean,
            normalization: Normalization::L2,
            query_prefix: "query: ".to_string(),
            document_prefix: "passage: ".to_string(),
            tokenizer_id: "intfloat/multilingual-e5-small".to_string(),
            tokenizer_revision: "614241f622f53c4eeff9890bdc4f31cfecc418b3".to_string(),
            tokenizer_artifact_id: "tokenizer.json".to_string(),
            max_sequence: MaxSequencePolicy::Fixed(512),
            truncation: TruncationBehavior::ModelDefault,
            padding: PaddingBehavior::LongestInBatch,
            output_element: OutputElement::F32,
            backend_options: Vec::new(),
        };
        assert_eq!(
            cfg.config_id().0,
            "b970e3e38cfd58a1842434924862a98cd938d4c269a1cb25b790c467bf104008"
        );
    }

    ///   old (HAREMCORE domain tag): c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417
    #[test]
    fn frozen_contract_id_matches() {
        let key = ContractKey {
            model_id: "intfloat/multilingual-e5-small".to_string(),
            model_revision: "614241f622f53c4eeff9890bdc4f31cfecc418b3".to_string(),
            artifact_fingerprint: ArtifactFingerprint(
                "aa523705556811ad95adc956fa18fc0f5e60d725ee3a3f1a1aa101a9d5e83dec".to_string(),
            ),
            config_id: ConfigId(
                "d3d6c8ee12b7e7dbf0c1ff842c79c19cf834df7807779d4a0a1ba3465294e5b9".to_string(),
            ),
            dimension: 384,
        };
        assert_eq!(
            key.contract_id().0,
            "fdac88d7be1c34da4fa55c2cd8ef446a4cc387eec1d027d6b9f1f7abce337a30"
        );
    }
}
