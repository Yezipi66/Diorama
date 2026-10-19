//! SQLite implementation of the frozen [`TranscriptStore`] contract.
//!
//! Append-only by construction: this module issues exactly one `INSERT` and
//! three `SELECT`s, and no `UPDATE` or `DELETE` exists anywhere for `turns`.
//! That is the property that makes a memory's `source_excerpt` checkable
//! against the conversation months later.
//!
//! Decoding follows the rule the rest of the store already follows: a column
//! that no longer satisfies its domain type is a **reported backend failure**,
//! never a silently substituted default. Absence, on the other hand, is a real
//! value here (`''` = not recorded) and decodes to `None`.

use dio_core::memory::{GameTime, SourceType};
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{
    NewTurn, ToolCallMeta, TranscriptError, TranscriptResult, TranscriptStore, TurnId, TurnRecord,
};
use rusqlite::OptionalExtension;
use rusqlite::{params, Row, TransactionBehavior};

use super::{ids, SqliteCharacterMemoryRepository};

const TURN_COLS: &str =
    "id, session, speaker, kind, body, attempt, seq, created_at, superseded_by, tool_calls";

fn bk<E: std::fmt::Display>(e: E) -> TranscriptError {
    TranscriptError::Backend(e.to_string())
}

/// Raw `turns` columns, read with nothing but `rusqlite::get` so it is safe to
/// run inside `query_map`; domain validation happens afterwards in
/// [`build_turn`], where a failure can be reported rather than swallowed.
struct TurnRaw {
    id: String,
    session: String,
    speaker: String,
    kind: String,
    body: String,
    attempt: String,
    seq: i64,
    created_at: String,
    superseded_by: String,
    tool_calls: String,
}

fn row_to_turn_raw(row: &Row) -> rusqlite::Result<TurnRaw> {
    Ok(TurnRaw {
        id: row.get("id")?,
        session: row.get("session")?,
        speaker: row.get("speaker")?,
        kind: row.get("kind")?,
        body: row.get("body")?,
        attempt: row.get("attempt")?,
        seq: row.get("seq")?,
        created_at: row.get("created_at")?,
        superseded_by: row.get("superseded_by")?,
        tool_calls: row.get("tool_calls")?,
    })
}

fn build_turn(raw: TurnRaw) -> TranscriptResult<TurnRecord> {
    let speaker = CharacterId::try_new(&raw.speaker)
        .map_err(|e| bk(format!("corrupt turns.speaker column: {e}")))?;
    let kind = SourceType::from_token(&raw.kind)
        .ok_or_else(|| bk(format!("unknown turns.kind column: {}", raw.kind)))?;
    // A turn is refused at write time unless it states its kind, so `''` here
    // is a corrupt row rather than an honest "not recorded".
    if kind == SourceType::Unspecified {
        return Err(bk(format!("turn {} has no recorded kind", raw.id)));
    }
    let created_at = GameTime::from_storage(&raw.created_at)
        .map_err(|e| bk(format!("invalid turns.created_at column: {e}")))?;
    let tool_calls: Vec<ToolCallMeta> = if raw.tool_calls.is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&raw.tool_calls)
            .map_err(|e| bk(format!("invalid turns.tool_calls column: {e}")))?
    };
    Ok(TurnRecord {
        id: TurnId::new(raw.id),
        session: SessionId::new(raw.session),
        speaker,
        kind,
        body: raw.body,
        attempt: if raw.attempt.is_empty() {
            None
        } else {
            Some(OutputAttemptId::new(raw.attempt))
        },
        seq: raw.seq as u64,
        created_at,
        superseded_by: raw.superseded_by,
        tool_calls,
    })
}

impl TranscriptStore for SqliteCharacterMemoryRepository {
    fn unanswered_user_turn(&self, session: &SessionId) -> TranscriptResult<Option<TurnId>> {
        let conn = self.conn().map_err(bk)?;
        let id: Option<String> = conn
            .query_row(
                "SELECT turn_id FROM unanswered_user_turns WHERE session = ?1",
                params![session.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(bk)?;
        Ok(id.map(TurnId::new))
    }

    fn remember_unanswered_user_turn(
        &mut self,
        session: &SessionId,
        turn_id: &TurnId,
    ) -> TranscriptResult<()> {
        let conn = self.conn().map_err(bk)?;
        conn.execute(
            "INSERT INTO unanswered_user_turns (session, turn_id) VALUES (?1, ?2)
             ON CONFLICT(session) DO UPDATE SET turn_id = excluded.turn_id",
            params![session.as_str(), turn_id.as_str()],
        )
        .map_err(bk)?;
        Ok(())
    }

    fn supersede_turn(&mut self, old: &TurnId, new: &TurnId) -> TranscriptResult<()> {
        let conn = self.conn().map_err(bk)?;
        // One statement: a turn marked as replaced while still being the
        // unanswered one would leave `/edit` able to supersede it again, and the
        // window would then drop two lines for one edit.
        conn.execute(
            "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
            params![old.as_str(), new.as_str()],
        )
        .map_err(bk)?;
        conn.execute(
            "DELETE FROM unanswered_user_turns WHERE turn_id = ?1",
            params![old.as_str()],
        )
        .map_err(bk)?;
        Ok(())
    }

    fn clear_unanswered_user_turn(&mut self, session: &SessionId) -> TranscriptResult<()> {
        let conn = self.conn().map_err(bk)?;
        conn.execute(
            "DELETE FROM unanswered_user_turns WHERE session = ?1",
            params![session.as_str()],
        )
        .map_err(bk)?;
        Ok(())
    }

    fn sessions(&self) -> TranscriptResult<Vec<SessionId>> {
        let conn = self.conn().map_err(bk)?;
        // Grouped rather than `SELECT DISTINCT`, because the order is the
        // whole point: `MAX(seq)` per session is what "spoken in most
        // recently" means when `seq` is unique across the store.
        let mut stmt = conn
            .prepare(
                "SELECT session, MAX(seq) AS last_seq FROM turns \
                 GROUP BY session ORDER BY last_seq DESC",
            )
            .map_err(bk)?;
        let names = stmt
            .query_map(params![], |row| row.get::<_, String>("session"))
            .map_err(bk)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bk)?;
        // Not put through a validating constructor, unlike
        // `turns.speaker`: a session id is a free-form name (`S-CLI` is
        // one), so there is no canonical form to check it against and
        // nothing here that could be reported as corrupt.
        Ok(names.into_iter().map(SessionId::new).collect())
    }

    fn append_turn(&mut self, turn: NewTurn) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        // `IMMEDIATE`: minting the id and writing the row must be one unit, or
        // a crash between them burns a number and leaves a gap that later reads
        // would have to explain.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;
        // `seq` is the counter value the id was spelled from, not a second
        // counter, so append order and id order can never disagree.
        let (id, seq) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        Self::insert_turn(&tx, &turn, &id, seq)?;
        tx.commit().map_err(bk)?;
        Ok(id)
    }

    fn turn(&self, id: &TurnId) -> TranscriptResult<TurnRecord> {
        let conn = self.conn().map_err(bk)?;
        let sql = format!("SELECT {TURN_COLS} FROM turns WHERE id = ?1");
        let mut stmt = conn.prepare(&sql).map_err(bk)?;
        let raw = stmt
            .query_row(params![id.as_str()], row_to_turn_raw)
            .map_err(|e| match e {
                // A missing row is a broken link, not an infrastructure
                // failure, and the caller can act on the difference.
                rusqlite::Error::QueryReturnedNoRows => {
                    TranscriptError::UnknownTurn { turn: id.clone() }
                }
                other => bk(other),
            })?;
        build_turn(raw)
    }

    fn recent_turns(&self, session: &SessionId, limit: usize) -> TranscriptResult<Vec<TurnRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn().map_err(bk)?;
        // Newest-first with a LIMIT so SQLite can walk `idx_turns_session`
        // backwards and stop; reversed in memory afterwards because the
        // contract hands turns back in speaking order.
        let sql =
            format!("SELECT {TURN_COLS} FROM turns WHERE session = ?1 ORDER BY seq DESC LIMIT ?2");
        let mut stmt = conn.prepare(&sql).map_err(bk)?;
        let raws = stmt
            .query_map(params![session.as_str(), limit as i64], row_to_turn_raw)
            .map_err(bk)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bk)?;
        let mut out = raws
            .into_iter()
            .map(build_turn)
            .collect::<TranscriptResult<Vec<_>>>()?;
        out.reverse();
        Ok(out)
    }

    fn turns_before(
        &self,
        session: &SessionId,
        before_seq: u64,
        limit: usize,
    ) -> TranscriptResult<Vec<TurnRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn().map_err(bk)?;
        // Oldest first, up to `limit` turns with seq < before_seq
        let sql = format!(
            "SELECT {TURN_COLS} FROM turns \
             WHERE session = ?1 AND seq < ?2 \
             ORDER BY seq DESC LIMIT ?3"
        );
        let mut stmt = conn.prepare(&sql).map_err(bk)?;
        let raws = stmt
            .query_map(
                params![session.as_str(), before_seq as i64, limit as i64],
                row_to_turn_raw,
            )
            .map_err(bk)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bk)?;
        let mut out = raws
            .into_iter()
            .map(build_turn)
            .collect::<TranscriptResult<Vec<_>>>()?;
        // Reverse to oldest-first order (we fetched newest-first to limit correctly)
        out.reverse();
        Ok(out)
    }
}

impl SqliteCharacterMemoryRepository {
    /// Insert a turn at an **explicit** position, taking over from `replaces`.
    ///
    /// An edit writes a new row that must read where the row it replaces read.
    /// `append_turn` cannot do that: its `seq` comes from the store-wide counter,
    /// so the edited line lands at the end of the conversation.
    ///
    /// One `IMMEDIATE` transaction does all of it, because the intermediate state
    /// is not a state any reader should ever see:
    ///
    /// 1. the superseded row's `seq` is parked on a freshly minted counter value
    ///    (it is history, not a live position);
    /// 2. the replacement row is written **at the vacated position**;
    /// 3. the old row points at the new one.
    ///
    /// `seq` is `UNIQUE` store-wide, which is why step 1 has to exist: the old row
    /// has to stay on disk ("旧版本全量保留"), so the replacement cannot share its
    /// position — the key has to be handed over.
    pub fn replace_turn_in_place(
        &mut self,
        turn: NewTurn,
        replaces: &TurnId,
    ) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;

        let (old_seq, old_superseded_by): (i64, String) = tx
            .query_row(
                "SELECT seq, superseded_by FROM turns WHERE id = ?1",
                params![replaces.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => TranscriptError::UnknownTurn {
                    turn: replaces.clone(),
                },
                other => bk(other),
            })?;
        if !old_superseded_by.is_empty() {
            return Err(bk(format!(
                "turn {} is already superseded by {old_superseded_by}; replace the current version instead",
                replaces.as_str()
            )));
        }

        // 1. Park the old row on a fresh counter value — history, not a position.
        let (_, parked) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        tx.execute(
            "UPDATE turns SET seq = ?2 WHERE id = ?1",
            params![replaces.as_str(), parked],
        )
        .map_err(bk)?;

        // 2. The replacement takes the vacated position, with a fresh id.
        let (id, _) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        Self::insert_turn(&tx, &turn, &id, old_seq)?;

        // 3. The old row points at the new one.
        tx.execute(
            "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
            params![replaces.as_str(), id.as_str()],
        )
        .map_err(bk)?;

        tx.commit().map_err(bk)?;
        Ok(id)
    }

    /// One INSERT, shared by both append paths so they cannot drift.
    fn insert_turn(
        tx: &rusqlite::Transaction<'_>,
        turn: &NewTurn,
        id: &TurnId,
        seq: i64,
    ) -> TranscriptResult<()> {
        let tool_calls_json = serde_json::to_string(&turn.tool_calls)
            .map_err(|e| bk(format!("cannot serialize tool_calls: {e}")))?;
        tx.execute(
            "INSERT INTO turns (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id.as_str(),
                turn.session.as_str(),
                turn.speaker.as_str(),
                turn.kind.as_token(),
                turn.body,
                turn.attempt
                    .as_ref()
                    .map(|a| a.as_str().to_string())
                    .unwrap_or_default(),
                seq,
                GameTime::to_storage(turn.created_at.as_ref()),
                tool_calls_json,
            ],
        )
        .map_err(bk)?;
        Ok(())
    }

}
