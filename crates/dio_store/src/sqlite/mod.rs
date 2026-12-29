//! SQLite-backed [`CharacterMemoryRepository`] (B6b) and
//! `SemanticMappingStore` (B6c2-beta Persistence Slice 2B).

mod attachments;
mod card_revisions;
/// 清单第 9 项：删卡时把角色从所有世界撤下。
mod cast_removal;
mod chapters;
mod codec;
mod failure;
mod ids;
mod journal_world;
mod lorebook;
/// Slice 2B: SQLite implementation of the frozen `SemanticMappingStore`.
///
/// Private because the module exposes no new public type -- it only provides a
/// trait implementation on [`SqliteCharacterMemoryRepository`], which callers
/// reach through `dio_retrieval::mapping::SemanticMappingStore`.
mod mapping;
/// Phase 5.1: `pub` so `RetrievalAttributionRecord` can be re-exported from
/// the crate root and named in the persistence contract. Bilingual-ready.
pub mod repo;
mod role_world;
mod schema;
mod session_removal;
mod state_journal;
mod state_snapshots;

/// 手改改记到不在场角色名下的发言（说话人不知情）。按需建表。
const TURN_UNOWNED_DDL: &str = "CREATE TABLE IF NOT EXISTS turn_unowned_speakers (\n    turn    TEXT NOT NULL PRIMARY KEY,\n    session TEXT NOT NULL\n) STRICT;";
/// v5: SQLite implementation of the frozen `TranscriptStore`.
///
/// Private for the same reason as `mapping`: it exposes no new public type,
/// only a trait implementation on [`SqliteCharacterMemoryRepository`], which
/// callers reach through `dio_core::transcript::TranscriptStore`.
mod transcript;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use dio_core::memory::MemoryError;
use dio_core::scope::EvolvedField;
use dio_core::session::{CardInstance, EvolvedInterior};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{params, Connection, OptionalExtension};

use crate::map_path::{LAYER_SCENE, LAYER_ZONE};

/// The separator one evolvable interior list is stored with.
///
/// The same `"; "` [`dio_core::card_field`] renders a card list with, named here
/// so the write and the read cannot drift apart: a value written as one list and
/// read as another would compare unequal to itself.
const EVOLVED_LIST_SEPARATOR: &str = "; ";

/// Render one evolvable interior list for storage.
///
/// Trimmed element-wise, blanks dropped, joined with the canonical separator —
/// the same shape [`dio_core::card_field`] renders a card list with, so a value
/// written here compares equal to the same value read off a card. A list of
/// nothing but blanks renders as the empty string, which the reader turns back
/// into "nobody wrote this".
fn render_evolved_list(values: &[String]) -> String {
    values
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(EVOLVED_LIST_SEPARATOR)
}

use crate::payload::{
    bind_payload_root, companion_payload_root, resolve_absolute, DeletionGate,
    FilesystemVectorPayloadStore,
};

pub use cast_removal::CastRemoval;
pub use chapters::{Chapter, ChapterLevel, ChapterLine, ChapterMemoryLink, ChapterMemoryMode};
pub use failure::{diagnose, FailureKind};
pub use schema::SCHEMA_VERSION;
pub use session_removal::SessionRemoval;
pub use state_journal::{
    is_write_refused, JournalEntry, RetractPolicy, RetractReport, StateActor, StateSource,
    WriteRefused, WRITE_REFUSED,
};
pub use transcript::{HistoryPage, TurnVersion};
// Phase 5.1: retrieval-attribution row shape is part of the persistence
// contract; re-exported so callers (Tauri command, integration tests) do not
// have to go through the private `repo` module. Bilingual-ready.
pub use repo::RetrievalAttributionRecord;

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
    /// The database and its companion vector-payload directory failed their
    /// open-time binding check (Slice 2C, D-H).
    ///
    /// Normal operation must not continue in this state: the alternative is to
    /// guess which of two databases owns a directory of derived files, and a
    /// wrong guess would attribute one database's vectors to another. Nothing is
    /// merged, overwritten, or deleted; the open simply refuses.
    PayloadBinding(String),
    /// A SQLite failure whose category was kept rather than flattened into a
    /// string (see [`FailureKind`]). Read paths a user-facing caller has to
    /// explain use this; the rest still use [`StoreError::Sqlite`].
    Failure {
        /// What kind of failure, as far as the error code tells.
        kind: FailureKind,
        /// The original message, for logs.
        detail: String,
    },
    /// A request the store refused because it breaks a rule the store owns
    /// (for example a chapter that skips a level). The message is for people.
    Invalid(String),
}

impl StoreError {
    /// Keep the SQLite error code's category instead of only its text.
    pub(crate) fn from_sqlite(e: rusqlite::Error) -> Self {
        StoreError::Failure {
            kind: FailureKind::of(&e),
            detail: e.to_string(),
        }
    }

    /// 写闸拒绝了这次写入：来源发言里有已删除的，数据与流水都没落（契约 §5.12）。
    pub fn is_write_refused(&self) -> bool {
        state_journal::is_write_refused(&self.to_string())
    }

    /// The failure's category, when this error still knows it.
    ///
    /// `None` for errors that were flattened into a string before this
    /// existed ([`StoreError::Sqlite`], [`StoreError::Migration`],
    /// [`StoreError::PayloadBinding`]).
    pub fn kind(&self) -> Option<FailureKind> {
        match self {
            StoreError::Failure { kind, .. } => Some(*kind),
            StoreError::Pool(_) => Some(FailureKind::Pool),
            _ => None,
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Pool(d) => write!(f, "connection pool error: {d}"),
            StoreError::Sqlite(d) => write!(f, "sqlite error: {d}"),
            StoreError::Migration(d) => write!(f, "migration error: {d}"),
            StoreError::PayloadBinding(d) => write!(f, "payload binding error: {d}"),
            StoreError::Invalid(d) => write!(f, "{d}"),
            StoreError::Failure { kind, detail } => {
                write!(f, "sqlite error [{}]: {detail}", kind.tag())
            }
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
/// [`dio_core::memory::InMemoryCharacterMemoryRepository`]. The caller
/// The SQLite-backed memory repository, safe to clone and move across threads.
/// Cheap to clone: the connection pool is shared via Arc, and the filesystem
/// payload store was made Clone for this purpose.
#[derive(Clone)]
pub struct SqliteCharacterMemoryRepository {
    pub(crate) pool: r2d2::Pool<SqliteConnectionManager>,
    /// Deterministic id prefix (empty in production; set in tests to keep
    /// independent id spaces distinct, mirroring `SequentialMemoryIds`).
    pub(crate) prefix: String,
    /// The one stable absolute database path, resolved once at `open`.
    db_path: PathBuf,
    /// External vector-payload storage bound to `db_path`'s companion root.
    payloads: FilesystemVectorPayloadStore,
    /// Repository-level deletion gate shared with `payloads` (Slice 2C, D-G).
    pub(crate) gate: DeletionGate,
}

impl SqliteCharacterMemoryRepository {
    /// Open (creating if absent) the store at `path`, applying pragmas and
    /// migrating to the current schema version.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with_prefix(path, "")
    }

    /// Open with a deterministic id prefix (test aid, mirrors
    /// [`dio_core::memory::SequentialMemoryIds::with_prefix`]).
    pub fn open_with_prefix(
        path: impl AsRef<Path>,
        prefix: impl Into<String>,
    ) -> Result<Self, StoreError> {
        // --- D-H step 1: resolve ONE stable absolute path, exactly once -------
        //
        // Every later use -- the connection manager, schema initialization, each
        // pooled connection, and the companion payload root -- is derived from
        // `db_path`. The caller-supplied (possibly relative) path is never
        // touched again, so a later process `chdir` cannot separate the database
        // from its derived storage.
        let db_path = resolve_absolute(path.as_ref())?;
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StoreError::Sqlite(e.to_string()))?;
        }

        // --- steps 3-5: one manager, one schema init, every pooled connection -
        let manager = SqliteConnectionManager::file(&db_path).with_init(Self::init_connection);
        let pool = r2d2::Pool::builder()
            .max_size(8)
            .build(manager)
            .map_err(|e| StoreError::Pool(e.to_string()))?;
        {
            let mut conn = pool.get().map_err(|e| StoreError::Pool(e.to_string()))?;
            schema::ensure_schema(&mut conn)?;
            // --- step 7: actually open and validate before returning success --
            //
            // Building a pool is lazy enough that a broken database can survive
            // until the first query. Force one now so `open` never hands back a
            // handle that cannot read.
            conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        }

        // --- step 6 + the open-time consistency gate --------------------------
        let payload_root = companion_payload_root(&db_path);
        bind_payload_root(&payload_root, &db_path)?;

        let gate: DeletionGate = Arc::new(RwLock::new(()));
        let payloads = FilesystemVectorPayloadStore::new(payload_root, Arc::clone(&gate));

        Ok(Self {
            pool,
            prefix: prefix.into(),
            db_path,
            payloads,
            gate,
        })
    }

    /// The one stable absolute database path this store resolved at `open`.
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    /// The companion vector-payload root derived from [`Self::database_path`].
    pub fn payload_root(&self) -> &Path {
        self.payloads.root()
    }

    /// The external vector-payload store bound to this database.
    ///
    /// Reached through the frozen
    /// [`dio_retrieval::mapping::VectorPayloadStore`] trait; the concrete
    /// type is exposed only so callers can inspect the resolved root.
    pub fn payload_store(&self) -> &FilesystemVectorPayloadStore {
        &self.payloads
    }

    /// The repository-level deletion gate (Slice 2C, D-G).
    ///
    /// Readers and publishers take it shared; a deletion takes it exclusively,
    /// which both refuses new related operations and waits for active ones.
    pub fn deletion_gate(&self) -> &DeletionGate {
        &self.gate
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
    ///
    /// # This is not a complete backup of semantic data (Slice 2C)
    ///
    /// `backup_to` copies the database only. Vector payload bytes live in the
    /// companion directory reported by [`Self::payload_root`] and are **not**
    /// included. Restoring or moving only the database file, without its
    /// companion directory, makes every affected semantic read report a missing
    /// payload.
    ///
    /// That state is recoverable and never destructive: payloads are derived,
    /// rebuildable data. Authoritative Memory and Revision content lives in the
    /// database and is fully covered here.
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
    pub(crate) fn conn(&self) -> dio_core::memory::MemoryResult<PooledConn> {
        self.pool.get().map_err(be)
    }

    /// 确保 `card_revisions` 表存在（老库没跑 v12 migrate 时兜底建表）。
    ///
    /// v12 机制上线前就存在的角色，其库连 `card_revisions` 表都没有——
    /// `ensure_baseline` 往不存在的表写会直接 Store 错。建表 DDL 与
    /// [`crate::sqlite::schema`] 的 `SCHEMA_V12` 一致，幂等（IF NOT EXISTS）。
    pub fn ensure_card_revisions_table(&self) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS card_revisions (
                character  TEXT NOT NULL,
                version    INTEGER NOT NULL,
                parent     INTEGER,
                content_hash TEXT NOT NULL,
                card_json  TEXT NOT NULL,
                diff_json  TEXT NOT NULL,
                reason     TEXT NOT NULL,
                source_turns_json TEXT NOT NULL,
                recorded_at INTEGER NOT NULL,
                PRIMARY KEY (character, version)
            );
            CREATE INDEX IF NOT EXISTS idx_card_revisions_character
                ON card_revisions(character, version);",
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }
}

fn sq(e: rusqlite::Error) -> StoreError {
    StoreError::Sqlite(e.to_string())
}

// State persistence (Slice 2D): character_states table CRUD.
impl SqliteCharacterMemoryRepository {
    /// 开一个写事务（`BEGIN IMMEDIATE`）。状态写入与流水同一个事务。
    fn write_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sq)?;
        let out = f(&tx)?;
        tx.commit().map_err(sq)?;
        Ok(out)
    }

    /// 写世界数据的一行（或几行）并记账（v49，唯一写入口）：读下这些行 → 跑 `f`
    /// → 按变化追加流水、挂来源。来源里有已删除的发言时写闸拒绝，整个事务回滚。
    fn write_rows<T>(
        &self,
        session: &str,
        rows: &[(&'static str, &str)],
        source: &StateSource,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.write_tx(|tx| {
            let mut captured = Vec::with_capacity(rows.len());
            for (table, key) in rows {
                captured.push(state_journal::capture_row(tx, session, table, key).map_err(sq)?);
            }
            let out = f(tx)?;
            state_journal::commit(tx, session, captured, source).map_err(sq)?;
            Ok(out)
        })
    }

    /// Record that a state change happened in this world: clear the quiet-round
    /// counter so StateLLM is not triggered for a world that has just changed.
    ///
    /// One row per session; absent means zero. This is deliberately not derived
    /// from `state_history`: emotion / relationship / interior / memory writes
    /// change state without touching that table, while the "开场位置" seed rows
    /// are in it without being changes.
    pub fn note_state_change(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        conn.execute(
            "INSERT INTO state_llm_quiet_rounds (session, quiet_rounds, updated_at)
             VALUES (?1, 0, ?2)
             ON CONFLICT(session) DO UPDATE SET quiet_rounds = 0, updated_at = excluded.updated_at",
            params![session.as_str(), now],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Advance the quiet-round counter by one and return the new value.
    /// Called once at the end of a user round in which no state changed.
    pub fn bump_quiet_rounds(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<u32, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        conn.execute(
            "INSERT INTO state_llm_quiet_rounds (session, quiet_rounds, updated_at)
             VALUES (?1, 1, ?2)
             ON CONFLICT(session) DO UPDATE SET
                 quiet_rounds = quiet_rounds + 1, updated_at = excluded.updated_at",
            params![session.as_str(), now],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let value: i64 = conn
            .query_row(
                "SELECT quiet_rounds FROM state_llm_quiet_rounds WHERE session = ?1",
                params![session.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(value.max(0) as u32)
    }

    /// Read the quiet-round count without changing it.
    pub fn quiet_rounds(&self, session: &dio_core::session::SessionId) -> Result<u32, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let value: Option<i64> = conn
            .query_row(
                "SELECT quiet_rounds FROM state_llm_quiet_rounds WHERE session = ?1",
                params![session.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(value.unwrap_or(0).max(0) as u32)
    }

    /// Save (upsert) a character's state (health and/or position) to the database.
    ///
    /// 主人手改的写法：流水记 `actor = user`、没有来源发言。由发言产生的写入走
    /// [`Self::save_character_state_by`]。
    pub fn save_character_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        position: Option<&dio_core::session::position::CharacterPosition>,
        health: Option<dio_core::session::position::HealthStatus>,
    ) -> Result<(), StoreError> {
        self.save_character_state_by(session, character, position, health, &StateSource::user())
    }

    /// 写健康 / 位置，并按 `source` 记流水（唯一写入口，见 `state_journal`）。
    pub fn save_character_state_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        position: Option<&dio_core::session::position::CharacterPosition>,
        health: Option<dio_core::session::position::HealthStatus>,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        if position.is_none() && health.is_none() {
            return Ok(());
        }
        let mut fields = Vec::new();
        if position.is_some() {
            fields.push(state_journal::StateField::Position);
        }
        if health.is_some() {
            fields.push(state_journal::StateField::Health);
        }
        self.write_tx(|conn| {
            let captured =
                state_journal::capture_state(conn, session.as_str(), character.as_str(), &fields)
                    .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;

            // The two cold-start columns are read into `existing` and written back
            // unchanged. An `ON CONFLICT DO UPDATE` that did not name them would
            // leave them at the insert-time default, so every `/move` or heal would
            // silently re-arm a retired cold start.
            let existing: Option<(String, String, String, String, String, i64, i64)> = conn
            .query_row(
                "SELECT health, realm, zone, scene, detail, cold_start_rounds, cold_start_active \
                 FROM character_states WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

            let (health_str, realm, zone, scene, detail, cold_turns, cold_active) = match existing {
                Some((h, r, z, s, d, t, a)) => (
                    health.map(health_to_str).unwrap_or(h),
                    position.map(|p| p.realm.to_string()).unwrap_or(r),
                    position.map(|p| p.zone.to_string()).unwrap_or(z),
                    position.map(|p| p.scene.to_string()).unwrap_or(s),
                    position
                        .and_then(|p| p.detail.as_ref().map(|x| x.to_string()))
                        .unwrap_or(d),
                    t,
                    a,
                ),
                None => (
                    health
                        .map(health_to_str)
                        .unwrap_or_else(|| "Normal".to_string()),
                    position.map(|p| p.realm.to_string()).unwrap_or_default(),
                    position.map(|p| p.zone.to_string()).unwrap_or_default(),
                    position.map(|p| p.scene.to_string()).unwrap_or_default(),
                    position
                        .and_then(|p| p.detail.as_ref().map(|x| x.to_string()))
                        .unwrap_or_default(),
                    0,
                    1,
                ),
            };

            conn.execute(
            "INSERT INTO character_states (session, character, health, realm, zone, scene, detail, \
             cold_start_rounds, cold_start_active, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(session, character) DO UPDATE SET \
               health = excluded.health, \
               realm = excluded.realm, \
               zone = excluded.zone, \
               scene = excluded.scene, \
               detail = excluded.detail, \
               cold_start_rounds = excluded.cold_start_rounds, \
               cold_start_active = excluded.cold_start_active, \
               updated_at = excluded.updated_at",
            params![
                session.as_str(),
                character.as_str(),
                health_str,
                realm,
                zone,
                scene,
                detail,
                cold_turns,
                cold_active,
                now.to_string(),
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
    }

    /// 追随者 / 寄宿者跟着玩家走：位置由玩家推导，不记流水（契约 §5.3.1）。
    pub fn save_derived_position(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        position: &dio_core::session::position::CharacterPosition,
    ) -> Result<(), StoreError> {
        self.write_tx(|tx| {
            state_journal::write_derived_position(
                tx,
                session.as_str(),
                character.as_str(),
                position,
            )
            .map_err(sq)
        })
    }

    /// Persist one character's cold-start lifecycle runtime: how many rounds it
    /// has been through, and whether its cold start is still in force.
    ///
    /// Written at the end of each round for every character that spoke, and read
    /// back at bind time to rebuild the binding's lifecycle fact. Without it the
    /// kernel's answer is rebuilt from zero on every launch, so an `AfterTurns(n)`
    /// cold start that already expired comes back from the dead still running.
    ///
    /// Deliberately narrow: it names only the two lifecycle columns, so a heal
    /// cannot reset a retired cold start and a lifecycle write cannot resurrect a
    /// Whether a character has any memories in the current session.
    ///
    /// Used by the `OnFirstRelationshipMemory` expiry policy: if the character
    /// has at least one memory row, the relationship memory has formed and the
    /// cold start can retire.
    pub fn has_memories(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<bool, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memories WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(count > 0)
    }

    /// Permanently retire a character's cold start lifecycle.
    ///
    /// This is the backend for the `retire_cold_start` Tauri command. It sets
    /// `cold_start_active = false` in the store, which is the authoritative
    /// flag read on the next session launch. The retirement is permanent: there
    /// is no reactivation path through this method.
    pub fn retire_cold_start(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        conn.execute(
            "INSERT INTO character_states (session, character, cold_start_rounds, cold_start_active, updated_at) \
             VALUES (?1, ?2, 0, 0, ?3) \
             ON CONFLICT(session, character) DO UPDATE SET \
               cold_start_active = 0, \
               updated_at = excluded.updated_at",
            params![session.as_str(), character.as_str(), now],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Persist one character's cold-start lifecycle state.
    ///
    /// Deliberately narrow: it names only the two lifecycle columns, so a heal
    /// cannot reset a retired cold start and a lifecycle write cannot resurrect a
    /// dead character. Two writers on one table each update what they own.
    ///
    /// The cold-start *text* is deliberately not here. It stays in
    /// `card.cold_start` and is read on demand; copying it in would create a
    /// second copy that can disagree with the card it came from.
    pub fn save_cold_start_runtime(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        turns: u32,
        active: bool,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        // Health and position are omitted on purpose: the column defaults give a
        // row that had none a neutral state, and a row that had one keeps it,
        // because this statement's `DO UPDATE` names only the two columns it owns.
        conn.execute(
            "INSERT INTO character_states (session, character, cold_start_rounds, cold_start_active, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(session, character) DO UPDATE SET \
               cold_start_rounds = excluded.cold_start_rounds, \
               cold_start_active = excluded.cold_start_active, \
               updated_at = excluded.updated_at",
            params![
                session.as_str(),
                character.as_str(),
                i64::from(turns),
                i64::from(active),
                now.to_string(),
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Persist one character's own emotional state.
    ///
    /// Written when the owning character's Chat LLM says what it feels, and read
    /// back at bind time. Without it the value lives only in the kernel, and a
    /// restart would hand a character with a running `emotional_state` streak
    /// back an empty state — which the divergence counter would read as "back on
    /// baseline" and reset. A streak that a restart silently zeroes is not
    /// counting anything.
    ///
    /// Narrow for the same reason [`Self::save_cold_start_runtime`] is: the
    /// statement's `DO UPDATE` names only the column it owns, so writing an
    /// emotion can neither move a body nor re-arm a retired cold start.
    ///
    /// A blank value clears the record rather than storing an empty feeling —
    /// `''` means "has not said", matching the `Option<String>` on the state.
    pub fn save_emotional_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        emotional_state: &str,
    ) -> Result<(), StoreError> {
        self.save_emotional_state_by(session, character, emotional_state, &StateSource::user())
    }

    /// [`Self::save_emotional_state`]，按 `source` 记流水。
    pub fn save_emotional_state_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        emotional_state: &str,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        self.write_tx(|conn| {
            let captured = state_journal::capture_state(
                conn,
                session.as_str(),
                character.as_str(),
                &[state_journal::StateField::Emotional],
            )
            .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            let value = emotional_state.trim();
            conn.execute(
                "INSERT INTO character_states (session, character, emotional_state, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(session, character) DO UPDATE SET \
               emotional_state = excluded.emotional_state, \
               updated_at = excluded.updated_at",
                params![session.as_str(), character.as_str(), value, now.to_string(),],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
    }

    /// 存一个角色的随身关系（追随 / 寄宿 / 现身 / 两个「可自行」开关）。
    ///
    /// 窄写，理由同 [`Self::save_emotional_state`]：`DO UPDATE` 只点名自己的五列，
    /// 写随身关系既挪不动身体，也不会重新武装一个退役的冷启动。
    ///
    /// 存之前先规范化：没寄宿就不可能现身（`CompanionState::normalized`）。
    pub fn save_companion_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        state: &dio_core::session::CompanionState,
    ) -> Result<(), StoreError> {
        self.save_companion_state_by(session, character, state, &StateSource::user())
    }

    /// [`Self::save_companion_state`]，按 `source` 记流水。
    pub fn save_companion_state_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        state: &dio_core::session::CompanionState,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        let state = state.clone().normalized();
        self.write_tx(|conn| {
            let captured = state_journal::capture_state(
                conn,
                session.as_str(),
                character.as_str(),
                &[state_journal::StateField::Companion],
            )
            .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            conn.execute(
                "INSERT INTO character_states (session, character, follow_target, reside_host, \
             manifested, may_leave, may_manifest, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(session, character) DO UPDATE SET \
               follow_target = excluded.follow_target, \
               reside_host = excluded.reside_host, \
               manifested = excluded.manifested, \
               may_leave = excluded.may_leave, \
               may_manifest = excluded.may_manifest, \
               updated_at = excluded.updated_at",
                params![
                    session.as_str(),
                    character.as_str(),
                    state.follow.as_ref().map(|c| c.as_str()).unwrap_or(""),
                    state.reside.as_ref().map(|c| c.as_str()).unwrap_or(""),
                    i64::from(state.manifested),
                    i64::from(state.may_leave),
                    i64::from(state.may_manifest),
                    now.to_string(),
                ],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
    }

    /// 读一个角色的随身关系；没有行就是默认（什么关系都没有）。
    pub fn load_companion_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<dio_core::session::CompanionState, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row = conn
            .query_row(
                "SELECT follow_target, reside_host, manifested, may_leave, may_manifest \
                 FROM character_states WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                companion_from_row,
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row.unwrap_or_default())
    }

    /// 这个世界里所有角色的随身关系（空关系不返回）。
    pub fn all_companion_states(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<dio_core::session::CompanionBook, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT character, follow_target, reside_host, manifested, may_leave, may_manifest \
                 FROM character_states WHERE session = ?1 ORDER BY character",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                let id: String = r.get(0)?;
                let follow: String = r.get(1)?;
                let reside: String = r.get(2)?;
                let manifested: i64 = r.get(3)?;
                let may_leave: i64 = r.get(4)?;
                let may_manifest: i64 = r.get(5)?;
                Ok((id, follow, reside, manifested, may_leave, may_manifest))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, follow, reside, manifested, may_leave, may_manifest) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            let Ok(id) = dio_core::session::CharacterId::try_new(&id) else {
                continue;
            };
            out.push((
                id,
                companion_from_parts(&follow, &reside, manifested, may_leave, may_manifest),
            ));
        }
        Ok(dio_core::session::CompanionBook::new(out))
    }

    /// 记一条发言的私密记录（v43）。`audience = None` = 公开；`Some` = 只有名单
    /// 上的人听得见。没有私语也没有心声读者时不写 —— 没有行就是公开。
    pub fn save_turn_privacy(
        &self,
        session: &dio_core::session::SessionId,
        turn: &str,
        row: &dio_core::memory::PrivacyRow,
    ) -> Result<(), StoreError> {
        if row.audience.is_none() && row.inner_readers.is_empty() {
            return Ok(());
        }
        let join = |ids: &[dio_core::session::CharacterId]| {
            ids.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(" ")
        };
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "INSERT INTO turn_privacy (turn, session, is_private, audience, inner_readers) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(turn) DO UPDATE SET \
               is_private = excluded.is_private, \
               audience = excluded.audience, \
               inner_readers = excluded.inner_readers",
            params![
                turn,
                session.as_str(),
                i64::from(row.audience.is_some()),
                row.audience.as_deref().map(join).unwrap_or_default(),
                join(&row.inner_readers),
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// 读这个世界全部私密记录。
    pub fn load_turn_privacy(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<dio_core::memory::TurnPrivacy, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT turn, is_private, audience, inner_readers FROM turn_privacy \
                 WHERE session = ?1",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let split = |raw: &str| -> Vec<dio_core::session::CharacterId> {
            raw.split_whitespace()
                .filter_map(|id| dio_core::session::CharacterId::try_new(id).ok())
                .collect()
        };
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (turn, is_private, audience, readers) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            out.push((
                turn,
                dio_core::memory::PrivacyRow {
                    audience: (is_private != 0).then(|| split(&audience)),
                    inner_readers: split(&readers),
                },
            ));
        }
        conn.execute_batch(TURN_UNOWNED_DDL)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT turn FROM turn_unowned_speakers WHERE session = ?1")
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let unowned = stmt
            .query_map(params![session.as_str()], |r| r.get::<_, String>(0))
            .map_err(|e| StoreError::Sqlite(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(dio_core::memory::TurnPrivacy::new(out).with_unowned(unowned))
    }

    /// 记下「说话人不知道自己说过」这句（手改改记到不在场角色名下）。
    /// 见 `TurnPrivacy::speaker_owns`。表按需建，不占 schema 版本号。
    pub fn mark_turn_speaker_unowned(
        &self,
        session: &dio_core::session::SessionId,
        turn: &str,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute_batch(TURN_UNOWNED_DDL)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "INSERT OR IGNORE INTO turn_unowned_speakers (turn, session) VALUES (?1, ?2)",
            params![turn, session.as_str()],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Read back one character's own emotional state, or `None` if it has never
    /// said.
    pub fn load_emotional_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<Option<String>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<String> = conn
            .query_row(
                "SELECT emotional_state FROM character_states \
                 WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
    }

    /// Persist one character's own current value for the three evolvable
    /// interior fields.
    ///
    /// Written when the owning character's Chat LLM says how it has become, and
    /// read back at bind time. Without it these values live only in the kernel,
    /// and a restart would hand a character with a running streak back its
    /// card's values — which the divergence counter reads as "back on baseline"
    /// and resets. A streak a restart silently zeroes is not counting anything.
    ///
    /// All three are written in one statement on purpose. They are three fields
    /// of one interior, and three separate writes would leave a reader able to
    /// observe a state no writer ever held: a personality from this round beside
    /// goals from the last.
    ///
    /// Narrow for the same reason [`Self::save_emotional_state`] is: the
    /// statement's `DO UPDATE` names only the columns it owns, so writing an
    /// interior can neither move a body nor re-arm a retired cold start.
    ///
    /// # Errors
    ///
    /// Returns a store error. The three lists are joined with the same `"; "`
    /// separator [`dio_core::card_field`] renders a card list with, so a value
    /// written here and read back compares equal to the same value in a card.
    pub fn save_evolved_interior(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        interior: &EvolvedInterior,
    ) -> Result<(), StoreError> {
        self.save_evolved_interior_by(session, character, interior, &StateSource::user())
    }

    /// [`Self::save_evolved_interior`]，按 `source` 记流水。
    pub fn save_evolved_interior_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        interior: &EvolvedInterior,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        use state_journal::StateField as F;
        self.write_tx(|conn| {
            let captured = state_journal::capture_state(
                conn,
                session.as_str(),
                character.as_str(),
                &[F::Personality, F::Principles, F::Goals, F::Anchors],
            )
            .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            let render = |values: &[String]| -> String { render_evolved_list(values) };
            conn.execute(
                "INSERT INTO character_states (session, character, evolved_personality, \
             evolved_principles, evolved_long_term_goals, \
             evolved_role_anchors, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(session, character) DO UPDATE SET \
               evolved_personality = excluded.evolved_personality, \
               evolved_principles = excluded.evolved_principles, \
               evolved_long_term_goals = excluded.evolved_long_term_goals, \
               evolved_role_anchors = excluded.evolved_role_anchors, \
               updated_at = excluded.updated_at",
                params![
                    session.as_str(),
                    character.as_str(),
                    render(&interior.personality),
                    render(&interior.principles),
                    render(&interior.long_term_goals),
                    render(&interior.role_anchors),
                    now.to_string(),
                ],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
    }

    /// Read back one character's own current interior, or `None` when it has
    /// never been baselined.
    ///
    /// `None` is not "its interior is empty": it is "nobody has ever written
    /// this character's interior", and the two demand different handling. `None`
    /// is the bind-time baseline's cue; an all-empty triple is a character whose
    /// baseline was itself empty. Collapsing them would mean re-seeding a
    /// character whose values had been deliberately cleared.
    pub fn load_evolved_interior(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<Option<EvolvedInterior>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<(String, String, String, String)> = conn
            .query_row(
                "SELECT evolved_personality, evolved_principles, evolved_long_term_goals, \
                 evolved_role_anchors \
                 FROM character_states WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let Some((personality, principles, goals, anchors)) = row else {
            return Ok(None);
        };
        let split = |raw: String| -> Vec<String> {
            raw.split(EVOLVED_LIST_SEPARATOR)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };
        // Four columns, one verdict: a character whose only written value is
        // its role has still been baselined, so the check counts all four.
        if personality.trim().is_empty()
            && principles.trim().is_empty()
            && goals.trim().is_empty()
            && anchors.trim().is_empty()
        {
            return Ok(None);
        }
        Ok(Some(EvolvedInterior {
            personality: split(personality),
            principles: split(principles),
            long_term_goals: split(goals),
            role_anchors: split(anchors),
        }))
    }

    /// Persist one character's own current value for **one** evolvable interior
    /// field.
    ///
    /// The narrow writer, and the one the chat loop uses. The three fields
    /// have three separate tools and therefore three separate writers, and this
    /// is the statement that keeps that true on the durable side:
    /// `set_evolved` changes one field, so the statement's `DO UPDATE` names one
    /// column.
    ///
    /// [`Self::save_evolved_interior`] writes all three, which means a write to
    /// one field persists the current values of the other two as well — a write
    /// whose author is none of the three tools, landing on two fields whose
    /// timestamps move for a reason that has nothing to do with them. The values
    /// usually match, so a value-only check cannot see it; the `updated_at` bump
    /// is the observable half, and an audit reader asking "when did this field
    /// last change?" is exactly who it misleads.
    ///
    /// Narrow for the same reason [`Self::save_emotional_state`] is: the
    /// `DO UPDATE` names only the column it owns, so writing an interior field
    /// can neither move a body nor re-arm a retired cold start. It also does not
    /// name its neighbours in the `INSERT`, so a field nobody has written stays
    /// absent rather than becoming a blank value — "nobody expressed this" and
    /// "the last writer blanked it" are different facts that look identical in a
    /// row.
    ///
    /// The list is joined with the same `"; "` separator
    /// [`dio_core::card_field`] renders a card list with, so a value written here
    /// and read back compares equal to the same value in a card.
    ///
    /// # Errors
    ///
    /// Returns a store error.
    pub fn save_evolved_field(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        field: EvolvedField,
        values: &[String],
    ) -> Result<(), StoreError> {
        self.save_evolved_field_by(session, character, field, values, &StateSource::user())
    }

    /// [`Self::save_evolved_field`]，按 `source` 记流水。
    pub fn save_evolved_field_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        field: EvolvedField,
        values: &[String],
        source: &StateSource,
    ) -> Result<(), StoreError> {
        use dio_core::scope::EvolvedField as F;
        use state_journal::StateField as J;
        let (column, rendered, journal_field) = match field {
            F::Personality => (
                "evolved_personality",
                render_evolved_list(values),
                J::Personality,
            ),
            F::Principles => (
                "evolved_principles",
                render_evolved_list(values),
                J::Principles,
            ),
            F::RoleAnchors => (
                "evolved_role_anchors",
                render_evolved_list(values),
                J::Anchors,
            ),
            F::LongTermGoals => (
                "evolved_long_term_goals",
                render_evolved_list(values),
                J::Goals,
            ),
        };
        // The column is chosen from a closed enum, never from caller text, so it
        // can be pasted into the statement rather than bound. A statement built
        // from a parameter would be one refactor away from being injectable.
        let sql = format!(
            "INSERT INTO character_states (session, character, {column}, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(session, character) DO UPDATE SET \
               {column} = excluded.{column}, \
               updated_at = excluded.updated_at"
        );
        self.write_tx(|conn| {
            let captured = state_journal::capture_state(
                conn,
                session.as_str(),
                character.as_str(),
                &[journal_field],
            )
            .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            conn.execute(
                &sql,
                params![session.as_str(), character.as_str(), rendered, now],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
    }

    /// The three evolvable columns exactly as the row holds them, untrimmed and
    /// unparsed.
    ///
    /// An inspection surface, not a loader. [`Self::load_evolved_interior`]
    /// exists to answer "what does this character hold?", and it answers that
    /// well — but it cannot answer "was this column written by the write I just
    /// made, or did it happen to already hold this value?", because it returns
    /// values and the question is about writes. A whole-interior write is
    /// invisible in the values and obvious in the raw row, so the guarantee that
    /// one field's write touches only its own column is only testable against
    /// the raw row.
    ///
    /// Returns `(personality, principles, long_term_goals)`, each `""` when the
    /// column has never been written.
    ///
    /// # Errors
    ///
    /// Returns a store error.
    pub fn evolved_columns(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<(String, String, String, String), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.query_row(
            "SELECT evolved_personality, evolved_principles, evolved_long_term_goals, \
             evolved_role_anchors \
             FROM character_states WHERE session = ?1 AND character = ?2",
            params![session.as_str(), character.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| StoreError::Sqlite(e.to_string()))?
        .ok_or_else(|| {
            StoreError::Sqlite(format!(
                "character_states: {}/{character} has no row to inspect",
                session.as_str()
            ))
        })
    }

    /// Persist one session's card instance for a character.
    ///
    /// The two columns are written in one statement: they are one snapshot, and
    /// two writes would let a reader observe a card from this save beside a
    /// base version from the last. Narrow for the same reason
    /// [`Self::save_evolved_interior`] is — the `DO UPDATE` names only the
    /// columns it owns, so saving an instance can neither move a body nor
    /// rewrite an interior.
    ///
    /// The content hash is deliberately not stored. It is derived from the
    /// card, and a stored copy could disagree with the content it claims to
    /// describe; [`Self::load_card_instance`] recomputes it on the way out.
    ///
    /// # Errors
    ///
    /// Returns a message when the card cannot be serialized or the write
    /// fails.
    pub fn save_card_instance(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        instance: &CardInstance,
    ) -> Result<(), String> {
        self.save_card_instance_by(session, character, instance, &StateSource::user())
    }

    /// [`Self::save_card_instance`] with its journal source (v48).
    ///
    /// The instance is one journaled field (`card_instance`): a long-term
    /// evaluation's save is retracted as a whole when any turn its accepted
    /// candidates cited is deleted, and the instance falls back to the last
    /// save still standing. `save_card_instance` is the owner's write.
    pub fn save_card_instance_by(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        instance: &CardInstance,
        source: &StateSource,
    ) -> Result<(), String> {
        let card_json = serde_json::to_string(&instance.card).map_err(|e| {
            format!("character_states: cannot serialize the card instance for {character}: {e}")
        })?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        self.write_tx(|conn| {
            let captured = state_journal::capture_state(
                conn,
                session.as_str(),
                character.as_str(),
                &[state_journal::StateField::CardInstance],
            )
            .map_err(sq)?;
            conn.execute(
                "INSERT INTO character_states (session, character, instance_card_json, \
                 instance_base_version, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(session, character) DO UPDATE SET \
                   instance_card_json = excluded.instance_card_json, \
                   instance_base_version = excluded.instance_base_version, \
                   updated_at = excluded.updated_at",
                params![
                    session.as_str(),
                    character.as_str(),
                    card_json,
                    i64::try_from(instance.base_version).unwrap_or(i64::MAX),
                    now.to_string(),
                ],
            )
            .map_err(sq)?;
            state_journal::commit(conn, session.as_str(), captured, source).map_err(sq)?;
            Ok(())
        })
        .map_err(|e| e.to_string())
    }

    /// Read back one session's card instance for a character, or `None` when
    /// none has been taken.
    ///
    /// `None` covers both "no row" and "a row whose instance columns are NULL":
    /// a row written before v30, or by a writer that only recorded health or an
    /// interior, genuinely has no instance, and the bind path's cue is the same
    /// in both cases.
    ///
    /// The instance is reconstructed through [`CardInstance::new`], so the
    /// content hash is recomputed from the stored card rather than trusted from
    /// disk — a hash that could rot independently of its card would make the
    /// version tag a claim nothing verifies.
    ///
    /// # Errors
    ///
    /// Returns a message when the stored card cannot be read, or when a card
    /// is present without its base version — a half-written snapshot the
    /// single-statement writer cannot produce, and not one to guess at.
    pub fn load_card_instance(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<Option<CardInstance>, String> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT instance_card_json, instance_base_version FROM character_states \
                 WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let Some((card_json, base_version)) = row else {
            return Ok(None);
        };
        let Some(card_json) = card_json else {
            return Ok(None);
        };
        let Some(base_version) = base_version else {
            return Err(format!(
                "character_states: {}/{character} holds an instance card without a base version",
                session.as_str()
            ));
        };
        let base_version = u64::try_from(base_version).map_err(|_| {
            format!(
                "character_states: {}/{character} holds a negative instance base version",
                session.as_str()
            )
        })?;
        let card: dio_core::character_card::CharacterCard = serde_json::from_str(&card_json)
            .map_err(|e| {
                format!(
                    "character_states: {}/{character} holds an unreadable instance card: {e}",
                    session.as_str()
                )
            })?;
        Ok(Some(CardInstance::new(base_version, card)))
    }

    /// Read back one character's cold-start lifecycle runtime.
    ///
    /// `None` means **no row**, which is a different fact from a row at the
    /// defaults: the first is a session that never recorded anything about this
    /// character, the second is one that recorded it as being at the start. The
    /// bind path has to tell them apart — the second restores, the first
    /// initializes from the card.
    pub fn load_cold_start_runtime(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<Option<(u32, bool)>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<(i64, i64)> = conn
            .query_row(
                "SELECT cold_start_rounds, cold_start_active FROM character_states \
                 WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row.map(|(turns, active)| {
            // A negative count cannot have been written by this build's domain
            // types, so it reads as zero rather than as a wrapped `u32`.
            (u32::try_from(turns).unwrap_or(0), active != 0)
        }))
    }

    /// Load a character's state from the database.
    /// Returns (health, position) if a row exists, None otherwise.
    ///
    /// Empty tier columns stay empty. They mean the session never recorded
    /// where this character stands, and [`dio_core::session::position::CharacterPosition::is_placed`]
    /// is what reads them that way — substituting a placeholder here used to
    /// hand every unplaced character in every world the same scene, which made
    /// them mutually audible and let the prompt state a position nobody had.
    pub fn load_character_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<
        Option<(
            dio_core::session::position::HealthStatus,
            dio_core::session::position::CharacterPosition,
        )>,
        StoreError,
    > {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<(String, String, String, String, String)> = conn
            .query_row(
                "SELECT health, realm, zone, scene, detail FROM character_states WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        match row {
            Some((health_str, realm, zone, scene, detail)) => {
                let health = health_from_str(&health_str);
                let mut pos =
                    dio_core::session::position::CharacterPosition::new(realm, zone, scene);
                if !detail.is_empty() {
                    pos = pos.with_detail(detail);
                }
                Ok(Some((health, pos)))
            }
            None => Ok(None),
        }
    }

    /// All persisted character states for one session (feat/llm-tools Phase 1).
    ///
    /// Used by the write lane to build the position map for perspective
    /// filtering. Characters with no row are simply absent from the result.
    /// A row whose tier columns are empty is returned **as it is stored** —
    /// unplaced, per [`dio_core::session::position::CharacterPosition::is_placed`]
    /// — because "the session never said where they stand" is a fact the read
    /// path has to be able to see; the filter that consumes it treats an
    /// unplaced speaker as absent, exactly as it treats a missing row.
    pub fn all_character_states(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<
        Vec<(
            dio_core::session::CharacterId,
            dio_core::session::position::HealthStatus,
            dio_core::session::position::CharacterPosition,
        )>,
        StoreError,
    > {
        // 这条读路径的失败要能向用户解释（开局读名册，Hark 验收 #21），
        // 所以保留错误类别而不是压成字符串。
        let conn = self.conn().map_err(|e| StoreError::Failure {
            kind: FailureKind::Pool,
            detail: e.to_string(),
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT character, health, realm, zone, scene, detail FROM character_states WHERE session = ?1",
            )
            .map_err(StoreError::from_sqlite)?;
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(StoreError::from_sqlite)?;

        let mut out = Vec::new();
        for row in rows {
            let (character, health_str, realm, zone, scene, detail) =
                row.map_err(StoreError::from_sqlite)?;
            let health = match health_str.as_str() {
                "Normal" => dio_core::session::position::HealthStatus::Normal,
                "Injured" => dio_core::session::position::HealthStatus::Injured,
                "Unconscious" => dio_core::session::position::HealthStatus::Unconscious,
                "Dead" => dio_core::session::position::HealthStatus::Dead,
                "Sleeping" => dio_core::session::position::HealthStatus::Sleeping,
                _ => dio_core::session::position::HealthStatus::Normal,
            };
            let mut pos = dio_core::session::position::CharacterPosition::new(realm, zone, scene);
            if !detail.is_empty() {
                pos = pos.with_detail(detail);
            }
            out.push((dio_core::session::CharacterId::new(character), health, pos));
        }
        Ok(out)
    }

    /// Every stored placement in one session, ordered by character id.
    ///
    /// This is the read side of the position columns as written, for callers
    /// that project them into a hierarchy rather than comparing two positions.
    /// `ORDER BY character` makes the result a function of the table alone: two
    /// calls on unchanged data return the same rows in the same order, which is
    /// what lets a renderer treat an id as a stable key.
    pub fn character_placements(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<Vec<CharacterPlacement>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT character, health, realm, zone, scene, detail FROM character_states \
                 WHERE session = ?1 ORDER BY character",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                Ok(CharacterPlacement {
                    character: dio_core::session::CharacterId::new(r.get::<_, String>(0)?),
                    health: r.get(1)?,
                    realm: r.get(2)?,
                    zone: r.get(3)?,
                    scene: r.get(4)?,
                    detail: r.get(5)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// ⭐ The story ruler for one session: the act, the in-story clock, and the
    /// last settlement, each absent unless something has written it.
    ///
    /// This is a reader, and it is deliberately a *tolerant* one. Every field
    /// that is not in the transcript comes back as `None` until a writer puts
    /// it there, because "nobody has recorded an act" and "the story is in act
    /// 1" are different claims and only the first of them is true about a
    /// session nothing has written a ruler for.
    ///
    /// The act is the *highest* `act_index` on file rather than the newest
    /// row. Acts are written out of order exactly when a story is renumbered,
    /// and "the act the story is in" is the furthest one reached, not the last
    /// one inserted — a `created_at`-style tiebreak would put act 2 back on
    /// screen after act 4.
    pub fn story_ruler(&self, session: &dio_core::session::SessionId) -> StoryRulerRead {
        let act = self.story_act(session);
        let in_story_time = self
            .world_clock(session)
            .ok()
            .flatten()
            .filter(|text| !text.trim().is_empty());
        let last_settlement = self.last_settlement(session).ok().flatten();
        StoryRulerRead {
            act,
            in_story_time,
            last_settlement,
        }
    }

    /// The highest act recorded for `session`, or `None` if none is.
    fn story_act(&self, session: &dio_core::session::SessionId) -> Option<StoryAct> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()))
            .ok()?;
        conn.query_row(
            "SELECT act_index, title FROM story_acts WHERE session = ?1 \
             ORDER BY act_index DESC LIMIT 1",
            params![session.as_str()],
            |r| {
                Ok(StoryAct {
                    index: r.get::<_, i64>(0)? as u32,
                    title: r.get::<_, String>(1)?,
                })
            },
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))
        .ok()
    }

    /// The clock's in-story time string for `session`, or `None`.
    ///
    /// The row existing and the row carrying a time are two different facts:
    /// `''` means a writer has claimed the clock without saying what it reads,
    /// which is not the same as never having looked. Both read back as `None`
    /// here — the caller has nothing to render either way — but the empty
    /// string is kept rather than substituted with a placeholder, so a caller
    /// that *does* want to tell them apart can go to
    /// [`Self::world_clock`] itself.
    fn world_clock(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<Option<String>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let text: Option<String> = conn
            .query_row(
                "SELECT in_story_time FROM world_clock WHERE session = ?1",
                params![session.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(text)
    }

    /// ⭐ Record that the world settled at `round_index`.
    ///
    /// The one writer behind `world_settlements`: called by the chat loop the
    /// moment the state LLM's changes were actually applied to the kernel, so
    /// the row means "the world changed here" and not "the loop ran here".
    /// The caller is responsible for that condition — a call with a round
    /// where nothing was applied would turn "last settlement" into "last
    /// pass", which is a different and far less useful claim.
    ///
    /// Upsert on `(session, round_index)`: a settlement is a fact about a
    /// round, and re-reading the same round — a replayed round, a manual
    /// `/state` re-run — must refresh the row rather than shadow it. The
    /// `turn_id` is deliberately *not* part of the identity: the round is
    /// what the ruler measures, and a turn id can legitimately be corrected
    /// by `/edit` while the round it closed stays the same round.
    ///
    /// # What is deliberately not written here
    ///
    /// `world_clock` and `story_acts` stay untouched by this method, and not
    /// by oversight:
    ///
    /// - The state LLM's output ([`dio_app::state_llm::StateChange`]) carries
    ///   health, position, card fields and scene events. It carries **no
    ///   in-story time**, so there is nothing to put in `world_clock` and
    ///   inventing a wall-clock reading as a story time would be a
    ///   fabrication the ruler then displays as fact.
    /// - No act mechanism exists: nothing in the codebase opens, closes, or
    ///   names an act, and an act boundary is a *narrative* decision ("the
    ///   second act starts here") that a state evaluator has no standing to
    ///   make. `story_acts` waits for a user-driven act command, not an
    ///   automatic writer.
    ///
    /// # Errors
    ///
    /// Returns a store error. Callers treat it as advisory: the settlement is
    /// a fact the UI reads and no model reads, so failing to record it must
    /// not end a conversation.
    pub fn record_settlement(
        &self,
        session: &dio_core::session::SessionId,
        round_index: u32,
        turn_id: &str,
        at_ms: u64,
    ) -> Result<(), StoreError> {
        self.record_settlement_by(session, round_index, turn_id, at_ms, &StateSource::system())
    }

    /// [`Self::record_settlement`]，并按 `source` 记流水（v49）。结算点按行记账：
    /// 这次结算的来源发言里有一条被删，这一行撤回（新建 → 删掉，更新 → 上一版）。
    pub fn record_settlement_by(
        &self,
        session: &dio_core::session::SessionId,
        round_index: u32,
        turn_id: &str,
        at_ms: u64,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        let key = round_index.to_string();
        self.write_rows(
            session.as_str(),
            &[(journal_world::T_SETTLEMENTS, &key)],
            source,
            |conn| {
                conn.execute(
                    "INSERT INTO world_settlements (session, round_index, turn_id, at_ms) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(session, round_index) DO UPDATE SET \
               turn_id = excluded.turn_id, \
               at_ms = excluded.at_ms",
                    params![
                        session.as_str(),
                        i64::from(round_index),
                        turn_id,
                        at_ms as i64,
                    ],
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }

    /// 拨世界时钟（v49）。单值字段：重算取最后一条未撤回流水的值。
    ///
    /// 现在没有任何发言来源的写入方（StateLLM 不给剧情内时间，见
    /// [`Self::record_settlement`]）；入口先接好，以后有了照样记账、照样撤回。
    pub fn set_world_clock_by(
        &self,
        session: &dio_core::session::SessionId,
        in_story_time: &str,
        updated_at_turn: &str,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        let s = session.as_str();
        self.write_rows(s, &[(journal_world::T_CLOCK, s)], source, |tx| {
            tx.execute(
                "INSERT INTO world_clock (session, in_story_time, updated_at_turn) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(session) DO UPDATE SET in_story_time = excluded.in_story_time, \
                   updated_at_turn = excluded.updated_at_turn",
                params![s, in_story_time, updated_at_turn],
            )
            .map_err(sq)?;
            Ok(())
        })
    }

    /// 记一幕（v49）：新建或改名第 `act_index` 幕，按行记账。现在没有发言来源的
    /// 写入方（幕是叙事决定，见 [`Self::record_settlement`]）。
    pub fn record_story_act_by(
        &self,
        session: &dio_core::session::SessionId,
        act_index: u32,
        title: &str,
        started_at_turn: &str,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        let key = act_index.to_string();
        self.write_rows(session.as_str(), &[(journal_world::T_ACTS, &key)], source, |tx| {
            tx.execute(
                "INSERT INTO story_acts (session, act_index, title, started_at_turn) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(session, act_index) DO UPDATE SET title = excluded.title, \
                   started_at_turn = excluded.started_at_turn",
                params![session.as_str(), i64::from(act_index), title, started_at_turn],
            )
            .map_err(sq)?;
            Ok(())
        })
    }

    /// ⭐ The most recent settlement for `session`, or `None` if none was recorded.
    ///
    /// Ordered by `round_index DESC`, not by `at_ms`. The two disagree exactly
    /// when rounds are backfilled or a settlement is written late; the round is
    /// what the ruler is measuring, so it is the thing to order by.
    pub fn last_settlement(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<Option<SettlementPoint>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row = conn
            .query_row(
                "SELECT round_index, turn_id, at_ms FROM world_settlements \
                 WHERE session = ?1 ORDER BY round_index DESC LIMIT 1",
                params![session.as_str()],
                |r| {
                    Ok(SettlementPoint {
                        round_index: r.get::<_, i64>(0)? as u32,
                        turn_id: r.get(1)?,
                        at_ms: r.get::<_, i64>(2)? as u64,
                    })
                },
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row)
    }

    /// ⭐ Which round this session is on, counting user turns.
    ///
    /// A round is one user message plus the whole chain of replies the director
    /// drove from it — the same unit the frontend groups by. Counting
    /// [`SourceType::UserMessage`] rows is therefore the same count, and it is
    /// computed in SQL rather than by loading turns, because the question
    /// stays constant while the story does not: every tool iteration of a long
    /// round asks again, and a scan of a 700-turn transcript on each one is a
    /// cost that buys nothing.
    ///
    /// Superseded rows are skipped. `/retry` and `/edit` leave the replaced turn
    /// on disk with `superseded_by` set, and counting it would give a story the
    /// extra round that was taken back — so a session where the user edited
    /// their message twice reports one round, not three.
    ///
    /// # Known limit: the boundaries are read, not recorded
    ///
    /// Nothing stores which turn *closed* a round, so a round is inferred from
    /// the next user turn's existence. Two cases follow from that and are not
    /// fixed here:
    ///
    /// - A user message the runtime never answered — an interrupted stream, a
    ///   turn still generating — has no follower, so the count below does not
    ///   include it. `round_index` is therefore "completed rounds + 1", which
    ///   is the round the story is *currently in* rather than the number of
    ///   things the user typed.
    /// - A `/edit` that rewrites an *earlier* user message appends its
    ///   replacement at the end of the transcript, so the replacement sits
    ///   after the rounds it belongs to. The count stays right (the superseded
    ///   original is skipped) but the replacement is at the wrong end of the
    ///   story, which is a property of the append-only transcript rather than
    ///   of this count.
    ///
    /// Recording a real `round_index` on each turn is the fix, and it belongs
    /// with the v23 writer rather than here.
    pub fn current_round_index(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<u32, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        // `idx_turns_session` is on `(session, seq)`, so the scan below is
        // index-only in the sense that matters: it walks the session's rows and
        // no table-wide pages.
        let completed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM turns \
                 WHERE session = ?1 AND kind = 'UserMessage' AND superseded_by = ''",
                params![session.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        // +1 for the round in progress: the empty session is round 1, not
        // round 0, because a user who has typed nothing yet is at the start of
        // the first round and not past the end of one.
        let current = (completed as u64).saturating_add(1);
        u32::try_from(current).map_err(|e| StoreError::Sqlite(e.to_string()))
    }

    /// ⭐ The session's turns folded into narrative groups, oldest first.
    ///
    /// A "group" is one user input plus every reply the director drove out of
    /// it — the causal unit of a multi-character turn, not one message. The
    /// frontend renders these as one block with a cue rail, so it needs the
    /// grouping decided once, in the store, rather than re-derived per view and
    /// drifted between views.
    ///
    /// Boundaries: a `UserMessage` that is not superseded opens a group, and the
    /// group closes on the next such line. Rows `superseded_by` names are not
    /// narrative facts — `/retry` and `/edit` leave the replaced row in place as
    /// evidence, and a group that counted one would show a reply nobody saw.
    ///
    /// A **replaced user line** is skipped the same way, and this is what makes
    /// a rewritten round stay one round. `/retry` and `/edit` rewrite the
    /// user's line where it stands: the old row stays on disk as evidence and
    /// the new row takes its position. The old row must not open a group — it
    /// is not a round, it is the history of one — and it must not close the
    /// group before it either, because the *replacement* is the line that
    /// opens that round.
    ///
    /// No new column and no `group_id` on `turns`: the transcript is
    /// append-only by contract, and a row is already unambiguously placed by
    /// its own `seq` and the user line that precedes it. The id returned here
    /// is that user line's `seq`, which is stable across reads for as long as
    /// the transcript is.
    pub fn turn_groups(
        &self,
        session: &dio_core::session::SessionId,
        limit: usize,
    ) -> Result<Vec<TurnGroup>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, seq, kind, speaker, superseded_by, scene_id FROM turns \
                 WHERE session = ?1 ORDER BY seq ASC",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        let mut groups: Vec<TurnGroup> = Vec::new();
        let mut open: Option<TurnGroup> = None;
        let mut round: u32 = 0;

        for row in rows {
            let (id, seq, kind, speaker, superseded_by, scene_id) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            let is_user = kind == "UserMessage";

            if is_user {
                //  A user line that was **replaced** does not open a group.
                //
                //  The doc above says "a `UserMessage` that is not superseded
                //  opens a group", and the code did not say it: a replaced
                //  user line opened one too, so an in-place rewrite left an
                //  empty group behind at the end of the story — the round
                //  that was just redone, and then a second round for a line
                //  that is history.
                //
                //  It matters because the redone round has to *stay* the last
                //  round. `/retry` and `/edit` rewrite the user's line where
                //  it stands and withdraw that round's replies, and the
                //  reader has to see one round at the end of the story, not
                //  two.
                //
                //  A replaced line does not close the open group either: the
                //  round it belonged to is still the round that follows the
                //  previous one, and the *replacement* is the line that opens
                //  it. So the group is closed when the replacement arrives,
                //  not when the original is parked.
                if !superseded_by.is_empty() {
                    continue;
                }
                // Close the group being built, then open a new one. The seq of
                // the user line is the group's key, so the same transcript
                // always produces the same ids.
                if let Some(g) = open.take() {
                    groups.push(g);
                }
                round += 1;
                open = Some(TurnGroup {
                    group_id: format!("g_{seq}"),
                    user_turn_id: Some(id),
                    turn_ids: vec![],
                    // 这一组从哪个场景开始：开组那一行自己的场景。用户是
                    // 说话人，所以这是玩家当时站的地方 —— 也正是读者在分组
                    // 头上期望看到的那一间。空串是「当时没有人被记录位置」，
                    // 不是错误。
                    scene_at_start: scene_id,
                    reply_count: 0,
                    round_index: round,
                });
                continue;
            }

            // A character reply belongs to whichever group is open. Rows named
            // by `superseded_by` are skipped entirely: they were replaced, and
            // counting one would put a reply nobody saw into the narrative.
            if !superseded_by.is_empty() {
                continue;
            }
            if let Some(g) = open.as_mut() {
                g.turn_ids.push(id);
                g.reply_count += 1;
                let _ = speaker;
            } else {
                // Replies before the first user line (a story opened with a
                // cold start) still need a home, or they would vanish.
                open = Some(TurnGroup {
                    group_id: format!("g_{seq}"),
                    user_turn_id: None,
                    turn_ids: vec![id],
                    scene_at_start: scene_id,
                    reply_count: 1,
                    round_index: 0,
                });
            }
        }
        if let Some(g) = open.take() {
            groups.push(g);
        }

        // `limit` counts groups, not rows — a `LIMIT` in the SQL would cut the
        // turn rows and return a half-built first group, which is worse than
        // no limit at all. Crop here instead, keeping the tail: the live end of
        // the story is what a reader wants, not what they scrolled past.
        if groups.len() > limit {
            let drop = groups.len() - limit;
            groups.drain(0..drop);
        }
        Ok(groups)
    }

    /// ⭐ How many times each character spoke in the recent `limit` groups.
    ///
    /// The number the director bar needs to show a rotation that has gone
    /// lopsided: a session where one character has answered eleven of the
    /// last twelve replies is round-robin that has quietly stopped working,
    /// and `reply_count` per group cannot show it — it reports how busy a
    /// *group* was, not who was busy.
    ///
    /// Reuses [`Self::turn_groups`]' grouping rather than a second SQL window:
    /// "the recent N groups" must mean the same thing in both places, or the
    /// stats and the cue rail would disagree about which replies are recent.
    /// That is also where superseded rows are excluded, so a `/retry` nobody
    /// saw never lands in a count.
    ///
    /// Speakers with a zero count are absent, not reported as zero: the caller
    /// builds a proportion bar, and a placeholder row would be a bar segment
    /// for somebody who has not spoken. Counts sum to the session's reply
    /// count in the window; the user is not a speaker here.
    pub fn speaker_stats(
        &self,
        session: &dio_core::session::SessionId,
        limit: usize,
    ) -> Result<Vec<(String, u32)>, StoreError> {
        let groups = self.turn_groups(session, limit)?;
        // The whole window, as turn ids: the set of replies the recent groups
        // hold is what defines "recent" here, so grouping and stats cannot
        // disagree about it.
        let wanted: std::collections::HashSet<&str> = groups
            .iter()
            .flat_map(|g| g.turn_ids.iter().map(String::as_str))
            .collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT id, speaker FROM turns WHERE session = ?1")
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        let mut tally: Vec<(String, u32)> = Vec::new();
        for row in rows {
            let (id, speaker) = row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            if !wanted.contains(id.as_str()) {
                continue;
            }
            if let Some(slot) = tally.iter_mut().find(|(s, _)| *s == speaker) {
                slot.1 += 1;
            } else {
                tally.push((speaker, 1));
            }
        }
        // Loudest first: the bar's lead row is the imbalance the user opened
        // it to see, and it should not be the one they have to scan for.
        tally.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(tally)
    }

    /// Persist one directed relationship: `owner`'s own feeling about `target`.
    ///
    /// Upsert on `(session, owner, target)`, so re-reading a feeling replaces
    /// it instead of accumulating a second row for the same pair. `owner` and
    /// `target` are both explicit parameters rather than being inferred from a
    /// state blob, which is what keeps A → B and B → A in two rows: the
    /// database has no representation of "the relationship between these two"
    /// to overwrite.
    ///
    /// The caller must be the owner. Nothing here checks *who* is writing —
    /// the direction lives in the argument, and the only production writer is
    /// the owning character's own Chat LLM via `set_own_relationship`.
    pub fn save_relationship(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
        target: &dio_core::session::CharacterId,
        summary: &str,
    ) -> Result<(), StoreError> {
        self.save_relationship_by(session, owner, target, summary, &StateSource::user())
    }

    /// [`Self::save_relationship`]，按 `source` 记流水。
    pub fn save_relationship_by(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
        target: &dio_core::session::CharacterId,
        summary: &str,
        source: &StateSource,
    ) -> Result<(), StoreError> {
        if owner == target {
            return Err(StoreError::Sqlite(
                "a relationship must have a target other than its owner".into(),
            ));
        }
        self.write_tx(|conn| {
            let captured = state_journal::capture_relationship(
                conn,
                session.as_str(),
                owner.as_str(),
                target.as_str(),
            )
            .map_err(sq)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .to_string();
            conn.execute(
                "INSERT INTO character_relationships (session, owner, target, summary, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session, owner, target) DO UPDATE SET
               summary = excluded.summary,
               updated_at = excluded.updated_at",
                params![
                    session.as_str(),
                    owner.as_str(),
                    target.as_str(),
                    summary,
                    now,
                ],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), vec![captured], source).map_err(sq)?;
            Ok(())
        })
    }

    /// Every relationship `owner` holds, for one session.
    ///
    /// Scoped by `owner` in the query, so this can only ever return rows this
    /// character wrote. There is deliberately no "load all relationships" or
    /// "load the relationship between two characters" method: a caller that
    /// wanted another character's opinion would have nothing to call.
    ///
    /// The returned rows may name a `target` that is no longer bound — the
    /// caller decides what to do with a dangling referent (the chat loop drops
    /// it rather than restoring a feeling about nobody).
    pub fn load_relationships(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
    ) -> Result<Vec<dio_core::scope::DirectedRelationship>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT target, summary FROM character_relationships
                 WHERE session = ?1 AND owner = ?2
                 ORDER BY rowid",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str(), owner.as_str()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (target, summary) = row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            out.push(dio_core::scope::DirectedRelationship::new(
                owner.clone(),
                dio_core::session::CharacterId::new(target),
                summary,
            ));
        }
        Ok(out)
    }

    /// Drop every relationship `owner` holds. Used when a character leaves the
    /// session, so a later return does not resurrect a stale first impression.
    ///
    /// 流水记 `actor = user`（离场是主人的决定），每条删掉的关系一行。
    pub fn clear_relationships(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
    ) -> Result<(), StoreError> {
        self.write_tx(|conn| {
            let targets: Vec<String> = {
                let mut stmt = conn
                    .prepare(
                        "SELECT target FROM character_relationships \
                         WHERE session = ?1 AND owner = ?2 ORDER BY rowid",
                    )
                    .map_err(sq)?;
                let rows = stmt
                    .query_map(params![session.as_str(), owner.as_str()], |r| r.get(0))
                    .map_err(sq)?;
                rows.collect::<rusqlite::Result<Vec<String>>>()
                    .map_err(sq)?
            };
            let mut captured = Vec::with_capacity(targets.len());
            for t in &targets {
                captured.push(
                    state_journal::capture_relationship(conn, session.as_str(), owner.as_str(), t)
                        .map_err(sq)?,
                );
            }
            conn.execute(
                "DELETE FROM character_relationships WHERE session = ?1 AND owner = ?2",
                params![session.as_str(), owner.as_str()],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), captured, &StateSource::user())
                .map_err(sq)?;
            Ok(())
        })
    }

    /// Drop **one** relationship `owner` holds toward `target`.
    ///
    /// [`Self::clear_relationships`] 是「离场清场」用的整段删除；这条是主人
    /// 在界面里删掉单条感觉用的。两个都存在，因为它们回答两个问题。
    pub fn delete_relationship(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
        target: &dio_core::session::CharacterId,
    ) -> Result<(), StoreError> {
        self.write_tx(|conn| {
            let captured = state_journal::capture_relationship(
                conn,
                session.as_str(),
                owner.as_str(),
                target.as_str(),
            )
            .map_err(sq)?;
            conn.execute(
                "DELETE FROM character_relationships \
                 WHERE session = ?1 AND owner = ?2 AND target = ?3",
                params![session.as_str(), owner.as_str(), target.as_str()],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(conn, session.as_str(), vec![captured], &StateSource::user())
                .map_err(sq)?;
            Ok(())
        })
    }

    /// Save one Chat→Memory mark (feat/llm-tools Phase 3).
    ///
    /// The chat LLM's "worth remembering" hint. Delivered to the write LLM at
    /// most once: [`Self::pending_marks_for`] returns only `consumed = 0` rows
    /// and [`Self::mark_consumed`] flips them after a pass has seen them.
    pub fn save_marked_memory(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        body: &str,
        reason: &str,
        turn_seq: u64,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        conn.execute(
            "INSERT INTO marked_memories (session, character, body, reason, turn_seq, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                session.as_str(),
                character.as_str(),
                body,
                reason,
                turn_seq,
                now
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// The unconsumed marks for one scope, oldest first, at most `limit`.
    pub fn pending_marks_for(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        limit: usize,
    ) -> Result<Vec<MarkedMemory>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, body, reason, turn_seq FROM marked_memories \
                 WHERE session = ?1 AND character = ?2 AND consumed = 0 \
                 ORDER BY id LIMIT ?3",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(
                params![session.as_str(), character.as_str(), (limit as i64)],
                |r| {
                    Ok(MarkedMemory {
                        id: r.get(0)?,
                        body: r.get(1)?,
                        reason: r.get(2)?,
                        turn_seq: r.get(3)?,
                    })
                },
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// Flip marks to consumed after a pass has seen them.
    pub fn mark_consumed(&self, ids: &[i64]) -> Result<(), StoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        // ids come from our own SELECT; they are integers, never user text.
        let placeholders = vec!["?"; ids.len()].join(",");
        let sql = format!("UPDATE marked_memories SET consumed = 1 WHERE id IN ({placeholders})");
        let params: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
        conn.execute(&sql, params.as_slice())
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Append one state-history row (feat/llm-tools Phase 3).
    ///
    /// Append-only: there is no UPDATE path, and the current `character_states`
    /// row and this log are written together by the caller so the log can be
    /// replayed to verify the present.
    pub fn append_state_history(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        health: dio_core::session::position::HealthStatus,
        position: &dio_core::session::position::CharacterPosition,
        reason: &str,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        conn.execute(
            "INSERT INTO state_history \
             (session, character, health, realm, zone, scene, detail, reason, changed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session.as_str(),
                character.as_str(),
                health_to_str(health),
                position.realm.as_str(),
                position.zone.as_str(),
                position.scene.as_str(),
                position.detail.as_ref().map(|d| d.as_str()).unwrap_or(""),
                reason,
                now
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Append one state-history row, stamped with the turn it happened at.
    ///
    /// `at_seq` is the seq of the newest turn that had been written when the
    /// change happened. It is what lets a perspective ask "what had happened
    /// before I got here" without a clock — see [`crate::sqlite::schema`]'s
    /// v29 note for why a timestamp cannot answer that question here.
    pub fn append_state_history_at(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        health: dio_core::session::position::HealthStatus,
        position: &dio_core::session::position::CharacterPosition,
        reason: &str,
        at_seq: u64,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        conn.execute(
            "INSERT INTO state_history \
             (session, character, health, realm, zone, scene, detail, reason, changed_at, at_seq) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                session.as_str(),
                character.as_str(),
                health_to_str(health),
                position.realm.as_str(),
                position.zone.as_str(),
                position.scene.as_str(),
                position.detail.as_ref().map(|d| d.as_str()).unwrap_or(""),
                reason,
                now,
                at_seq as i64
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// The transcript's own "now" for `session`: the `seq` of the newest turn
    /// still in the current version of the conversation, or `0` when nothing
    /// has been said yet.
    ///
    /// This is the anchor every state change is stamped with. A wall-clock
    /// timestamp cannot serve: `turns.created_at` is in-world time and is
    /// usually absent by design, while `state_history.changed_at` is
    /// milliseconds — two coordinate systems, no shared axis. `seq` is the one
    /// ordering both tables can agree on.
    ///
    /// `superseded_by = ''` for the same reason [`Self::recent_turns`] uses it:
    /// a withdrawn line is not part of what the conversation *is*, so it cannot
    /// be the moment a move happened in.
    pub fn latest_turn_seq(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<u64, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let seq: Option<i64> = conn
            .query_row(
                "SELECT MAX(seq) FROM turns WHERE session = ?1 AND superseded_by = ''",
                params![session.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(seq.map(|v| v.max(0) as u64).unwrap_or(0))
    }

    /// Every recorded stop on `character`'s trail through `session`, oldest
    /// first, as `(at_seq, scene)` where `scene` is `realm/zone/scene`.
    ///
    /// The reader half of [`Self::append_state_history_at`], and what
    /// [`dio_core::memory::SceneTrail`] is built from. A move wrote the seq of
    /// the newest turn at the time, so a stop is directly comparable with
    /// `TurnRecord::seq` — which is the whole reason `at_seq` exists.
    ///
    /// Ordered by `id` rather than by `at_seq`: two changes can share a seq (a
    /// rough on the same turn), and the row written later must win. `id` is the
    /// insertion order, `at_seq` is not.
    ///
    /// A row whose position has an empty tier renders as `""` — "not placed",
    /// the same value a turn's `scene_id` carries when its speaker had no
    /// position. Empty is absence, not agreement.
    ///
    /// No limit. A session's moves are counted in moves, not in turns, and a
    /// cap would silently misreport every seq older than the oldest stop kept.
    pub fn scene_trail(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
    ) -> Result<Vec<(u64, String, bool)>, StoreError> {
        let open: std::collections::HashSet<String> = self
            .open_place_paths(session.as_str())
            .unwrap_or_default()
            .into_iter()
            .collect();
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT at_seq, realm, zone, scene, health, detail FROM state_history \
                 WHERE session = ?1 AND character = ?2 ORDER BY id ASC",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str(), character.as_str()], |r| {
                let at_seq: i64 = r.get(0)?;
                let realm: String = r.get(1)?;
                let zone: String = r.get(2)?;
                let scene: String = r.get(3)?;
                let health: String = r.get(4)?;
                let detail: String = r.get(5)?;
                let placed = if realm.is_empty() || zone.is_empty() || scene.is_empty() {
                    String::new()
                } else {
                    format!("{realm}/{zone}/{scene}")
                };
                //  隔音的处是自己的一间屋（v46）。与 `turns.scene_id` 同一口径。
                let placed = hearing_path(&placed, &detail, &open);
                //  这一条记录的状态能不能参与对话（与写入簇时的口径同一句）：
                //  昏迷/死亡/睡着不能。用户永远是能参与的 —— 说话的是屏幕前
                //  的人，它的「昏迷」只是叙事。
                let active = character.is_user()
                    || dio_core::session::position::is_communicative(health_from_str(&health));
                Ok((at_seq.max(0) as u64, placed, active))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// Record what one character could see of one turn when it was rendered.
    ///
    /// Upsert on `(session, turn_id, observer_character)`, so re-rendering the
    /// same turn for the same observer replaces the verdict instead of
    /// accumulating a second row. Positions move between renders — a character
    /// who was in the next room when a line was said may be standing beside
    /// the speaker by the time it is rendered again — and the row has to hold
    /// the *latest* judgement rather than a pile of historical ones. Which
    /// render is the latest is a question this store does not answer for free:
    /// there is no timestamp, because nothing has ever needed "when was this
    /// judged" and a column that exists for a hypothetical reader is a column
    /// someone will eventually read as authoritative.
    ///
    /// The verdict vocabulary is documented with the table (`SCHEMA_V24`):
    /// `full`, `dropped`, `unknown`, `own`. Nothing here constrains the string
    /// — the store records the chat loop's judgement, it does not make one.
    ///
    /// # Errors
    ///
    /// Returns a store error. A *failure* is left to surface rather than being
    /// logged and swallowed: a rendering that cannot say what it showed is a
    /// rendering whose audit trail has a hole in it, and the caller decides
    /// whether that hole is survivable. Do not reach for
    /// `map_err(|_| ())` at the call site to make a chat turn survive it.
    pub fn record_visibility(
        &self,
        session: &dio_core::session::SessionId,
        turn_id: &str,
        observer: &dio_core::session::CharacterId,
        verdict: &str,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "INSERT INTO turn_visibility (session, turn_id, observer_character, verdict)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session, turn_id, observer_character) DO UPDATE SET
               verdict = excluded.verdict",
            params![session.as_str(), turn_id, observer.as_str(), verdict,],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Record one render's worth of verdicts in a single transaction.
    ///
    /// The whole of why this exists rather than a loop over
    /// [`Self::record_visibility`]: the verdicts are produced by the chat
    /// loop's history rebuild, which walks **every character × every turn in
    /// the window** on every single reply. Calling the single-row writer
    /// there would put a synchronous `INSERT` per (character, turn) pair on
    /// the hot path — a 20-turn window with a cast of four is 80 writes per
    /// reply, each paying a lock acquire and a disk sync. One transaction
    /// with one prepared statement makes it 80 cheap row writes and one
    /// commit.
    ///
    /// Semantics are exactly [`Self::record_visibility`]'s, per row: the
    /// upsert replaces on `(session, turn_id, observer_character)`, and a
    /// `verdict` outside the three the schema names is stored as given —
    /// judge at the call site, not here.
    ///
    /// An empty slice writes nothing and does not open a transaction.
    ///
    /// # Errors
    ///
    /// Returns a store error. The batch is atomic: a failure mid-way rolls
    /// back the whole render rather than leaving half an audit trail, for
    /// the same reason [`Self::record_visibility`] refuses to swallow a
    /// failure — a partial record of what was shown is worse than a
    /// missing one, because it reads as truth.
    pub fn record_visibility_batch(
        &self,
        session: &dio_core::session::SessionId,
        verdicts: &[(String, String, &str)],
    ) -> Result<(), StoreError> {
        if verdicts.is_empty() {
            return Ok(());
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO turn_visibility (session, turn_id, observer_character, verdict)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(session, turn_id, observer_character) DO UPDATE SET
                       verdict = excluded.verdict",
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            for (turn_id, observer, verdict) in verdicts {
                stmt.execute(params![
                    session.as_str(),
                    turn_id.as_str(),
                    observer.as_str(),
                    verdict,
                ])
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            }
        }
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// The visibility verdicts for `turn_ids`, as `(turn_id, observer, verdict)`.
    ///
    /// The reader half of [`Self::record_visibility`], and the one the
    /// "视角高亮" frontend hits: it wants a whole batch of turns rendered at
    /// once, so it asks once for the window rather than once per turn.
    ///
    /// Ordered by `turn_id` then `observer_character`, which makes the result
    /// a function of the table alone: two calls on unchanged data return the
    /// same rows in the same order, and a renderer can use a pair as a stable
    /// key.
    ///
    /// An unknown turn id is simply absent from the result rather than an
    /// error. "No verdict was recorded" is the truthful answer for a turn that
    /// was never rendered to anyone — the frontend draws nothing, which is what
    /// "nothing was recorded" means.
    ///
    /// # Errors
    ///
    /// Returns a store error.
    pub fn visibility_map(
        &self,
        session: &dio_core::session::SessionId,
        turn_ids: &[String],
    ) -> Result<Vec<(String, String, String)>, StoreError> {
        if turn_ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        // Turn ids come from our own transcript read, but they are still
        // caller-supplied text landing inside a statement. They are bound, not
        // pasted: the placeholders below are `?` marks and the ids travel as
        // parameters, so a transcript holding an id with a quote in it is a
        // value and not a second statement.
        let placeholders = vec!["?"; turn_ids.len()].join(",");
        let sql = format!(
            "SELECT turn_id, observer_character, verdict FROM turn_visibility
             WHERE session = ? AND turn_id IN ({placeholders})
             ORDER BY turn_id, observer_character"
        );
        // `as_str` borrows from `session`, which outlives this scope; the
        // temporary is bound so the `&dyn ToSql` stays valid for the query.
        let session_id: &str = session.as_str();
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(1 + turn_ids.len());
        params.push(&session_id as &dyn rusqlite::ToSql);
        for id in turn_ids {
            params.push(id as &dyn rusqlite::ToSql);
        }
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params.as_slice(), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// The most recent `limit` state-history rows for one character, newest first.
    pub fn state_history_for(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        limit: usize,
    ) -> Result<Vec<StateHistoryEntry>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT health, realm, zone, scene, detail, reason, changed_at FROM state_history \
                 WHERE session = ?1 AND character = ?2 \
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(
                params![session.as_str(), character.as_str(), (limit as i64)],
                |r| {
                    Ok(StateHistoryEntry {
                        health: r.get(0)?,
                        realm: r.get(1)?,
                        zone: r.get(2)?,
                        scene: r.get(3)?,
                        detail: r.get(4)?,
                        reason: r.get(5)?,
                        changed_at: r.get(6)?,
                    })
                },
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }
}

// Divergence counter persistence (v11, debt-2 phase 6).
//
// Implements `dio_core::divergence::DivergenceStore` so the counter's streaks
// live in SQLite between runs. Without this, "consecutive divergent
// observations" would be defeated by a restart: the streak would reset on every
// launch and a character could drift forever without ever reaching a threshold.
impl dio_core::divergence::DivergenceStore for SqliteCharacterMemoryRepository {
    fn load_divergence_counts(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<Vec<(dio_core::session::CharacterId, String, u32)>, String> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT character, field, count FROM divergence_counters \
                 WHERE session = ?1 ORDER BY character, field",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (character, field, count) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
            // A negative count cannot be written by the counter, and a row that
            // somehow holds one is clamped rather than surfaced: a corrupt
            // counter must not become a negative "streak".
            //
            // `from_key` filters out rows nobody declared as a divergence
            // field. `divergence_counters` is a shared table: the role-world
            // round tally borrows it because both are a per-character,
            // per-session integer that must survive a restart, and it keys its
            // row as field='role_world'. Without this filter that row came back
            // here and reached the UI as an English label climbing toward 20 and
            // 50 — a number about how far a character has wandered, shown in a
            // panel about a character's relationship and mood.
            //
            // Filtering by `from_key` rather than by naming `role_world` is the
            // point: any borrowed counter drops out on its own, and the next one
            // does too without a second edit. An exclusion list would have
            // needed editing for every borrower, which is the same mistake as
            // leaving the write un-persisted — a convention in prose that nothing
            // enforces.
            if dio_core::divergence::DivergenceField::from_key(&field).is_none() {
                continue;
            }
            out.push((
                dio_core::session::CharacterId::new(character),
                field,
                count.max(0) as u32,
            ));
        }
        Ok(out)
    }

    fn store_divergence_count(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        field: &str,
        count: u32,
    ) -> Result<(), String> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        // SET, not increment. The caller passes the current streak, so
        // writing the same value twice must leave one row holding that value —
        // an accumulating UPDATE here would double a streak on every persist.
        conn.execute(
            "INSERT INTO divergence_counters (session, character, field, count, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(session, character, field) DO UPDATE SET \
               count = excluded.count, updated_at = excluded.updated_at",
            params![
                session.as_str(),
                character.as_str(),
                field,
                (count as i64),
                now
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        Ok(())
    }

    fn delete_divergence_count(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        field: &str,
    ) -> Result<(), String> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        conn.execute(
            "DELETE FROM divergence_counters WHERE session = ?1 AND character = ?2 AND field = ?3",
            params![session.as_str(), character.as_str(), field],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        Ok(())
    }
}

// Map state persistence (v9): map_states + pending_map_changes.
//
// # One map per world (#60)
//
// Every function in this block takes the session first, and that is not a
// convenience parameter: v9 created these tables without a `session` column, so
// the map was a single global object. A zone proposed in one story was listed for
// approval in every other story, and approving it in the wrong one mutated the
// map of whichever world happened to be open.
//
// v27 rebuilt both tables with `session` in the primary key. Reads are therefore
// scoped by session; writes are scoped by session *and* by the `sessions` row
// existing (the foreign key makes a write for an unknown world an error rather
// than a silent insert into a world that does not exist).
impl SqliteCharacterMemoryRepository {
    pub fn load_map_state(&self, session: &str, id: &str) -> Result<Option<MapState>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<(i64, String, String, String, String, String, String)> = conn
            .query_row(
                "SELECT layer, id, parent_id, name, description, status, source FROM map_states WHERE session = ?1 AND id = ?2",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row.map(
            |(layer, id, parent_id, name, description, status, source)| MapState {
                layer,
                id,
                parent_id,
                name,
                description,
                status,
                source,
            },
        ))
    }

    pub fn list_map_children(
        &self,
        session: &str,
        parent_id: &str,
    ) -> Result<Vec<MapState>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT layer, id, parent_id, name, description, status, source FROM map_states WHERE session = ?1 AND parent_id = ?2 ORDER BY layer, name",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session, parent_id], |row| {
                Ok(MapState {
                    layer: row.get(0)?,
                    id: row.get(1)?,
                    parent_id: row.get(2)?,
                    name: row.get(3)?,
                    description: row.get(4)?,
                    status: row.get(5)?,
                    source: row.get(6)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// 这个会话的**全部存活地图节点**（所有层，`status = 'active'`）。
    ///
    /// 场景树的正本：地图节点先于任何角色存在，空节点也是节点。
    /// 角色站位只说明「谁站在上面」，不决定节点在不在。
    pub fn list_map_nodes(&self, session: &str) -> Result<Vec<MapState>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT layer, id, parent_id, name, description, status, source FROM map_states WHERE session = ?1 AND status = 'active' ORDER BY layer, name",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session], |row| {
                Ok(MapState {
                    layer: row.get(0)?,
                    id: row.get(1)?,
                    parent_id: row.get(2)?,
                    name: row.get(3)?,
                    description: row.get(4)?,
                    status: row.get(5)?,
                    source: row.get(6)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// 打开了「与上层互通」的第四级地点，按名字路径（`界/域/场/处`）。
    ///
    /// 没列在这里的处都隔音（所有者 2026-12-27）。读不到表（极老的库）按空处理。
    pub fn open_place_paths(&self, session: &str) -> Result<Vec<String>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT path FROM place_acoustics WHERE session = ?1 AND open_to_parent = 1 ORDER BY path")
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session], |r| r.get::<_, String>(0))
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// 设一个第四级地点是否与上层互通。`path` 是 `界/域/场/处` 四段名字。
    pub fn set_place_open_to_parent(
        &self,
        session: &str,
        path: &str,
        open: bool,
    ) -> Result<(), StoreError> {
        if path.split('/').count() != 4 || path.split('/').any(|s| s.trim().is_empty()) {
            return Err(StoreError::Sqlite(
                "只有第四级地点（处）能设隔音".to_string(),
            ));
        }
        //  主人在地图上拨的开关：记 `user`，删除对话不撤（v49）。
        self.write_rows(session, &[(journal_world::T_ACOUSTICS, path)], &StateSource::user(), |conn| {
        conn.execute(
            "INSERT INTO place_acoustics (id, session, path, open_to_parent) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(session, path) DO UPDATE SET open_to_parent = excluded.open_to_parent",
            params![format!("{session}\u{1}{path}"), session, path, i64::from(open)],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
        })
    }

    /// 这个会话的地图是不是「完全为空」：一个有内容的存活节点都没有。
    ///
    /// 为真时这个世界是一屋，所有按地点的视角闸都放行。判据本身在
    /// [`dio_core::session::scene_map::scene_map_is_empty`]，这里只负责把节点
    /// 读出来交给它 —— 一条规则，一处实现。
    pub fn scene_map_is_empty(&self, session: &str) -> Result<bool, StoreError> {
        let nodes = self.list_map_nodes(session)?;
        Ok(dio_core::session::scene_map::scene_map_is_empty(
            nodes
                .iter()
                .map(|node| dio_core::session::scene_map::MapNodeContent {
                    name: &node.name,
                    description: &node.description,
                    status: &node.status,
                }),
        ))
    }

    pub fn list_map_by_layer(
        &self,
        session: &str,
        layer: i64,
    ) -> Result<Vec<MapState>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT layer, id, parent_id, name, description, status, source FROM map_states WHERE session = ?1 AND layer = ?2 AND status = 'active' ORDER BY name",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session, layer], |row| {
                Ok(MapState {
                    layer: row.get(0)?,
                    id: row.get(1)?,
                    parent_id: row.get(2)?,
                    name: row.get(3)?,
                    description: row.get(4)?,
                    status: row.get(5)?,
                    source: row.get(6)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)] // (session, layer, id, parent, name, description, source) 就是一行 map_states
    pub fn insert_map_state(
        &self,
        session: &str,
        layer: i64,
        id: &str,
        parent_id: Option<&str>,
        name: &str,
        description: Option<&str>,
        source: &str,
    ) -> Result<(), StoreError> {
        self.insert_map_state_by(
            session,
            layer,
            id,
            parent_id,
            name,
            description,
            source,
            &StateSource::system(),
        )
    }

    /// [`Self::insert_map_state`]，并按 `by` 记流水（v49，地图节点按行记账）。
    #[allow(clippy::too_many_arguments)]
    pub fn insert_map_state_by(
        &self,
        session: &str,
        layer: i64,
        id: &str,
        parent_id: Option<&str>,
        name: &str,
        description: Option<&str>,
        source: &str,
        by: &StateSource,
    ) -> Result<(), StoreError> {
        self.write_rows(session, &[(journal_world::T_MAP, id)], by, |conn| {
        conn.execute(
            "INSERT INTO map_states (session, layer, id, parent_id, name, description, status, source, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, datetime('now'))
             ON CONFLICT(session, id) DO NOTHING",
            params![session, layer, id, parent_id.unwrap_or(""), name, description.unwrap_or(""), source],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
        })
    }

    /// 新建一个地图节点。与 [`insert_map_state`] 的区别：**冲突就报错**，
    /// 不静默吞掉 —— 新建节点失败必须是用户看得见的事实。
    #[allow(clippy::too_many_arguments)] // 与 insert_map_state 同构；拆结构体会让调用方多一层包装
    pub fn create_map_node(
        &self,
        session: &str,
        layer: i64,
        id: &str,
        parent_id: Option<&str>,
        name: &str,
        description: Option<&str>,
        source: &str,
    ) -> Result<(), StoreError> {
        //  桌面端「新建地点」与 `/map add`：主人手画，记 `user`（v49）。
        self.write_rows(session, &[(journal_world::T_MAP, id)], &StateSource::user(), |conn| {
        conn.execute(
            "INSERT INTO map_states (session, layer, id, parent_id, name, description, status, source, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, datetime('now'))",
            params![session, layer, id, parent_id.unwrap_or(""), name, description.unwrap_or(""), source],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
        })
    }

    /// 把一条名字路径写进地图：**缺哪层就建哪层**。
    ///
    /// `names` 是完整路径：第 1 段界，第 2 段域，第 3 段场，第 4 段处。1–4 段都接受，
    /// 调用方负责把路径拼成它真正想写的样子 —— `/map add` 会先用用户当前所在位置
    /// 把左边补齐到四级，所以这里拿到的一定是它想写的那条路径。
    ///
    /// 每段按名字在上一层下面找，找不到就建；同级同名复用，不重复建。界已存在就
    /// 沿用它的身份与名字，不按第 1 段改名 —— 角色的 realm 词本来就不是地图节点名。
    ///
    /// 返回从界到最深一层的节点 id（与 `names` 一一对应）。
    pub fn ensure_map_path(
        &self,
        session: &str,
        names: &[&str],
        source: &str,
    ) -> Result<Vec<String>, StoreError> {
        let names: Vec<&str> = names.iter().map(|name| name.trim()).collect();
        if names.is_empty() || names.iter().any(|name| name.is_empty()) {
            return Err(StoreError::Sqlite("地图路径里有空的层级".to_string()));
        }
        if names.len() > 4 {
            return Err(StoreError::Sqlite(
                "地图一共四层（界/域/场/处），路径最多四段".to_string(),
            ));
        }

        // 界按名字找：顶层同名节点就是它，没有就新建一个界。
        //
        // 这里**不做**「顶层只有一个界就兜底」——那条兜底只服务于读旧位置
        // （`map_path::resolve_path`）。写路径时把「仙界」落到旧库那个「世界1」
        // 上，等于把用户要新建的界悄悄改名，两个地方就混成一个了。
        let realm = match self
            .list_map_children(session, "")?
            .into_iter()
            .find(|node| node.name == names[0] && node.status == "active")
        {
            Some(realm) => realm,
            None => {
                let id = mint_map_node_id(1);
                self.create_map_node(session, 1, &id, None, names[0], None, source)?;
                self.load_map_state(session, &id)?
                    .ok_or_else(|| StoreError::Sqlite("界写入后读不回来".to_string()))?
            }
        };

        let mut parent = realm.id.clone();
        let mut ids = vec![realm.id];
        for (index, name) in names.iter().enumerate().skip(1) {
            // 域 = 2，场 = 3，处 = 4。
            let layer = (index + 1) as i64;
            let existing = self
                .list_map_children(session, &parent)?
                .into_iter()
                .find(|node| node.name == *name && node.status == "active");
            let node = match existing {
                Some(node) => node,
                None => {
                    let id = mint_map_node_id(layer);
                    self.create_map_node(session, layer, &id, Some(&parent), name, None, source)?;
                    self.load_map_state(session, &id)?.ok_or_else(|| {
                        StoreError::Sqlite(format!("地图节点 {id} 写入后读不回来"))
                    })?
                }
            };
            parent = node.id.clone();
            ids.push(node.id);
        }
        Ok(ids)
    }

    pub fn seal_map_state(&self, session: &str, id: &str) -> Result<(), StoreError> {
        self.write_rows(
            session,
            &[(journal_world::T_MAP, id)],
            &StateSource::user(),
            |conn| {
                conn.execute(
                    "UPDATE map_states SET status = 'sealed' WHERE session = ?1 AND id = ?2",
                    params![session, id],
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }

    /// 改一个地图节点的名字，并把它在所有「按名字记位置」的地方一起改掉。
    ///
    /// # 为什么要级联
    ///
    /// 判定、窗口、审计、簇路径、排队中的移动请求都按 `界/域/场` 三个字符串
    /// 记位置（`character_states`、`state_history`、`turns.scene_id`、
    /// `clusters.path`、`pending_map_changes.name`）。只改 `map_states.name`
    /// 会让同一处出现两个名字：屋里的人还是旧名，用新名走进来的人是新名——
    /// 判定成两处，同处的人互相听不见（`docs/CLUSTER-DESIGN.md` §8 的
    /// 「改名撕裂」）。这里在一个事务里把这些字符串一起改写。
    ///
    /// # 级联什么、不级联什么
    ///
    /// - **域、场**：位置里存的就是地图上的共享名字，级联。
    /// - **界**：`map_path` 从不按名字找界（一个世界只有一个界），位置里的
    ///   `realm` 列是**角色自己的叫法**；界改名只动 `map_states.name`，
    ///   不去改谁的说话方式。
    ///
    /// 同名兄弟已存在时拒绝：解析按名字找子节点，两个同名兄弟会把「同一处」
    /// 变成「谁先被找到算谁」。
    pub fn rename_map_node(
        &self,
        session: &str,
        id: &str,
        new_name: &str,
    ) -> Result<MapRename, StoreError> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(StoreError::Sqlite("地图节点的名字不能为空".to_string()));
        }
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        let node: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT layer, parent_id, name FROM map_states WHERE session = ?1 AND id = ?2",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let Some((layer, parent_id, old_name)) = node else {
            return Err(StoreError::Sqlite(format!("地图上没有节点 {id}")));
        };
        if old_name == new_name {
            return Ok(MapRename {
                old_name,
                new_name: new_name.to_owned(),
                layer,
                rewritten: 0,
            });
        }
        let clash: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM map_states \
                 WHERE session = ?1 AND parent_id = ?2 AND name = ?3 AND id <> ?4",
                params![session, parent_id, new_name, id],
                |r| r.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        if clash > 0 {
            return Err(StoreError::Sqlite(format!(
                "同一层已经有叫「{new_name}」的地方了"
            )));
        }
        //  改名是主人手改：记 `user`（v49）。级联改写的位置、路径不另记账。
        let captured =
            state_journal::capture_row(&tx, session, journal_world::T_MAP, id).map_err(sq)?;
        tx.execute(
            "UPDATE map_states SET name = ?1 WHERE session = ?2 AND id = ?3",
            params![new_name, session, id],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        state_journal::commit(&tx, session, vec![captured], &StateSource::user()).map_err(sq)?;

        let mut rewritten = 0usize;
        match layer {
            LAYER_ZONE => {
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET zone = ?1 WHERE session = ?2 AND zone = ?3",
                        params![new_name, session, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET zone = ?1 WHERE session = ?2 AND zone = ?3",
                        params![new_name, session, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(&tx, session, 1, &[], &old_name, new_name)
                    .map_err(sq)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "turns",
                    "scene_id",
                    session,
                    1,
                    &[],
                    &old_name,
                    new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx,
                    "clusters",
                    "path",
                    session,
                    1,
                    &[],
                    &old_name,
                    new_name,
                )?;
                rewritten += rewrite_pending_move_paths(&tx, session, 1, &[], &old_name, new_name)?;
            }
            LAYER_SCENE => {
                //  场的父节点是域：只改「这个域下面、叫旧名」的场。别处
                //  同名的场不是这一处（解析按父子关系找）。
                let zone: Option<String> = tx
                    .query_row(
                        "SELECT name FROM map_states WHERE session = ?1 AND id = ?2",
                        params![session, parent_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                let Some(zone) = zone else {
                    return Err(StoreError::Sqlite(format!("场的父节点 {parent_id} 不见了")));
                };
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET scene = ?1 \
                         WHERE session = ?2 AND zone = ?3 AND scene = ?4",
                        params![new_name, session, zone, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET scene = ?1 \
                         WHERE session = ?2 AND zone = ?3 AND scene = ?4",
                        params![new_name, session, zone, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(
                    &tx,
                    session,
                    2,
                    &[(1, zone.as_str())],
                    &old_name,
                    new_name,
                )
                .map_err(sq)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "turns",
                    "scene_id",
                    session,
                    2,
                    &[(1, zone.as_str())],
                    &old_name,
                    new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx,
                    "clusters",
                    "path",
                    session,
                    2,
                    &[(1, zone.as_str())],
                    &old_name,
                    new_name,
                )?;
                rewritten += rewrite_pending_move_paths(
                    &tx,
                    session,
                    2,
                    &[(1, zone.as_str())],
                    &old_name,
                    new_name,
                )?;
            }
            //  界：位置里的叫法是角色自己的词，不动。
            _ => {}
        }
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(MapRename {
            old_name,
            new_name: new_name.to_owned(),
            layer,
            rewritten,
        })
    }

    /// 按**位置路径**改一个场景节点（界/域/场/处），并级联所有按名字记位置的地方。
    ///
    /// 与 [`Self::rename_map_node`] 的区别：那个从**地图节点 id** 出发（审批链上
    /// 的骨架），这个从**位置路径**出发（场景树页面看到的那棵树，是
    /// `character_states` 的投影）。两者共用同一套段改写；位置路径这条**不要求
    /// 地图上有对应节点** —— 世界可能从没审批过地图（初始站位直接写在位置里）；
    /// 地图上有同名节点的，顺带同步。
    ///
    /// `level` 与 `path` 必须一致：1 = 界，2 = 域，3 = 场，4 = 处。
    /// 改哪一层就只动那一层的位置列与路径段，别的层不碰。
    pub fn rename_place(
        &self,
        session: &str,
        level: i64,
        path: &str,
        new_name: &str,
    ) -> Result<PlaceRename, StoreError> {
        let segments: Vec<&str> = path.split('/').collect();
        if !(1..=4).contains(&level)
            || segments.len() != level as usize
            || segments.iter().any(|segment| segment.trim().is_empty())
        {
            return Err(StoreError::Sqlite("路径与层数不一致".to_string()));
        }
        let old_name = segments[(level - 1) as usize];
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(StoreError::Sqlite("场景节点的名字不能为空".to_string()));
        }
        if old_name == new_name {
            return Ok(PlaceRename {
                old_name: old_name.to_owned(),
                new_name: new_name.to_owned(),
                level,
                rewritten: 0,
            });
        }
        let realm = segments[0];
        let zone = segments.get(1).copied().unwrap_or("");
        let scene = segments.get(2).copied().unwrap_or("");

        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        //  同一层已经有叫新名字的地方 → 拒绝：改名会把两处并成一处，
        //  而那些消息、轨迹、簇会从此分不清谁在哪。
        let (clash_sql, clash_params) = match level {
            1 => (
                "SELECT COUNT(*) FROM character_states WHERE session = ?1 AND realm = ?2",
                params![session, new_name],
            ),
            2 => (
                "SELECT COUNT(*) FROM character_states \
                 WHERE session = ?1 AND realm = ?2 AND zone = ?3",
                params![session, realm, new_name],
            ),
            3 => (
                "SELECT COUNT(*) FROM character_states \
                 WHERE session = ?1 AND realm = ?2 AND zone = ?3 AND scene = ?4",
                params![session, realm, zone, new_name],
            ),
            _ => (
                "SELECT COUNT(*) FROM character_states \
                 WHERE session = ?1 AND realm = ?2 AND zone = ?3 AND scene = ?4 AND detail = ?5",
                params![session, realm, zone, scene, new_name],
            ),
        };
        let clash: i64 = tx
            .query_row(clash_sql, clash_params, |r| r.get(0))
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        if clash > 0 {
            return Err(StoreError::Sqlite(format!(
                "同一层已经有叫「{new_name}」的地方了"
            )));
        }

        let mut rewritten = 0usize;
        match level {
            1 => {
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET realm = ?1 \
                         WHERE session = ?2 AND realm = ?3",
                        params![new_name, session, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET realm = ?1 \
                         WHERE session = ?2 AND realm = ?3",
                        params![new_name, session, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(&tx, session, 0, &[], old_name, new_name)
                    .map_err(sq)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "turns",
                    "scene_id",
                    session,
                    0,
                    &[],
                    old_name,
                    new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx,
                    "clusters",
                    "path",
                    session,
                    0,
                    &[],
                    old_name,
                    new_name,
                )?;
                rewritten += rewrite_pending_move_paths(&tx, session, 0, &[], old_name, new_name)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "place_acoustics",
                    "path",
                    session,
                    0,
                    &[],
                    old_name,
                    new_name,
                )?;
                // 界自己也在地图上：改界名要同步顶层节点，否则位置说「仙界」、
                // 地图还叫「人界」，场景树会把角色挂到旧名字下面。
                if map_realm_id(&tx, session, old_name)?.is_some() {
                    rewritten += rename_map_child(&tx, session, "", old_name, new_name)?;
                }
            }
            2 => {
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET zone = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4",
                        params![new_name, session, realm, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET zone = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4",
                        params![new_name, session, realm, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(&tx, session, 1, &[(0, realm)], old_name, new_name)
                    .map_err(sq)?;
                let guards = [(0usize, realm)];
                rewritten += rewrite_path_column(
                    &tx, "turns", "scene_id", session, 1, &guards, old_name, new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx, "clusters", "path", session, 1, &guards, old_name, new_name,
                )?;
                rewritten +=
                    rewrite_pending_move_paths(&tx, session, 1, &guards, old_name, new_name)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "place_acoustics",
                    "path",
                    session,
                    1,
                    &guards,
                    old_name,
                    new_name,
                )?;
                if let Some(realm_id) = map_realm_id(&tx, session, realm)? {
                    rewritten += rename_map_child(&tx, session, &realm_id, old_name, new_name)?;
                }
            }
            3 => {
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET scene = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4 AND scene = ?5",
                        params![new_name, session, realm, zone, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET scene = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4 AND scene = ?5",
                        params![new_name, session, realm, zone, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(
                    &tx,
                    session,
                    2,
                    &[(0, realm), (1, zone)],
                    old_name,
                    new_name,
                )
                .map_err(sq)?;
                let guards = [(0usize, realm), (1usize, zone)];
                rewritten += rewrite_path_column(
                    &tx, "turns", "scene_id", session, 2, &guards, old_name, new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx, "clusters", "path", session, 2, &guards, old_name, new_name,
                )?;
                rewritten +=
                    rewrite_pending_move_paths(&tx, session, 2, &guards, old_name, new_name)?;
                rewritten += rewrite_path_column(
                    &tx,
                    "place_acoustics",
                    "path",
                    session,
                    2,
                    &guards,
                    old_name,
                    new_name,
                )?;
                //  地图上的场挂在同名域下面；域不在图上时找不到，跳过。
                if let Some(realm_id) = map_realm_id(&tx, session, realm)? {
                    if let Some(zone_id) = map_child_id(&tx, session, &realm_id, zone)? {
                        rewritten += rename_map_child(&tx, session, &zone_id, old_name, new_name)?;
                    }
                }
            }
            _ => {
                rewritten += tx
                    .execute(
                        "UPDATE character_states SET detail = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4 AND scene = ?5 AND detail = ?6",
                        params![new_name, session, realm, zone, scene, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                rewritten += tx
                    .execute(
                        "UPDATE state_history SET detail = ?1 \
                         WHERE session = ?2 AND realm = ?3 AND zone = ?4 AND scene = ?5 AND detail = ?6",
                        params![new_name, session, realm, zone, scene, old_name],
                    )
                    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                state_journal::rename_position(
                    &tx,
                    session,
                    3,
                    &[(0, realm), (1, zone), (2, scene)],
                    old_name,
                    new_name,
                )
                .map_err(sq)?;
                //  隔音的处在 `turns.scene_id` 里是第四段（v46），开关也按路径记。
                let guards = [(0usize, realm), (1usize, zone), (2usize, scene)];
                rewritten += rewrite_path_column(
                    &tx, "turns", "scene_id", session, 3, &guards, old_name, new_name,
                )?;
                rewritten += rewrite_path_column(
                    &tx,
                    "place_acoustics",
                    "path",
                    session,
                    3,
                    &guards,
                    old_name,
                    new_name,
                )?;
            }
        }
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(PlaceRename {
            old_name: old_name.to_owned(),
            new_name: new_name.to_owned(),
            level,
            rewritten,
        })
    }

    #[allow(clippy::too_many_arguments)] // 待审批项的一行就是这些列，参数面即表结构
    pub fn add_pending_map_change(
        &self,
        session: &str,
        layer: i64,
        action: &str,
        parent_id: Option<&str>,
        name: &str,
        reason: Option<&str>,
        kind: &str,
        requested_by: &str,
    ) -> Result<i64, StoreError> {
        self.add_pending_map_change_by(
            session,
            layer,
            action,
            parent_id,
            name,
            reason,
            kind,
            requested_by,
            &StateSource::user(),
        )
    }

    /// [`Self::add_pending_map_change`]，并按 `by` 记流水（v49）。角色的移动请求在
    /// 回复落库前登记，记 `self`、暂无来源，回复落库后由聊天循环补上来源；这句回复
    /// 被删时提议从待审列表撤掉。
    #[allow(clippy::too_many_arguments)]
    pub fn add_pending_map_change_by(
        &self,
        session: &str,
        layer: i64,
        action: &str,
        parent_id: Option<&str>,
        name: &str,
        reason: Option<&str>,
        kind: &str,
        requested_by: &str,
        by: &StateSource,
    ) -> Result<i64, StoreError> {
        self.write_tx(|conn| {
        conn.execute(
            "INSERT INTO pending_map_changes (session, layer, action, parent_id, name, reason, kind, requested_by, proposed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, datetime('now'))",
            params![
                session,
                layer,
                action,
                parent_id.unwrap_or(""),
                name,
                reason.unwrap_or(""),
                kind,
                requested_by
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let id = conn.last_insert_rowid();
        let created = state_journal::created_row(journal_world::T_PENDING_MAP, &id.to_string());
        state_journal::commit(conn, session, vec![created], by).map_err(sq)?;
        Ok(id)
        })
    }

    pub fn list_pending_map_changes(
        &self,
        session: &str,
    ) -> Result<Vec<PendingMapChange>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, layer, action, parent_id, name, reason, proposed_at, kind, requested_by FROM pending_map_changes WHERE session = ?1 ORDER BY id DESC",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session], |row| {
                Ok(PendingMapChange {
                    id: row.get(0)?,
                    layer: row.get(1)?,
                    action: row.get(2)?,
                    parent_id: row.get(3)?,
                    name: row.get(4)?,
                    reason: row.get(5)?,
                    proposed_at: row.get(6)?,
                    kind: row.get(7)?,
                    requested_by: row.get(8)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn approve_pending_change(&self, session: &str, id: i64) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        //  获批：记 `approved`、没有来源（§5.10：地图提议获批不记出处，删除对话不撤）。
        //  提议行的删除与新节点都是这次获批写下的。
        let approved = StateSource::new(StateActor::Approved, Vec::<String>::new());
        let id_key = id.to_string();
        let new_node = format!("map_{:08}", id);
        let mut captured =
            vec![
                state_journal::capture_row(&tx, session, journal_world::T_PENDING_MAP, &id_key)
                    .map_err(sq)?,
            ];
        let pending: Option<(i64, String, String, String)> = tx
            .query_row(
                "SELECT layer, action, parent_id, name FROM pending_map_changes WHERE session = ?1 AND id = ?2",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        if let Some((layer, action, parent_id, name)) = pending {
            if action == "add" {
                // The new node's id is derived from the pending row's id, so it
                // is only unique per world — which is what `map_{:08}` now
                // means. Under v9's global primary key two worlds approving
                // their own change #1 would collide on `map_00000001`; the
                // `ON CONFLICT(session, id)` below turns that into a no-op
                // rather than an error, but the (session, id) key makes the
                // collision impossible in the first place.
                let new_id = new_node.clone();
                captured.push(
                    state_journal::capture_row(&tx, session, journal_world::T_MAP, &new_id)
                        .map_err(sq)?,
                );
                tx.execute(
                    "INSERT INTO map_states (session, layer, id, parent_id, name, status, source, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'active', 'state_llm', datetime('now'))
                     ON CONFLICT(session, id) DO NOTHING",
                    params![session, layer, new_id, parent_id, name],
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            }
            tx.execute(
                "DELETE FROM pending_map_changes WHERE session = ?1 AND id = ?2",
                params![session, id],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            state_journal::commit(&tx, session, captured, &approved).map_err(sq)?;
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        }
        Ok(())
    }

    /// 驳回（或作废）一条待审地图提议：主人的决定，记 `user`（v49）。
    pub fn reject_pending_change(&self, session: &str, id: i64) -> Result<(), StoreError> {
        let key = id.to_string();
        self.write_rows(
            session,
            &[(journal_world::T_PENDING_MAP, &key)],
            &StateSource::user(),
            |conn| {
                conn.execute(
                    "DELETE FROM pending_map_changes WHERE session = ?1 AND id = ?2",
                    params![session, id],
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }

    pub fn latest_pending_change(
        &self,
        session: &str,
    ) -> Result<Option<PendingMapChange>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<PendingChangeRow> = conn
            .query_row(
                "SELECT id, layer, action, parent_id, name, reason, proposed_at, kind, requested_by FROM pending_map_changes WHERE session = ?1 ORDER BY id DESC LIMIT 1",
                params![session],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(row.map(
            |(id, layer, action, parent_id, name, reason, proposed_at, kind, requested_by)| {
                PendingMapChange {
                    id,
                    layer,
                    action,
                    parent_id,
                    name,
                    reason,
                    proposed_at,
                    kind,
                    requested_by,
                }
            },
        ))
    }

    /// Stage a character's proposal to change another character's state.
    /// The proposal is not applied here — only the owner's approval writes
    /// the objective state layer. Returns the new row id.
    #[allow(clippy::too_many_arguments)]
    pub fn add_pending_state_change(
        &self,
        session: &str,
        target_id: &str,
        field: &str,
        before: &str,
        after: &str,
        reason: &str,
        proposed_by: &str,
    ) -> Result<i64, StoreError> {
        self.add_pending_state_change_by(
            session,
            target_id,
            field,
            before,
            after,
            reason,
            proposed_by,
            &StateSource::new(StateActor::SelfWrite, Vec::<String>::new()),
        )
    }

    /// [`Self::add_pending_state_change`]，并按 `by` 记流水（v49）。`source_turn` 列
    /// 取 `by` 的第一条来源（批准落地时那次写入以它为来源，§5.10）；提议所在的回复
    /// 被删时，提议从待审列表撤掉。
    #[allow(clippy::too_many_arguments)]
    pub fn add_pending_state_change_by(
        &self,
        session: &str,
        target_id: &str,
        field: &str,
        before: &str,
        after: &str,
        reason: &str,
        proposed_by: &str,
        by: &StateSource,
    ) -> Result<i64, StoreError> {
        let source_turn = by.turns.first().cloned().unwrap_or_default();
        self.write_tx(|conn| {
            conn.execute(
                "INSERT INTO pending_state_changes \
                 (session, target_id, field, before_value, after_value, reason, proposed_by, source_turn) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![session, target_id, field, before, after, reason, proposed_by, source_turn],
            )
            .map_err(sq)?;
            let id = conn.last_insert_rowid();
            let created =
                state_journal::created_row(journal_world::T_PENDING_STATE, &id.to_string());
            state_journal::commit(conn, session, vec![created], by).map_err(sq)?;
            Ok(id)
        })
    }

    /// All state proposals in a world, newest first.
    pub fn list_pending_state_changes(
        &self,
        session: &str,
    ) -> Result<Vec<PendingStateChange>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, session, target_id, field, before_value, after_value, \
                 reason, proposed_by, proposed_at, source_turn FROM pending_state_changes \
                 WHERE session = ?1 ORDER BY id DESC",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session], |r| {
                Ok(PendingStateChange {
                    id: r.get(0)?,
                    session: r.get(1)?,
                    target_id: r.get(2)?,
                    field: r.get(3)?,
                    before_value: r.get(4)?,
                    after_value: r.get(5)?,
                    reason: r.get(6)?,
                    proposed_by: r.get(7)?,
                    proposed_at: r.get(8)?,
                    source_turn: r.get(9)?,
                })
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// 记下提议是哪一句回复提的（v47）。批准落地时，那次写入的流水以它为来源。
    pub fn set_pending_state_change_source(
        &self,
        session: &str,
        id: i64,
        source_turn: &str,
    ) -> Result<(), StoreError> {
        //  补来源是角色自己那次提议的一部分：记 `self`，来源就是这句回复（v49）。
        let key = id.to_string();
        let by = StateSource::new(StateActor::SelfWrite, [source_turn]);
        self.write_rows(
            session,
            &[(journal_world::T_PENDING_STATE, &key)],
            &by,
            |conn| {
                conn.execute(
            "UPDATE pending_state_changes SET source_turn = ?3 WHERE session = ?1 AND id = ?2",
            params![session, id, source_turn],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }

    /// 驳回 / 撤下一条待审状态提议：主人的决定，记 `user`（v49）。
    pub fn reject_pending_state_change(&self, session: &str, id: i64) -> Result<(), StoreError> {
        self.reject_pending_state_change_by(session, id, &StateSource::user())
    }

    /// [`Self::reject_pending_state_change`]，按 `by` 记流水。批准落地后清掉提议用
    /// `approved` + 提议所在的回复：与落地那次写入同来源，删掉那句回复两者一起撤回。
    pub fn reject_pending_state_change_by(
        &self,
        session: &str,
        id: i64,
        by: &StateSource,
    ) -> Result<(), StoreError> {
        let key = id.to_string();
        self.write_rows(
            session,
            &[(journal_world::T_PENDING_STATE, &key)],
            by,
            |conn| {
                conn.execute(
                    "DELETE FROM pending_state_changes WHERE session = ?1 AND id = ?2",
                    params![session, id],
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }

    /// Replace the proposed after-value (the "编辑" branch of approval).
    pub fn edit_pending_state_change(
        &self,
        session: &str,
        id: i64,
        after: &str,
    ) -> Result<(), StoreError> {
        let key = id.to_string();
        self.write_rows(
            session,
            &[(journal_world::T_PENDING_STATE, &key)],
            &StateSource::user(),
            |conn| {
                conn.execute(
            "UPDATE pending_state_changes SET after_value = ?3 WHERE session = ?1 AND id = ?2",
            params![session, id, after],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok(())
            },
        )
    }
}

/// 一条待主人审核的「角色改他人状态」提议。
///
/// before / after 都是字符串：健康存 `Normal/Injured/...`，位置存
/// `界/域/场[/处]`。提议不落地，只有主人允许或交由状态模型裁决后才写状态层。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingStateChange {
    pub id: i64,
    pub session: String,
    pub target_id: String,
    pub field: String,
    pub before_value: String,
    pub after_value: String,
    pub reason: String,
    pub proposed_by: String,
    pub proposed_at: String,
    /// 提这条提议的那句回复（v47；空串 = 旧提议）。
    #[serde(default)]
    pub source_turn: String,
}

/// One Chat→Memory mark, as the write LLM sees it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkedMemory {
    /// Row id — what [`SqliteCharacterMemoryRepository::mark_consumed`] wants.
    pub id: i64,
    /// The marked span, verbatim.
    pub body: String,
    /// Why the chat LLM thought it mattered.
    pub reason: String,
    /// The turn the mark was made against.
    pub turn_seq: u64,
}

/// One state-history row, as the state LLM / user audit sees it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StateHistoryEntry {
    pub health: String,
    pub realm: String,
    pub zone: String,
    pub scene: String,
    pub detail: String,
    pub reason: String,
    pub changed_at: String,
}

/// One character's stored position, as the four `character_states` columns
/// hold them.
///
/// Deliberately *not* a [`dio_core::session::position::CharacterPosition`]: that
/// type's own vocabulary (`is_placed`, and the presence rules built on it) folds
/// "no location" together with "a location", so a reader that has to answer
/// "does this character have a location at all" reads the columns instead. A
/// hierarchy built over a placed-looking value would show a place the world
/// never named. Emptiness stays emptiness here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharacterPlacement {
    pub character: dio_core::session::CharacterId,
    /// The stored health spelling（`Normal`…）—— 前端的状态灯直接按它映射。
    pub health: String,
    pub realm: String,
    pub zone: String,
    pub scene: String,
    /// The empty string, not `None`, because that is how the column stores
    /// "no detail" — the reader has to keep the distinction or it invents a
    /// detail node for every character who is only at a scene.
    pub detail: String,
}

/// ⭐ The story ruler as storage reads it: the three v23 facts, none of them
/// derived from the transcript.
///
/// A *read* type rather than the command's DTO, and the split is deliberate:
/// this one is what the store can answer and the Tauri layer is free to shape
/// for the wire. What keeps them from disagreeing is that neither invents a
/// value — `None` here means no row, and `None` on the wire means the same,
/// so the frontend renders "unknown" for both instead of a fabricated act 1.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoryRulerRead {
    /// The furthest act reached. `None` until something writes one.
    pub act: Option<StoryAct>,
    /// The world clock's own reading, verbatim. `None` when there is no clock.
    pub in_story_time: Option<String>,
    /// The last recorded settlement. `None` when none has been recorded.
    pub last_settlement: Option<SettlementPoint>,
}

/// One act of a story, as `story_acts` holds it.
///
/// `title` is the empty string rather than `None` for the reason the column is
/// `NOT NULL DEFAULT ''`: the store's absence convention is `''` → `None` at
/// the *edge* that cares. A caller that renders `ACT -` when there is no act
/// wants no title; one that wants to tell "an act nobody named" from "no act"
/// can compare against `""` without a second type.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoryAct {
    pub index: u32,
    pub title: String,
}

/// One settlement point, as `world_settlements` holds it.
///
/// `at_ms` is a wall-clock epoch in milliseconds, *not* story time. It exists
/// so a renderer can say "3 days ago" without inventing a calendar, and it is
/// the one field here that is not a round.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SettlementPoint {
    pub round_index: u32,
    pub turn_id: String,
    pub at_ms: u64,
}

/// One narrative group: a user input plus the replies the director drove out
/// of it. The causal unit of a multi-character turn, not one message.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnGroup {
    /// Stable key: the `seq` of the user line that opened this group. Read from
    /// the same transcript twice, it is the same id both times.
    pub group_id: String,
    /// The user turn that started it, if any. `None` for the replies that
    /// precede the first user line (a story opened with a cold start).
    pub user_turn_id: Option<String>,
    /// The character replies in speak order. Excludes superseded rows.
    pub turn_ids: Vec<String>,
    /// The scene path when the group opened, `realm/zone/scene`. Empty when the
    /// store cannot tell — an unnamed position is not an error here.
    pub scene_at_start: String,
    /// How many character replies this group holds.
    pub reply_count: u32,
    /// Which round this group is, counting the user line it starts from.
    pub round_index: u32,
}

/// 一次地图改名的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRename {
    /// 改之前的名字。
    pub old_name: String,
    /// 改之后的名字。
    pub new_name: String,
    /// 1 = 界，2 = 域，3 = 场。
    pub layer: i64,
    /// 被改写的行数（四张位置表 + 排队请求的合计；界改名恒为 0）。
    pub rewritten: usize,
}

/// 一次「场景」改名（从场景树页面按路径发起）的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRename {
    /// 改之前的名字。
    pub old_name: String,
    /// 改之后的名字。
    pub new_name: String,
    /// 1 = 界，2 = 域，3 = 场，4 = 处。
    pub level: i64,
    /// 被改写的行数（位置/轨迹/消息/簇/排队请求/地图节点合计）。
    pub rewritten: usize,
}

/// 新建地图节点用的 id。
///
/// 主键是 `(session, id)`，所以只要同一会话内唯一即可；时间戳够用，且不像自增
/// 计数那样需要先读一遍最大 id（读数与写入之间的竞争会让两个节点撞号）。
fn mint_map_node_id(layer: i64) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    //  有的机器时钟是粗粒度的，同一刻连建两个节点会撞号；进程内再加一个序号。
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("node_{nanos}_{seq}_{layer}")
}

/// One map node (v9).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapState {
    pub layer: i64,
    pub id: String,
    pub parent_id: String,
    pub name: String,
    pub description: String,
    pub status: String,
    pub source: String,
}

/// `pending_map_changes` 一行的原始列：`(id, layer, action, parent_id, name,
/// reason, proposed_at, kind, requested_by)`。别名只为让查询签名读得出来。
type PendingChangeRow = (
    i64,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

/// One pending map change (v9; `kind`/`requested_by` from v28).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]

pub struct PendingMapChange {
    pub id: i64,
    pub layer: i64,
    pub action: String,
    pub parent_id: String,
    pub name: String,
    pub reason: String,
    pub proposed_at: String,
    /// What kind of change this is: `"map"` for a world-map proposal, `"move"`
    /// for a character asking to stand somewhere.
    ///
    /// Empty is read as `"map"`: a row written before v28 has no `kind`, and
    /// every row written before v28 was a map proposal.
    pub kind: String,
    /// Who asked, for a `"move"` row: the character's id.
    ///
    /// Empty for a `"map"` row — a map proposal is nobody's, it is the world's.
    pub requested_by: String,
}

/// The exact spelling this store persists a health status as.
///
/// Public because callers dedup on it: `state_history.health` holds this
/// string, *not* `HealthStatus`'s `Display` ("受伤"). Comparing a
/// `Display` against a stored row silently never matches, which is how a
/// "same value" dedup turns into a no-op that appends a duplicate history
/// line on every pass.
/// 地图上某个父节点下面、叫 `name` 的子节点 id（没有则 `None`）。
///
/// 用在地图同步上：位置的场景树改了名，图上同名节点跟着改——两套名字
/// 各改各的，下一轮解析就会把同一处当成不存在的地方。
fn map_child_id(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    parent_id: &str,
    name: &str,
) -> Result<Option<String>, StoreError> {
    let id: Option<String> = tx
        .query_row(
            "SELECT id FROM map_states \
             WHERE session = ?1 AND parent_id = ?2 AND name = ?3 LIMIT 1",
            params![session, parent_id, name],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(id)
}

/// 顶层界节点的 id：同名优先；顶层只有一个界时兜底到它（旧库）。
///
/// 与 `map_path::find_realm` 同一条规则，只是这里在事务里跑。改名要能在多界世界
/// 里找到「仙界的域」，而不是一律往旧的那个唯一界下面找。
fn map_realm_id(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    name: &str,
) -> Result<Option<String>, StoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT id, name FROM map_states \
             WHERE session = ?1 AND parent_id = '' AND status = 'active'",
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    let rows = stmt
        .query_map(params![session], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    let mut roots: Vec<(String, String)> = Vec::new();
    for row in rows {
        roots.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
    }
    if let Some((id, _)) = roots.iter().find(|(_, root_name)| root_name == name) {
        return Ok(Some(id.clone()));
    }
    if roots.len() == 1 {
        return Ok(roots.into_iter().next().map(|(id, _)| id));
    }
    Ok(None)
}

/// 把地图上某个父节点下面叫 `old` 的子节点改名成 `new`（没有则无事）。
///
/// 只动 `map_states.name`：位置与路径的级联由调用方做完了。同层已有同名
/// 节点时拒绝 —— 与位置表的同名拒绝同一条理由。
fn rename_map_child(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    parent_id: &str,
    old: &str,
    new: &str,
) -> Result<usize, StoreError> {
    let Some(id) = map_child_id(tx, session, parent_id, old)? else {
        return Ok(0);
    };
    if map_child_id(tx, session, parent_id, new)?.is_some() {
        return Err(StoreError::Sqlite(format!(
            "地图上同一层已经有叫「{new}」的地方了"
        )));
    }
    let captured =
        state_journal::capture_row(tx, session, journal_world::T_MAP, &id).map_err(sq)?;
    tx.execute(
        "UPDATE map_states SET name = ?1 WHERE session = ?2 AND id = ?3",
        params![new, session, id],
    )
    .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    state_journal::commit(tx, session, vec![captured], &StateSource::user()).map_err(sq)?;
    Ok(1)
}

/// 把一列「界/域/场」路径里的第 `index` 段从 `from` 换成 `to`。
///
/// `parent` 是场这一层要额外核对的父段（域的名字）：别处同名的场不是这一处。
/// 路径不是三段、或那一段对不上，都不动 —— 改名只改它真能认出是自己的行。
fn rename_segment(
    path: &str,
    index: usize,
    guards: &[(usize, &str)],
    from: &str,
    to: &str,
) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    //  v46 起隔音处的路径是四段（scene_id / 簇路径 / 排队路径都可能是）：
    //  三段与四段都要命中，只认三段会把隔音处说的话留在旧名字上。
    //  三段路径没有第四段，index=3 时自然不命中，不用另判。
    if !matches!(parts.len(), 3 | 4) {
        return None;
    }
    for (at, expected) in guards {
        if parts.get(*at).copied() != Some(*expected) {
            return None;
        }
    }
    if parts.get(index).copied() != Some(from) {
        return None;
    }
    parts[index] = to;
    Some(parts.join("/"))
}

/// 把 `table.column` 里所有路径的第 `index` 段改掉。返回改写的行数。
///
/// 表名与列名是调用方的常量（`turns.scene_id` / `clusters.path`），不从外部
/// 进来；值一律走占位符。
/// 表名与列名是调用方的常量（`turns.scene_id` / `clusters.path`），不从外部
/// 进来；值一律走占位符。
/// 听觉上的「哪间屋」：三级路径，处隔音时再加第四段。
///
/// `scene3` 为空（没落位）原样返回空；处为空或打开了「与上层互通」就是三级。
/// `turns.scene_id` 冻结的、`scene_trail` 读出的、`CharacterPosition::hearing_path`
/// 算出的，都是这一句。
pub(crate) fn hearing_path(
    scene3: &str,
    detail: &str,
    open: &std::collections::HashSet<String>,
) -> String {
    let detail = detail.trim();
    if scene3.is_empty() || detail.is_empty() {
        return scene3.to_owned();
    }
    let full = format!("{scene3}/{detail}");
    if open.contains(&full) {
        scene3.to_owned()
    } else {
        full
    }
}

#[allow(clippy::too_many_arguments)] // 事务 + 四个定位参数 + 两个替换值，是这条级联改写的完整输入
fn rewrite_path_column(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    column: &str,
    session: &str,
    index: usize,
    guards: &[(usize, &str)],
    from: &str,
    to: &str,
) -> Result<usize, StoreError> {
    let rows: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT id, {column} FROM {table} WHERE session = ?1"
            ))
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mapped = stmt
            .query_map(params![session], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        out
    };
    let mut rewritten = 0usize;
    for (id, path) in rows {
        if let Some(new_path) = rename_segment(&path, index, guards, from, to) {
            tx.execute(
                &format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"),
                params![new_path, id],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}

/// 排队中的移动请求里，路径的那一段同样要改。
///
/// 只改 `kind = 'move'` 的行：它们的 `name` 是整条路径（批准时按它建地方、
/// 放人）。地图提议（`kind = 'map'`）的 `name` 是要补的那一层的名字，且挂在
/// `parent_id` 下面 —— 父节点的 id 不变，名字不用改。
fn rewrite_pending_move_paths(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    index: usize,
    guards: &[(usize, &str)],
    from: &str,
    to: &str,
) -> Result<usize, StoreError> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT id, name FROM pending_map_changes WHERE session = ?1 AND kind = 'move'",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mapped = stmt
            .query_map(params![session], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        out
    };
    let mut rewritten = 0usize;
    for (id, path) in rows {
        if let Some(new_path) = rename_segment(&path, index, guards, from, to) {
            tx.execute(
                "UPDATE pending_map_changes SET name = ?1 WHERE id = ?2",
                params![new_path, id],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}

/// 读回 `state_history.health` 那一列。认不出的值按 `Normal` 处理：一行写坏
/// 不该让整条轨迹变成「昏迷」，那会把角色的记忆静默清掉。
pub fn health_from_str(raw: &str) -> dio_core::session::position::HealthStatus {
    match raw {
        "Injured" => dio_core::session::position::HealthStatus::Injured,
        "Unconscious" => dio_core::session::position::HealthStatus::Unconscious,
        "Dead" => dio_core::session::position::HealthStatus::Dead,
        "Sleeping" => dio_core::session::position::HealthStatus::Sleeping,
        _ => dio_core::session::position::HealthStatus::Normal,
    }
}

pub fn health_to_str(health: dio_core::session::position::HealthStatus) -> String {
    match health {
        dio_core::session::position::HealthStatus::Normal => "Normal",
        dio_core::session::position::HealthStatus::Injured => "Injured",
        dio_core::session::position::HealthStatus::Unconscious => "Unconscious",
        dio_core::session::position::HealthStatus::Dead => "Dead",
        dio_core::session::position::HealthStatus::Sleeping => "Sleeping",
        _ => "Unknown",
    }
    .to_string()
}

/// 五列 → 一个随身关系。空串是「没有」；读不出的 id 也当没有，而不是一个
/// 指向谁都不是的追随。
fn companion_from_parts(
    follow: &str,
    reside: &str,
    manifested: i64,
    may_leave: i64,
    may_manifest: i64,
) -> dio_core::session::CompanionState {
    let id = |raw: &str| {
        let raw = raw.trim();
        (!raw.is_empty())
            .then(|| dio_core::session::CharacterId::try_new(raw).ok())
            .flatten()
    };
    dio_core::session::CompanionState {
        follow: id(follow),
        reside: id(reside),
        manifested: manifested != 0,
        may_leave: may_leave != 0,
        may_manifest: may_manifest != 0,
    }
    .normalized()
}

fn companion_from_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<dio_core::session::CompanionState> {
    let follow: String = r.get(0)?;
    let reside: String = r.get(1)?;
    Ok(companion_from_parts(
        &follow,
        &reside,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
    ))
}
