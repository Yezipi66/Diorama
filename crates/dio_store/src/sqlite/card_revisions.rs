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
//!
//! # Migration is applied on both sides of the row
//!
//! A `card_json` column outlives the build that wrote it. After a schema
//! version is added, every version recorded by an earlier build is a version in
//! the *old* shape, and this table is where they are kept — so the migration
//! belongs here, on the way in and on the way out, and nowhere else.
//!
//! **Out** ([`read_revisions`]) because a reader must never be handed a card
//! whose shape the code does not expect. **In** ([`insert_revision`]) because a
//! row written in the old shape would otherwise survive to be read again, and
//! the read-side migration would be doing the same work forever.
//!
//! What makes this more than a version stamp is the hash. A row carries a
//! `content_hash` and a `diff` computed from the card as it was *written*;
//! migrate that card and both describe content that no longer exists. So a
//! migrated row's hash and diff are re-derived from the migrated card — see
//! [`dio_core::card_schema::migrate_history`], which is where the reasoning
//! lives. A chain that skipped this would hand a reader a version whose
//! identity disagrees with its content, and every staleness check in the
//! mechanism would then be comparing against a hash nothing ever had.

use dio_core::card_field::{diff_cards, CardFieldDiff, FieldChangeClaim};
use dio_core::card_revision::{apply_claim, plan_rollback, CardRevision};
use dio_core::card_schema::{migrate_card, migrate_history};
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
///
/// v48: a version whose write was retracted (contract §5.3) is not the head;
/// the head is the greatest version still shown. Numbering a new version is
/// [`next_version`]'s job, because a hidden version still holds its number.
fn head_version(tx: &Transaction<'_>, character: &CharacterId) -> Result<Option<u64>, StoreError> {
    let version: Option<i64> = tx
        .query_row(
            "SELECT MAX(version) FROM card_revisions WHERE character = ?1 \
             AND retracted_at IS NULL",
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

/// The number the next version gets: one past every number already taken,
/// hidden versions included (the primary key is `(character, version)`).
fn next_version(tx: &Transaction<'_>, character: &CharacterId) -> Result<u64, StoreError> {
    let version: Option<i64> = tx
        .query_row(
            "SELECT MAX(version) FROM card_revisions WHERE character = ?1",
            params![character.as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::Sqlite(e.to_string()))?
        .flatten();
    Ok(version.map_or(0, |v| (v.max(0) as u64).saturating_add(1)))
}

/// Journal one recorded version (v48, contract §5.3 point 3).
///
/// The value is the version number: the chain's head is the greatest version
/// not hidden, which is the last live entry's `after`. Sources are the
/// revision's `source_turn_ids` that are real turns (the manual-edit marker and
/// imported ids drop out); the entry's session is the first source's. A
/// version backed by no turn is the owner's (or, for version 0, the engine's
/// seed) and is never retracted by deleting turns.
fn journal_version(
    tx: &Transaction<'_>,
    revision: &CardRevision,
    head: Option<u64>,
    actor: Option<super::StateActor>,
) -> Result<(), StoreError> {
    use super::state_journal;
    let sq = |e: rusqlite::Error| StoreError::Sqlite(e.to_string());
    let turns = state_journal::existing_turns(tx, None, &revision.source_turn_ids).map_err(sq)?;
    let session = match turns.first() {
        Some(t) => state_journal::session_of_turn(tx, t)
            .map_err(sq)?
            .unwrap_or_default(),
        None => String::new(),
    };
    //  只认同一场的来源：链不分场次，流水挂在第一条来源那一场。
    let mut same: Vec<String> = Vec::new();
    for t in &turns {
        if state_journal::session_of_turn(tx, t)
            .map_err(sq)?
            .as_deref()
            == Some(session.as_str())
        {
            same.push(t.clone());
        }
    }
    let actor = actor.unwrap_or(if !same.is_empty() {
        super::StateActor::Bg
    } else if revision.parent.is_none() {
        super::StateActor::System
    } else {
        super::StateActor::User
    });
    let before = head.map(|h| serde_json::json!(h));
    let after = serde_json::json!(revision.version);
    state_journal::append_row(
        tx,
        &session,
        state_journal::T_CARD_REVS,
        revision.character.as_str(),
        before.as_ref(),
        Some(&after),
        &super::StateSource::new(actor, same),
    )
    .map_err(sq)?;
    Ok(())
}

/// Bring a chain read out of the table up to the current schema version.
///
/// Both read paths go through here, and there are two of them on purpose: one
/// reads outside a transaction for callers that only want to look, the other
/// reads inside the write transaction that will record a new version. A
/// migration applied to only one of them would make a claim checked inside a
/// transaction disagree with the same claim checked outside it.
///
/// Recomputes each version's `content_hash` and `diff` from the migrated cards
/// — see [`migrate_history`], which is where the reasoning lives. A row whose
/// version this build cannot read fails the whole read rather than being
/// skipped: skipping it would present a broken chain as a shorter one, and a
/// rollback into that gap would restore the wrong content.
fn migrate_read(history: Vec<CardRevision>) -> Result<Vec<CardRevision>, String> {
    migrate_history(history).map_err(|e| format!("card_revisions: {e}"))
}

/// One version's stored card, as written.
///
/// Read inside the write transaction that will record a version whose diff is
/// stated against it: reading it outside would be a comparison against a card
/// that a concurrent writer could have replaced between the read and the
/// insert, which is the same lost-update shape as handing out the version number
/// from a read taken outside the transaction.
///
/// Returns `Err` for a row that is not there and for one whose `card_json` does
/// not parse — a version whose card cannot be read is a broken chain, and
/// presenting it as a missing one would let a version claim a parent that does
/// not exist.
fn read_card(
    tx: &Transaction<'_>,
    character: &CharacterId,
    version: u64,
) -> Result<CharacterCard, StoreError> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT card_json FROM card_revisions WHERE character = ?1 AND version = ?2",
            params![
                character.as_str(),
                i64::try_from(version).unwrap_or(i64::MAX)
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    let raw = raw.ok_or_else(|| {
        StoreError::Sqlite(format!(
            "card_revisions: {character} has no version {version} to compare against"
        ))
    })?;
    serde_json::from_str(&raw).map_err(|e| {
        StoreError::Sqlite(format!(
            "card_revisions: version {version} of {character} holds an unreadable card: {e}"
        ))
    })
}

/// Insert one version, checking that it continues the chain rather than forking
/// it.
fn insert_revision(
    tx: &Transaction<'_>,
    revision: &CardRevision,
    head: Option<u64>,
    actor: Option<super::StateActor>,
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

    // Migrated before it is written, not after it is read. A row in the old
    // shape would otherwise sit here being re-migrated on every read forever,
    // and the version chain would hold two shapes at once depending on which
    // build opened the database. The number, the parent and the evidence are
    // untouched: a migration is not an edit to a character's history.
    let stored = migrate_card(&revision.card).map_err(|e| {
        StoreError::Sqlite(format!(
            "card_revisions: version {} of {} cannot be recorded: {e}",
            revision.version, revision.character
        ))
    })?;
    // The diff is derived here, from the two cards, rather than taken from
    // the caller or blanked.
    //
    // It used to be `Vec::new()`, which made the persisted column a lie: every
    // version said "nothing changed here" while `card_json` said otherwise. The
    // read path recomputes diffs, so nothing in the product noticed — the
    // column is only wrong to whoever reads the *table* rather than the API. An
    // audit tool, a history comparison in a UI, a support query: all of them
    // would report that no field ever changed, on a table whose entire purpose
    // is to record that a field changed and why.
    //
    // Derived from the cards rather than trusted from the caller for two
    // reasons. The card is migrated on the way in, so a diff computed by the
    // caller could describe a comparison against a version that no longer
    // exists — the same argument the module docs make about `content_hash`. And
    // a diff is a statement about two cards, so the store holding both cards is
    // the only layer that can make the statement without being handed a
    // conclusion.
    // Version 0 has no parent to differ from, and an empty diff is the honest
    // answer there rather than a placeholder. Every other version is diffed
    // against the parent row, migrated the same way — a diff between a v0-shaped
    // parent and a current child describes a comparison no reader could make,
    // which is the same reason `migrate_history` recomputes after migrating the
    // whole chain.
    let diff = match revision.parent {
        None => Vec::new(),
        Some(parent) => {
            let raw = read_card(tx, &revision.character, parent).map_err(|_| {
                StoreError::Sqlite(format!(
                    "card_revisions: version {} of {} claims parent v{parent}, which is \
                     not in the table, so what it changed cannot be stated",
                    revision.version, revision.character
                ))
            })?;
            let parent = migrate_card(&raw).map_err(|e| {
                StoreError::Sqlite(format!(
                    "card_revisions: the parent v{parent} of version {} of {} cannot be \
                     read: {e}",
                    revision.version, revision.character
                ))
            })?;
            diff_cards(&parent.card, &stored.card)
        }
    };
    //  v48：被藏起的版本仍占着号；调用方按露出的头算的号撞上它时，改用下一个空号。
    let next = next_version(tx, &revision.character)?;
    let above_head = match head {
        None => true,
        Some(h) => revision.version > h,
    };
    let version = if revision.version < next && above_head {
        next
    } else {
        revision.version
    };
    let revision = &CardRevision {
        content_hash: dio_core::card_field::card_content_hash(&stored.card),
        card: stored.card,
        diff,
        version,
        ..revision.clone()
    };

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
    journal_version(tx, revision, head, actor)?;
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
                 WHERE character = ?1 AND retracted_at IS NULL ORDER BY version",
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
            //  v1 → v2 的 cold_start 折叠必须在反序列化**之前**：v2 的结构体
            //  不再认识 `initial_scene_hint` / `opening_behavior_guidance`，
            //  serde 会把作者写在那两个槽里的文本静默丢掉。
            let mut card_value: serde_json::Value =
                serde_json::from_str(&card_json).map_err(|e| {
                    format!("card_revisions: version {version} holds unreadable card JSON: {e}")
                })?;
            dio_core::card_schema::fold_cold_start_into_first_meeting(&mut card_value);
            let card: CharacterCard = serde_json::from_value(card_value).map_err(|e| {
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
        migrate_read(out)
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
        insert_revision(&tx, revision, head, None).map_err(|e| e.to_string())?;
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
        planned.version = next_version(&tx, &claim.character).map_err(|e| e.to_string())?;
        planned.parent = head;
        insert_revision(&tx, &planned, head, None).map_err(|e| e.to_string())?;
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
        planned.version = next_version(&tx, character).map_err(|e| e.to_string())?;
        planned.parent = head_version_number;
        insert_revision(
            &tx,
            &planned,
            head_version_number,
            Some(super::StateActor::User),
        )
        .map_err(|e| e.to_string())?;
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
                 WHERE character = ?1 AND retracted_at IS NULL ORDER BY version",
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
        migrate_read(out)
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
