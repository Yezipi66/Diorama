//! HaremCore persistence backend (B6b).
//!
//! This crate implements the authoritative
//! [`haremcore_core::memory::CharacterMemoryRepository`] contract on a local,
//! embedded **SQLite** store, behavior-equivalent to the pure
//! [`haremcore_core::memory::InMemoryCharacterMemoryRepository`]. It keeps the
//! heavy `rusqlite`/`r2d2` dependencies out of the pure-domain core crate.
//!
//! ## Scope (B6b decisions)
//!
//! - **D1 synchronous.** The repository is fully synchronous; asynchrony belongs
//!   to the product-layer background runner, not to this trait. Genuine backend
//!   failures surface as [`haremcore_core::memory::MemoryError::Backend`] so a
//!   write **failure** is reported honestly rather than hidden.
//! - **D2 one DB per profile/workspace.** Isolation namespace is the composite
//!   `(SessionId, CharacterId)` ([`haremcore_core::memory::CharacterMemoryScope`]).
//!   The same character in different Sessions is never shared; a new Session
//!   inherits nothing. Character Memory **only** — no universal `owner_kind`
//!   table, no `Scene_memory`.
//! - **D3 domain-generated ids** persisted via a monotonic counter table (unique
//!   across restarts, no read-max-first over data rows).
//! - **D4 `PRAGMA user_version`** migrations: schema `0` (empty) → `1` (initial
//!   B6b schema).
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
//! Out of scope (unchanged from the B6b decisions): vectors/retrieval (B6c),
//! `Scene_memory`, migration execution, branch/hot-start copying, background
//! runner scheduling, Recorder/gate logic, frontend rendering, remote DBs.

pub mod sqlite;

pub use sqlite::{SqliteCharacterMemoryRepository, StoreError, SCHEMA_VERSION};
