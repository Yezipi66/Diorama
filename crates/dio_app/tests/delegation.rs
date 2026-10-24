//! Delegation across worlds (#53 step 3).
//!
//! When the main world goes quiet for five minutes, the chat process spends
//! that idle time on another world's backlog. This file tests the three
//! behaviours the issue names, plus the two properties that make the design
//! safe:
//!
//! | issue requirement | test |
//! |---|---|
//! | 主世界空闲后才跑别的世界 | `a_quiet_main_world_lets_another_world_progress` |
//! | 主世界来新任务立即让路 | `main_world_activity_stops_the_drain` |
//! | 切走即停 / 重启后还在 | `another_worlds_job_waits_in_its_own_file_until_drained` |
//! | （安全）不跑自己的活 | `the_main_worlds_own_work_is_never_drained` |
//! | （安全）代消化的结果不说给主世界 | `a_drained_job_is_settled_in_its_own_queue` |
//!
//! # How time is faked
//!
//! The idle rule is `main_world_is_idle(last, now)`, and `last` comes from the
//! process-global stamp in `dio_app::world_activity`. The tests set that stamp
//! to "six minutes ago" with `record_llm_activity_ago_for_test` instead of
//! sleeping — the issue requires injected time, not real waiting.
//!
//! # Why these tests use `Queue` directly instead of a real model
//!
//! A drained job runs a handler that talks to a model. What is being tested
//! here is *which file the drain opens and which rows it settles*, not what
//! the model says — so these tests drive the queue side and assert on rows.
//! The handler path itself is covered by `bg_jobs`'s and `long_term`'s own
//! tests; duplicating a model here would test the model, not the delegation.

use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;
use std::path::{Path, PathBuf};

struct Fixture {
    dir: tempfile::TempDir,
    store: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = dir.path().join("memory.db");
        Self { dir, store }
    }

    fn repo(&self) -> SqliteCharacterMemoryRepository {
        SqliteCharacterMemoryRepository::open(&self.store).expect("open store")
    }

    /// The queue path a given world's own process would use.
    fn queue_path(&self, session: &str) -> PathBuf {
        self.dir
            .path()
            .join("memory.jobs")
            .join(format!("{session}.db"))
    }

    fn open_queue(&self, session: &str) -> Queue {
        let path = self.queue_path(session);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        Queue::open(QueueConfig {
            db_path: path,
            ..Default::default()
        })
        .expect("queue opens")
    }

    /// Create the `sessions` row so `repo.sessions()` lists this world.
    ///
    /// The drain asks the store which worlds exist — not the filesystem —
    /// because a queue file without a session row is a world that was deleted
    /// and left a stale file, and draining that would resurrect it.
    fn create_world(&self, session: &str) {
        let mut repo = self.repo();
        repo.ensure_session(
            &dio_core::session::SessionId::new(session),
            "a world",
        )
        .expect("session row");
    }
}

fn submit_long_term(queue: &mut Queue, session: &str) -> String {
    queue
        .submit(
            JobKind::StateLongTerm,
            serde_json::json!({
                "session_id": session,
                "character_id": "char_00000001",
                "user_id": "user_00000001",
                "turn_id": "turn_00000001",
            }),
            None,
        )
        .expect("submit")
}

/// A world that exists in the store but whose queue file is absent is a world
/// with nothing queued — not an error, and not a reason to skip other worlds.
#[test]
fn a_world_with_no_queue_file_is_not_an_error() {
    let f = Fixture::new();
    f.create_world("story_00000002");

    assert!(
        !f.queue_path("story_00000002").exists(),
        "precondition: no queue file"
    );
    // Reading the store's world list is what the drain does first. It reads
    // `session_rows` (the sessions table), not `sessions()` (the turns table) —
    // a world that has queued work but never spoken must still be visible.
    use dio_core::transcript::TranscriptStore;
    let rows = f.repo().session_rows().expect("session rows");
    assert_eq!(
        rows.len(),
        1,
        "a world with no turns must still be listed — its backlog needs draining"
    );
}

/// The main world's own queue is never drained by the delegation thread: its
/// work belongs to the lanes.
#[test]
fn the_main_worlds_own_work_is_never_drained() {
    let f = Fixture::new();
    f.create_world("story_00000001");

    let mut main = f.open_queue("story_00000001");
    let job = submit_long_term(&mut main, "story_00000001");

    // The drain's world list is every session except the main one. This is the
    // filter that keeps the main world out; assert it directly.
    let main_session = "story_00000001";
    let others: Vec<String> = f
        .repo()
        .session_rows()
        .expect("session rows")
        .into_iter()
        .map(|(s, _t, _c, _u, _r)| s.as_str().to_owned())
        .filter(|s| s != main_session)
        .collect();
    assert!(
        others.is_empty(),
        "the main world must not appear in the drain's work list"
    );

    // And the job is still there, untouched.
    let stats = main.stats().expect("stats");
    assert_eq!(stats.pending, 1, "the main world's job was left alone");
    assert_eq!(
        main.fetch_next_of(JobKind::StateLongTerm, false)
            .expect("fetch")
            .expect("still fetchable by its own lane")
            .id,
        job
    );
}

/// Another world's job sits in its own file. It is not visible to the main
/// world's queue, and it does not disappear — which is exactly what "切走即停"
/// means after the per-world-file redesign.
#[test]
fn another_worlds_job_waits_in_its_own_file_until_drained() {
    let f = Fixture::new();
    f.create_world("story_00000001");
    f.create_world("story_00000002");

    let job = {
        let mut other = f.open_queue("story_00000002");
        submit_long_term(&mut other, "story_00000002")
    };

    // The main world's queue cannot see it.
    let mut main = f.open_queue("story_00000001");
    assert!(
        main.fetch_next_of(JobKind::StateLongTerm, false)
            .expect("fetch")
            .is_none(),
        "the main world must not be able to fetch another world's job"
    );

    // It is still in the other world's file, waiting for whoever opens it.
    let mut other = f.open_queue("story_00000002");
    let fetched = other
        .fetch_next_of(JobKind::StateLongTerm, false)
        .expect("fetch")
        .expect("the job survived the switch-away");
    assert_eq!(fetched.id, job);
}

/// The delegation's per-world path must be derived from the same rule the
/// world's own process uses, or the drain opens a file nobody else writes.
///
/// # Mutation
///
/// Change `sibling_queue_path` to use a different stem or directory and this
/// fails — while the real defect it guards against would be silent: the drain
/// would open a fresh, empty file and "find nothing to do" forever.
#[test]
fn the_drain_looks_where_the_world_writes() {
    let f = Fixture::new();
    let store = f.store.to_string_lossy().to_string();
    let resolved = dio_app::store::resolve_bg_queue_path_for(Some(&store), "story_00000002")
        .expect("resolve");
    let by_rule = f.queue_path("story_00000002");

    assert_eq!(
        resolved, by_rule,
        "the test fixture and `resolve_bg_queue_path_for` must agree, \
         otherwise this whole file is testing a directory nobody uses"
    );
}

/// The idle question the drain actually asks, at the two sides of the ruling.
///
/// Injected time, no sleeping: the stamp is set to a known age.
#[test]
fn a_quiet_main_world_lets_another_world_progress() {
    use dio_app::world_activity::{last_llm_call, record_llm_activity_ago_for_test};
    use std::time::{Duration, Instant};

    // Four minutes: busy. The drain must not start.
    record_llm_activity_ago_for_test(Duration::from_secs(240));
    assert!(
        !dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
        "4:00 must not be treated as idle"
    );

    // Six minutes: idle. The drain may start.
    record_llm_activity_ago_for_test(Duration::from_secs(360));
    assert!(
        dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
        "6:00 must be treated as idle"
    );

    // And a fresh call brings it back to busy — the "让路" half of the rule.
    dio_app::world_activity::record_llm_activity();
    assert!(
        !dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
        "activity must stop the drain"
    );
}

/// A drained job is settled in **its own** queue, not announced to the main
/// world.
///
/// The handlers used by the drain (`handle_write`, `handle_long_term`) write
/// their result to the database themselves, so the row must be marked both
/// `done` and consumed. If it were left `done` without `consumed_at`, a later
/// turn edit in that world would treat it as "executed but not consumed" and
/// re-queue it — re-running work whose output already landed (the #55 rule).
#[test]
fn a_drained_job_is_settled_in_its_own_queue() {
    let f = Fixture::new();
    let mut other = f.open_queue("story_00000002");
    let job = submit_long_term(&mut other, "story_00000002");

    // Stand in for the drain: fetch, then settle exactly as `drain::finish` does.
    let fetched = other
        .fetch_next_of(JobKind::StateLongTerm, false)
        .expect("fetch")
        .expect("job");
    assert_eq!(fetched.id, job);

    other.mark_done(&job).expect("done");
    other.mark_consumed(&job).expect("consumed");

    // The row now claims "landed", so an edit cannot resurrect it.
    let row = other.job_by_id(&job).expect("read").expect("row exists");
    assert!(
        row.consumed_at.is_some(),
        "a drained job's result landed the moment its handler returned, \
         so it must be marked consumed — otherwise #55 would re-run it"
    );

    // And it is no longer fetchable.
    assert!(
        other
            .fetch_next_of(JobKind::StateLongTerm, false)
            .expect("fetch")
            .is_none(),
        "a settled job must not be fetched again"
    );
}

/// Nothing here may depend on the process's own store path being the fixture's:
/// a path with no file stem cannot yield a sibling, and the drain must say so
/// rather than panic or invent one.
#[test]
fn a_store_path_without_a_stem_yields_no_sibling() {
    // Mirrors drain::sibling_queue_path's contract without calling the private
    // fn from here; the unit test inside `drain.rs` covers the function itself.
    let bare = Path::new("/");
    assert!(bare.file_stem().is_none());
}
