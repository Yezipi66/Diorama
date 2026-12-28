//! Diorama persistence backend (B6b).
//!
//! This crate implements the authoritative
//! [`dio_core::memory::CharacterMemoryRepository`] contract on a local,
//! embedded **SQLite** store, behavior-equivalent to the pure
//! [`dio_core::memory::InMemoryCharacterMemoryRepository`]. It keeps the
//! heavy `rusqlite`/`r2d2` dependencies out of the pure-domain core crate.
//!
//! ## Scope (B6b decisions)
//!
//! - **D1 synchronous.** The repository is fully synchronous; asynchrony belongs
//!   to the product-layer background runner, not to this trait. Genuine backend
//!   failures surface as [`dio_core::memory::MemoryError::Backend`] so a
//!   write **failure** is reported honestly rather than hidden.
//! - **D2 one DB per profile/workspace.** Isolation namespace is the composite
//!   `(SessionId, CharacterId)` ([`dio_core::memory::CharacterMemoryScope`]).
//!   The same character in different Sessions is never shared; a new Session
//!   inherits nothing. Character Memory **only** — no universal `owner_kind`
//!   table, no `Scene_memory`.
//! - **D3 domain-generated ids** persisted via a monotonic counter table (unique
//!   across restarts, no read-max-first over data rows).
//! - **D4 `PRAGMA user_version`** migrations. The supported paths are exactly
//!   `0 -> 2`, `1 -> 2`, and `2 -> 2` (no-op); [`SCHEMA_VERSION`] is `2`. An
//!   empty database is **not** migrated stepwise through `1`: it applies the v1
//!   and v2 stages inside one transaction and is stamped `2` only after both
//!   succeed, so `1` is never observable as a committed state of a fresh
//!   database. An existing v1 database applies only the additive v2 stage, which
//!   introduces the `semantic_mappings` table and leaves every v1 table
//!   untouched. Any other version — including any version above
//!   [`SCHEMA_VERSION`] — is rejected rather than opened; there is no downgrade
//!   and no legacy support. Slice 2B adds no migration and does not change
//!   [`SCHEMA_VERSION`].
//! - **D5 bundled SQLite.**
//! - **D6 structured columns** for identity/content/status; nested collections
//!   and complete idempotency replay evidence stored as canonical JSON. Bodies
//!   are stored **verbatim** (never parsed, scored, or sanitized).
//! - **D7 `r2d2` connection pool**; every connection configures `foreign_keys`,
//!   WAL, `busy_timeout`, and `synchronous`.
//! - **D8 `backup_to`** via the SQLite online-backup API.
//! - **D9 append-only** change log (no truncation/compaction/GC).
//! - **D10 caller-supplied DB path.**
//!
//! ## B6c2-beta Persistence Slice 2B
//!
//! This crate additionally implements
//! [`dio_retrieval::mapping::SemanticMappingStore`] on
//! [`SqliteCharacterMemoryRepository`], backed by the additive v2
//! `semantic_mappings` table. That makes the production dependency edge
//! `dio_store -> dio_retrieval -> dio_core`;
//! `dio_retrieval` retains only a *dev*-dependency back onto this crate.
//!
//! Mapping rows are **immutable**: the implementation never emits
//! `ON CONFLICT DO UPDATE`, `INSERT OR REPLACE`, or a forced no-op `UPDATE`, and
//! it never classifies a uniqueness collision by parsing SQLite error text.
//!
//! **Feature note (R-1).** This crate enables no `dio_retrieval` feature.
//! If another target in the same resolved graph enables
//! `dio_retrieval/semantic-onnx`, Cargo feature unification builds the
//! shared `dio_retrieval` package with that feature, bringing
//! `ort`/`tokenizers` into the overall build graph. This crate uses no ONNX API.
//!
//! Out of scope (unchanged from the B6b decisions): vectors/retrieval (B6c),
//! `Scene_memory`, migration execution, branch/hot-start copying, background
//! runner scheduling, Recorder/gate logic, frontend rendering, remote DBs.

//! ## Slice 2C -- external vector payload storage
//!
//! [`payload`] adds the filesystem side of semantic persistence. SQLite stays
//! authoritative for Memory/Revision state and for semantic mapping metadata;
//! only the vector bytes move out, into one content-addressed file per
//! `VectorKey` under a companion directory derived from the resolved database
//! path.
//!
//! This module is deliberately **backend-neutral**: it names no embedding
//! engine, model, or execution provider, and it treats `ContractId` as an
//! opaque canonical hex string. Replacing the embedding model changes the
//! `ContractId`, which changes the `VectorKey`, which changes the storage path
//! -- so old and new derived data coexist with no schema change and no rewrite
//! here. A guard test enforces the neutrality.

pub mod map_path;
pub mod payload;
pub mod sqlite;

pub use payload::{
    DeletionOutcome, FilesystemVectorPayloadStore, PublishError, PublishOutcome, BINDING_FILE,
    CONFLICT_DIR, PAYLOAD_ROOT_SUFFIX, STAGING_DIR,
};
pub use sqlite::{
    diagnose, CastRemoval, Chapter, ChapterLevel, ChapterLine, ChapterMemoryLink,
    ChapterMemoryMode, FailureKind, HistoryPage, JournalEntry, RetractPolicy, RetractReport,
    SqliteCharacterMemoryRepository, StateActor, StateSource, StoreError, SCHEMA_VERSION,
};
pub use sqlite::{is_write_refused, WriteRefused, WRITE_REFUSED};
