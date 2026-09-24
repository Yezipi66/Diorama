//! Persistent semantic mapping -- **contract & codec foundation** (Slice 1).
//!
//! This module defines the candidate first accepted v1 identity and payload
//! contracts that later persistence work may build on. It performs no persistence
//! itself: there is no SQLite, filesystem, migration, background work, or
//! retrieval policy.
//!
//! A semantic mapping describes exactly one immutable Revision under one
//! embedding Contract mapped to one vector artifact. [`VectorKey`] is derived
//! from `(revision_id, contract_id)` only. Session does not participate in that
//! identity; future Memory Migration identity semantics are outside Slice 1.
//!
//! Memory ownership, Character ownership, provenance, and active-head truth stay
//! authoritative in the existing Memory/Revision store. They are not duplicated
//! in [`SemanticMapping`] or the external [`payload`]. `memories.head` remains
//! the source of truth for the active Revision.
//!
//! Dependency direction: this lives in `dio_retrieval`, which depends only
//! on `dio_core` (+ `sha2`). The [`SemanticMappingStore`] trait is defined
//! here without a normal dependency on `dio_store`.
//!
//! The SQLite implementation of this contract lives in `dio_store`
//! (B6c2-beta Persistence Slice 2B), so the approved production edge is
//! `dio_store -> dio_retrieval -> dio_core`. This crate keeps
//! only a *dev*-dependency back onto `dio_store` for contract-level
//! integration tests. There is no `persistence` feature, adapter newtype, or
//! SQLite type anywhere in this module.

pub mod payload;
pub mod payload_store;
pub mod semantic_mapping;
pub mod store;
pub mod vector_key;

pub use payload::{
    decode_payload, encode_payload, PayloadError, PayloadIdentity, VectorPayload, ELEMENT_TYPE_F32,
    PAYLOAD_DOMAIN_TAG, PAYLOAD_LAYOUT_VERSION, SHA256_LEN,
};
pub use payload_store::{
    shard_components, user_facing_publish_message, PayloadPublishOutcome, PayloadStoreError,
    VectorPayloadStore, USER_MESSAGE_CACHE_CLEANUP, USER_MESSAGE_INCOMPLETE_SAVE,
};
pub use semantic_mapping::{content_sha256, SemanticMapping};
pub use store::{MappingStoreError, MappingWriteOutcome, SemanticMappingStore};
pub use vector_key::{VectorKey, VECKEY_DOMAIN_TAG, VECKEY_SCHEMA_VERSION};
