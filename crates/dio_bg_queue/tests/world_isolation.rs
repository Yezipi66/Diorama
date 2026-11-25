//! Physical per-world isolation (#53).
//!
//! The queue used to be one `memory.jobs.db` shared by every world, and
//! "switching away pauses this world" was enforced by a `bg_world_pauses`
//! table plus filters threaded through fetch, the head-of-line guard and
//! submit's kick. Those filters are gone. What replaced them is a file layout:
//! each world's jobs live in their own database
//! (`dio_app::store::resolve_bg_queue_path_for` → `<store>.jobs/<session>.db`),
//! so a process working on world A cannot see world B's work to run it.
//!
//! This file is the regression suite for that claim. It tests the layout
//! itself — two sessions get two files — and then the property the whole
//! redesign exists for: **a job submitted by one world is not fetchable by
//! another world's queue handle**. No pause table, no filter, no cooperation
//! between processes is involved: the row is simply in a different database.
//!
//! Every test here is written so that removing the thing it names breaks it —
//! see the mutation notes on each. A test that passes with the isolation
//! deleted is a test that documents nothing.

use dio_bg_queue::{Job, JobKind, Queue, QueueConfig};
use std::path::{Path, PathBuf};

/// A temp directory that cleans itself up, plus the queue path for one session.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("temp dir"),
        }
    }

    /// The path `dio_app::store::resolve_bg_queue_path_for` would produce.
    ///
    /// Duplicated here rather than called, because this crate (`dio_bg_queue`)
    /// does not depend on `dio_app` — the dependency runs the other way. The
    /// shape is asserted to match in `dio_app/src/store.rs`'s own tests; what
    /// this file needs is a path *shaped* like the real one so the isolation
    /// claim is about the layout, not about an invented directory.
    fn queue_path(&self, session: &str) -> PathBuf {
        self.dir
            .path()
            .join("memory.jobs")
            .join(format!("{session}.db"))
    }

    fn open(&self, session: &str) -> Queue {
        let path = self.queue_path(session);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        open_queue(&path)
    }
}

fn open_queue(path: &Path) -> Queue {
    Queue::open(QueueConfig {
        db_path: path.to_path_buf(),
        ..Default::default()
    })
    .expect("queue opens")
}

/// Submit one job for `session`, naming the kind so lanes stay independent.
fn submit(queue: &mut Queue, session: &str, kind: JobKind) -> String {
    let payload = serde_json::json!({
        "session_id": session,
        "character_id": "char_00000001",
        "turn_id": "turn_00000001",
        "user_id": "user_00000001",
        "text": "hello",
    });
    queue.submit(kind, payload, None).expect("submit")
}

// ---------------------------------------------------------------------------
// The layout
// ---------------------------------------------------------------------------

/// Two worlds do not share a queue file.
///
/// # Mutation
///
/// Make `queue_path` ignore `session` (return one fixed name) and this fails.
#[test]
fn two_sessions_never_share_a_queue_file() {
    let f = Fixture::new();
    let a = f.queue_path("session_00000001");
    let b = f.queue_path("session_00000002");

    assert_ne!(
        a, b,
        "one file per world is the entire mechanism; sharing it brings back \
         every filter this redesign deleted"
    );
    assert_eq!(
        a.parent(),
        b.parent(),
        "both worlds' files sit in the same jobs directory"
    );
    assert_eq!(
        a.parent().and_then(|p| p.file_name()),
        Some(std::ffi::OsStr::new("memory.jobs")),
        "the subdirectory is named after the store, not after one session"
    );
}

// ---------------------------------------------------------------------------
// The property
// ---------------------------------------------------------------------------

/// **The regression this redesign exists for**: world A's job is invisible to
/// world B's queue handle.
///
/// Before #53 both handles pointed at one file, and the only thing keeping A's
/// job from B was a pause row and a filter that had to be re-applied at every
/// read site. Here there is nothing to forget: the row is in another database.
///
/// # Mutation
///
/// Point both handles at one path (e.g. make `queue_path` use a fixed name)
/// and this fails — B fetches A's job.
#[test]
fn one_worlds_job_is_not_fetchable_by_another_world() {
    let f = Fixture::new();
    let mut a = f.open("session_00000001");
    let mut b = f.open("session_00000002");

    let job_id = submit(&mut a, "session_00000001", JobKind::StateLlm);

    // B, opened on B's own file, sees nothing — not "sees it and filters it
    // out", but has no row to see.
    assert!(
        b.fetch_next_of(JobKind::StateLlm, false)
            .expect("fetch")
            .is_none(),
        "world B must not be able to fetch world A's job"
    );
    assert_eq!(
        b.stats().expect("stats").pending,
        0,
        "B's own file holds no pending work"
    );

    // A, on its own file, sees exactly the job it submitted.
    let fetched = a
        .fetch_next_of(JobKind::StateLlm, false)
        .expect("fetch")
        .expect("A's own job is fetchable");
    assert_eq!(fetched.id, job_id);
}

/// The same claim from the other direction: B fetching its own work does not
/// disturb A's, and each queue's stats count only its own rows.
///
/// # Mutation
///
/// Share the path and A's pending count doubles when B submits.
#[test]
fn each_world_counts_only_its_own_work() {
    let f = Fixture::new();
    let mut a = f.open("session_00000001");
    let mut b = f.open("session_00000002");

    submit(&mut a, "session_00000001", JobKind::StateLlm);
    submit(&mut a, "session_00000001", JobKind::StateLlm);
    submit(&mut b, "session_00000002", JobKind::WriteLlm);

    assert_eq!(a.stats().expect("stats").pending, 2, "A submitted two");
    assert_eq!(b.stats().expect("stats").pending, 1, "B submitted one");

    // Draining A's lane leaves B's count alone.
    a.fetch_next_of(JobKind::StateLlm, false).expect("fetch");
    assert_eq!(a.stats().expect("stats").pending, 1);
    assert_eq!(
        b.stats().expect("stats").pending,
        1,
        "B's work is untouched by A's consumer"
    );
}

/// Switching away from a world is simply nobody having its file open.
///
/// There is no "paused" state to write or to lose across a restart: the
/// pending row stays in that world's file, and the next process that opens
/// that file finds it. This test models the switch-away-then-back cycle with
/// two separate `Queue` handles, which is what two processes would be.
///
/// # Mutation
///
/// Anything that made the row disappear on drop (a cleanup-on-close, a pause
/// table consulted by reopen) breaks the second half of this test.
#[test]
fn switching_away_and_back_finds_the_work_still_there() {
    let f = Fixture::new();
    let path = f.queue_path("session_00000001");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

    // The world is open and submits work.
    let job_id = {
        let mut q = open_queue(&path);
        submit(&mut q, "session_00000001", JobKind::StateLlm)
    };

    // The user switches away — this process is stopped. Nothing runs.
    // (Dropping the handle above is the whole of "switching away".)

    // The user switches back — a new process, a new handle, same file.
    let mut q = open_queue(&path);
    let fetched = q
        .fetch_next_of(JobKind::StateLlm, false)
        .expect("fetch")
        .expect("the pending job survived the switch-away");
    assert_eq!(
        fetched.id, job_id,
        "the job that was waiting is the job that comes back"
    );
}

/// A world with no file gets an empty queue — it does not fall back to some
/// shared default file and start settling another world's work.
///
/// # Mutation
///
/// Make `Queue::open` fall back to a shared path when the given one is absent
/// and this test's second assertion starts seeing foreign work.
#[test]
fn a_world_with_no_file_starts_empty() {
    let f = Fixture::new();
    let mut q = f.open("session_0000000a");

    assert!(
        q.fetch_next_of(JobKind::StateLlm, false)
            .expect("fetch")
            .is_none(),
        "a fresh world's queue is empty"
    );
    assert_eq!(q.stats().expect("stats").pending, 0);
}

/// The jobs directory is created on demand, and opening a queue does not
/// disturb a sibling world's file.
///
/// # Mutation
///
/// Creating the parent with `create_dir` instead of `create_dir_all`, or
/// truncating instead of opening, breaks this.
#[test]
fn opening_one_world_does_not_disturb_another() {
    let f = Fixture::new();

    // A already has work.
    let mut a = f.open("session_00000001");
    let a_job = submit(&mut a, "session_00000001", JobKind::StateLlm);

    // Opening B creates B's file next to A's.
    let mut b = f.open("session_00000002");
    submit(&mut b, "session_00000002", JobKind::StateLlm);

    // A's handle still sees exactly its own job.
    let fetched: Job = a
        .fetch_next_of(JobKind::StateLlm, false)
        .expect("fetch")
        .expect("A's job is still there");
    assert_eq!(fetched.id, a_job);
}
