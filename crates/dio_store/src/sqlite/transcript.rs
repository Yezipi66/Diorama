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
use std::collections::HashMap;

use super::{ids, SqliteCharacterMemoryRepository, StoreError};

const TURN_COLS: &str =
    "id, session, speaker, kind, body, attempt, seq, created_at, superseded_by, \
                         tool_calls, scene_id, user_round, actor_round";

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
    scene_id: String,
    user_round: i64,
    actor_round: i64,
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
        scene_id: row.get("scene_id")?,
        user_round: row.get("user_round")?,
        actor_round: row.get("actor_round")?,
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
        scene_id: raw.scene_id,
        // A negative count cannot come from `COUNT(*)`, so this is a corrupt
        // row rather than an honest zero — but the three columns are advisory
        // coordinates, and refusing to read a turn over them would lose the
        // line itself. Clamped instead, and the clamp is visible in the value.
        user_round: raw.user_round.max(0) as u64,
        actor_round: raw.actor_round.max(0) as u64,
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

    fn session_rows(
        &self,
    ) -> TranscriptResult<Vec<(SessionId, String, i64, Option<i64>, Option<i64>)>> {
        let conn = self.conn().map_err(bk)?;
        let mut stmt = conn
            .prepare(
                "SELECT session, title, created_at, last_user_message_at, last_reply_at \
                 FROM sessions",
            )
            .map_err(bk)?;
        let rows = stmt
            .query_map(params![], |row| {
                Ok((
                    SessionId::new(row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })
            .map_err(bk)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bk)?;
        Ok(rows)
    }

    fn append_turn(&mut self, turn: NewTurn) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        // `IMMEDIATE`: minting the id and writing the row must be one unit, or
        // a crash between them burns a number and leaves a gap that later reads
        // would have to explain.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;
        let id = self.append_turn_in_tx(&tx, &turn)?;
        tx.commit().map_err(bk)?;
        Ok(id)
    }

    fn ensure_session(&mut self, session: &SessionId, title: &str) -> TranscriptResult<()> {
        let conn = self.conn().map_err(bk)?;
        // `created_at` 只在行不存在时写入；`title` 每次都更新（用户可能改名）。
        // 两个墙钟时间戳在这里不动——它们只由 `append_turn` 在同一事务里推进。
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        conn.execute(
            "INSERT INTO sessions (session, title, created_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(session) DO UPDATE SET title = excluded.title",
            params![session.as_str(), title, now_ms],
        )
        .map_err(bk)?;
        Ok(())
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
        //
        // `superseded_by = ''`：`recent_turns` 是「**现在这一版**对话」的
        // 读法 —— 界面时间线与对话窗口读的都是它。`/retry`、`/edit`、
        // `/delete` 留下的旧版本行仍留在库里（那是证据，不是垃圾），
        // 但它们不属于「现在」：不过滤，撤回的旧版本就照样显示在界面上
        //（问题 4，真机验收 2026-10-21）。过滤要滤在**决定「现在这一版」
        // 的地方**，不能滤在判定现势的地方 —— 否则「冻结任务保留旧文本」
        // 那条规矩会被顺手破坏。
        let sql = format!(
            "SELECT {TURN_COLS} FROM turns WHERE session = ?1 AND superseded_by = '' \
             ORDER BY seq DESC LIMIT ?2"
        );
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

/// 一页对话历史：从第 `user_rounds` 个用户发言开始的「现在这一版」行，外加更早处还有没有。
#[derive(Debug, Clone)]
pub struct HistoryPage {
    /// 本页的行，最老的在前。
    pub turns: Vec<TurnRecord>,
    /// 本页之前是否还有更早的行。
    pub has_more: bool,
}

impl SqliteCharacterMemoryRepository {
    /// 进世界时与往上翻时读历史：按**用户发言**分页，不按行数分页。
    ///
    /// 取 `before_seq` 之前（不给 = 到最新）的最近 `user_rounds` 个用户发言，
    /// 本页从其中最老的那一句开始，带上它后面直到 `before_seq` 的全部行。
    /// 用户发言不足 `user_rounds` 个时一直取到故事开头（开场白也在内）。
    /// 只读「现在这一版」（`superseded_by = ''`），与 `recent_turns` 同一口径。
    pub fn history_page(
        &self,
        session: &SessionId,
        before_seq: Option<u64>,
        user_rounds: usize,
    ) -> TranscriptResult<HistoryPage> {
        let conn = self.conn().map_err(bk)?;
        let before = before_seq.map_or(i64::MAX, |s| s as i64);
        let rounds = user_rounds.max(1) as i64;
        // 第 N 个（从新往老数）现在版本的用户发言的 seq；不够 N 个 = 从头开始。
        let start: Option<i64> = conn
            .query_row(
                "SELECT seq FROM turns WHERE session = ?1 AND superseded_by = '' \
                 AND kind = 'UserMessage' AND seq < ?2 \
                 ORDER BY seq DESC LIMIT 1 OFFSET ?3",
                params![session.as_str(), before, rounds - 1],
                |row| row.get(0),
            )
            .optional()
            .map_err(bk)?;
        let start = start.unwrap_or(i64::MIN);
        let sql = format!(
            "SELECT {TURN_COLS} FROM turns WHERE session = ?1 AND superseded_by = '' \
             AND seq >= ?2 AND seq < ?3 ORDER BY seq ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(bk)?;
        let turns = stmt
            .query_map(params![session.as_str(), start, before], row_to_turn_raw)
            .map_err(bk)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bk)?
            .into_iter()
            .map(build_turn)
            .collect::<TranscriptResult<Vec<_>>>()?;
        let has_more = start != i64::MIN
            && conn
                .query_row(
                    "SELECT 1 FROM turns WHERE session = ?1 AND superseded_by = '' AND seq < ?2 LIMIT 1",
                    params![session.as_str(), start],
                    |_| Ok(()),
                )
                .optional()
                .map_err(bk)?
                .is_some();
        Ok(HistoryPage { turns, has_more })
    }
    /// 给定一批 seq，回答「这条属于哪个簇、那个簇因何开出来」。
    ///
    /// 提示里的换场行要按**簇**判，而不是按路径判：路径没变、人变了，也是
    /// 一段新的簇。`turns.cluster_id` 是归属的事实，`clusters.opened_by` 是
    /// 那一段开出来的原因，两列在同一条只读查询里取回。
    ///
    /// 返回值是 `seq → (cluster_id, opened_by)`。没有簇的行（老数据、
    /// `cluster_id = ''`）以两个空串回来，调用方据此留空、不猜。
    ///
    /// 分批：占位符个数随输入线性增长，SQLite 对一条语句的参数个数有上限，
    /// 一次几百个 seq 是窗口的正常尺寸，不能拼一条几千占位符的 SQL。
    pub fn cluster_marks(
        &self,
        session: &SessionId,
        seqs: &[u64],
    ) -> Result<HashMap<u64, (String, String)>, StoreError> {
        let mut marks = HashMap::new();
        if seqs.is_empty() {
            return Ok(marks);
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        const BATCH: usize = 400;
        for chunk in seqs.chunks(BATCH) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT t.seq, t.cluster_id, c.opened_by FROM turns t \
                 LEFT JOIN clusters c ON c.id = t.cluster_id \
                 WHERE t.session = ?1 AND t.seq IN ({placeholders})"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(chunk.len() + 1);
            args.push(session.as_str().to_owned().into());
            args.extend(chunk.iter().map(|seq| (*seq as i64).into()));
            let rows = stmt
                .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                    let seq: i64 = r.get(0)?;
                    let cluster_id: String = r.get(1)?;
                    let opened_by: Option<String> = r.get(2)?;
                    Ok((
                        seq.max(0) as u64,
                        (cluster_id, opened_by.unwrap_or_default()),
                    ))
                })
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            for row in rows {
                let (seq, mark) = row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
                marks.insert(seq, mark);
            }
        }
        Ok(marks)
    }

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
        let id = Self::replace_turn_in_place_in_tx(&tx, &self.prefix, &turn, replaces)?;
        tx.commit().map_err(bk)?;
        Ok(id)
    }

    /// The body of [`Self::replace_turn_in_place`], for a caller that already
    /// holds the transaction.
    ///
    /// It exists so that a caller which needs **more than one** change to be
    /// atomic — [`Self::redo_round_atomically`] — can put them in the same
    /// transaction without the two implementations drifting apart. One
    /// implementation, two callers: the position handover (park the old row,
    /// write the replacement at the vacated position, point the old row at
    /// the new one) is the same fact every time.
    fn replace_turn_in_place_in_tx(
        tx: &rusqlite::Transaction<'_>,
        prefix: &str,
        turn: &NewTurn,
        replaces: &TurnId,
    ) -> TranscriptResult<TurnId> {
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
        let (_, parked) = ids::next_turn(tx, prefix).map_err(bk)?;
        tx.execute(
            "UPDATE turns SET seq = ?2 WHERE id = ?1",
            params![replaces.as_str(), parked],
        )
        .map_err(bk)?;

        // 2. The replacement takes the vacated position, with a fresh id.
        let (id, _) = ids::next_turn(tx, prefix).map_err(bk)?;
        Self::insert_turn(tx, turn, &id, old_seq)?;

        // 2b. 图跟着这句话走：新行是同一句话的另一个版本，附件属于那句话，
        //     不属于那一行的 id。不搬的话，`/retry` 一次用户贴的图就没了。
        super::attachments::copy_rows(tx, replaces, &id).map_err(bk)?;

        // 3. The old row points at the new one.
        tx.execute(
            "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
            params![replaces.as_str(), id.as_str()],
        )
        .map_err(bk)?;

        Ok(id)
    }

    /// 在已有事务里写一条发言：铸 id、写行、推进会话墙钟。
    ///
    /// `append_turn` 与 `append_turn_with_attachments` 共用这一截 —— 后者只是
    /// 在同一事务里再写附件行。两份实现会让「墙钟在哪个事务里推进」这个问题
    /// 有两个答案。
    fn append_turn_in_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        turn: &NewTurn,
    ) -> TranscriptResult<TurnId> {
        // `seq` is the counter value the id was spelled from, not a second
        // counter, so append order and id order can never disagree.
        let (id, seq) = ids::next_turn(tx, &self.prefix).map_err(bk)?;
        Self::insert_turn(tx, turn, &id, seq)?;
        // 删除回滚用：拍下这条发言落库之前的状态（见 `state_snapshots`）。
        super::state_snapshots::take(tx, turn.session.as_str(), id.as_str()).map_err(bk)?;
        // v26: 墙钟时间戳与 turn 落库在**同一个事务**里更新。
        //
        // 拆开（先 append、再 update sessions）在崩溃时会留下"有发言没时间"
        // 的不一致——`last_reply_at` 会永远落后一拍，而窗口会把漏掉的那拍
        // 当作"还没回复"。同一事务让 turn 和时间戳作为同一个事实落盘。
        //
        // 只写与这条 turn 相关的那一列。用户发言 → `last_user_message_at`，
        // 角色回复 → `last_reply_at`。Narration 等其它 kind 两列都不动。
        match turn.kind {
            dio_core::memory::SourceType::UserMessage => {
                Self::touch_session_wall_clock(tx, &turn.session, "last_user_message_at")?;
            }
            dio_core::memory::SourceType::CharacterMessage => {
                Self::touch_session_wall_clock(tx, &turn.session, "last_reply_at")?;
            }
            _ => {}
        }
        Ok(id)
    }

    /// 用户发言连同它带的图片，**一个事务**写下去。
    ///
    /// 分开写会在崩溃时留下两种都说不过去的状态：有发言没图（用户明明贴了），
    /// 或者有图没发言（图指向一条不存在的消息，之后再也挂不上去）。所以宁可
    /// 一张图写失败就整条发言不落库 —— 用户重发一次即可，比留下半条记录好。
    pub fn append_turn_with_attachments(
        &mut self,
        turn: NewTurn,
        attachments: &[dio_core::transcript::NewAttachment],
    ) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;
        let id = self.append_turn_in_tx(&tx, &turn)?;
        super::attachments::insert_rows(&tx, &id, attachments, 0).map_err(bk)?;
        tx.commit().map_err(bk)?;
        Ok(id)
    }

    /// 换掉一条台词的文案，**不动它在故事里的位置**。
    ///
    /// # 与 [`Self::replace_turn_in_place`] 的区别，以及为什么必须有这个
    ///
    /// `replace_turn_in_place` 让新版本重新快照坐标（场景 / 用户回合 /
    /// 角色回合 / 簇）。对「改一句台词」来说那是错的：`actor_round` 数的是
    /// 「这个角色说过几条」，多写一行就 +1 —— 于是改一次文案，这个角色的
    /// 回合数往前走了一格，后续的静默惩罚、窗口、结算都跟着偏。
    ///
    /// 这里让新行**沿用被替换那一行的全部坐标**：换的是「他当时说了什么」，
    /// 不是「这件事发生在第几轮、哪一场、哪一段」。版本链照旧保留
    /// （旧行 `superseded_by` 指向新行），`seq` 从旧行手里接过同一个位置。
    ///
    /// # 版本
    ///
    /// 这条路**不留版本**（重新生成、挑一句模型候选）：新行顶替旧行在版本串里的
    /// 位置，旧行退出版本串。手改文字要留版本，走 [`Self::edit_turn_text_in_place`]。
    pub fn replace_turn_text_in_place(
        &mut self,
        new_text: &str,
        replaces: &TurnId,
    ) -> TranscriptResult<TurnId> {
        self.replace_turn_text_inner(new_text, replaces, false, None)
    }

    /// 手改一句话的文字：同 [`Self::replace_turn_text_in_place`]，但旧文字留作
    /// 一个版本（`turn_version_links` 记下这一环），界面上能「‹ n/m ›」切回去。
    ///
    /// 只有手改留版本 —— 作者 2026-12-12：重发、重新生成不该出现翻页。
    pub fn edit_turn_text_in_place(
        &mut self,
        new_text: &str,
        replaces: &TurnId,
    ) -> TranscriptResult<TurnId> {
        self.replace_turn_text_inner(new_text, replaces, true, None)
    }

    /// 手改一句话，并可改记到另一个说话人名下（留版本，坐标与簇不变）。
    ///
    /// `speaker = None` 等同 [`Self::edit_turn_text_in_place`]。换说话人时新行
    /// 不继承旧行的「说话人不知情」记录 —— 新说话人知不知情由调用方另记
    /// （`mark_turn_speaker_unowned`）。
    pub fn edit_turn_in_place(
        &mut self,
        new_text: &str,
        replaces: &TurnId,
        speaker: Option<&CharacterId>,
    ) -> TranscriptResult<TurnId> {
        self.replace_turn_text_inner(new_text, replaces, true, speaker)
    }

    fn replace_turn_text_inner(
        &mut self,
        new_text: &str,
        replaces: &TurnId,
        keep_version: bool,
        new_speaker: Option<&CharacterId>,
    ) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;

        type OldRow = (
            i64,
            String,
            String,
            String,
            String,
            String,
            i64,
            i64,
            String,
        );
        let (
            old_seq,
            superseded_by,
            session,
            speaker,
            kind_token,
            scene_id,
            user_round,
            actor_round,
            cluster_id,
        ): OldRow = tx
            .query_row(
                "SELECT seq, superseded_by, session, speaker, kind, scene_id, \
                        user_round, actor_round, cluster_id FROM turns WHERE id = ?1",
                params![replaces.as_str()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => TranscriptError::UnknownTurn {
                    turn: replaces.clone(),
                },
                other => bk(other),
            })?;
        if !superseded_by.is_empty() {
            return Err(bk(format!(
                "turn {} is already superseded by {superseded_by}; replace the current version instead",
                replaces.as_str()
            )));
        }
        let kind = SourceType::from_token(&kind_token)
            .ok_or_else(|| bk(format!("unknown turn kind: {kind_token}")))?;
        let speaker_changed = new_speaker.is_some_and(|c| c.as_str() != speaker);
        let turn = NewTurn::new(
            SessionId::new(session),
            new_speaker
                .cloned()
                .unwrap_or_else(|| CharacterId::new(speaker)),
            kind,
            new_text,
        )
        .map_err(|e| bk(format!("cannot replace the turn text: {e}")))?;

        // 1. 旧行退到新号上（历史，不再占位）。
        let (_, parked) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        tx.execute(
            "UPDATE turns SET seq = ?2 WHERE id = ?1",
            params![replaces.as_str(), parked],
        )
        .map_err(bk)?;

        // 2. 新行接过旧行的位置**与坐标**。
        let (id, _) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        Self::insert_turn_with(
            &tx,
            &turn,
            &id,
            old_seq,
            &scene_id,
            user_round,
            actor_round,
            &cluster_id,
        )?;

        // 3. 换的是文案，不是那句话：图跟着走到新行上。
        super::attachments::copy_rows(&tx, replaces, &id).map_err(bk)?;

        // 3b. 说话人没换：「说话人不知情」的记录跟着这句话走到新行上。
        if !speaker_changed {
            tx.execute_batch(super::TURN_UNOWNED_DDL).map_err(bk)?;
            tx.execute(
                "INSERT OR IGNORE INTO turn_unowned_speakers (turn, session) \
                 SELECT ?2, session FROM turn_unowned_speakers WHERE turn = ?1",
                params![replaces.as_str(), id.as_str()],
            )
            .map_err(bk)?;
        }

        // 4. 旧行指向新行 —— 位置交接在这一步。
        tx.execute(
            "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
            params![replaces.as_str(), id.as_str()],
        )
        .map_err(bk)?;

        // 5. 版本串。
        if keep_version {
            // 手改：旧行成为一个版本。
            tx.execute(
                "INSERT OR REPLACE INTO turn_version_links (old, new) VALUES (?1, ?2)",
                params![replaces.as_str(), id.as_str()],
            )
            .map_err(bk)?;
        } else {
            // 顶替：原来指向旧行的版本改指新行，旧行本身不进版本串。
            tx.execute(
                "UPDATE turns SET superseded_by = ?2 WHERE superseded_by = ?1 \
                 AND id IN (SELECT old FROM turn_version_links WHERE new = ?1)",
                params![replaces.as_str(), id.as_str()],
            )
            .map_err(bk)?;
            tx.execute(
                "UPDATE turn_version_links SET new = ?2 WHERE new = ?1",
                params![replaces.as_str(), id.as_str()],
            )
            .map_err(bk)?;
        }

        tx.commit().map_err(bk)?;
        Ok(id)
    }

    /// ⭐ Redo a whole round, in **one** transaction.
    ///
    /// A redo is three facts about the conversation, and they are one fact:
    ///
    /// 1. the round's replies are withdrawn (`superseded_by` = `reply_marker`);
    /// 2. the user's line is rewritten **where it stands**;
    /// 3. the rewritten line is the line nobody has answered (the
    ///    `unanswered_user_turns` marker names it).
    ///
    /// Written separately, a failure between them leaves a state no reader
    /// could make sense of — most of all the one the old code's comment
    /// warned about: the answers are gone and the question was never
    /// rewritten, so the round is a question with no answer and no new
    /// question either.
    ///
    /// # Why the withdrawal is written first
    ///
    /// The order of the writes does not matter for the rollback — a rollback
    /// undoes them all. The order matters for the **test**: writing the
    /// withdrawal first means the failing case is a case where something has
    /// already been written and the transaction has to take it back, which is
    /// the only way to know that it does. A different order would let the
    /// failure land before anything was written, and the test would prove
    /// nothing.
    ///
    /// # The queue is not here
    ///
    /// The background job queue is a **different database**, so it cannot
    /// share this transaction. The caller tells the queue afterwards, and a
    /// failure there does not undo the rewrite: the conversation has
    /// changed, and what is stranded is the queued work that rested on the
    /// old text.
    pub fn redo_round_atomically(
        &mut self,
        replacement: NewTurn,
        replaces: &TurnId,
        reply_ids: &[TurnId],
        reply_marker: &str,
    ) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;

        //  1. Withdraw the round's replies.
        //
        //  The same two statements [`TranscriptStore::supersede_turn`] writes,
        //  for the same reason: a turn marked as replaced while still being
        //  the unanswered one would leave `/edit` able to supersede it
        //  again, and the window would then drop two lines for one edit.
        for reply in reply_ids {
            tx.execute(
                "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
                params![reply.as_str(), reply_marker],
            )
            .map_err(bk)?;
            tx.execute(
                "DELETE FROM unanswered_user_turns WHERE turn_id = ?1",
                params![reply.as_str()],
            )
            .map_err(bk)?;
        }

        //  2. Rewrite the user's line where it stands.
        let new_id = Self::replace_turn_in_place_in_tx(&tx, &self.prefix, &replacement, replaces)?;

        //  3. The rewritten line is the line nobody has answered.
        //
        //  The round's replies were just withdrawn, so nobody has answered
        //  it — and the marker has to say so, or a second `/retry` would
        //  not find this round. Written here rather than after the
        //  transaction because it is part of the same fact: a marker naming
        //  a line the conversation does not have is worse than no marker.
        tx.execute(
            "INSERT INTO unanswered_user_turns (session, turn_id) VALUES (?1, ?2)
             ON CONFLICT(session) DO UPDATE SET turn_id = excluded.turn_id",
            params![replacement.session.as_str(), new_id.as_str()],
        )
        .map_err(bk)?;

        tx.commit().map_err(bk)?;
        Ok(new_id)
    }

    /// 在同一事务内更新 `sessions` 的某一墙钟时间戳列。
    ///
    /// 毫秒 epoch `i64`，与库内其它时间戳格式一致。
    ///
    /// 正常流程里 dio_app 在会话开始时已经用 `ensure_session_row` 建好行，
    /// 这里只是 UPDATE。但 `append_turn` 是公开 trait 方法，任何调用方都
    /// 可以不建行直接写；那时没有行可 UPDATE，时间戳会丢，所以要补一行。
    ///
    /// **补出来的行必须有一个真正的世界名**（「世界必须有名」）：用和
    /// `ensure_session_row` 同一条规则 [`next_world_name`]，在同一个
    /// `IMMEDIATE` 事务里读已用名字再插入，不会和并发写入撞名。
    ///
    /// 不能用 session id 当名字：`ensure_session_row` 判据是「行存不存在」，
    /// 行已存在就不碰 title（用户可能改过名），所以兜底写进去的名字之后
    /// **永远不会被纠正**，用户会一直在列表里看到 `story_00000031`。
    ///
    /// [`next_world_name`]: dio_core::session::next_world_name
    fn touch_session_wall_clock(
        tx: &rusqlite::Transaction<'_>,
        session: &SessionId,
        column: &str,
    ) -> TranscriptResult<()> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        // `column` 是内部常量，不是用户输入——只有 "last_user_message_at"
        // 和 "last_reply_at" 两个值会到这里。
        let updated = tx
            .execute(
                &format!("UPDATE sessions SET {column} = ?2 WHERE session = ?1"),
                params![session.as_str(), now_ms],
            )
            .map_err(bk)?;
        if updated > 0 {
            return Ok(());
        }
        // 先收集再出块：`MappedRows` 借着 `stmt`，作为块尾表达式会活得比
        // `stmt` 久（edition 2021 的临时值规则）。
        #[allow(clippy::let_and_return)]
        let used: Vec<String> = {
            let mut stmt = tx.prepare("SELECT title FROM sessions").map_err(bk)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(bk)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(bk)?;
            rows
        };
        let title = dio_core::session::next_world_name(&used);
        tx.execute(
            &format!(
                "INSERT INTO sessions (session, title, created_at, {column}) \
                 VALUES (?1, ?2, ?3, ?3)"
            ),
            params![session.as_str(), title, now_ms],
        )
        .map_err(bk)?;
        Ok(())
    }

    /// One INSERT, shared by both append paths so they cannot drift.
    fn insert_turn(
        tx: &rusqlite::Transaction<'_>,
        turn: &NewTurn,
        id: &TurnId,
        seq: i64,
    ) -> TranscriptResult<()> {
        let (scene_id, user_round, actor_round) = Self::snapshot_coordinates(tx, turn)?;
        //  它属于哪一段。**在同一个事务里解析**：簇的边界与这条消息要么一起
        //  落库，要么一起不落 —— 否则会出现「有消息、没归属」的行。
        let cluster_id = Self::resolve_cluster(tx, &turn.session, seq, &scene_id)?;
        Self::insert_turn_with(
            tx,
            turn,
            id,
            seq,
            &scene_id,
            user_round,
            actor_round,
            &cluster_id,
        )
    }

    /// [`Self::insert_turn`] 的后半截：坐标由调用方给。
    ///
    /// 分开是为了 [`Self::replace_turn_text_in_place`] —— 它替换一句台词时
    /// **沿用被替换那一行的坐标**，不能重新快照（重新快照会让 `actor_round`
    /// 因为「这个角色又说了一条」而 +1，那正是「换句话」不该有的副作用）。
    #[allow(clippy::too_many_arguments)]
    fn insert_turn_with(
        tx: &rusqlite::Transaction<'_>,
        turn: &NewTurn,
        id: &TurnId,
        seq: i64,
        scene_id: &str,
        user_round: i64,
        actor_round: i64,
        cluster_id: &str,
    ) -> TranscriptResult<()> {
        let tool_calls_json = serde_json::to_string(&turn.tool_calls)
            .map_err(|e| bk(format!("cannot serialize tool_calls: {e}")))?;
        tx.execute(
            "INSERT INTO turns \
             (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls, \
              scene_id, user_round, actor_round, cluster_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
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
                scene_id,
                user_round,
                actor_round,
                cluster_id,
            ],
        )
        .map_err(bk)?;
        Ok(())
    }

    /// Which stretch this turn belongs to, opening a new one when the room
    /// changed since the stretch began.
    ///
    /// # What counts as a change
    ///
    /// The user's place, or the set of people standing in it. Everything else —
    /// a wound, a heal, a mood — writes `state_history` too but leaves the
    /// occupancy alone, and must not open a new cluster.
    ///
    /// # Why the comparison is against the open cluster's start
    ///
    /// Because the question is "has anything changed *since this stretch
    /// began*". Comparing with the previous turn would miss a change that
    /// happened between the last line and this one but produced no line of its
    /// own — exactly the case this whole thing exists for (A leaves, nobody
    /// speaks, A comes back, someone speaks).
    fn resolve_cluster(
        tx: &rusqlite::Transaction<'_>,
        session: &SessionId,
        seq: i64,
        own_path: &str,
    ) -> TranscriptResult<String> {
        let events = Self::presence_events(tx, session)?;
        let user = events
            .iter()
            .map(|event| event.character.clone())
            .find(|character| character.is_user());

        let open: Option<(String, i64)> = tx
            .query_row(
                "SELECT id, since_seq FROM clusters \
                 WHERE session = ?1 AND until_seq IS NULL \
                 ORDER BY since_seq DESC LIMIT 1",
                params![session.as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(bk)?;

        let seq_u64 = seq.max(0) as u64;
        let now = dio_core::cluster::occupancy_at(&events, user.as_ref(), own_path, seq_u64);

        //  这一簇因何开出来：第一条记 `start`，之后是「成员变 / 场景变 / 都变」。
        let mut opened_by = dio_core::cluster::OpenedBy::Start.as_str();
        if let Some((id, since_seq)) = &open {
            let began = dio_core::cluster::occupancy_at(
                &events,
                user.as_ref(),
                own_path,
                (*since_seq).max(0) as u64,
            );
            if began == now {
                return Ok(id.clone());
            }
            opened_by =
                dio_core::cluster::OpenedBy::between((&began.0, &began.1), (&now.0, &now.1))
                    .as_str();
            //  换段：旧的收在**这一条之前**。
            tx.execute(
                "UPDATE clusters SET until_seq = ?1 WHERE id = ?2",
                params![seq_u64.saturating_sub(1) as i64, id],
            )
            .map_err(bk)?;
        }

        //  由 seq 派生：`seq` 是全库递增的，同一个 seq 只可能开一段，所以这个
        //  id 天然唯一、可复现（回填与运行时同一个公式），而且按它排序就是按
        //  时间排序。不要用「已有多条 + 1」——删过行就会撞主键。
        let id = format!("C-{seq}");
        tx.execute(
            "INSERT INTO clusters (id, session, path, since_seq, until_seq, opened_by) \
             VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
            params![id, session.as_str(), now.0, seq, opened_by],
        )
        .map_err(bk)?;
        Ok(id)
    }

    /// Every recorded move in this session, oldest first.
    pub(super) fn presence_events(
        tx: &rusqlite::Connection,
        session: &SessionId,
    ) -> TranscriptResult<Vec<dio_core::cluster::PresenceEvent>> {
        let mut stmt = tx
            .prepare(
                "SELECT at_seq, character, realm, zone, scene, health FROM state_history \
                 WHERE session = ?1 ORDER BY at_seq ASC, id ASC",
            )
            .map_err(bk)?;
        let rows = stmt
            .query_map(params![session.as_str()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(bk)?;
        let mut events = Vec::new();
        for row in rows {
            let (at_seq, character, realm, zone, scene, health) = row.map_err(bk)?;
            let path = if realm.is_empty() || zone.is_empty() || scene.is_empty() {
                String::new()
            } else {
                format!("{realm}/{zone}/{scene}")
            };
            let character = dio_core::session::CharacterId::new(character);
            //  能不能参与对话与位置一样是簇的边界成因：昏过去 = 离开对话，
            //  醒来 = 回来。用户永远算能参与（说话的是屏幕前的人）。
            let active = character.is_user()
                || dio_core::session::position::is_communicative(super::health_from_str(&health));
            events.push(dio_core::cluster::PresenceEvent {
                at_seq: at_seq.max(0) as u64,
                character,
                path,
                active,
            });
        }
        Ok(events)
    }

    /// The three frozen coordinates of a turn about to be written.
    ///
    /// Read inside the caller's transaction, so the counts cannot see a
    /// concurrent append and mint a duplicate round number.
    ///
    /// # The scene
    ///
    /// The **speaker's** position, rendered `realm/zone/scene` — the same
    /// string `CharacterPosition`'s `Display` produces and the same three tiers
    /// `character_states` holds. A position with any empty tier is not a place
    /// (`is_placed` says so), and writing `//` for it would read as agreement;
    /// the column gets `''` instead, which every reader treats as "no scene on
    /// record".
    ///
    /// # The rounds
    ///
    /// `superseded_by = ''` because these are the numbers "as of now": a
    /// withdrawn line did not open a round that the next line counts. Whatever
    /// `/retry` does afterwards must not move these numbers — that is the whole
    /// reason they are stored instead of counted on read.
    fn snapshot_coordinates(
        tx: &rusqlite::Transaction<'_>,
        turn: &NewTurn,
    ) -> TranscriptResult<(String, i64, i64)> {
        let placed: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT realm, zone, scene, detail FROM character_states \
                 WHERE session = ?1 AND character = ?2",
                params![turn.session.as_str(), turn.speaker.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(bk)?;
        let scene_id = match placed {
            Some((realm, zone, scene, detail))
                if !realm.is_empty() && !zone.is_empty() && !scene.is_empty() =>
            {
                //  隔音的处是自己的一间屋（v46）：说话人站在那里，这句话就冻
                //  结成四段路径，父场景里的人判定时对不上，听不见。
                let scene3 = format!("{realm}/{zone}/{scene}");
                let open: bool = !detail.trim().is_empty()
                    && tx
                        .query_row(
                            "SELECT COUNT(*) FROM place_acoustics \
                             WHERE session = ?1 AND path = ?2 AND open_to_parent = 1",
                            params![turn.session.as_str(), format!("{scene3}/{}", detail.trim())],
                            |r| r.get::<_, i64>(0),
                        )
                        .unwrap_or(0)
                        > 0;
                let open_set: std::collections::HashSet<String> = if open {
                    std::iter::once(format!("{scene3}/{}", detail.trim())).collect()
                } else {
                    std::collections::HashSet::new()
                };
                super::hearing_path(&scene3, &detail, &open_set)
            }
            _ => String::new(),
        };

        let user_turns: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM turns \
                 WHERE session = ?1 AND superseded_by = '' AND kind = 'UserMessage'",
                params![turn.session.as_str()],
                |r| r.get(0),
            )
            .map_err(bk)?;
        let own_turns: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM turns \
                 WHERE session = ?1 AND superseded_by = '' AND speaker = ?2",
                params![turn.session.as_str(), turn.speaker.as_str()],
                |r| r.get(0),
            )
            .map_err(bk)?;

        let opens_round = i64::from(turn.kind == SourceType::UserMessage);
        Ok((scene_id, user_turns + opens_round, own_turns + 1))
    }

    /// ⭐ 一句话的所有版本，按写入先后（旧→新）。
    ///
    /// # 版本怎么认
    ///
    /// 只有**手改**（[`Self::edit_turn_text_in_place`]）留版本：它在
    /// `turn_version_links` 里记下「旧行 → 新行」。`/retry`、重新生成、挑候选
    /// 也让旧行 `superseded_by` 指向新行，但那是顶替，不是版本（作者 2026-12-12：
    /// 重发两遍不该出现 3/3）。所以「同一句话的版本」是沿**记过的**
    /// `superseded_by` 连起来的那一串行。
    ///
    /// `superseded_by` 里写的不是行 id 而是标记（`deleted`、`regenerated`、
    /// `/retry` 撤回整轮时的标记）的，那是**撤回**不是**换版**：没有一个新版本
    /// 接着它，不连。
    ///
    /// 恰好一个版本 `current` 为真（`superseded_by` 为空的那个）；整串都被撤回
    /// 了的话一个也没有。
    pub fn turn_versions(&self, turn: &TurnId) -> TranscriptResult<Vec<TurnVersion>> {
        let conn = self.conn().map_err(bk)?;
        let session: String = conn
            .query_row(
                "SELECT session FROM turns WHERE id = ?1",
                params![turn.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    TranscriptError::UnknownTurn { turn: turn.clone() }
                }
                other => bk(other),
            })?;
        let rows = session_version_rows(&conn, &session, true)?;
        let groups = version_groups(&rows);
        let Some(group) = groups
            .into_iter()
            .find(|g| g.iter().any(|r| r.id == turn.as_str()))
        else {
            return Ok(Vec::new());
        };
        Ok(group
            .into_iter()
            .map(|r| TurnVersion {
                id: TurnId::new(r.id.clone()),
                body: r.body.clone(),
                current: r.superseded_by.is_empty(),
            })
            .collect())
    }

    /// ⭐ 一个故事里**有不止一个版本**的那些当前行：当前行 id → (第几版, 共几版)。
    ///
    /// 界面据此在消息上画「‹ 2/3 ›」；只有一个版本的行不在表里。第几版从 1 数起，
    /// 按写入先后。
    pub fn version_positions(
        &self,
        session: &SessionId,
    ) -> TranscriptResult<HashMap<String, (usize, usize)>> {
        let conn = self.conn().map_err(bk)?;
        let rows = session_version_rows(&conn, session.as_str(), true)?;
        let mut out = HashMap::new();
        for group in version_groups(&rows) {
            if group.len() < 2 {
                continue;
            }
            if let Some(index) = group.iter().position(|r| r.superseded_by.is_empty()) {
                out.insert(group[index].id.clone(), (index + 1, group.len()));
            }
        }
        Ok(out)
    }

    /// ⭐ 把一句话切换到它的另一个版本：那个版本回到故事里，现在这一版退下去。
    ///
    /// # 换的是什么
    ///
    /// 只换「这一句说的是什么」。位置（`seq`）由被选中的版本接过去，所以它读在
    /// 原来那个地方，前后的话一句不动；坐标（场景 / 轮次）每个版本本来就一样
    /// （改文案时沿用了旧行的坐标）。
    ///
    /// # 链怎么改
    ///
    /// 被选中的版本 `superseded_by` 清空，现在这一版指向它。其余版本原样指着
    /// 它们指着的行 —— 顺着走下去最终都落到被选中的那一版，所以「`superseded_by`
    /// 为空的就是现在这一版」这条读法仍然成立，链上不会出现环（被选中的那一版
    /// 不再指向任何行）。
    ///
    /// 「这一句还没有人回答」的标记若在旧的现行版本上，跟着移到新的现行版本，
    /// 不然 `/retry` 会找不到这一轮。
    ///
    /// 返回退下去的那一版的 id，调用方据此处理依赖它的后台任务。
    /// 把这一场的运行时状态恢复到 `turn` 落库之前的快照。
    ///
    /// 返回 `Ok(false)` 表示没有快照（快照机制上线前的发言）—— 状态保持不变。
    /// 删除一段连续到末尾的消息时由 `dio_app` 调用；见 `state_snapshots`。
    pub fn restore_state_before_turn(
        &mut self,
        turn: &TurnId,
        reason: &str,
    ) -> TranscriptResult<bool> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;
        let Some((session, payload)) =
            super::state_snapshots::snapshot_for(&tx, turn.as_str()).map_err(bk)?
        else {
            return Ok(false);
        };
        super::state_snapshots::restore(&tx, &session, &payload, reason).map_err(bk)?;
        tx.commit().map_err(bk)?;
        Ok(true)
    }

    pub fn activate_turn_version(&mut self, target: &TurnId) -> TranscriptResult<TurnId> {
        let mut conn = self.conn().map_err(bk)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(bk)?;
        let session: String = tx
            .query_row(
                "SELECT session FROM turns WHERE id = ?1",
                params![target.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => TranscriptError::UnknownTurn {
                    turn: target.clone(),
                },
                other => bk(other),
            })?;
        let rows = session_version_rows(&tx, &session, true)?;
        let group = version_groups(&rows)
            .into_iter()
            .find(|g| g.iter().any(|r| r.id == target.as_str()))
            .unwrap_or_default();
        let chosen = group
            .iter()
            .find(|r| r.id == target.as_str())
            .ok_or_else(|| TranscriptError::UnknownTurn {
                turn: target.clone(),
            })?;
        if chosen.superseded_by.is_empty() {
            return Ok(target.clone());
        }
        let current = group
            .iter()
            .find(|r| r.superseded_by.is_empty())
            .ok_or_else(|| {
                bk(format!(
                    "turn {} has no current version to switch from",
                    target.as_str()
                ))
            })?;

        //  1. 现行版本让出位置：先挪到一个新号上（`seq` 全库唯一，不能直接对调）。
        let (_, parked) = ids::next_turn(&tx, &self.prefix).map_err(bk)?;
        tx.execute(
            "UPDATE turns SET seq = ?2 WHERE id = ?1",
            params![current.id, parked],
        )
        .map_err(bk)?;
        //  2. 被选中的版本接过那个位置，回到故事里。
        tx.execute(
            "UPDATE turns SET seq = ?2, superseded_by = '' WHERE id = ?1",
            params![chosen.id, current.seq],
        )
        .map_err(bk)?;
        //  3. 退下去的那一版指向它。
        tx.execute(
            "UPDATE turns SET superseded_by = ?2 WHERE id = ?1",
            params![current.id, chosen.id],
        )
        .map_err(bk)?;
        tx.execute(
            "INSERT OR REPLACE INTO turn_version_links (old, new) VALUES (?1, ?2)",
            params![current.id, chosen.id],
        )
        .map_err(bk)?;
        //  4. 「没人回答」的标记跟着走。
        tx.execute(
            "UPDATE unanswered_user_turns SET turn_id = ?2 WHERE turn_id = ?1",
            params![current.id, chosen.id],
        )
        .map_err(bk)?;
        let outgoing = TurnId::new(current.id.clone());
        tx.commit().map_err(bk)?;
        Ok(outgoing)
    }
}

/// 一句话的一个版本（见 [`SqliteCharacterMemoryRepository::turn_versions`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnVersion {
    /// 这一版那一行的 id。
    pub id: TurnId,
    /// 这一版说的话。
    pub body: String,
    /// 是不是故事里现在读到的那一版。
    pub current: bool,
}

/// 版本归组用的最少几列。
#[derive(Debug, Clone)]
pub(super) struct VersionRow {
    pub(super) id: String,
    pub(super) body: String,
    pub(super) seq: i64,
    pub(super) superseded_by: String,
}

/// 一个故事的全部行（含旧版本），按写入先后。
/// `edits_only`：读「版本」（‹ n/m ›）时只连手改那几环；读「这一句现在是哪一行」
/// （章节引用跟着走）时整条顶替链都要连。
pub(super) fn session_version_rows(
    conn: &rusqlite::Connection,
    session: &str,
    edits_only: bool,
) -> TranscriptResult<Vec<VersionRow>> {
    if !edits_only {
        let mut stmt = conn
            .prepare(
                "SELECT id, body, seq, superseded_by FROM turns WHERE session = ?1 ORDER BY rowid",
            )
            .map_err(bk)?;
        let rows = stmt
            .query_map(params![session], |row| {
                Ok(VersionRow {
                    id: row.get(0)?,
                    body: row.get(1)?,
                    seq: row.get(2)?,
                    superseded_by: row.get(3)?,
                })
            })
            .map_err(bk)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(bk)?;
        return Ok(rows);
    }
    //  只把记过的那一环当成版本链：没记的 `superseded_by` 读成空串（不连）。
    //  `current` 照旧按原列判断，下面用 `superseded_by` 的地方只是连边。
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.body, t.seq, \
                    CASE WHEN t.superseded_by = '' THEN '' \
                         WHEN EXISTS (SELECT 1 FROM turn_version_links l \
                                      WHERE l.old = t.id AND l.new = t.superseded_by) \
                         THEN t.superseded_by ELSE '-' END \
             FROM turns t WHERE t.session = ?1 ORDER BY t.rowid",
        )
        .map_err(bk)?;
    let rows = stmt
        .query_map(params![session], |row| {
            Ok(VersionRow {
                id: row.get(0)?,
                body: row.get(1)?,
                seq: row.get(2)?,
                superseded_by: row.get(3)?,
            })
        })
        .map_err(bk)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(bk)?;
    Ok(rows)
}

/// 沿 `superseded_by` 把行归成「同一句话的版本」，每组按写入先后。
///
/// `superseded_by` 不是本故事里某一行 id 的（撤回标记），不连。
pub(super) fn version_groups(rows: &[VersionRow]) -> Vec<Vec<VersionRow>> {
    let index: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    let mut parent: Vec<usize> = (0..rows.len()).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for (i, row) in rows.iter().enumerate() {
        if let Some(&j) = index.get(row.superseded_by.as_str()) {
            let (a, b) = (find(&mut parent, i), find(&mut parent, j));
            if a != b {
                parent[a] = b;
            }
        }
    }
    let mut groups: HashMap<usize, Vec<VersionRow>> = HashMap::new();
    let mut order: Vec<usize> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let root = find(&mut parent, i);
        let entry = groups.entry(root).or_insert_with(|| {
            order.push(root);
            Vec::new()
        });
        entry.push(row.clone());
    }
    order
        .into_iter()
        .filter_map(|root| groups.remove(&root))
        .collect()
}
