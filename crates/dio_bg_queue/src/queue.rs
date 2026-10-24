//! Core queue operations: schema management, submission, fetching, lifecycle, stats.

use std::time::Duration;

use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::recovery::calculate_backoff;
use crate::types::session_of;

// Re-export types for backward compatibility (worker.rs + external crates
// import via `crate::queue::`)
pub use crate::types::{Job, JobKind, JobStatus, QueueConfig, QueueError, QueueStats};

/// What a turn edit did to the jobs that rested on it (#55).
///
/// # The two halves
///
/// [`Self::superseded`] are jobs that will not run: they were pending, in
/// flight, parked after a failure, or finished-but-not-yet-applied. Their work
/// is genuinely cancelled and the caller re-queues replacements.
///
/// [`Self::already_landed`] are jobs whose result **already went into the
/// world** — `done` *and* consumed. They cannot be re-run, because re-running
/// would not undo anything; the memory they produced is already in the
/// character's head. What the caller can do is *tell the user*: the line they
/// edited was the basis for N pieces of settled work, so that character's
/// state and memory may now be offset from the text.
///
/// # Why a struct and not just the first half
///
/// An earlier version returned only `superseded`, and the second half was
/// silently dropped on the floor — the edit path had no way to see that
/// anything had been left behind. The user got a clean "rewritten" message
/// while the world quietly kept facts derived from text that no longer
/// existed.
pub struct SupersedeOutcome {
    /// Jobs marked `superseded`, with their payloads (the caller re-queues
    /// replacements from them).
    pub superseded: Vec<Job>,
    /// Jobs that rest on an edited turn and already landed. Ordered oldest
    /// first, deduplicated.
    pub already_landed: Vec<Job>,
}

impl Default for SupersedeOutcome {
    fn default() -> Self {
        Self {
            superseded: Vec::new(),
            already_landed: Vec::new(),
        }
    }
}

impl SupersedeOutcome {
    /// Did this edit leave settled work behind?
    #[must_use]
    pub fn has_landed_dependents(&self) -> bool {
        !self.already_landed.is_empty()
    }
}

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

    /// Open the queue **without** running the crash-recovery replay.
    ///
    /// The replay turns `running` and `failed` rows back into `pending`, which
    /// is right for a process that is starting up and wrong for a bystander
    /// that only wants to write one row: it would re-queue a job another
    /// process is running *right now*, and that job could then run twice.
    ///
    /// The same reasoning is why
    /// [`crate::recovery::probe_lane_head_in_backoff`] opens its connection
    /// read-only. A question — or a single write — must not have the side
    /// effect of resetting the queue.
    pub fn open_without_recovery(config: QueueConfig) -> Result<Self, QueueError> {
        let path = &config.db_path;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = rusqlite::Connection::open(path)?;
        let mut queue = Self { conn, config };
        queue.init_schema()?;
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
                last_error TEXT,
                consumed_at INTEGER
            );

            CREATE INDEX IF NOT EXISTS bg_jobs_status_retry
            ON background_jobs (status, next_retry_at, created_at);

            CREATE INDEX IF NOT EXISTS bg_jobs_created
            ON background_jobs (created_at);
            ",
            )?;

        //  Each ALTER runs on its own.
        //
        //  Not one batch: `execute_batch` stops at the first statement that
        //  fails, and an `ALTER ... ADD COLUMN` on an existing column fails
        //  every time after the first. So a batch of two ALTERs would run the
        //  first, fail on it, and **never reach the second** — the column
        //  would silently not exist on every database that was opened before
        //  it was added, and every query naming it would then fail with "no
        //  such column".
        //
        //  Each statement is therefore executed alone and its "duplicate
        //  column" error swallowed — the expected outcome on every open after
        //  the first.
        for column in [
            "last_error TEXT",
            "consumed_at INTEGER",
            // The world this job belongs to, copied out of the payload at
            // submit time.
            //
            // Since #53 this column is **a record, not a rule**. Each world
            // has its own queue file, so which world a row belongs to is
            // already answered by which file it is in — nothing filters on
            // this column any more. It is kept because it is free (copied
            // from the payload at submit, never read back) and because a
            // human looking at a queue file can then see at a glance that it
            // holds one world's work rather than having to trust the path.
            //
            // Empty for a job submitted before this column existed, and for
            // a payload that never carried a session. Nothing depends on the
            // distinction; it used to mean "unrecorded, so never paused",
            // which was a rule the pause table needed and the file layout
            // does not.
            "session TEXT NOT NULL DEFAULT ''",
        ] {
            let altered = self
                .conn
                .execute(&format!("ALTER TABLE background_jobs ADD COLUMN {column}"), []);
            match altered {
                Ok(_) => {}
                Err(e) if e.to_string().contains("duplicate column name") => {}
                Err(e) => return Err(e.into()),
            }
        }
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
        let session = session_of(&payload);

        self.conn.execute(
            "INSERT INTO background_jobs
             (id, kind, payload, status, retry_count, max_retries, created_at, updated_at, session)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?6, ?7)",
            params![
                &id,
                &kind_str,
                payload.to_string(),
                &status_str,
                max_retries,
                now,
                &session,
            ],
        )?;

        // Kick: pull the oldest in-backoff pending job of this kind to
        // "ready now" (next_retry_at = NULL). Failed/parked jobs are NOT
        // kicked — they wait for the startup replay.
        //
        // # This kick can only reach this world's jobs
        //
        // The kick's purpose is "my own work is waiting behind a stuck head,
        // pull that head forward". It needs no scope condition of its own any
        // more: since #53 the file this `Queue` was opened on holds one
        // world's rows, so the oldest in-backoff job of this kind *is* this
        // world's. An earlier revision passed `AND (session = '' OR session =
        // ?)` here, which was the same guarantee expressed by hand — and a
        // guarantee expressed by hand is one a future edit can drop.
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
    ///
    /// # This one only ever sees one world's work
    ///
    /// Since #53 each world has its own queue file
    /// (`dio_app::store::resolve_bg_queue_path_for`), so a `Queue` opened by a
    /// process working on world A holds world A's jobs and nothing else. The
    /// isolation is in the file, not in a filter here — which is why there is
    /// no pause check to forget. See [`crate::pause`].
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
    ///
    /// Unscoped: it answers for the whole file this `Queue` was opened on —
    /// which, since #53, is one world's file. See [`crate::pause`].
    pub fn lane_head_in_backoff(&self, kind: JobKind) -> Result<bool, QueueError> {
        crate::recovery::head_in_backoff(&self.conn, kind)
    }

    fn fetch_impl(&mut self, lane: Option<(JobKind, bool)>) -> Result<Option<Job>, QueueError> {
        let now_ms = Utc::now().timestamp_millis();

        // Head-of-line guard: if the oldest job of this lane is pending but
        // NOT ready (in backoff), the lane waits for it — return None.
        //
        // One world's file, so the oldest job of this lane is this world's.
        // Before #53 the file was shared and this guard had to be told which
        // worlds the caller could work on, or another world's backoff would
        // freeze this one's lane; that question is now answered by which
        // file was opened.
        if let Some((kind, true)) = lane.as_ref().filter(|(_, strict)| *strict)
            && self.lane_head_in_backoff(kind.clone())?
        {
            return Ok(None); // lane head is in backoff — wait for it
        }

        let kind_filter = lane.map(|(kind, _strict)| kind.to_string());

        // Find the oldest pending job that's ready for retry
        let mut sql = String::from(
            "SELECT j.id, j.kind, j.payload, j.status, j.retry_count, j.max_retries,
                    j.next_retry_at, j.created_at, j.updated_at, j.consumed_at
             FROM background_jobs j
             WHERE j.status = 'pending'
               AND (j.next_retry_at IS NULL OR j.next_retry_at <= ?1)",
        );
        if let Some(ref k) = kind_filter {
            sql.push_str(&format!(" AND j.kind = '{k}'"));
        }
        sql.push_str(" ORDER BY j.created_at ASC LIMIT 1");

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
    ///
    /// # A superseded job is never marked done
    ///
    /// The row is left as `superseded` if that is what it already is. The
    /// reason is a race, not a hypothetical: the lane marks a job done the
    /// moment its handler returns, and the editor may have superseded that
    /// very job a moment earlier because the turn it rested on was replaced.
    /// Overwriting `superseded` with `done` would erase the only record that
    /// the work was dropped — and would claim a result landed in the world
    /// when it was deliberately thrown away.
    pub fn mark_done(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        self.conn.execute(
            "UPDATE background_jobs SET status = 'done', updated_at = ?1 \
             WHERE id = ?2 AND status != 'superseded'",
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
    ///
    /// # A superseded job is never failed
    ///
    /// The row keeps its `superseded` status. A job whose premise is gone
    /// must not be handed back to the retry machinery — that is exactly the
    /// "the retry logic picks up a superseded job" failure the new state was
    /// introduced to prevent. So this call is a no-op on a superseded row, and
    /// says so by returning `false`: nothing will be retried.
    pub fn mark_failed(&mut self, id: &str, error: &str) -> Result<bool, QueueError> {
        let now = Utc::now().timestamp();

        // A superseded job is not owed a retry. Checked before the retry
        // arithmetic, so a superseded row keeps its status and its retry
        // count — the row is a record of what was dropped, and rewriting it
        // into "attempt 3 failed" would be a different (false) story.
        if self.is_superseded(id)? {
            return Ok(false);
        }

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

    /// Mark a job as superseded: its premise is gone, so it will never run.
    ///
    /// # Why this is not `mark_failed`
    ///
    /// A failed job is *owed* work — it is retried, and the retry is the whole
    /// point of parking it rather than dropping it. A superseded job is owed
    /// nothing: the turn it was going to read has been replaced, so the answer
    /// it would produce describes a version of the conversation that no longer
    /// exists. Retrying it would burn the model's quota to compute a fact
    /// about a deleted world.
    ///
    /// So the row goes to `superseded` and **stays there**: it is not pending
    /// (nothing will fetch it), not failed (the retry logic must not pick it
    /// back up), and not done (it never happened). The row is kept because a
    /// superseded job is the only record of "this work was dropped because the
    /// user changed the text it rested on".
    ///
    /// # Which rows may be superseded
    ///
    /// Everything except a row whose result already landed in the world:
    /// `pending`, `running` (the work is in flight and will be thrown away),
    /// `failed` (parked, and will never be retried), and `done` with no
    /// `consumed_at` (executed but not consumed — the result exists but was
    /// never applied).
    ///
    /// A row that is `done` **and** consumed is left alone: its result really
    /// did land, and rewriting that would be a lie about what happened.
    ///
    /// Returns the number of rows changed, so a caller can tell "superseded"
    /// from "was already finished".
    pub fn mark_superseded(&mut self, id: &str) -> Result<usize, QueueError> {
        let now = Utc::now().timestamp();
        let changed = self.conn.execute(
            "UPDATE background_jobs SET status = 'superseded', next_retry_at = NULL, \
             updated_at = ?1 WHERE id = ?2 AND ( \
                 status IN ('pending', 'running', 'failed') \
                 OR (status = 'done' AND consumed_at IS NULL) \
             )",
            params![now, id],
        )?;
        Ok(changed)
    }

    /// Mark a job's *result* as discarded: it was produced, but it is thrown
    /// away because the world it described is gone.
    ///
    /// # This is the "executed but not consumed" case
    ///
    /// A settlement is computed by the lane and then applied by the chat loop,
    /// and those are two moments. Between them the job row already says
    /// `done` — the lane finished it — while the result has not yet touched
    /// the world. If the user edits a turn in that window, the result is
    /// computed about a version of the conversation that no longer exists,
    /// and applying it would write old-version state changes into the new
    /// world.
    ///
    /// So the consumer checks before it applies, and this is the write that
    /// records the decision: `done` becomes `superseded`, so the row stops
    /// claiming the work landed.
    ///
    /// Only a row that was not consumed may be discarded this way: a result
    /// that already landed in the world stays `done`, because rewriting that
    /// would be a lie about what happened.
    pub fn mark_result_discarded(&mut self, id: &str) -> Result<usize, QueueError> {
        let now = Utc::now().timestamp();
        let changed = self.conn.execute(
            "UPDATE background_jobs SET status = 'superseded', updated_at = ?1 \
             WHERE id = ?2 AND status = 'done' AND consumed_at IS NULL",
            params![now, id],
        )?;
        Ok(changed)
    }

    /// Mark a job's result as **consumed**: it landed in the world.
    ///
    /// # Why this is a column and not a status
    ///
    /// A settlement is *computed* by the lane and *applied* by the chat loop,
    /// and those are two moments. The queue's status can only say "the lane
    /// finished it"; it cannot say "the world has it yet".
    ///
    /// So the two facts are kept apart: `status = 'done'` means the work was
    /// computed, and `consumed_at` says when it was applied. A row with
    /// `status = 'done'` and no `consumed_at` is the **executed but not
    /// consumed** case — the result exists, and it is about a conversation
    /// that may since have been replaced.
    ///
    /// The lanes that write inside their handler (the write lane, the
    /// long-term lane, the role-world lane) mark their work consumed the
    /// moment it lands. The settlement lane cannot: its result is applied by
    /// the chat loop, which is the only place that knows whether it was
    /// applied.
    pub fn mark_consumed(&mut self, id: &str) -> Result<(), QueueError> {
        let now = Utc::now().timestamp();
        self.conn.execute(
            "UPDATE background_jobs SET consumed_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(())
    }

    /// The ids of the unfinished jobs whose payload declares a dependency on
    /// `turn_id`.
    ///
    /// # How the dependency is found
    ///
    /// The dependency lives *inside* the payload, because that is where the
    /// frozen content the job depends on also lives — splitting them would
    /// mean inventing a second table that has to be kept in step with a JSON
    /// blob by hand.
    ///
    /// SQLite's `json_each` reads the `depends_on_turns` array out of the
    /// payload and matches it exactly. A text search would be simpler but
    /// wrong in a way that matters: a bare `T-3` also matches `T-30`, so one
    /// superseded turn would take down every job that happened to touch a
    /// neighbouring id.
    ///
    /// The `CASE WHEN json_valid(...)` guard is there because `json_each`
    /// *errors* on a malformed payload rather than skipping it, and one bad
    /// row must not make the whole edit fail.
    ///
    /// # Which rows count as "resting on" this turn
    ///
    /// Three of the four states are unfinished work — pending, frozen but not
    /// yet run, and running. The fourth is **executed but not consumed**: the
    /// lane finished and the result exists, but the chat loop has not applied
    /// it yet. That row is still fair game, because its result is about a
    /// version of the conversation that is being replaced.
    ///
    /// A row that was both done *and* consumed is left alone: its result
    /// really did land in the world, and rewriting that would be a lie about
    /// what happened.
    fn jobs_depending_on(&self, turn_id: &str) -> Result<Vec<Job>, QueueError> {
        let mut stmt = self.conn.prepare(
            "SELECT j.id, j.kind, j.payload, j.status, j.retry_count, j.max_retries, \
             j.next_retry_at, j.created_at, j.updated_at, j.consumed_at \
             FROM background_jobs j, \
             json_each(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{}' END, \
                       '$.depends_on_turns') d \
             WHERE d.value = ?1 AND ( \
                 j.status IN ('pending', 'running', 'failed') \
                 OR (j.status = 'done' AND j.consumed_at IS NULL) \
             )",
        )?;
        let rows = stmt.query_map(params![turn_id], row_to_job)?;
        let mut jobs = Vec::new();
        for row in rows {
            jobs.push(row?);
        }
        Ok(jobs)
    }

    /// Supersede every job whose payload depends on any of `turn_ids`.
    ///
    /// The bulk form of [`Self::mark_superseded`], and the one the edit path
    /// actually needs: a single turn edit can invalidate several queued jobs,
    /// and finding them one at a time would mean asking "does this job depend
    /// on this turn?" a thousand times.
    ///
    /// Only *unfinished* jobs are touched. A `done` job already landed its
    /// result in the world, and rewriting that history would be a lie about
    /// what happened — the case where a result was produced but not yet
    /// consumed is handled by the consumer, which is the only place that can
    /// tell the two apart.
    ///
    /// Returns the jobs that were superseded, **with their payloads**. The
    /// caller needs the payload to build the replacement: the new job is the
    /// old one with its frozen content refreshed, and the frozen content is
    /// the payload.
    pub fn supersede_jobs_depending_on(
        &mut self,
        turn_ids: &[String],
    ) -> Result<SupersedeOutcome, QueueError> {
        if turn_ids.is_empty() {
            return Ok(SupersedeOutcome::default());
        }
        // #55: the jobs that could NOT be superseded because their result
        // already landed in the world. See `SupersedeOutcome`.
        let mut already_landed: Vec<Job> = Vec::new();
        for turn_id in turn_ids {
            for job in self.settled_jobs_depending_on(turn_id)? {
                already_landed.push(job);
            }
        }
        already_landed.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        already_landed.dedup_by(|a, b| a.id == b.id);

        let now = Utc::now().timestamp();
        let mut superseded: Vec<Job> = Vec::new();
        for turn_id in turn_ids {
            for job in self.jobs_depending_on(turn_id)? {
                let changed = self.conn.execute(
                    "UPDATE background_jobs SET status = 'superseded', next_retry_at = NULL, \
                     updated_at = ?1 WHERE id = ?2 AND ( \
                         status IN ('pending', 'running', 'failed') \
                         OR (status = 'done' AND consumed_at IS NULL) \
                     )",
                    params![now, &job.id],
                )?;
                if changed > 0 {
                    superseded.push(job);
                }
            }
        }
        superseded.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        superseded.dedup_by(|a, b| a.id == b.id);

        Ok(SupersedeOutcome {
            superseded,
            already_landed,
        })
    }

    /// The jobs that rest on `turn_id` **and whose result already landed**.
    ///
    /// # Why this is a separate query and not a filter on the one above
    ///
    /// `jobs_depending_on` deliberately excludes finished work: a job whose
    /// result was applied describes something that really happened, and
    /// rewriting its row would be a lie about the past. That exclusion is
    /// right for the *supersede* step and wrong for the *report* step — the
    /// user is entitled to know that editing a line left N memories built on
    /// the old version (#55).
    ///
    /// So the same join runs twice with opposite halves of the status
    /// predicate: once to find what can still be stopped, once to find what
    /// already happened.
    ///
    /// # Why `consumed_at IS NOT NULL` is here even though it looks redundant
    ///
    /// This query runs *after* the supersede step, which has already turned
    /// every `done`-but-unconsumed row into `superseded`. So by the time it
    /// runs, `status = 'done'` alone would match the same rows, and dropping
    /// the `consumed_at` clause is an **undetectable mutation** — verified: the
    /// nine tests in `landed_dependents.rs` all still pass with it removed.
    ///
    /// It stays because the two conditions answer different questions, and
    /// only one of them is about the current row state. "`done`" says the lane
    /// finished; "`consumed_at` is set" says the result reached the world. A
    /// future change that runs this query *before* the supersede step (which
    /// would be needed if the report is ever wanted from a read-only path)
    /// would silently start reporting unapplied work as landed if this clause
    /// were gone. Leaving it costs one comparison and keeps the definition
    /// local to this query instead of depending on statement order elsewhere.
    fn settled_jobs_depending_on(&self, turn_id: &str) -> Result<Vec<Job>, QueueError> {
        let mut stmt = self.conn.prepare(
            "SELECT j.id, j.kind, j.payload, j.status, j.retry_count, j.max_retries, \
             j.next_retry_at, j.created_at, j.updated_at, j.consumed_at \
             FROM background_jobs j, \
             json_each(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{}' END, \
                       '$.depends_on_turns') d \
             WHERE d.value = ?1 AND j.status = 'done' AND j.consumed_at IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![turn_id], row_to_job)?;
        let mut jobs = Vec::new();
        for row in rows {
            jobs.push(row?);
        }
        Ok(jobs)
    }

    /// One job by its id, read without claiming it.
    ///
    /// The reader needs this to answer "what did this job depend on?" at the
    /// moment the job's *result* is about to be applied — which is after the
    /// lane has already marked it done, and therefore after the row stopped
    /// being visible to anything that only looks at unfinished jobs.
    pub fn job_by_id(&self, id: &str) -> Result<Option<Job>, QueueError> {
        let job = self
            .conn
            .query_row(
                "SELECT id, kind, payload, status, retry_count, max_retries, \
                 next_retry_at, created_at, updated_at, consumed_at \
                 FROM background_jobs WHERE id = ?1",
                [id],
                row_to_job,
            )
            .optional()?;
        Ok(job)
    }

    /// Is this job already superseded?
    ///
    /// The lane asks this *after* its handler returned and *before* it marks
    /// the job done: the premise can disappear while the job runs, and a
    /// result computed against a world that no longer exists must not land.
    pub fn is_superseded(&self, id: &str) -> Result<bool, QueueError> {
        let status: Option<String> = self
            .conn
            .query_row(
                "SELECT status FROM background_jobs WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(status.as_deref() == Some(JobStatus::Superseded.as_str()))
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
    ///
    /// # A superseded job is not re-queued
    ///
    /// The `status = 'failed'` predicate already excludes it, and that is the
    /// point: a superseded job is a job whose premise is gone, and re-running
    /// it would compute an answer about a world that no longer exists. The
    /// call therefore fails with [`QueueError::NotFound`] — the same answer it
    /// gives for a job in any other state that cannot be re-queued — and the
    /// row stays `superseded`.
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
             created_at, updated_at, consumed_at \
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
        // Counted apart from `done`, not inside it: a superseded job never
        // ran, so counting it as finished would claim work that did not
        // happen. See `QueueStats`.
        let superseded: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM background_jobs WHERE status = 'superseded'",
            [],
            |row| row.get(0),
        )?;

        Ok(QueueStats {
            pending: pending as usize,
            running: running as usize,
            failed: failed as usize,
            done: done as usize,
            superseded: superseded as usize,
        })
    }

    /// Clear completed jobs older than the given duration.
    ///
    /// # `superseded` rows are kept, deliberately
    ///
    /// The requirement is that a superseded job stays in the library: it is
    /// the only record of "this work was dropped because the user changed the
    /// text it rested on". Deleting it on a cleanup timer would make that
    /// record disappear on a schedule nobody chose, and the audit surface
    /// would go quiet exactly when somebody wants to ask "what happened to
    /// that settlement?".
    ///
    /// `done` rows are deleted because a finished job leaves nothing to
    /// explain — its result is in the world. A superseded job leaves *nothing*
    /// in the world, so its row is the evidence.
    ///
    /// So `cleanup` deletes only `done` rows, exactly as before.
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
        //
        // Parsed through `JobStatus::from_str` rather than a second match:
        // one place names a status, so a status that writes itself out cannot
        // be unable to read itself back. A row written before `superseded`
        // existed still parses — the parser only has to know the *current*
        // vocabulary.
        status: row
            .get::<_, String>(3)?
            .parse::<JobStatus>()
            .map_err(|e: String| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
                )
            })?,
        retry_count: row.get(4)?,
        max_retries: row.get(5)?,
        next_retry_at: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        // `None` for a job whose result was never applied. A row written
        // before the column existed reads as "not applied", which is the
        // honest answer: nothing recorded that it was.
        consumed_at: row.get(9)?,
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

    /// A malformed payload must not break the supersede pass.
    ///
    /// One corrupt row must not make the whole edit fail: the edit is a user
    /// action, and failing it because of an unrelated bad payload would mean
    /// the conversation could not be corrected at all.
    ///
    /// The row is written straight to the table because `submit` takes a
    /// `Value` and cannot produce a payload that is not JSON.
    #[test]
    fn a_malformed_payload_does_not_break_the_supersede_pass() {
        let (mut q, _dir) = test_queue();
        let good = q
            .submit(
                JobKind::StateLlm,
                serde_json::json!({"depends_on_turns": ["T-1"]}),
                None,
            )
            .unwrap();
        q.conn
            .execute(
                "INSERT INTO background_jobs
                 (id, kind, payload, status, retry_count, created_at, updated_at)
                 VALUES ('broken', 'state_llm', 'not json at all', 'pending', 0, 0, 0)",
                [],
            )
            .unwrap();

        let superseded = q
            .supersede_jobs_depending_on(&["T-1".to_string()])
            .unwrap();
        assert_eq!(
            superseded
                .superseded
                .iter()
                .map(|j| j.id.clone())
                .collect::<Vec<_>>(),
            vec![good.clone()]
        );
        assert_eq!(
            q.job_by_id(&good).unwrap().unwrap().status,
            JobStatus::Superseded
        );
    }

    /// A job whose result landed in the world is not superseded.
    ///
    /// The mirror of the "executed but not consumed" case: a settlement that
    /// was applied really did change the world, and rewriting its row would
    /// be a lie about what happened.
    #[test]
    fn a_result_that_landed_in_the_world_is_not_superseded() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(
                JobKind::StateLlm,
                serde_json::json!({"depends_on_turns": ["T-1"]}),
                None,
            )
            .unwrap();
        q.fetch_next().unwrap();
        q.mark_done(&id).unwrap();
        q.mark_consumed(&id).unwrap();

        let superseded = q
            .supersede_jobs_depending_on(&["T-1".to_string()])
            .unwrap();
        assert!(
            superseded.superseded.is_empty(),
            "an applied result is history, not pending work"
        );
        assert_eq!(
            q.job_by_id(&id).unwrap().unwrap().status,
            JobStatus::Done
        );
    }

    /// A job whose result was computed but never applied **is** superseded.
    ///
    /// This is the "executed but not consumed" window: the lane finished, the
    /// row says `done`, and the chat loop has not applied the result yet. The
    /// result is about a version of the conversation that is being replaced,
    /// so it must be discarded rather than applied.
    #[test]
    fn an_executed_but_unconsumed_result_is_superseded() {
        let (mut q, _dir) = test_queue();
        let id = q
            .submit(
                JobKind::StateLlm,
                serde_json::json!({"depends_on_turns": ["T-1"]}),
                None,
            )
            .unwrap();
        q.fetch_next().unwrap();
        q.mark_done(&id).unwrap();
        // Not consumed: the chat loop has not applied it.
        assert!(q.job_by_id(&id).unwrap().unwrap().consumed_at.is_none());

        let superseded = q
            .supersede_jobs_depending_on(&["T-1".to_string()])
            .unwrap();
        assert_eq!(superseded.superseded.len(), 1);
        assert_eq!(
            q.job_by_id(&id).unwrap().unwrap().status,
            JobStatus::Superseded
        );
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
