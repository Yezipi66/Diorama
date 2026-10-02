//! SQLite persistence for the lorebook's version chain (v16, feat/worldview
//! slice 1).
//!
//! Implements [`dio_core::lorebook::LorebookStore`] on
//! `SqliteCharacterMemoryRepository`, backed by the additive v16
//! `lore_revisions` table.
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

//! - **Making the decision and the write one step.** [`write_lorebook`] re-reads
//!   the head and inserts in a single transaction. A version decided against one
//!   head and written against another is a version whose `parent` never held.
//!
//! # Why nothing here takes a `CharacterId`
//!
//! The lorebook is one world's canon. The chain is global, so the table has no
//! character column and these methods take no character. That is not a
//! simplification — it is the invariant, and a signature that accepted a
//! character would be an invitation to key the table by one. The failure such a
//! design invites is not an error anywhere: it is two people standing in the
//! same room reading different laws, which every test written against a single
//! chain would pass.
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
use dio_lorebook::lorebook::{LoreError, LoreRevision, Lorebook, LorebookStore};
use rusqlite::{params, OptionalExtension, Transaction};

use super::{SqliteCharacterMemoryRepository, StoreError};

fn store_err(e: LoreError) -> StoreError {
    StoreError::Sqlite(e.to_string())
}

/// The greatest version number present, or `None` for an unwritten world.
fn head_version(tx: &Transaction<'_>) -> Result<Option<u64>, StoreError> {
    tx.query_row("SELECT MAX(version) FROM lore_revisions", [], |row| {
        row.get::<_, Option<i64>>(0)
    })
    .map(|v| v.map(|n| u64::try_from(n).unwrap_or_default()))
    .map_err(|e| StoreError::Sqlite(e.to_string()))
}

/// Read one row into a revision.
fn read_revision(row: &rusqlite::Row<'_>) -> rusqlite::Result<LoreRevision> {
    let canon: String = row.get("canon")?;
    let rules: Option<String> = row.get("rules")?;
    Ok(LoreRevision {
        version: u64::try_from(row.get::<_, i64>("version")?).unwrap_or_default(),
        parent: row
            .get::<_, Option<i64>>("parent")?
            .map(|p| u64::try_from(p).unwrap_or_default()),
        lore: Lorebook { canon, rules },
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

impl SqliteCharacterMemoryRepository {
    /// Append a version, numbering it here.
    ///
    /// `recorded_at` is taken from the caller rather than the clock so that a
    /// test can place two versions at known times, and so that a caller
    /// replaying a queued edit records when the edit happened rather than when
    /// the worker got to it.
    fn append_lore(
        &self,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, StoreError> {
        if lore.is_empty() {
            return Err(store_err(LoreError::Empty));
        }
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let head = head_version(&tx)?;
        let version = head.map_or(0, |h| h + 1);
        let parent = head;
        check_chain(version, parent, head)?;

        tx.execute(
            "INSERT INTO lore_revisions (version, parent, canon, rules, reason, recorded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                version,
                parent.map(|p| p as i64),
                lore.canon,
                lore.rules,
                reason,
                recorded_at,
            ],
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
    fn read_lorebook(&self) -> Result<Lorebook, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let lore = conn
            .query_row(
                "SELECT canon, rules FROM lore_revisions ORDER BY version DESC LIMIT 1",
                [],
                |row| {
                    Ok(Lorebook {
                        canon: row.get("canon")?,
                        rules: row.get("rules")?,
                    })
                },
            )
            .optional()
            .map_err(|e| LoreError::Store(e.to_string()))?;
        lore.ok_or(LoreError::NoLorebook)
    }

    fn read_lorebook_version(&self, version: u64) -> Result<Option<Lorebook>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        conn.query_row(
            "SELECT canon, rules FROM lore_revisions WHERE version = ?1",
            params![version as i64],
            |row| {
                Ok(Lorebook {
                    canon: row.get("canon")?,
                    rules: row.get("rules")?,
                })
            },
        )
        .optional()
        .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn load_lore_revisions(&self) -> Result<Vec<LoreRevision>, LoreError> {
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT version, parent, canon, rules, reason, recorded_at \
                      FROM lore_revisions ORDER BY version ASC",
            )
            .map_err(|e| LoreError::Store(e.to_string()))?;
        let rows = stmt
            .query_map([], read_revision)
            .map_err(|e| LoreError::Store(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn write_lorebook(
        &self,
        lore: &Lorebook,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError> {
        self.append_lore(lore, reason, recorded_at)
            .map_err(|e| LoreError::Store(e.to_string()))
    }

    fn rollback_lorebook(
        &self,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<LoreRevision, LoreError> {
        // ⚠ The target is read *before* anything is written, and a missing one
        // is refused rather than treated as empty. A rollback that invented a
        // version would answer "restore the world as authored" with a blank
        // world, and the author would have no way to tell that from having
        // authored a blank world.
        let restored = self
            .read_lorebook_version(target)?
            .ok_or(LoreError::NoSuchVersion(target))?;
        self.append_lore(&restored, reason, recorded_at)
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
        // ⭐ Specific character first, session-wide second. Both in one
        // statement so a flag cannot be read by the first query and spent by
        // the second if another turn interleaves.
        //
        // `RETURNING payload` gives the two `Some` states apart: a NULL column
        // means "inject the lorebook", a value means "inject this".
        let conn = self.conn().map_err(|e| LoreError::Store(e.to_string()))?;
        let take = |who: &str| -> Result<Option<Option<String>>, rusqlite::Error> {
            // ⭐ Read the column as `Value`, not `Option<String>`. rusqlite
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
