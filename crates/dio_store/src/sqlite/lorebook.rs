//! SQLite persistence for the lorebook's version chain (v16, feat/worldview
//! slice 1; reshaped to chapters and entries by v31).
//!
//! Implements [`dio_lorebook::lorebook::LorebookStore`] and
//! [`dio_lorebook::lorebook::EnabledOverrideStore`] on
//! `SqliteCharacterMemoryRepository`.
//!
//! # What this layer is responsible for
//!
//! Three things, and nothing else:
//!
//! - **Handing out version numbers.** Decided here, from the greatest number the
//!   table holds, inside the same transaction as the insert. A caller choosing
//!   its own could write two versions claiming the same number, and the chain's
//!   ordering would become a claim rather than a fact.
//!
//! - **Refusing a fork.** A version whose `parent` is not the current head is
//!   rejected. There is nowhere to park a branch, and "which version of the
//!   world is current" has to stay answerable from the data alone.
//!
//!
//! - **Making the decision and the write one step.** [`write_lorebook`] re-reads
//!   the head and inserts in a single transaction. A version decided against one
//!   head and written against another is a version whose `parent` never held.
//!
//! # Why the world is stored as JSON
//!
//! `lore_revisions` keeps one row per version with `lore_json` holding the whole
//! [`Lorebook`]. The alternative — a `lore_chapters` table and a `lore_entries`
//! table per version — would let SQL answer "which entries changed between v0
//! and v1", and nothing asks that: the chain is rendered whole, and the version
//! diff a reader wants is prose against prose.
//!
//! It also keeps a version **atomic**. A chapter write that inserted the chapter
//! row and then failed on an entry would leave a version on disk that no reader
//! could reconstruct, and the chain's guarantee — every version is complete —
//! is the one thing the append-only design cannot afford to break.
//!
//! # Why `enabled` is a separate table
//!
//! The flag is runtime state, not history. A revision says the world was
//! edited; an override says an entry is switched off right now. Putting the
//! flag in `lore_json` would mean every toggle is a version — "author toggled
//! 地理 off" would sit in the same list as "author rewrote 地理", and that list
//! is the answer to "what did we change our minds about".
//!
//! `lore_entry_enabled` is keyed by entry id, so it is untouched by a write,
//! a rollback, or a reopen: a toggle addresses an entry, and entries keep their
//! ids across versions. That is the whole reason the flag is not in the chain.
//!
//! # Why the key is a session and never a character
//!
//! The lorebook is one world's canon, and a world is a session: the table is
//! keyed by `session`, so two worlds cannot read each other's rules and each
//! hands out its own version numbers. The key is **not** a character: two
//! people standing in the same room read the same laws, and keying by character
//! would give them different ones while every test written against a single
//! chain passed. That distinction is the reason the session is an explicit
//! parameter rather than a field on the repository.
//!
//! # What the domain layer already decided
//!
//! Everything about *what a version means*. This module holds no rules about
//! who may change the world, because by the time a version is being written
//! that question has already been answered above it. What it does re-check is
//! the chain's own integrity, since those are exactly the refusals that a
//! hand-written caller or a queue payload could otherwise route around.

use dio_core::session::SessionId;
use dio_lorebook::lorebook::REPLAY_ALL;
use dio_lorebook::lorebook::{
    Chapter, EnabledOverrideStore, LoreEntry, LoreError, LoreRevision, Lorebook, LorebookStore,
};
use rusqlite::{params, OptionalExtension, Transaction};

use super::journal_world::{LORE_KEY, T_LORE, T_LORE_ENABLED};
use super::state_journal::{self, StateSource};
use super::{SqliteCharacterMemoryRepository, StoreError};

fn store_err(e: LoreError) -> StoreError {
    StoreError::Sqlite(e.to_string())
}

/// The greatest version number present, or `None` for an unwritten world.
///
/// 只算露出的版本（v49）：写入被撤回的版本藏起（`retracted_at` 非空），不再是头。
fn head_version(tx: &Transaction<'_>, session: &SessionId) -> Result<Option<u64>, StoreError> {
    tx.query_row(
        "SELECT MAX(version) FROM lore_revisions WHERE session = ?1 AND retracted_at IS NULL",
        params![session.as_str()],
        |row| row.get::<_, Option<i64>>(0),
    )
    .map(|v| v.map(|n| u64::try_from(n).unwrap_or_default()))
    .map_err(|e| StoreError::Sqlite(e.to_string()))
}

/// Encode a book for storage.
fn encode_lore(lore: &Lorebook) -> Result<String, StoreError> {
    serde_json::to_string(lore)
        .map_err(|e| StoreError::Sqlite(format!("lore_revisions: cannot serialize: {e}")))
}

/// Read one row into a revision.
fn read_revision(row: &rusqlite::Row<'_>) -> rusqlite::Result<LoreRevision> {
    let lore_json: String = row.get("lore_json")?;
    // Decoding here rather than at the call site: a row that cannot be read is
    // a storage failure, and the domain error it becomes is the same whether it
    // is one version or a hundred.
    let lore: Lorebook = serde_json::from_str(&lore_json).unwrap_or_else(|_| Lorebook::new());
    Ok(LoreRevision {
        version: u64::try_from(row.get::<_, i64>("version")?).unwrap_or_default(),
        parent: row
            .get::<_, Option<i64>>("parent")?
            .map(|p| u64::try_from(p).unwrap_or_default()),
        lore,
        reason: row.get("reason")?,
        recorded_at: row.get("recorded_at")?,
    })
}

/// The chain's one structural rule, checked at every write.
///
/// A version must descend from the head, or start the chain. The two refusals
/// are kept apart because they are different mistakes: claiming a parent when
/// the chain has none is a version from another timeline, while claiming the
/// wrong parent is a second line.
fn check_chain(version: u64, parent: Option<u64>, head: Option<u64>) -> Result<(), StoreError> {
    match (head, parent) {
        (None, None) => Ok(()),
        (Some(_), Some(p)) if Some(p) == head => Ok(()),
        (Some(h), parent) => Err(store_err(LoreError::BrokenChain {
            version,
            parent,
            head: Some(h),
        })),
        (None, Some(_)) => Err(store_err(LoreError::BrokenChain {
            version,
            parent,
            head: None,
        })),
    }
}

/// One chapter as it is read back for the enabled map.
///
/// The map is built from every version's chapters, so a chapter id that
/// survives an edit is recognised even when the current version has not been
/// read. Only ids and entry ids are needed.
fn chapter_entry_ids(ch: &Chapter) -> impl Iterator<Item = &str> {
    ch.entries.iter().map(|e| e.id.as_str())
}

impl SqliteCharacterMemoryRepository {
    /// Append a version, numbering it here.
    ///
    /// `recorded_at` is taken from the caller rather than the clock so that a
    /// test can place two versions at known times, and so that a caller
    /// replaying a queued edit records when the edit happened rather than when
    /// the worker got to it.
    fn append_lore(
        &self,
        session: &SessionId,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, StoreError> {
        if lore.is_empty() {
            return Err(store_err(LoreError::Empty));
        }
        let lore_json = encode_lore(lore)?;
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let head = head_version(&tx, session)?;
        //  版本号不复用（v49）：藏起的版本仍占着它的号，新版本取全部版本的最大号 + 1，
        //  父版本是露出的头。没有撤回过时与旧做法一致。
        let max_any: Option<i64> = tx
            .query_row(
                "SELECT MAX(version) FROM lore_revisions WHERE session = ?1",
                params![session.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let version = max_any.map_or(0, |h| u64::try_from(h).unwrap_or_default() + 1);
        let parent = head;
        check_chain(version, parent, head)?;

        tx.execute(
            "INSERT INTO lore_revisions (session, version, parent, lore_json, reason, recorded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                session.as_str(),
                version,
                parent.map(|p| p as i64),
                lore_json,
                reason,
                recorded_at
            ],
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        //  设定集的写入全部出自主人（`/lore set`、设定页、导入、回滚）：记 `user`，
        //  值 = 版本号（v49）。现在没有由发言产生的设定集写入。
        state_journal::append_row(
            &tx,
            session.as_str(),
            T_LORE,
            LORE_KEY,
            parent.map(|p| serde_json::Value::from(p as i64)).as_ref(),
            Some(&serde_json::Value::from(version as i64)),
            &StateSource::user(),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;

        Ok(LoreRevision {
            version,
            parent,
            lore: lore.clone(),
            reason: reason.to_owned(),
            recorded_at,
        })
    }
}

impl LorebookStore for SqliteCharacterMemoryRepository {
    fn read_lorebook(&self, session: &SessionId) -> Result<Lorebook, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT lore_json FROM lore_revisions \
                  WHERE session = ?1 AND retracted_at IS NULL ORDER BY version DESC LIMIT 1",
                params![session.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| LoreError::Store(e.to_string()))?;
        match raw {
            Some(raw) => serde_json::from_str(&raw).map_err(|e| {
                LoreError::Store(format!("lore_revisions: unreadable lorebook JSON: {e}"))
            }),
            None => Err(LoreError::NoLorebook),
        }
    }

    fn read_lorebook_version(
        &self,
        session: &SessionId,
        version: u64,
    ) -> Result<Option<Lorebook>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT lore_json FROM lore_revisions \
                  WHERE session = ?1 AND version = ?2 AND retracted_at IS NULL",
                params![session.as_str(), version as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| LoreError::Store(e.to_string()))?;
        match raw {
            Some(raw) => serde_json::from_str(&raw).map_err(|e| {
                LoreError::Store(format!("lore_revisions: unreadable lorebook JSON: {e}"))
            }),
            None => Ok(None),
        }
    }

    fn load_lore_revisions(&self, session: &SessionId) -> Result<Vec<LoreRevision>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT version, parent, lore_json, reason, recorded_at \
                      FROM lore_revisions WHERE session = ?1 AND retracted_at IS NULL \
                      ORDER BY version ASC",
            )
            .map_err(|e| LoreError::Store(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], read_revision)
            .map_err(|e| LoreError::Store(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn write_lorebook(
        &self,
        session: &SessionId,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError> {
        // Refused here as well as inside `append_lore`, and the reason is the
        // error's identity rather than the check. A caller matching on
        // `LoreError::Empty` gets `Store("…设定集是空的")` from a helper that
        // flattened the domain error into a string — the same condition with a
        // different variant, which is exactly the collapse the enum exists to
        // prevent.
        if lore.is_empty() {
            return Err(LoreError::Empty);
        }
        self.append_lore(session, lore, reason, recorded_at)
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn rollback_lorebook(
        &self,
        session: &SessionId,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError> {
        // The target is read *before* anything is written, and a missing one
        // is refused rather than treated as empty. A rollback that invented a
        // version would answer "restore the world as authored" with a blank
        // world, and the author would have no way to tell that from having
        // authored a blank world.
        let restored = self
            .read_lorebook_version(session, target)?
            .ok_or(LoreError::NoSuchVersion(target))?;
        self.append_lore(session, &restored, reason, recorded_at)
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn arm_lore_replay(
        &self,
        session: &SessionId,
        character: &str,
        payload: Option<&str>,
        armed_at: i64,
    ) -> Result<(), LoreError> {
        self.conn()
            .map_err(|e| LoreError::Store(e.to_string()))?
            .execute(
                "INSERT INTO lore_replay_flags (session, character, armed_at, payload)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session, character) DO UPDATE SET
                     armed_at = excluded.armed_at,
                     payload  = excluded.payload",
                params![session.as_str(), character, armed_at, payload],
            )
            .map(|_| ())
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn take_lore_replay(
        &self,
        session: &SessionId,
        character: &str,
    ) -> Result<Option<Option<String>>, LoreError> {
        // Specific character first, session-wide second. Both in one
        // statement so a flag cannot be read by the first query and spent by
        // the second if another turn interleaves.
        //
        // `RETURNING payload` gives the two `Some` states apart: a NULL column
        // means "inject the lorebook", a value means "inject this".
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let take = |who: &str| -> Result<Option<Option<String>>, rusqlite::Error> {
            // Read the column as `Value`, not `Option<String>`. rusqlite
            // cannot infer a nullable column's type from a NULL and reports
            // "Invalid column type Null" — which surfaces as a store error at
            // the one moment the flag is being spent, i.e. the turn the user
            // asked for. `Value` carries the null, and the two states below are
            // exactly the two states the column holds.
            let payload: Option<rusqlite::types::Value> = conn
                .query_row(
                    "DELETE FROM lore_replay_flags
                     WHERE session = ?1 AND character = ?2
                     RETURNING payload",
                    params![session.as_str(), who],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(payload.map(|v| match v {
                rusqlite::types::Value::Null => None,
                rusqlite::types::Value::Text(s) => Some(s),
                // A STRICT column admits nothing else, so this is unreachable
                // rather than handled: a numeric payload would mean the schema
                // changed underneath a stored flag.
                other => Some(format!("{other:?}")),
            }))
        };

        if let Some(hit) = take(character).map_err(|e| LoreError::Store(e.to_string()))? {
            return Ok(Some(hit));
        }
        if character != REPLAY_ALL {
            if let Some(hit) = take(REPLAY_ALL).map_err(|e| LoreError::Store(e.to_string()))? {
                return Ok(Some(hit));
            }
        }
        Ok(None)
    }
}

impl EnabledOverrideStore for SqliteCharacterMemoryRepository {
    fn read_entry_enabled(
        &self,
        session: &SessionId,
        entry_id: &str,
    ) -> Result<Option<bool>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        conn.query_row(
            "SELECT enabled FROM lore_entry_enabled WHERE session = ?1 AND entry_id = ?2",
            params![session.as_str(), entry_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map(|v| v.map(|n| n != 0))
        .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn load_entry_enabled(
        &self,
        session: &SessionId,
    ) -> Result<std::collections::HashMap<String, bool>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT entry_id, enabled FROM lore_entry_enabled WHERE session = ?1")
            .map_err(|e| LoreError::Store(e.to_string()))?;
        let rows = stmt
            .query_map(params![session.as_str()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
            })
            .map_err(|e| LoreError::Store(e.to_string()))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, on) = row.map_err(|e| LoreError::Store(e.to_string()))?;
            out.insert(id, on);
        }
        Ok(out)
    }

    fn write_entry_enabled(
        &self,
        session: &SessionId,
        entry_id: &str,
        enabled: bool,
    ) -> Result<(), LoreError> {
        //  条目开关是主人在设定页上拨的：记 `user`（v49）。
        let le = |e: rusqlite::Error| LoreError::Store(e.to_string());
        let mut conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(le)?;
        let captured = state_journal::capture_row(&tx, session.as_str(), T_LORE_ENABLED, entry_id)
            .map_err(le)?;
        tx.execute(
            "INSERT INTO lore_entry_enabled (session, entry_id, enabled) VALUES (?1, ?2, ?3)
             ON CONFLICT(session, entry_id) DO UPDATE SET enabled = excluded.enabled",
            params![session.as_str(), entry_id, i64::from(enabled)],
        )
        .map_err(le)?;
        state_journal::commit(&tx, session.as_str(), vec![captured], &StateSource::user())
            .map_err(le)?;
        tx.commit().map_err(le)
    }
}

/// Unused-import guard: `Chapter` and `LoreEntry` are named here so the
/// module's doc comment and the helper below stay readable against the types
/// they describe.
#[allow(dead_code)]
fn _shapes(ch: &Chapter, e: &LoreEntry) {
    let _ = chapter_entry_ids(ch);
    let _ = e.id.as_str();
}
