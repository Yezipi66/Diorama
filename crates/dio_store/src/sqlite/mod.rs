//! SQLite-backed [`CharacterMemoryRepository`] (B6b) and
//! `SemanticMappingStore` (B6c2-beta Persistence Slice 2B).

mod card_revisions;
/// 清单第 9 项：删卡时把角色从所有世界撤下。
mod cast_removal;
mod session_removal;
mod codec;
mod failure;
mod ids;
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

pub use schema::SCHEMA_VERSION;
pub use cast_removal::CastRemoval;
pub use session_removal::SessionRemoval;
pub use failure::{diagnose, FailureKind};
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
}

impl StoreError {
    /// Keep the SQLite error code's category instead of only its text.
    pub(crate) fn from_sqlite(e: rusqlite::Error) -> Self {
        StoreError::Failure {
            kind: FailureKind::of(&e),
            detail: e.to_string(),
        }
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

// State persistence (Slice 2D): character_states table CRUD.
impl SqliteCharacterMemoryRepository {
    /// Save (upsert) a character's state (health and/or position) to the database.
    pub fn save_character_state(
        &self,
        session: &dio_core::session::SessionId,
        character: &dio_core::session::CharacterId,
        position: Option<&dio_core::session::position::CharacterPosition>,
        health: Option<dio_core::session::position::HealthStatus>,
    ) -> Result<(), StoreError> {
        if position.is_none() && health.is_none() {
            return Ok(());
        }

        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        Ok(())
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        Ok(())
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
        use dio_core::scope::EvolvedField as F;
        let (column, rendered) = match field {
            F::Personality => ("evolved_personality", render_evolved_list(values)),
            F::Principles => ("evolved_principles", render_evolved_list(values)),
            F::RoleAnchors => ("evolved_role_anchors", render_evolved_list(values)),
            F::LongTermGoals => ("evolved_long_term_goals", render_evolved_list(values)),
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        conn.execute(
            &sql,
            params![session.as_str(), character.as_str(), rendered, now],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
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
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let card_json = serde_json::to_string(&instance.card).map_err(|e| {
            format!(
                "character_states: cannot serialize the card instance for {character}: {e}"
            )
        })?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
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
        .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        Ok(())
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
        let card: dio_core::character_card::CharacterCard =
            serde_json::from_str(&card_json).map_err(|e| {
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
                let health = match health_str.as_str() {
                    "Normal" => dio_core::session::position::HealthStatus::Normal,
                    "Injured" => dio_core::session::position::HealthStatus::Injured,
                    "Unconscious" => dio_core::session::position::HealthStatus::Unconscious,
                    "Dead" => dio_core::session::position::HealthStatus::Dead,
                    "Sleeping" => dio_core::session::position::HealthStatus::Sleeping,
                    _ => dio_core::session::position::HealthStatus::Normal,
                };
                let mut pos = dio_core::session::position::CharacterPosition::new(
                    realm, zone, scene,
                );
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        if owner == target {
            return Err(StoreError::Sqlite(
                "a relationship must have a target other than its owner".into(),
            ));
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        Ok(())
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
    pub fn clear_relationships(
        &self,
        session: &dio_core::session::SessionId,
        owner: &dio_core::session::CharacterId,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "DELETE FROM character_relationships WHERE session = ?1 AND owner = ?2",
            params![session.as_str(), owner.as_str()],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "DELETE FROM character_relationships \
             WHERE session = ?1 AND owner = ?2 AND target = ?3",
            params![session.as_str(), owner.as_str(), target.as_str()],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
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
    ) -> Result<Vec<(u64, String)>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT at_seq, realm, zone, scene FROM state_history \
                 WHERE session = ?1 AND character = ?2 ORDER BY id ASC",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str(), character.as_str()], |r| {
                let at_seq: i64 = r.get(0)?;
                let realm: String = r.get(1)?;
                let zone: String = r.get(2)?;
                let scene: String = r.get(3)?;
                let placed = if realm.is_empty() || zone.is_empty() || scene.is_empty() {
                    String::new()
                } else {
                    format!("{realm}/{zone}/{scene}")
                };
                Ok((at_seq.max(0) as u64, placed))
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
    pub fn load_map_state(
        &self,
        session: &str,
        id: &str,
    ) -> Result<Option<MapState>, StoreError> {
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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "INSERT INTO map_states (session, layer, id, parent_id, name, description, status, source, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, datetime('now'))
             ON CONFLICT(session, id) DO NOTHING",
            params![session, layer, id, parent_id.unwrap_or(""), name, description.unwrap_or(""), source],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn seal_map_state(&self, session: &str, id: &str) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "UPDATE map_states SET status = 'sealed' WHERE session = ?1 AND id = ?2",
            params![session, id],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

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
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        Ok(conn.last_insert_rowid())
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

    pub fn approve_pending_change(
        &self,
        session: &str,
        id: i64,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
                let new_id = format!("map_{:08}", id);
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
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        }
        Ok(())
    }

    pub fn reject_pending_change(&self, session: &str, id: i64) -> Result<(), StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        conn.execute(
            "DELETE FROM pending_map_changes WHERE session = ?1 AND id = ?2",
            params![session, id],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn latest_pending_change(
        &self,
        session: &str,
    ) -> Result<Option<PendingMapChange>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let row: Option<(i64, i64, String, String, String, String, String, String, String)> = conn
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
            |(
                id,
                layer,
                action,
                parent_id,
                name,
                reason,
                proposed_at,
                kind,
                requested_by,
            )| PendingMapChange {
                id,
                layer,
                action,
                parent_id,
                name,
                reason,
                proposed_at,
                kind,
                requested_by,
            },
        ))
    }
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
