//! 代消化：#53 第 3 步 —— 主世界空闲时，替别的世界跑它的积压。
//!
//! # 它解决什么问题
//!
//! #53 改成每个世界一个队列文件之后，「切走即停」是结构性成立的：切走的世界
//! 没人开它的文件，它的 pending 行就静静躺着。**但躺着的活永远不会自己跑完**
//! —— 除非用户切回那个世界。issue 要的是：主世界空闲五分钟后，替它消化。
//!
//! # 谁在替谁消化
//!
//! 执行者**就是主世界的 chat 进程自己**。它活着（`stop_chat` 只在切换世界时
//! 杀进程），手里有一个 `repo`（同一个库文件，所有世界的行都在里面，靠
//! `session` 列区分）、一个 State LLM、一个 Write LLM。所以它不需要跨进程信号，
//! 只需要知道「主世界现在闲不闲」。
//!
//! # 空闲的判据
//!
//! 所有者裁决（issue #53, 2026-10-23）：连续 5 分钟内，四种 LLM（对话 / State /
//! 长期 State / Write）一种都没触发。任何一次触发就重新计时。判据由
//! [`dio_bg_queue::main_world_is_idle`] 提供，活动由
//! [`crate::world_activity::record_llm_activity`] 在真实调用点记录。
//!
//! # 让路策略：跑完当前这一个再让
//!
//! 主世界一来活动，代消化线程**不中断在途任务**，而是把这个任务做完再停。理由：
//! 中途中断一个 State 结算，会在「算了但没应用」和「应用了一半」之间留下一个
//! 没人知道的状态；而且这些 handler 不是为可中断写的。代价是主世界可能要等
//! 一个任务的时间（State 是秒级，Write 可能到分钟级）。所有者授权实现方自定，
//! 取安全的那一个。
//!
//! # 一个必须说清的边界：State 结算不在这里应用
//!
//! `handle_state` 只**算**变更，应用由 chat loop 的 `apply_settlement` 做，而那个
//! 函数需要**那个世界的 `SessionKernel`**。主世界进程手里只有一个 kernel，是它
//! 自己那个世界的。所以代消化线程跑 State 任务时：
//!
//! - **算**可以（handler 从 payload 取 session，读写的是那个世界的行）；
//! - **应用**不行，因为不能拿别的世界的变更去改主世界的 kernel。
//!
//! 于是这里的选择是：**代消化只跑「自己写库」的两条 lane —— Write 与长期 State**
//! （它们的 handler 直接把结果写进库里，不经过 kernel），State 结算留给那个世界
//! 自己的进程。理由：一个能算不能应用的 State 任务只会把结果堆在内存里然后丢掉，
//! 而 `mark_done` 之后那个变更就永远不会被应用了 —— 那是静默丢数据，比不做更糟。
//!
//! 这条边界是任务书没有提到的，写在这里而不是悄悄绕过。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::session::SessionId;
use dio_llm::WriteModel;
use dio_store::SqliteCharacterMemoryRepository;

use crate::bg_jobs::{handle_long_term, handle_write, QueueBackoff};

/// 多久检查一次「主世界还闲着吗 / 有没有别的世界的活」。
///
/// 与 `MAIN_WORLD_IDLE`（300 秒）相比足够小，空闲开始后最多晚这么多开始干活；
/// 又足够大，不至于每毫秒查一次库。五秒是「用户感觉不到延迟、CPU 也没有感
/// 觉」的中间值。
const DRAIN_POLL: Duration = Duration::from_secs(5);

/// The worlds this process is already working on, so two drain ticks cannot
/// pick up the same world's queue and run its rows twice.
///
/// A world is taken out of this set when its drain pass ends, so a world that
/// gets new work later is eligible again.
struct InFlight {
    busy: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl InFlight {
    fn new() -> Self {
        Self {
            busy: std::sync::Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// Try to claim `session`. `false` means someone already has it.
    fn claim(&self, session: &str) -> bool {
        self.busy
            .lock()
            .map(|mut set| set.insert(session.to_owned()))
            .unwrap_or(false)
    }

    fn release(&self, session: &str) {
        if let Ok(mut set) = self.busy.lock() {
            set.remove(session);
        }
    }
}

/// Everything the drain thread needs, cloned out of the runner at spawn.
///
/// A struct rather than a long parameter list because it is handed to a thread
/// and read by a loop: a named field per dependency is easier to check against
/// the module docs above than seven positional `Arc`s.
pub(crate) struct DrainContext<X>
where
    X: WriteModel + Send + Sync + Clone + 'static,
{
    /// The main world: this process's own session. Never drained here — its
    /// work is run by the lanes, and it is the world whose quiet is being
    /// measured.
    pub main_session: String,
    /// The store, so the drain can ask which other worlds exist.
    pub repo: SqliteCharacterMemoryRepository,
    /// The write model, shared with the write lane (one leased resource).
    pub writer: Option<X>,
    /// The state model, for the long-term lane only. See the module docs for
    /// why the settlement lane is deliberately absent.
    pub state_llm: Option<Arc<dyn crate::state_llm::StateLlm>>,
    /// The card library, without which a long-term evaluation has no baseline.
    pub cards: Option<crate::cards::CardLibrary>,
    /// The backoff overrides, so a drained world's retries use the same
    /// schedule as its own process would.
    pub queue_backoff: QueueBackoff,
    /// Where this store lives, so a sibling world's queue path can be derived.
    pub store_path: PathBuf,
}

/// Spawn the delegation thread (#53 step 3).
///
/// Returns `None` when this process has nothing it could run another world's
/// work *with* — no write model and no state model. In that case there is
/// nothing to delegate, and a thread that polls forever would be pure cost.
pub(crate) fn spawn<X>(
    ctx: DrainContext<X>,
    stop: Arc<AtomicBool>,
) -> Option<std::thread::JoinHandle<()>>
where
    X: WriteModel + Send + Sync + Clone + 'static,
{
    if ctx.writer.is_none() && ctx.state_llm.is_none() {
        return None;
    }

    let in_flight = Arc::new(InFlight::new());
    Some(std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            // Not idle → nothing to do but wait. This is the common case: the
            // user is talking, so the main world is busy.
            if !main_world_quiet() {
                std::thread::sleep(DRAIN_POLL);
                continue;
            }

            match drain_one_world(&ctx, &in_flight, &stop) {
                Ok(true) => {
                    // A world was drained (or at least one job ran). Loop
                    // immediately: there may be more, and the main world is
                    // still quiet.
                    continue;
                }
                Ok(false) => std::thread::sleep(DRAIN_POLL),
                Err(e) => {
                    // A broken sibling queue must not take the thread down:
                    // the next tick tries the next world, and the failing
                    // world's rows stay put.
                    eprintln!("⚠ 代消化跳过一轮: {e}");
                    std::thread::sleep(DRAIN_POLL);
                }
            }
        }
    }))
}

/// Is the main world quiet enough to work on someone else's backlog?
fn main_world_quiet() -> bool {
    dio_bg_queue::main_world_is_idle(
        crate::world_activity::last_llm_call(),
        std::time::Instant::now(),
    )
}

/// Pick the oldest world with pending work and run **one** job from it.
///
/// Returns whether anything ran. One job per call, not "drain the world dry":
/// the caller re-checks `main_world_quiet()` between jobs, which is what makes
/// "the main world comes back → the drain stops" true within one job rather
/// than within one world's whole backlog.
fn drain_one_world<X>(
    ctx: &DrainContext<X>,
    in_flight: &InFlight,
    stop: &Arc<AtomicBool>,
) -> Result<bool, String>
where
    X: WriteModel + Send + Sync + Clone + 'static,
{
    let store = ctx.store_path.to_string_lossy().to_string();
    for session in other_worlds(&ctx.repo, &ctx.main_session)? {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        // One process per world at a time. Without this, two ticks could open
        // the same file and both claim the same row.
        if !in_flight.claim(session.as_str()) {
            continue;
        }
        let ran = match drain_world_once(ctx, &session) {
            Ok(ran) => ran,
            Err(e) => {
                in_flight.release(session.as_str());
                return Err(format!("{}: {e}", session.as_str()));
            }
        };
        in_flight.release(session.as_str());
        if ran {
            return Ok(true);
        }
        // Nothing runnable in this world (empty, or everything in backoff).
        // Try the next one rather than sleeping: a world whose lane is backing
        // off should not stop the others from progressing.
        let _ = &store;
    }
    Ok(false)
}

/// Every session in the store except the main one.
///
/// # Why `session_rows` and not `sessions`
///
/// [`TranscriptStore::sessions`] answers "which worlds have been spoken in" —
/// it reads the `turns` table, grouped by session. That is the right list for
/// a session picker and the wrong one here: a world that queued work but has
/// not spoken a line yet would be invisible, and its backlog would never be
/// drained. [`TranscriptStore::session_rows`] reads the `sessions` table,
/// which has a row for every world that exists — the same list the picker
/// shows plus the silent ones.
///
/// # Why not the filesystem
///
/// Listing `memory.jobs/*.db` would also find the files, but it would find
/// *deleted* worlds too: `delete_session` removes the `sessions` row in its
/// transaction and the queue file afterwards, so a world deleted while its
/// file could not be unlinked would leave a file with no world behind it.
/// Draining that file would run work for a world the user deleted (#54).
/// The store is authoritative about which worlds exist; the filesystem is not.
///
/// Ordering matters only for fairness, and any fixed order is as fair as any
/// other — the worlds that have work are the ones that get drained.
fn other_worlds(
    repo: &SqliteCharacterMemoryRepository,
    main_session: &str,
) -> Result<Vec<SessionId>, String> {
    use dio_core::transcript::TranscriptStore;
    let rows = repo
        .session_rows()
        .map_err(|e| format!("cannot list sessions: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|(session, _title, _created, _user_at, _reply_at)| session)
        .filter(|s| s.as_str() != main_session)
        .collect())
}

/// Run at most one job belonging to `session`.
///
/// Only the two lanes that write the database themselves are considered; see
/// the module docs for why the settlement lane is excluded.
fn drain_world_once<X>(ctx: &DrainContext<X>, session: &SessionId) -> Result<bool, String>
where
    X: WriteModel + Send + Sync + Clone + 'static,
{
    let Some(path) = sibling_queue_path(&ctx.store_path, session.as_str()) else {
        return Ok(false);
    };
    if !path.exists() {
        // No file → this world never queued anything. Not an error.
        return Ok(false);
    }

    let mut queue = Queue::open(QueueConfig {
        db_path: path,
        base_delay: ctx.queue_backoff.base_delay,
        max_backoff: ctx.queue_backoff.max_backoff,
    })
    .map_err(|e| format!("cannot open {}'s queue: {e}", session.as_str()))?;

    // Long-term first: it is worth more to the next turn than a memory is
    // (it is rendered into the prompt; a memory is recalled on demand). Same
    // reasoning as the write lane polls RoleWorld before WriteLlm.
    if let (Some(state), Some(cards)) = (&ctx.state_llm, &ctx.cards) {
        match queue.fetch_next_of(JobKind::StateLongTerm, false) {
            Ok(Some(job)) => {
                let outcome = handle_long_term(&job, &ctx.repo, state, cards);
                finish(&mut queue, &job, outcome, session)?;
                return Ok(true);
            }
            Ok(None) => {}
            Err(e) => return Err(format!("long-term fetch failed: {e}")),
        }
    }

    if let Some(writer) = &ctx.writer {
        match queue.fetch_next_of(JobKind::WriteLlm, false) {
            Ok(Some(job)) => {
                let outcome = handle_write(&job, &ctx.repo, writer, ctx.cards.as_ref());
                finish(&mut queue, &job, outcome, session)?;
                return Ok(true);
            }
            Ok(None) => {}
            Err(e) => return Err(format!("write fetch failed: {e}")),
        }
    }

    Ok(false)
}

/// Settle one drained job's row.
///
/// # Why the result is not sent to the chat loop
///
/// The lanes that run in this process send their outcome over an mpsc the chat
/// loop drains, and the loop renders it into the main world's output — which
/// would tell the user that *their* character remembered something when it was
/// another world's character. So a drained job is settled here instead: the
/// row is marked done or failed in the world's own queue, and nothing is said
/// in the main world's transcript.
///
/// The two handlers used here (`handle_write`, `handle_long_term`) already
/// write their results to the database as part of the job — there is no
/// deferred "apply" step for them, which is exactly why they are the two that
/// can be delegated. See the module docs.
fn finish(
    queue: &mut Queue,
    job: &dio_bg_queue::Job,
    outcome: Result<crate::bg_jobs::BgJobOutcome, (crate::bg_jobs::BgJobOutcome, String)>,
    session: &SessionId,
) -> Result<(), String> {
    match outcome {
        Ok(_) => {
            queue
                .mark_done(&job.id)
                .map_err(|e| format!("cannot mark drained job done: {e}"))?;
            // The handler wrote inside itself, so the result landed the moment
            // it returned. Saying so is what keeps `supersede_jobs_depending_on`
            // from treating this row as "executed but not consumed" — which
            // would make a later turn edit re-run extraction for a world whose
            // memory is already written (#55's rule).
            queue
                .mark_consumed(&job.id)
                .map_err(|e| format!("cannot mark drained job consumed: {e}"))?;
        }
        Err((_outcome, why)) => {
            queue
                .mark_failed(&job.id, &why)
                .map_err(|e| format!("cannot mark drained job failed: {e}"))?;
        }
    }
    let _ = session;
    Ok(())
}

/// Where `session`'s queue file lives, given this store's path.
///
/// Mirrors `dio_app::store::resolve_bg_queue_path_for` for the case where the
/// caller already has an absolute store path. Kept here rather than calling
/// that function because it takes `Option<&str>` of the *user-supplied* store
/// flag and re-resolves the default; this side already knows exactly which
/// file the runner was built for, and re-resolving could disagree with it.
fn sibling_queue_path(store_path: &Path, session: &str) -> Option<PathBuf> {
    let stem = store_path.file_stem()?.to_str()?;
    let parent = store_path.parent()?;
    Some(
        parent
            .join(format!("{stem}.jobs"))
            .join(format!("{session}.db")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The main world is excluded by `other_worlds` itself — not by a filter
    /// a test copies.
    ///
    /// # Mutation
    ///
    /// Delete the `.filter(...)` line in `other_worlds` and this fails. An
    /// earlier version of this coverage lived in `tests/delegation.rs` and
    /// re-implemented the filter in the test body, so removing the real one
    /// changed nothing — the test was asserting on its own copy.
    #[test]
    fn other_worlds_excludes_the_main_one() {
        use dio_core::transcript::TranscriptStore;
        let dir = tempfile::tempdir().expect("temp dir");
        let store = dir.path().join("memory.db");
        let mut repo = SqliteCharacterMemoryRepository::open(&store).expect("open");

        for session in ["story_00000001", "story_00000002", "story_00000003"] {
            repo.ensure_session(&SessionId::new(session), "w")
                .expect("session row");
        }

        let others = other_worlds(&repo, "story_00000001").expect("list");
        let names: Vec<&str> = others.iter().map(SessionId::as_str).collect();

        assert!(
            !names.contains(&"story_00000001"),
            "the main world must be excluded, got {names:?}"
        );
        assert_eq!(
            names.len(),
            2,
            "the two other worlds must both be there, got {names:?}"
        );
    }

    /// `other_worlds` reads the sessions table, not the turns table: a world
    /// that queued work but never spoke must still be drained.
    ///
    /// # Mutation
    ///
    /// Swap `session_rows()` for `sessions()` and this fails with an empty
    /// list — `sessions()` groups the `turns` table, which has no rows here.
    #[test]
    fn a_world_that_never_spoke_is_still_listed() {
        use dio_core::transcript::TranscriptStore;
        let dir = tempfile::tempdir().expect("temp dir");
        let store = dir.path().join("memory.db");
        let mut repo = SqliteCharacterMemoryRepository::open(&store).expect("open");
        repo.ensure_session(&SessionId::new("silent_world"), "w")
            .expect("session row");

        assert!(
            repo.sessions().expect("turns list").is_empty(),
            "sanity: no turns, so the turns-based list is empty"
        );

        let others = other_worlds(&repo, "main").expect("list");
        assert_eq!(
            others.len(),
            1,
            "the silent world must be drained; its backlog is real work"
        );
    }

    #[test]
    fn a_sibling_queue_path_is_derived_from_the_store() {
        let p =
            sibling_queue_path(Path::new("/data/memory.db"), "story_00000001").expect("derivable");
        assert_eq!(
            p,
            PathBuf::from("/data/memory.jobs/story_00000001.db"),
            "the drain must look where the world's own process writes"
        );
    }

    #[test]
    fn two_worlds_do_not_share_a_drain_path() {
        let a = sibling_queue_path(Path::new("/data/memory.db"), "story_00000001").unwrap();
        let b = sibling_queue_path(Path::new("/data/memory.db"), "story_00000002").unwrap();
        assert_ne!(a, b, "physical isolation is the whole mechanism (#53)");
    }

    #[test]
    fn a_store_with_no_file_name_has_no_sibling() {
        // Not a real case, but the function must not panic on one.
        assert!(sibling_queue_path(Path::new("/"), "x").is_none());
    }
}
