//! SQLite-backed [`CharacterMemoryRepository`] (B6b) and
//! `SemanticMappingStore` (B6c2-beta Persistence Slice 2B).

mod codec;
mod ids;
/// Slice 2B: SQLite implementation of the frozen `SemanticMappingStore`.
///
/// Private because the module exposes no new public type -- it only provides a
/// trait implementation on [`SqliteCharacterMemoryRepository`], which callers
/// reach through `haremcore_retrieval::mapping::SemanticMappingStore`.
mod mapping;
mod repo;
mod schema;

use std::fmt;
use std::path::Path;

use haremcore_core::memory::MemoryError;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::Connection;

pub use schema::SCHEMA_VERSION;

/// A pooled SQLite connection.
pub(crate) type PooledConn = r2d2::PooledConnection<SqliteConnectionManager>;

/// Infrastructure error for the store's non-trait entry points (`open`,
/// `backup_to`). Trait methods surface failures as
/// [`MemoryError::Backend`] instead (D1).
#[derive(Debug)]
pub enum StoreError {
    /// Connection-pool construction/checkout failure.
    Pool(String),
    /// A SQLite / `rusqlite` failure.
    Sqlite(String),
    /// Schema migration failure or an unsupported on-disk schema version.
    Migration(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Pool(d) => write!(f, "connection pool error: {d}"),
            StoreError::Sqlite(d) => write!(f, "sqlite error: {d}"),
            StoreError::Migration(d) => write!(f, "migration error: {d}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<StoreError> for MemoryError {
    fn from(e: StoreError) -> Self {
        MemoryError::Backend(e.to_string())
    }
}

/// Map any displayable infrastructure error to a domain
/// [`MemoryError::Backend`] (D1: honest write-failure surfacing).
pub(crate) fn be<E: fmt::Display>(e: E) -> MemoryError {
    MemoryError::Backend(e.to_string())
}

/// A persistent, embedded-SQLite [`CharacterMemoryRepository`] (B6b).
///
/// Behavior-equivalent to
/// [`haremcore_core::memory::InMemoryCharacterMemoryRepository`]. The caller
/// supplies the profile/workspace database path (D10); this type owns the
/// connection pool lifetime and DB correctness, not OS directory policy.
pub struct SqliteCharacterMemoryRepository {
    pub(crate) pool: r2d2::Pool<SqliteConnectionManager>,
    /// Deterministic id prefix (empty in production; set in tests to keep
    /// independent id spaces distinct, mirroring `SequentialMemoryIds`).
    pub(crate) prefix: String,
}

impl SqliteCharacterMemoryRepository {
    /// Open (creating if absent) the store at `path`, applying pragmas and
    /// migrating to the current schema version.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with_prefix(path, "")
    }

    /// Open with a deterministic id prefix (test aid, mirrors
    /// [`haremcore_core::memory::SequentialMemoryIds::with_prefix`]).
    pub fn open_with_prefix(
        path: impl AsRef<Path>,
        prefix: impl Into<String>,
    ) -> Result<Self, StoreError> {
        let manager = SqliteConnectionManager::file(path).with_init(Self::init_connection);
        let pool = r2d2::Pool::builder()
            .max_size(8)
            .build(manager)
            .map_err(|e| StoreError::Pool(e.to_string()))?;
        {
            let mut conn = pool.get().map_err(|e| StoreError::Pool(e.to_string()))?;
            schema::ensure_schema(&mut conn)?;
        }
        Ok(Self {
            pool,
            prefix: prefix.into(),
        })
    }

    /// Per-connection configuration (D7): FK enforcement, WAL, busy timeout,
    /// and a durable-but-fast synchronous level. Runs on every new pooled
    /// connection.
    fn init_connection(conn: &mut Connection) -> Result<(), rusqlite::Error> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;\n\
             PRAGMA journal_mode = WAL;\n\
             PRAGMA busy_timeout = 5000;\n\
             PRAGMA synchronous = NORMAL;",
        )
    }

    /// Create a consistent backup of the whole store at `target_path` using the
    /// SQLite online-backup API (D8), safe with WAL in flight. The target is a
    /// standalone, fully-consistent database file.
    pub fn backup_to(&self, target_path: impl AsRef<Path>) -> Result<(), StoreError> {
        let src = self
            .pool
            .get()
            .map_err(|e| StoreError::Pool(e.to_string()))?;
        let mut dst =
            Connection::open(target_path).map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        backup
            .run_to_completion(64, std::time::Duration::from_millis(0), None)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Check out a pooled connection as a domain result.
    pub(crate) fn conn(&self) -> haremcore_core::memory::MemoryResult<PooledConn> {
        self.pool.get().map_err(be)
    }
}
