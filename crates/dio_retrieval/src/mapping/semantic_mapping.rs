//! The [`SemanticMapping`] record and the [`content_sha256`] binding helper.
//!
//! A semantic mapping describes exactly one immutable Revision under one
//! embedding Contract mapped to one vector artifact. Its [`VectorKey`] is
//! derived from `(revision_id, contract_id)` only. See the
//! [`super`](crate::mapping) module-level documentation for the full contract
//! and dependency-direction rationale.

use dio_core::RevisionId;
use sha2::{Digest, Sha256};

use crate::embedding::metadata::ContractId;
use crate::mapping::vector_key::VectorKey;

use super::payload::PayloadIdentity;

/// SHA-256 of the **assembled document text** a vector was produced from.
///
/// This binds a stored vector to the exact input it embeds. Callers must pass
/// `MemoryContent::embedding_text()` — the category anchor plus the body — not
/// the bare `content_body`.
///
/// # Why not `content_body` (payload layout v1 semantics)
///
/// The hash exists to detect a vector that no longer matches its input. Hashing
/// only the body would break that guarantee the moment anchors exist:
/// re-categorizing a memory changes the embedded text and therefore the vector,
/// while leaving the body — and thus the old hash — untouched. The integrity
/// check would then pass on a stale vector, which is worse than no check.
///
/// For an uncategorized memory both definitions agree, because an empty anchor
/// prefix is the empty string.
///
/// The backend's own internal `query_prefix` / `document_prefix` remain outside
/// this hash: they belong to the *contract*, and the contract is already part of
/// `VectorKey` identity.
pub fn content_sha256(embedding_text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(embedding_text.as_bytes()));
    out
}

/// The persisted semantic mapping for one Revision under one embedding Contract.
///
/// The record contains only the derived vector key, Revision identity, Contract
/// identity, content binding, and vector dimension. Ownership, provenance,
/// migration state, active state, vector bytes, body text, local paths, and
/// timestamps remain outside this contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticMapping {
    /// Derived composite identity for `(revision, contract_id)`.
    key: VectorKey,
    /// Immutable Revision whose content was embedded.
    revision: RevisionId,
    /// Embedding Contract used to produce the vector artifact.
    contract_id: ContractId,
    /// SHA-256 binding to the exact Revision `content_body`.
    content_sha256: [u8; 32],
    /// Declared vector dimension, which must match the payload.
    dimension: u32,
}

impl SemanticMapping {
    /// Construct a mapping and derive its [`VectorKey`] from `(revision, contract)`.
    ///
    /// Deriving the key internally prevents it from drifting from the two fields
    /// that define its composite identity.
    pub fn new(
        revision: RevisionId,
        contract_id: ContractId,
        content_sha256: [u8; 32],
        dimension: u32,
    ) -> Self {
        let key = VectorKey::derive(&revision, &contract_id);
        Self {
            key,
            revision,
            contract_id,
            content_sha256,
            dimension,
        }
    }

    /// The derived `(RevisionId, ContractId)` vector identity.
    pub fn key(&self) -> &VectorKey {
        &self.key
    }

    /// The immutable Revision represented by this mapping.
    pub fn revision(&self) -> &RevisionId {
        &self.revision
    }

    /// The embedding Contract represented by this mapping.
    pub fn contract_id(&self) -> &ContractId {
        &self.contract_id
    }

    /// SHA-256 of the exact Revision `content_body`.
    pub fn content_sha256(&self) -> &[u8; 32] {
        &self.content_sha256
    }

    /// The declared vector dimension for this mapping.
    pub fn dimension(&self) -> u32 {
        self.dimension
    }

    /// The minimal immutable identity carried by the external payload.
    pub fn payload_identity(&self) -> PayloadIdentity<'_> {
        PayloadIdentity {
            contract_id: &self.contract_id.0,
            revision_id: self.revision.as_str(),
            content_sha256: &self.content_sha256,
        }
    }
}
