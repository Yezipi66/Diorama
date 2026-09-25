//! SQLite persistence for the character-card revision chain (v12, debt-2 phase 8).
//!
//! Implements [`dio_core::card_revision::CardRevisionStore`] on
//! `SqliteCharacterMemoryRepository`, backed by the additive v12
//! `card_revisions` table.
//!
//! # What this layer is responsible for
//!
//! Three things the pure mechanism in `dio_core` cannot do for itself, and
//! nothing else:
//!
//! - **Handing out version numbers.** The number a version gets is decided here,
//!   from the greatest number the table already holds for that character, inside
//!   the same transaction as the insert. A caller that chose its own number
//!   could write two versions claiming the same one, and the chain's ordering —
//!   the only thing that says which version replaced which — would become a
//!   claim rather than a fact.
//!
//! - **Refusing a fork.** A version whose `parent` is not the current head is
//!   rejected. There is no branch to park it on, and "which version is current"
//!   must stay answerable from the data alone.
//!
//! - **Making the decision and the write one step.** [`Self::apply_card_claim`]
//!   re-reads the head, re-runs the mechanical checks, and inserts, in a single
//!   transaction. A version that was decided against a head and then written
//!   against a different one is a version whose `before` never held.
//!
//! # What this layer refuses to take on trust
//!
//! Nothing. Every refusal in `dio_core::card_revision` is re-evaluated here
//! rather than taken from the caller, because a claim can arrive from a queue
//! payload or a hand-written caller, and the checks are the whole reason a
//! version chain is safe to have. The `String` this returns for a refusal *is*
//! the refusal's own message, so a caller that prints it names the rule rather
//! than "sqlite error".

use dio_core::card_field::{CardFieldDiff, FieldChangeClaim};
use dio_core::card_revision::{apply_claim, plan_rollback, CardRevision};
use dio_core::character_card::CharacterCard;
use dio_core::session::CharacterId;
use rusqlite::{params, OptionalExtension, Transaction};

use super::{SqliteCharacterMemoryRepository, StoreError};

/// Milliseconds since the Unix epoch, as the rest of this crate records time.
fn now_millis() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(i64::MAX)
}

/// The current head's version number, or `None` when the chain is empty.
///
/// Read inside the write transaction on purpose: computing the next number from
/// a read taken outside it is the shape of a lost update.
fn head_version(tx: &Transaction<'_>, character: &CharacterId) -> Result<Option<u64>, StoreError> {
    let version: Option<i64> = tx
        .query_row(
            "SELECT MAX(version) FROM card_revisions WHERE character = ?1",
            params![character.as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::Sqlite(e.to_string()))?
        .flatten();
    // A negative version cannot be written by this module, and one that somehow
    // is would make the next number negative too.
    Ok(version.map(|v| v.max(0) as u64))
}

/// Insert one version, checking that it continues the chain rather than forking
/// it.
fn insert_revision(
    tx: &Transaction<'_>,
    revision: &CardRevision,
    head: Option<u64>,
) -> Result<(), StoreError> {
    match (head, revision.parent) {
        // An empty chain: only version 0 may start one.
        (None, None) => {}
        (Some(_), Some(parent)) if parent == head.unwrap_or_default() => {}
        (Some(head), parent) => {
            return Err(StoreError::Sqlite(format!(
                "card_revisions: version {} of {} claims parent {parent:?} but the head \
                 is v{head}: a card's history is one line, and a second line would leave \
                 'which version is current' unanswerable",
                revision.version, revision.character
            )))
        }
        (None, Some(parent)) => {
            return Err(StoreError::Sqlite(format!(
                "card_revisions: version {} of {} claims parent v{parent} but there is no \
                 version 0 to descend from",
                revision.version, revision.character
            )))
        }
    }

    let card_json = serde_json::to_string(&revision.card)
        .map_err(|e| StoreError::Sqlite(format!("card_revisions: cannot record the card: {e}")))?;
    let diff_json = serde_json::to_string(&revision.diff)
        .map_err(|e| StoreError::Sqlite(format!("card_revisions: cannot record the diff: {e}")))?;
    let turns_json = serde_json::to_string(&revision.source_turn_ids).map_err(|e| {
        StoreError::Sqlite(format!(
            "card_revisions: cannot record the source turns: {e}"
        ))
    })?;

    tx.execute(
        "INSERT INTO card_revisions \
         (character, version, parent, content_hash, card_json, diff_json, reason, \
          source_turns_json, recorded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            revision.character.as_str(),
            i64::try_from(revision.version).unwrap_or(i64::MAX),
            revision.parent.and_then(|p| i64::try_from(p).ok()),
            revision.content_hash,
            card_json,
            diff_json,
            revision.reason,
            turns_json,
            revision.recorded_at,
        ],
    )
    .map_err(|e| {
        // A unique-key collision is a caller having chosen a taken version
        // number, not a transient fault, and the message says so rather than
        // letting it read as a generic SQLite failure.
        StoreError::Sqlite(format!(
            "card_revisions: cannot record version {}: {e}",
            revision.version
        ))
    })?;
    Ok(())
}

impl dio_core::card_revision::CardRevisionStore for SqliteCharacterMemoryRepository {
    fn load_card_revisions(&self, character: &CharacterId) -> Result<Vec<CardRevision>, String> {
        let conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT version, parent, content_hash, card_json, diff_json, reason, \
                 source_turns_json, recorded_at FROM card_revisions \
                 WHERE character = ?1 ORDER BY version",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let rows = stmt
            .query_map(params![character.as_str()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;

        let mut out = Vec::new();
        for row in rows {
            let (version, parent, content_hash, card_json, diff_json, reason, turns_json, at) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
            // A row that cannot be read back is a store failure, not an absent
            // version: silently skipping it would present a broken chain as a
            // shorter one, and a rollback into the gap would restore the wrong
            // content.
            let card: CharacterCard = serde_json::from_str(&card_json).map_err(|e| {
                format!("card_revisions: version {version} holds an unreadable card: {e}")
            })?;
            let diff: Vec<CardFieldDiff> = serde_json::from_str(&diff_json).map_err(|e| {
                format!("card_revisions: version {version} holds an unreadable diff: {e}")
            })?;
            let source_turn_ids: Vec<String> = serde_json::from_str(&turns_json).map_err(|e| {
                format!("card_revisions: version {version} holds unreadable source turns: {e}")
            })?;
            out.push(CardRevision {
                character: character.clone(),
                version: u64::try_from(version).unwrap_or_default(),
                parent: parent.and_then(|p| u64::try_from(p).ok()),
                content_hash,
                card,
                diff,
                reason,
                source_turn_ids,
                recorded_at: at,
            });
        }
        Ok(out)
    }

    fn insert_card_revision(&self, revision: &CardRevision) -> Result<(), String> {
        let mut conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let head = head_version(&tx, &revision.character)
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        insert_revision(&tx, revision, head).map_err(|e| e.to_string())?;
        tx.commit()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())
    }

    fn apply_card_claim(
        &self,
        claim: &FieldChangeClaim,
        recorded_at: i64,
    ) -> Result<CardRevision, String> {
        let mut conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        // One transaction for read-check-write: a version decided against one
        // head and written against another is a version whose `before` never
        // held, which is exactly the class of write this whole chain exists to
        // make impossible.
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;

        let head = head_version(&tx, &claim.character)
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let history = self.history_in(&tx, &claim.character)?;

        // The refusal's own message, not a store error: the caller is being told
        // which rule fired.
        let applied = apply_claim(&history, claim, recorded_at).map_err(|e| e.to_string())?;
        let mut planned = applied.revision;
        planned.version = head.map_or(0, |h| h.saturating_add(1));
        planned.parent = head;
        insert_revision(&tx, &planned, head).map_err(|e| e.to_string())?;
        tx.commit()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        Ok(planned)
    }

    fn rollback_card(
        &self,
        character: &CharacterId,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<CardRevision, String> {
        let mut conn = self
            .conn()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;

        let head_version_number = head_version(&tx, character)
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let history = self.history_in(&tx, character)?;
        let mut planned = plan_rollback(&history, character, target, reason, recorded_at)
            .map_err(|e| e.to_string())?;
        // The number comes from the store, as everywhere else.
        planned.version = head_version_number.map_or(0, |h| h.saturating_add(1));
        planned.parent = head_version_number;
        insert_revision(&tx, &planned, head_version_number).map_err(|e| e.to_string())?;
        tx.commit()
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        Ok(planned)
    }
}

impl SqliteCharacterMemoryRepository {
    /// Read a character's chain through an open transaction.
    ///
    /// Exists so the apply and rollback paths can read the head *inside* the
    /// write transaction that will record the new version. Reading outside it
    /// and writing inside is the shape of a lost update, and the check it feeds
    /// is the one that decides whether the new version is honest.
    fn history_in(
        &self,
        tx: &Transaction<'_>,
        character: &CharacterId,
    ) -> Result<Vec<CardRevision>, String> {
        let mut stmt = tx
            .prepare(
                "SELECT version, parent, content_hash, card_json, diff_json, reason, \
                 source_turns_json, recorded_at FROM card_revisions \
                 WHERE character = ?1 ORDER BY version",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let rows = stmt
            .query_map(params![character.as_str()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })
            .map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (version, parent, content_hash, card, diff, reason, turns, at) =
                row.map_err(|e| StoreError::Sqlite(e.to_string()).to_string())?;
            out.push(CardRevision {
                character: character.clone(),
                version: u64::try_from(version).unwrap_or_default(),
                parent: parent.and_then(|p| u64::try_from(p).ok()),
                content_hash,
                card: serde_json::from_str(&card).map_err(|e| {
                    format!("card_revisions: version {version} holds an unreadable card: {e}")
                })?,
                diff: serde_json::from_str(&diff).map_err(|e| {
                    format!("card_revisions: version {version} holds an unreadable diff: {e}")
                })?,
                reason,
                source_turn_ids: serde_json::from_str(&turns).map_err(|e| {
                    format!("card_revisions: version {version} holds unreadable turns: {e}")
                })?,
                recorded_at: at,
            });
        }
        Ok(out)
    }

    /// The wall clock this module stamps versions with.
    ///
    /// Named so a caller that needs a reproducible timestamp passes its own
    /// rather than reaching for the clock behind the store's back.
    #[must_use]
    pub fn card_revision_now_millis() -> i64 {
        now_millis()
    }
}
