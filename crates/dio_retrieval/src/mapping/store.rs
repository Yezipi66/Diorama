//! The [`SemanticMappingStore`] persistence contract and its typed errors.
//!
//! Slice 1 defines only the model-independent contract. It does not implement a
//! persistence backend, ownership lookup, cursor, change log, health state,
//! generation, batch replay, or background synchronization. See the
//! [`super`](crate::mapping) module-level documentation for the full contract
//! and dependency-direction rationale.

use std::error::Error;
use std::fmt;

use dio_core::RevisionId;

use super::semantic_mapping::SemanticMapping;
use crate::embedding::metadata::ContractId;

/// Outcome of a conditional [`SemanticMappingStore::upsert_mapping_if_current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingWriteOutcome {
    /// The requested persisted state was successfully established.
    ///
    /// `Applied` describes the **resulting state**, not a physical write. When a
    /// valid record with byte-for-byte identical values already exists, the
    /// store performs no physical write and still returns `Applied`, because the
    /// requested state already holds. Stored records are immutable.
    Applied,
    /// The authoritative head expectation did not match and no write occurred.
    Stale,
}

/// A typed failure from a [`SemanticMappingStore`] operation.
///
/// The variants are deliberately minimal and programmatically distinguishable
/// (Slice 2B decisions D-B / D-C). Note what is **not** here:
///
/// * [`MappingWriteOutcome::Stale`] is a *successful* no-write outcome, not an
///   error. A stale head is an ordinary concurrent-write result.
/// * A uniqueness collision is **not** an infrastructure failure and never maps
///   to [`Self::Backend`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MappingStoreError {
    /// The referenced Revision does not exist in the authoritative store.
    ///
    /// This is kept strictly distinct from [`MappingWriteOutcome::Stale`]: a
    /// missing Revision means the caller referenced something that never
    /// existed (or was removed), whereas `Stale` means the Revision exists but
    /// is no longer the authoritative head.
    RevisionNotFound {
        /// The Revision that could not be resolved.
        revision: RevisionId,
    },
    /// A different, immutable persisted state already occupies this identity.
    ///
    /// Raised when the stored row for the same composite identity declares a
    /// different `dimension`, or when the derived [`VectorKey`] is already owned
    /// by a *different* `(RevisionId, ContractId)` pair. The existing row is
    /// always preserved.
    Conflict {
        /// Revision of the write that was rejected.
        revision: RevisionId,
        /// Contract of the write that was rejected.
        contract_id: ContractId,
    },
    /// A stored row is internally inconsistent and cannot be trusted.
    ///
    /// Examples: a non-canonical `contract_id`/`vector_key`, a content hash that
    /// is not a 32-byte BLOB, a `dimension` outside `u32`, a stored key that
    /// disagrees with `VectorKey::derive` of its own stored identity, or a
    /// stored content hash that disagrees with the authoritative immutable
    /// Revision body. Corruption is surfaced, never silently repaired.
    CorruptStoredMapping {
        /// Diagnostic detail; not a stable programmatic contract.
        reason: String,
    },
    /// The *incoming* request violates a frozen contract invariant.
    ///
    /// Examples: a supplied key that disagrees with `VectorKey::derive` of the
    /// supplied identity, an `expected_current_head` that is not the mapping's
    /// own Revision, a content hash that does not bind to the authoritative
    /// Revision body, or a Revision whose Memory relation is missing.
    InvariantViolation {
        /// Diagnostic detail; not a stable programmatic contract.
        reason: String,
    },
    /// The underlying storage backend failed; the message is diagnostic only.
    Backend(String),
}

impl fmt::Display for MappingStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RevisionNotFound { revision } => {
                write!(
                    f,
                    "semantic mapping store: unknown revision {}",
                    revision.as_str()
                )
            }
            Self::Conflict {
                revision,
                contract_id,
            } => write!(
                f,
                "semantic mapping store: conflicting immutable mapping for revision {} contract {}",
                revision.as_str(),
                contract_id.0
            ),
            Self::CorruptStoredMapping { reason } => {
                write!(
                    f,
                    "semantic mapping store: corrupt stored mapping: {reason}"
                )
            }
            Self::InvariantViolation { reason } => {
                write!(f, "semantic mapping store: invariant violation: {reason}")
            }
            Self::Backend(msg) => write!(f, "semantic mapping store backend error: {msg}"),
        }
    }
}

impl Error for MappingStoreError {}

/// The minimal persistence contract for semantic mappings.
///
/// Slice 1 defines only the model-independent contract. It does not implement a
/// persistence backend, ownership lookup, cursor, change log, health state,
/// generation, batch replay, or background synchronization.
///
/// The store is keyed by the composite `(RevisionId, ContractId)` identity.
/// Historical revisions may each have mappings under multiple Contracts. Active
/// visibility remains authoritative in the owning Memory's head; this trait
/// stores no duplicated active flag.
pub trait SemanticMappingStore {
    /// Fetch the mapping for one `(RevisionId, ContractId)` identity, if present.
    ///
    /// `contract_id` is required because the same immutable Revision may have a
    /// distinct vector artifact under each embedding Contract.
    ///
    /// An implementation **must validate the raw stored row before constructing
    /// a [`SemanticMapping`]**, in this order: canonical `ContractId`, canonical
    /// [`VectorKey`], 32-byte content hash, `u32` dimension, then compare the
    /// stored key against `VectorKey::derive(stored_revision, stored_contract)`.
    /// Any malformed field or derivation mismatch returns
    /// [`MappingStoreError::CorruptStoredMapping`].
    ///
    /// "Malformed" includes a field whose *stored type* is not the one the
    /// contract requires (for example a numeric value where canonical text is
    /// expected). Such a value is untrustworthy persisted state, so it is
    /// [`MappingStoreError::CorruptStoredMapping`] and never
    /// [`MappingStoreError::Backend`], which is reserved for infrastructure
    /// failures such as connection or I/O errors.
    ///
    /// This ordering is mandatory because [`SemanticMapping::new`] derives the
    /// key internally: constructing first would silently "repair" a corrupt
    /// stored key and hide the corruption. A corrupt existing row must never be
    /// reported as `Ok(None)`.
    fn get_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<Option<SemanticMapping>, MappingStoreError>;

    /// Delete one `(RevisionId, ContractId)` mapping.
    ///
    /// Deleting an absent mapping is idempotent and succeeds. Mappings for the
    /// same Revision under other Contracts are not removed.
    fn delete_mapping(
        &self,
        revision: &RevisionId,
        contract_id: &ContractId,
    ) -> Result<(), MappingStoreError>;

    /// Conditionally create a mapping against the authoritative head.
    ///
    /// An implementation must resolve the authority chain
    /// `RevisionId -> owning Memory -> that Memory's active head`, and perform
    /// every authority read *and* the write decision inside **one** atomic unit
    /// that serializes concurrent writers, so that no authority fact can change
    /// between being read and being acted upon. The semantic mapping does not
    /// duplicate Memory or ownership fields for this lookup.
    ///
    /// # Head semantics
    ///
    /// - `Some(expected_head)`: the frozen invariant is
    ///   `expected_head == mapping.revision()` **and**
    ///   `memories.head == expected_head`. A mismatch of the first is an
    ///   [`MappingStoreError::InvariantViolation`]; a mismatch of the second is
    ///   [`MappingWriteOutcome::Stale`] with no write.
    /// - `None`: historical rebuild/backfill. This removes **only** the
    ///   head-equality requirement. Revision existence, the Memory relation,
    ///   content-hash binding, identity, and conflict validation all still apply.
    ///
    /// # Immutable existing-row policy
    ///
    /// Stored rows are immutable: once written, a record for a given composite
    /// identity is never rewritten in place, replaced, or deleted-and-reinserted
    /// by this operation. An implementation must reach
    /// [`MappingWriteOutcome::Applied`] for an already-identical record without
    /// performing any physical write.
    ///
    /// | Situation | Result |
    /// |---|---|
    /// | no record, key unowned | create it, [`MappingWriteOutcome::Applied`] |
    /// | valid identical record | no physical write, [`MappingWriteOutcome::Applied`] |
    /// | stored `dimension` differs | [`MappingStoreError::Conflict`] |
    /// | stored field has the wrong storage type | [`MappingStoreError::CorruptStoredMapping`] |
    /// | key owned by another composite identity | [`MappingStoreError::Conflict`] |
    /// | stored hash differs from authoritative body | [`MappingStoreError::CorruptStoredMapping`] |
    /// | stored canonical field malformed | [`MappingStoreError::CorruptStoredMapping`] |
    /// | stored key differs from derivation | [`MappingStoreError::CorruptStoredMapping`] |
    /// | incoming hash differs from authoritative body | [`MappingStoreError::InvariantViolation`] |
    /// | incoming key differs from derivation | [`MappingStoreError::InvariantViolation`] |
    ///
    /// Because Revision content is immutable and the incoming content binding is
    /// validated *before* existing-row classification, a valid stored row and a
    /// valid incoming mapping cannot legitimately disagree on `content_sha256`;
    /// such a disagreement is stored corruption, never a business conflict.
    fn upsert_mapping_if_current(
        &self,
        mapping: &SemanticMapping,
        expected_current_head: Option<&RevisionId>,
    ) -> Result<MappingWriteOutcome, MappingStoreError>;
}
