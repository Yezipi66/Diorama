//! Core queue operations: schema management, submission, fetching, lifecycle, stats.

use std::time::Duration;

use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::recovery::calculate_backoff;

// Re-export types for backward compatibility (worker.rs + external crates
// import via `crate::queue::`)
pub use crate::types::{Job, JobKind, JobStatus, QueueConfig, QueueError, QueueStats};

/// The background job queue.
pub struct Queue {
    conn: rusqlite::Connection,
    config: QueueConfig,
}

impl Queue {
    /// Open or create the queue database at the given path.
    pub fn open(config: QueueConfig) -> Result<Self, QueueError> {
        let path = &config.db_path;

        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = rusqlite::Connection::open(path)?;
        let mut queue = Self { conn, config };
        queue.init_schema()?;
        let now = Utc::now().timestamp();
        crate::recovery::recover_on_open(&queue.conn, now)?;
        Ok(queue)
    }

    /// Initialize the database schema.
    fn init_schema(&mut self) -> Result<(), QueueError> {
        self.conn
            .execute_batch(
                "
            CREATE TABLE IF NOT EXISTS background_jobs (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                payload TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                retry_count INTEGER NOT NULL DEFAULT 0,
                max_retries INTEGER,
                next_retry_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_error TEXT
            );

            CREATE INDEX IF NOT EXISTS bg_jobs_status_retry
            ON background_jobs (status, next_retry_at, created_at);

            CREATE INDEX IF NOT EXISTS bg_jobs_created
            ON background_jobs (created_at);

            ALTER TABLE background_jobs ADD COLUMN last_error TEXT;
            ",
            )
            .or_else(|e| {
                // ALTER ADD COLUMN fails once the column exists (schema already
                // migrated) — that error is expected on every open after the
                // first, so swallow it specifically.
                if e.to_string().contains("duplicate column name") {
                    Ok(())
                } else {
                    Err(e)
                }
            })?;
        Ok(())
    }

    /// Submit a new job to the queue.
    ///
    /// Dual-trigger retry (BUG-5 lane design): submitting a job also KICKS
    /// the head of the same lane — if the oldest pending job of this kind is
    /// sitting in backoff, its deadline is pulled to "ready now". This makes
    /// retry latency adaptive to activity: an active session retries a stuck
    /// head on every submit, an idle session falls back to the timer (backoff
    /// cap). The kick does NOT reset `retry_count`, so the timer path's
    /// escalating backoff (the anti-hammer protection) stays intact.
    pub fn submit(
        &mut self,
        kind: JobKind,
        payload: Value,
        max_retries: Option<u32>,
    ) -> Result<String, QueueError> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        let kind_str = kind.to_string();
        let status_str = JobStatus::Pending.to_string();

        self.conn.execute(
            "INSERT INTO background_jobs
             (id, kind, payload, status, retry_count, max_retries, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?6)",
            params![
                &id,
                &kind_str,
                payload.to_string(),
                &status_str,
                max_retries,
                now,
            ],
        )?;

        // Kick: pull the oldest in-backoff pending job of this kind to
        // "ready now" (next_retry_at = NULL). Failed/parked jobs are NOT
        // kicked — they wait for the startup replay.
        self.conn.execute(
            "UPDATE background_jobs SET next_retry_at = NULL, updated_at = ?1
             WHERE id = (
                SELECT id FROM background_jobs
                WHERE status = 'pending' AND kind = ?2 AND next_retry_at IS NOT NULL
                ORDER BY created_at ASC LIMIT 1
             )",
            params![now, &kind_str],
        )?;

        Ok(id)
    }

    /// Fetch the next pending job (FIFO, respecting retry timing).
    ///
    /// Legacy all-kinds fetch. New code should prefer [`Queue::fetch_next_of`].
    pub fn fetch_next(&mut self) -> Result<Option<Job>, QueueError> {
        self.fetch_impl(None)
    }

    /// Lane-aware fetch (BUG-5): fetch the next ready job of ONE kind.
    ///
    /// Lanes let state jobs (soft-real-time) and write jobs (batch) run on
    /// independent consumer threads without one blocking the other.
    ///
    /// Head-of-line ordering (state lane): `strict_order = true` means the
    /// OLDEST job of this kind must complete (or park) before any later one
    /// is fetched. State changes are set-semantics with temporal meaning —
    /// executing "heal" before an older "injure" would resurrect state.
    /// Write jobs don't need this: the extraction watermark naturally
    /// serializes them (a later pass covers an earlier un-extracted segment,
    /// the earlier job then returns Stale).
    ///
    /// A parked (`failed`) head does NOT block the lane — it is out of the
    /// pending set entirely, waiting for the startup replay.
    pub fn fetch_next_of(
        &mut self,
        kind: JobKind,
        strict_order: bool,
    ) -> Result<Option<Job>, QueueError> {
        self.fetch_impl(Some((kind, strict_order)))
    }

    /// Is this lane's oldest job stuck in backoff, so nothing behind it runs?
    ///
    /// The head-of-line guard in [`Self::fetch_next_of`] is what *enforces*
    /// order: while the oldest job of a strict lane is waiting out its backoff,
    /// no later job of that lane may start. That is correct for correctness and
    /// hostile to liveness — during a provider outage every round piles up
    /// behind a five-minute backoff, and a caller that waits for its own job
    /// waits for the outage to end, not for its round to be handled.
    ///
    /// So the caller gets to ask *before* it waits. The chat loop uses this to
    /// tell the user the round is deferred instead of sitting silent, and to
    /// keep the story moving: the job is already durable, and the strict lane
    /// will still apply it in order once the head clears.
    pub fn lane_head_in_backoff(&self, kind: JobKind) -> Result<bool, QueueError> {
        crate::recovery::head_in_backoff(&self.conn, kind)
    }

    fn fetch_impl(&mut self, lane: Option<(JobKind, bool)>) -> Result<Option<Job>, QueueError> {
        let now_ms = Utc::now().timestamp_millis();

        // Head-of-line guard: if the oldest job of this lane is pending but
        // NOT ready (in backoff), the lane waits for it — return None.
        if let Some((kind, true)) = lane.as_ref().filter(|(_, strict)| *strict)
            && self.lane_head_in_backoff(kind.clone())?
        {
            return Ok(None); // lane head is in backoff — wait for it
        }

        let kind_filter = lane.map(|(kind, _strict)| kind.to_string());

        // Find the oldest pending job that's ready for retry
        let mut sql = String::from(
            "SELECT id, kind, payload, status, retry_count, max_retries,
                    next_retry_at, created_at, updated_at
             FROM background_jobs
             WHERE status = 'pending'
               AND (next_retry_at IS NULL OR next_retry_at <= ?1)",
        );
        if let Some(ref k) = kind_filter {
            sql.push_str(&format!(" AND kind = '{k}'"));
        }
        sql.push_str(" ORDER BY created_at ASC LIMIT 1");

        let job: Option<Job> = self
            .conn
            .query_row(sql.as_str(), [now_ms], row_to_job)
            .optional()?;

        if let Some(ref j) = job {
            // Mark as running
            self.conn.execute(
                "UPDATE background_jobs SET status = 'running', updated_at = ?1 WHERE id = ?2",
                params![Utc::now().timestamp(), &j.id],
            )?;
        }

        Ok(job)
    }

    /// Mark a job as done (success).
    pub fn mark_done(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        self.conn.execute(
            "UPDATE background_jobs SET status = 'done', updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(())
    }

    /// Mark a job as failed, schedule retry with exponential backoff.
    ///
    /// Error classification (no-dead-letter contract):
    /// - **Transient** failures (transport, timeout, 5xx): retry forever with
    ///   exponential backoff capped at `max_backoff`. The cap IS the circuit
    ///   breaker — a dead endpoint gets hit at most once per cap interval.
    /// - **Permanent** failures (bad payload, unknown kind — bugs in our own
    ///   serialization): mark `failed` (parked, NOT dropped) + stderr alert.
    ///   `Queue::open` re-queues `failed` jobs on next start (replay), so a
    ///   fixed bug automatically drains its parked jobs.
    ///
    /// Returns `false` if the job was parked as permanently failed.
    pub fn mark_failed(&mut self, id: &str, error: &str) -> Result<bool, QueueError> {
        let now = Utc::now().timestamp();

        // Get current retry count and max retries
        let (retry_count, max_retries): (u32, Option<u32>) = self.conn.query_row(
            "SELECT retry_count, max_retries FROM background_jobs WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let new_retry_count = retry_count + 1;

        // Permanent failure: only when the caller explicitly declared a
        // retry budget AND exhausted it. Jobs submitted with `max_retries =
        // None` (the default for LLM work) retry forever.
        if let Some(max) = max_retries
            && new_retry_count >= max
        {
            self.conn.execute(
                "UPDATE background_jobs SET status = 'failed', retry_count = ?1,
                 last_error = ?2, updated_at = ?3
                 WHERE id = ?4",
                params![new_retry_count, error, now, id],
            )?;
            // Bilingual-ready visibility: a parked job must be loud.
            // Silent parking violates "no silent failures".
            eprintln!(
                "⚠ 后台任务 {id} 重试 {new_retry_count} 次后搁置（{error}），\
                 已保留待下次启动重放 / background job {id} parked after \
                 {new_retry_count} retries, kept for replay on next start"
            );
            return Ok(false);
        }

        // Transient failure path: exponential backoff, retry forever.
        // BUG-4 fix (complete): the deadline must be computed from the
        // millisecond clock, NOT `seconds * 1000` — multiplying a second
        // timestamp by 1000 discards the sub-second part, so a 500ms backoff
        // could shrink to ~0ms depending on where inside the second the
        // failure landed (this is what flaked the kick/worker tests).
        let delay_ms = calculate_backoff(&self.config, new_retry_count);
        let next_retry_at_ms = Utc::now().timestamp_millis() + (delay_ms as i64);

        // Circuit-breaker visibility (replaces the old chat-loop breaker):
        // announce once at 5 retries, then every 10 after that.
        if new_retry_count == 5 || (new_retry_count > 5 && new_retry_count % 10 == 0) {
            eprintln!(
                "⚠ 后台任务 {id} 已连续失败 {new_retry_count} 次，请检查端点配置 / \
                 background job {id} failed {new_retry_count} times in a row, \
                 check the endpoint config"
            );
        }

        self.conn.execute(
            "UPDATE background_jobs SET status = 'pending', retry_count = ?1,
             next_retry_at = ?2, last_error = ?3, updated_at = ?4
             WHERE id = ?5",
            params![new_retry_count, next_retry_at_ms, error, now, id],
        )?;

        Ok(true)
    }

    /// The most recently created jobs of one kind, newest first.
    ///
    /// Read-only, and deliberately not a general-purpose query: the audit
    /// surface needs to answer "when did this character's long-term evaluation
    /// last fire, and did it land?", and the queue is the only durable record of
    /// that — the counter is cleared at trigger time, so a cleared counter and a
    /// trigger that never ran look identical from the counter's side alone.
    ///
    /// A job row is evidence that work was *scheduled*, never evidence of a
    /// conclusion: `status` and `last_error` are carried through so a reader can
    /// see the difference between "evaluated" and "still retrying".
    /// Re-queue a failed job for a fresh attempt.
    ///
    /// Resets status to `pending`, clears `next_retry_at` and zeroes
    /// `retry_count` so the backoff sequence restarts from the base delay.
    /// Only a `failed` (parked) job can be re-queued: a `done` job has no
    /// payload worth replaying, and a `pending`/`running` one is already going.
    pub fn retry_failed(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        let changed = self.conn.execute(
            "UPDATE background_jobs SET status = 'pending', retry_count = 0, \
             next_retry_at = NULL, last_error = NULL, updated_at = ?1 \
             WHERE id = ?2 AND status = 'failed'",
            params![now, id],
        )?;
        if changed == 0 {
            return Err(QueueError::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Drop a parked job from the queue entirely.
    ///
    /// Marks the row `done` so it stops being a candidate for replay, but keeps
    /// the row itself — the record that a job was abandoned is history, and
    /// deleting it would make the action untraceable.
    pub fn abandon(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        let changed = self.conn.execute(
            "UPDATE background_jobs SET status = 'done', updated_at = ?1 \
             WHERE id = ?2 AND status = 'failed'",
            params![now, id],
        )?;
        if changed == 0 {
            return Err(QueueError::NotFound(id.to_string()));
        }
        Ok(())
    }

    pub fn recent_of(&self, kind: JobKind, limit: usize) -> Result<Vec<Job>, QueueError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, payload, status, retry_count, max_retries, next_retry_at, \
             created_at, updated_at \
             FROM background_jobs WHERE kind = ?1 \
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![kind.as_str(), limit as i64], row_to_job)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Get queue statistics.
    pub fn stats(&self) -> Result<QueueStats, QueueError> {
        let pending: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM background_jobs WHERE status = 'pending'",
            [],
            |row| row.get(0),
        )?;
        let running: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM background_jobs WHERE status = 'running'",
            [],
            |row| row.get(0),
        )?;
        let failed: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM background_jobs WHERE status = 'failed'",
            [],
            |row| row.get(0),
        )?;
        let done: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM background_jobs WHERE status = 'done'",
            [],
            |row| row.get(0),
        )?;

        Ok(QueueStats {
            pending: pending as usize,
            running: running as usize,
            failed: failed as usize,
            done: done as usize,
        })
    }

    /// Clear completed jobs older than the given duration.
    pub fn cleanup(&mut self, older_than: Duration) -> Result<usize, QueueError> {
        let cutoff = Utc::now().timestamp() - older_than.as_secs() as i64;
        let rows = self.conn.execute(
            "DELETE FROM background_jobs WHERE status = 'done' AND updated_at < ?1",
            [cutoff],
        )?;
        Ok(rows)
    }
}

/// Decode one `background_jobs` row, in the column order every reader uses.
///
/// Extracted so the fetch path and the audit read path cannot drift: a column
/// added to the table once has to be read in one place, because a second
/// hand-written decoder is how "it is on disk and nobody can read it" happens.
fn row_to_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let kind_str: String = row.get(1)?;
    // Parsed, not pattern-matched here: `JobKind::from_str` is the single place
    // a kind is named, so a kind can never be written to disk and then be
    // unreadable.
    let kind: JobKind = kind_str.parse().map_err(|e: String| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        )
    })?;
    Ok(Job {
        id: row.get(0)?,
        kind,
        payload: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default(),
        // Read as a plain string, not JSON: the column stores `pending`,
        // `running`, `failed`, `done` with no quotes, and `serde_json::from_str`
        // on an unquoted word fails silently into `unwrap_or(Pending)` — which
        // makes every job look pending and quietly breaks status checks
        // everywhere `row_to_job` is called. Unknown values error loudly.
        status: match row.get::<_, String>(3)?.as_str() {
            "pending" => JobStatus::Pending,
            "running" => JobStatus::Running,
            "failed" => JobStatus::Failed,
            "done" => JobStatus::Done,
            other => {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("unknown job status: {other}"),
                    )),
                ));
            }
        },
        retry_count: row.get(4)?,
        max_retries: row.get(5)?,
        next_retry_at: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        BACKOFF_NEVER_EXPIRES, RETRY_IMMEDIATELY, test_queue, test_queue_with_backoff,
    };

    /// `created_at` is whole seconds, so three triggers inside one second tie.
    /// The tiebreak is `rowid` (insertion order), never the id: ids are UUIDs,
    /// and ordering by them would make "newest first" a coin flip that happens
    /// to pass whenever a test's jobs straddle a second boundary.
    #[test]
    fn recent_of_lists_one_kind_newest_first_without_mutating_it() {
        let (mut q, _dir) = test_queue();
        let long_term = q
            .submit(
                JobKind::StateLongTerm,
                serde_json::json!({"field": "relationship_state"}),
                None,
            )
            .unwrap();
        q.submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        let second = q
            .submit(
                JobKind::StateLongTerm,
                serde_json::json!({"field": "emotional_state"}),
                None,
            )
            .unwrap();

        let listed = q.recent_of(JobKind::StateLongTerm, 10).unwrap();
        assert_eq!(listed.len(), 2, "the write job is a different kind");
        assert_eq!(listed[0].id, second, "newest first");
        assert_eq!(listed[1].id, long_term);
        assert_eq!(listed[0].payload["field"], "emotional_state");
        // Reading is not fetching: status is untouched.
        assert_eq!(listed[0].status, JobStatus::Pending);

        assert_eq!(q.recent_of(JobKind::StateLongTerm, 1).unwrap().len(), 1);
    }

    #[test]
    fn recent_of_is_empty_for_a_kind_nothing_was_submitted_to() {
        let (mut q, _dir) = test_queue();
        q.submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        assert!(q.recent_of(JobKind::StateLongTerm, 10).unwrap().is_empty());
    }

    #[test]
    fn submit_and_fetch() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({"test": 1}), Some(3))
            .unwrap();

        let job = q.fetch_next().unwrap().unwrap();
        assert_eq!(job.id, id);
        assert_eq!(job.kind, JobKind::WriteLlm);
    }

    #[test]
    fn submit_kicks_backoff_head_of_same_lane() {
        // Dual-trigger: a new job in a lane pulls the lane's in-backoff
        // head to "ready now" — active sessions retry stuck heads without
        // waiting out the timer.
        //
        // The window is an hour because this test's subject is "the head is
        // *still* parked", and with the production 500ms first retry that claim
        // is only true for 375–625ms — long enough to be lost to a scheduling
        // delay in a parallel `cargo test --workspace` run.
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap(); // → running
        assert!(q.mark_failed(&id, "timeout").unwrap()); // → pending + backoff

        // Head is in backoff: strict-order fetch must block the lane.
        assert!(q.fetch_next_of(JobKind::StateLlm, true).unwrap().is_none());

        // A new state job kicks the head back to ready.
        q.submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        let kicked = q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
        assert_eq!(kicked.id, id, "kicked head should be fetched first (FIFO)");
        assert_eq!(kicked.retry_count, 1, "kick must not reset retry_count");
    }

    #[test]
    fn kick_does_not_cross_lanes() {
        // A write job must not kick a state lane's head (and vice versa).
        //
        // The hour-long window is what makes this a fact about the kick rule
        // instead of a race: with the production first retry the state head
        // leaves backoff on its own after 375–625ms, and this test would pass
        // or fail depending on how long the machine took between two lines.
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap();
        q.mark_failed(&id, "timeout").unwrap(); // state head in backoff

        q.submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        assert!(
            q.fetch_next_of(JobKind::StateLlm, true).unwrap().is_none(),
            "write submit must not kick the state lane head"
        );
        // ...and the write job itself is untouched by the state lane's backoff:
        // it was submitted ready, so its own lane fetches.
        let write = q.fetch_next_of(JobKind::WriteLlm, false).unwrap().unwrap();
        assert_eq!(write.kind, JobKind::WriteLlm);
    }

    /// The other direction of the same rule, so "lanes do not cross" is
    /// asserted on both sides rather than inferred from one.
    #[test]
    fn a_state_submit_does_not_kick_the_write_lane_head() {
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap();
        q.mark_failed(&id, "timeout").unwrap(); // write head in backoff

        q.submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();
        assert!(
            q.fetch_next_of(JobKind::WriteLlm, false).unwrap().is_none(),
            "state submit must not kick the write lane head"
        );
        // The state lane is unaffected by the write lane's parked head.
        let state = q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
        assert_eq!(state.kind, JobKind::StateLlm);
    }

    /// The retry deadline is *stamped*, not merely implied.
    ///
    /// Every other "still in backoff" assertion in this file compares a clock
    /// reading against a wall-clock window, so what they really assert is that
    /// the test got there quickly. This one reads the stored deadline and
    /// bounds it: the first retry sits one `base_delay` away, plus or minus
    /// the jitter `calculate_backoff` documents, and never at or before now.
    #[test]
    fn the_first_retry_deadline_is_one_backoff_away_and_in_the_future() {
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap();

        let before_ms = chrono::Utc::now().timestamp_millis();
        q.mark_failed(&id, "timeout").unwrap();
        let after_ms = chrono::Utc::now().timestamp_millis();

        let stored = q
            .recent_of(JobKind::WriteLlm, 1)
            .unwrap()
            .pop()
            .expect("the job is readable")
            .next_retry_at
            .expect("a transient failure schedules a retry");
        let base_ms = BACKOFF_NEVER_EXPIRES.as_millis() as i64;
        // `calculate_backoff` doubles base_delay by 2^retry, caps at
        // max_backoff, then applies ±25% jitter. With base == max the cap is
        // what pins retry 1 to exactly one base_delay before the jitter.
        assert!(
            stored >= before_ms + base_ms - base_ms / 4,
            "deadline {stored} is earlier than the jittered backoff from {before_ms}"
        );
        assert!(
            stored <= after_ms + base_ms + base_ms / 4,
            "deadline {stored} is later than the jittered backoff from {after_ms}"
        );
    }

    #[test]
    fn strict_order_blocks_state_lane_behind_backoff_head() {
        // Temporal ordering: when the oldest state job is in backoff, a
        // LATER ready state job must NOT be fetched (would apply "heal"
        // before an older "injure").
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let old = q
            .submit(JobKind::StateLlm, serde_json::json!({"n": 1}), None)
            .unwrap();
        let new = q
            .submit(JobKind::StateLlm, serde_json::json!({"n": 2}), None)
            .unwrap();
        q.fetch_next().unwrap(); // takes `old` → running
        q.mark_failed(&old, "timeout").unwrap(); // `old` back in backoff

        // `new` is ready, but the lane head (`old`) is in backoff → blocked.
        let got = q.fetch_next_of(JobKind::StateLlm, true).unwrap();
        assert!(got.is_none(), "state lane must wait for its head");

        // Without strict order (write-lane semantics) `new` WOULD be fetched.
        let got = q.fetch_next_of(JobKind::StateLlm, false).unwrap();
        assert_eq!(got.unwrap().id, new);
    }

    #[test]
    fn unlimited_retries_never_park() {
        // No-dead-letter contract: max_retries = None retries forever.
        //
        // Retry-immediately backoff so all 50 rounds really are 50 fetches: with
        // the production delay a `fetch_next` in the middle of the loop can
        // legitimately come back empty, and the loop would then be incrementing
        // retry_count without ever retrying.
        let (mut q, _dir) = test_queue_with_backoff(RETRY_IMMEDIATELY);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        for round in 0..50 {
            let fetched = q.fetch_next().unwrap();
            assert!(
                fetched.is_some(),
                "round {round} must actually retry the job"
            );
            assert!(q.mark_failed(&id, "flaky endpoint").unwrap());
        }
        let stats = q.stats().unwrap();
        assert_eq!(stats.failed, 0, "no job may park with max_retries=None");
        assert_eq!(stats.pending, 1, "job stays re-queued");
    }

    #[test]
    fn startup_replays_running_and_failed() {
        // BUG-6 + replay: a crash mid-flight (running) and a parked job
        // (failed) both come back as pending on the next open.
        //
        // Retry-immediately, because the second attempt below is a *fetch*: with
        // a real backoff the fetch may legitimately come back empty and the job
        // would then be marked failed while still pending — which parks it for
        // the wrong reason and hides what this test is about.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        // `test_queue_with_backoff` names its own file; this test is about two
        // opens of the *same* path, so the config is spelled out here.
        let config = QueueConfig {
            db_path: path.clone(),
            base_delay: RETRY_IMMEDIATELY,
            max_backoff: RETRY_IMMEDIATELY,
        };
        let mut q = Queue::open(config.clone()).unwrap();
        let running_id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        let parked_id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), Some(2))
            .unwrap();
        q.fetch_next().unwrap(); // running_id → running
        q.fetch_next().unwrap().unwrap(); // parked_id → running
        q.mark_failed(&parked_id, "bad payload").unwrap(); // retry 1
        q.fetch_next().unwrap(); // parked_id → running again
        q.mark_failed(&parked_id, "bad payload").unwrap(); // retry 2 → parked (failed)
        drop(q);

        // Simulate the restart: a fresh open must recover both.
        let mut q2 = Queue::open(QueueConfig {
            db_path: path,
            ..Default::default()
        })
        .unwrap();
        let stats = q2.stats().unwrap();
        assert_eq!(stats.running, 0);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.pending, 2, "both jobs must be re-queued on open");

        // FIFO order preserved: running_id was created first.
        let first = q2.fetch_next().unwrap().unwrap();
        assert_eq!(first.id, running_id);
    }

    #[test]
    fn lane_fetch_filters_by_kind() {
        let (mut q, _dir) = test_queue();
        q.submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        q.submit(JobKind::StateLlm, serde_json::json!({}), None)
            .unwrap();

        let state = q.fetch_next_of(JobKind::StateLlm, true).unwrap().unwrap();
        assert_eq!(state.kind, JobKind::StateLlm);
        let write = q.fetch_next_of(JobKind::WriteLlm, false).unwrap().unwrap();
        assert_eq!(write.kind, JobKind::WriteLlm);
    }

    #[test]
    fn mark_done() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(JobKind::StateLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        q.mark_done(&id).unwrap();

        let stats = q.stats().unwrap();
        assert_eq!(stats.done, 1);
        assert_eq!(stats.pending, 0);
    }

    #[test]
    fn mark_failed_retries() {
        // The transient path leaves the job pending and scheduled, not parked.
        let (mut q, _dir) = test_queue_with_backoff(BACKOFF_NEVER_EXPIRES);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        let will_retry = q.mark_failed(&id, "timeout").unwrap();
        assert!(will_retry);

        // An hour-long window: the job is unfetchable because it is *waiting*,
        // not because the test was quick. BUG-4 was the same assertion against a
        // truncated deadline — with a millisecond stamp and the production 500ms
        // delay, an expired deadline and an unexpired one look identical until
        // the delay is made large enough that only one of them can happen.
        let job = q.fetch_next().unwrap();
        assert!(job.is_none(), "first retry is still inside its backoff");
    }

    /// The production first retry is sub-second and must stay sub-second.
    ///
    /// BUG-4's regression, kept on the *default* config it was written for:
    /// `calculate_backoff` is applied to a millisecond clock, so the stored
    /// deadline is ~500ms out. When the delay was computed as `seconds * 1000`
    /// the sub-second part was discarded and the deadline landed at or before
    /// now, making a first retry immediately fetchable. Reading the deadline
    /// off the row is what makes this checkable — the old version could only
    /// observe it as "a fetch happened soon", which also passes when nothing
    /// was broken.
    #[test]
    fn the_default_first_retry_is_half_a_second_out_in_milliseconds() {
        let (mut q, _dir) = test_queue(); // production defaults: base_delay 500ms
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), None)
            .unwrap();
        q.fetch_next().unwrap();

        let before_ms = chrono::Utc::now().timestamp_millis();
        q.mark_failed(&id, "timeout").unwrap();

        let stored = q
            .recent_of(JobKind::WriteLlm, 1)
            .unwrap()
            .pop()
            .expect("the job is readable")
            .next_retry_at
            .expect("a transient failure schedules a retry");
        let base_ms = 500i64;
        assert!(
            stored >= before_ms + base_ms * 3 / 4,
            "the first retry deadline ({stored}) must be at least the jittered \
             500ms ahead of {before_ms} — a deadline at or before now is BUG-4"
        );
        // One hour past the ceiling would mean the milliseconds were truncated
        // into hours, or the deadline was never bounded at all.
        assert!(
            stored <= before_ms + base_ms * 5 / 4 + 3_600_000,
            "the first retry deadline ({stored}) is implausibly far out"
        );
        assert!(
            q.fetch_next().unwrap().is_none(),
            "and the job must not be fetchable yet"
        );
    }

    /// The other half of the backoff contract: once the deadline has passed, the
    /// job comes back.
    ///
    /// Uses a zero base delay rather than sleeping out the real one. A test that
    /// waits for a deadline to expire is asserting two things at once — that the
    /// retry works, and that the machine was idle enough — and only the first
    /// is about the queue. A deadline already in the past exercises the same
    /// fetch path with no wall clock involved.
    #[test]
    fn a_failed_job_is_fetchable_again_once_its_deadline_has_passed() {
        let (mut q, _dir) = test_queue_with_backoff(RETRY_IMMEDIATELY);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        q.mark_failed(&id, "timeout").unwrap();

        let job = q.fetch_next().unwrap().unwrap();
        assert_eq!(job.id, id);
        assert_eq!(job.retry_count, 1, "the retry carries the previous attempt");
    }

    #[test]
    fn mark_failed_exceeds_max_retries() {
        let (mut q, _dir) = test_queue_with_backoff(RETRY_IMMEDIATELY);
        let id = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(2))
            .unwrap();

        // First attempt
        q.fetch_next().unwrap();
        let will_retry = q.mark_failed(&id, "error 1").unwrap();
        assert!(will_retry);

        // Second attempt — `fetch_next` here has to really fetch: the test
        // claims the job parks on the second failure, which only holds if the
        // first failure left it retryable.
        assert!(
            q.fetch_next().unwrap().is_some(),
            "the first failure must leave the job retryable"
        );
        let will_retry = q.mark_failed(&id, "error 2").unwrap();
        assert!(!will_retry);

        // Should not be fetchable anymore (status = 'failed')
        let job = q.fetch_next().unwrap();
        assert!(job.is_none());
    }

    #[test]
    fn cleanup_deletes_only_done_jobs_older_than_threshold() {
        let (mut q, _dir) = test_queue();
        let id1 = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();
        let id2 = q
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        q.fetch_next().unwrap();
        q.mark_done(&id1).unwrap();
        q.fetch_next().unwrap();
        q.mark_done(&id2).unwrap();

        // Backdate job2 by 2 hours so it is unambiguously older than the 1-hour
        // threshold. The previous version called Utc::now() in both mark_done and
        // cleanup and failed whenever the two reads straddled a second boundary
        // (~5% of runs); backdating keeps the comparison off the wall clock.
        // The 1-hour threshold sits between the 2-hour-old job and the this-second
        // job, leaving an hour of slack on each side.
        q.conn
            .execute(
                "UPDATE background_jobs SET updated_at = updated_at - 7200 WHERE id = ?1",
                rusqlite::params![id2],
            )
            .unwrap();

        let cleaned = q.cleanup(Duration::from_secs(3600)).unwrap();
        assert_eq!(cleaned, 1); // Only the backdated job is old enough

        let stats = q.stats().unwrap();
        assert_eq!(stats.done, 1); // The recent job survives
    }
}
