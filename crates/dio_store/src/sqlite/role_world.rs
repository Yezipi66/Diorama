//! SQLite persistence for role-world (v17, feat/worldview slice 3).
//!
//! Implements [`dio_lorebook::roleworld::RoleWorldStore`] on
//! `SqliteCharacterMemoryRepository`.
//!
//! # What this layer decides
//!
//! One thing: the version number. Everything else was decided before a row is
//! written — whether a character has a reading at all, what one is allowed to
//! say — and re-deciding any of it here would give a caller a second answer to
//! a question that already has one.
//!
//! The version is advanced inside the same statement as the write, so a
//! concurrent regeneration cannot produce two rows both claiming to be the
//! current reading. That matters more here than it would for a lorebook
//! version: role-worlds are regenerated on a schedule, and two overlapping
//! passes are ordinary rather than exceptional.
//!
//! # Keyed by (session, character)
//!
//! Matching `character_states`, and for the same reason this table is not a
//! column on it: a reading belongs to a character's life in a particular story.
//! See [`dio_lorebook::roleworld`] for why the character alone is not enough.

use dio_core::session::{CharacterId, SessionId};
use dio_lorebook::roleworld::{
    RoleWorld, RoleWorldCounterStore, RoleWorldError, RoleWorldSource, RoleWorldStore,
    COUNTER_FIELD,
};
use rusqlite::{params, OptionalExtension};

use super::SqliteCharacterMemoryRepository;

/// A storage failure, as the domain sees it. The message is the store's
/// wording, which is what a user eventually reads.
fn store_err(message: impl std::fmt::Display) -> RoleWorldError {
    RoleWorldError::Store(message.to_string())
}

// ⭐ **Writes** go through the existing divergence-count methods rather than
// repeating their SQL: the table, the SET-not-increment discipline and the
// `updated_at` stamp are already correct there, and a second copy of the
// statement would be free to drift from the first.
//
// **Reads do not**, and the asymmetry is load-bearing. `load_divergence_counts`
// now filters to fields `DivergenceField::from_key` recognises, so a borrowed
// counter stays out of the divergence panel. This row is a borrowed counter, so
// reading it through that loader returned `None` for a count that had just been
// written — the reuse was genuine and it was also the bug. The two readers want
// opposite answers from one table, so sharing the query means sharing the
// filter.
//
// If someone tidies these two methods into one helper, this comment is what the
// tests say: `a_role_world_count_never_reads_as_a_character_divergence` and
// `an_observed_round_is_durable_before_anything_is_submitted` pull in opposite
// directions and cannot both survive a shared filter.
impl RoleWorldCounterStore for SqliteCharacterMemoryRepository {
    fn load_role_world_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<u32>, String> {
        // ⚠ A direct read, deliberately NOT `load_divergence_counts`.
        //
        // That loader filters to fields `DivergenceField::from_key` recognises,
        // which is what keeps a borrowed counter out of the divergence panel —
        // and this row is a borrowed counter, so routing through it returned
        // `None` for a count that had just been written. The reuse was real and
        // it was also the bug: the two readers want opposite answers from the
        // same table, so sharing the query shares the filter.
        let conn = self.conn().map_err(store_err)?;
        let count: Option<i64> = conn
            .query_row(
                r"SELECT count FROM divergence_counters
                 WHERE session = ?1 AND character = ?2 AND field = ?3",
                params![session.as_str(), character.as_str(), COUNTER_FIELD],
                |r| r.get(0),
            )
            .optional()
            .map_err(store_err)?;
        Ok(count.map(|c| c.max(0) as u32))
    }

    fn store_role_world_count(
        &self,
        session: &SessionId,
        character: &CharacterId,
        count: u32,
    ) -> Result<(), String> {
        use dio_core::divergence::DivergenceStore as _;
        self.store_divergence_count(session, character, COUNTER_FIELD, count)
    }
}

impl RoleWorldStore for SqliteCharacterMemoryRepository {
    fn read_role_world(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<RoleWorld>, RoleWorldError> {
        let conn = self
            .conn()
            .map_err(|e| RoleWorldError::Store(e.to_string()))?;
        conn.query_row(
            r"SELECT content, version, source, generated_at FROM role_worlds
             WHERE session = ?1 AND character = ?2",
            params![session.as_str(), character.as_str()],
            |row| {
                let source: String = row.get("source")?;
                Ok(RoleWorld {
                    character: character.clone(),
                    session: session.clone(),
                    content: row.get("content")?,
                    version: u64::try_from(row.get::<_, i64>("version")?).unwrap_or_default(),
                    // ⭐ An unrecognised `source` reads as `Initial` rather
                    // than failing. A row written by a build that knew a source
                    // this one does not is still a character's reading; losing
                    // it because of a label would turn a newer build into a
                    // reason an older one cannot read its own database.
                    source: match source.as_str() {
                        "periodic" => RoleWorldSource::Periodic,
                        "manual" => RoleWorldSource::Manual,
                        _ => RoleWorldSource::Initial,
                    },
                    generated_at: row.get("generated_at")?,
                })
            },
        )
        .optional()
        .map_err(|e| RoleWorldError::Store(e.to_string()))
    }

    fn write_role_world(
        &self,
        session: &SessionId,
        character: &CharacterId,
        content: &str,
        source: RoleWorldSource,
        generated_at: i64,
    ) -> Result<RoleWorld, RoleWorldError> {
        // ⚠ Checked here rather than only in the caller because the store is
        // the last place a blank reading can be refused. Writing one would
        // assert that a character holds a view about nothing, and every later
        // reader would render it as a view.
        if content.trim().is_empty() {
            return Err(RoleWorldError::Empty);
        }

        let mut conn = self.conn().map_err(store_err)?;
        let tx = conn.transaction().map_err(store_err)?;

        // ⭐ The version is the previous one plus one, computed inside the write
        // transaction. Reading it outside would let two overlapping
        // regenerations both write version N and one of them silently vanish —
        // not a lost job, but a lost reading, which is harder to notice and
        // easier to regret.
        let previous: Option<i64> = tx
            .query_row(
                "SELECT version FROM role_worlds WHERE session = ?1 AND character = ?2",
                params![session.as_str(), character.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_err)?;
        let version = previous.unwrap_or(-1) + 1;

        tx.execute(
            r"INSERT INTO role_worlds (session, character, content, version, source, generated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (session, character) DO UPDATE SET
                 content = excluded.content,
                 version = excluded.version,
                 source = excluded.source,
                 generated_at = excluded.generated_at",
            params![
                session.as_str(),
                character.as_str(),
                content,
                version,
                source.to_string(),
                generated_at,
            ],
        )
        .map_err(store_err)?;
        tx.commit().map_err(store_err)?;

        Ok(RoleWorld {
            character: character.clone(),
            session: session.clone(),
            content: content.to_owned(),
            version: u64::try_from(version).unwrap_or_default(),
            source,
            generated_at,
        })
    }
}
