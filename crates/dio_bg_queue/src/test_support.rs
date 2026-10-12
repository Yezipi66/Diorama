//! Test-only queue fixtures, shared by the crate's unit tests.
//!
//! Exists so that "how long a backoff window is" is stated in one place. Every
//! unit test that asserts a job is *inside* its backoff needs a window wider
//! than the gap between `mark_failed` and its own assertion, and the gap is not
//! a property of the test: under a parallel `cargo test --workspace` a thread
//! can be descheduled for hundreds of milliseconds between two lines that read
//! as one step. With the production 500ms first retry (±25% jitter) that window
//! is only 375–625ms, so such a test is a coin flip on machine load — which is
//! how `kick_does_not_cross_lanes` failed only in full-workspace runs.
//!
//! These constructors do not touch production behaviour: they set
//! [`QueueConfig::base_delay`]/[`QueueConfig::max_backoff`], which already
//! exists precisely so a caller can choose its own retry schedule.

use std::time::Duration;

use crate::queue::{Queue, QueueConfig};

/// A backoff window no test can outlast: an hour, jitter included.
///
/// For tests whose subject is "this job is still waiting out its backoff".
/// Making the window an hour turns the assertion into a fact about the config
/// rather than a race against the scheduler.
pub const BACKOFF_NEVER_EXPIRES: Duration = Duration::from_secs(3600);

/// A retry deadline of exactly *now*, so a failed job is fetchable again at
/// once.
///
/// For tests that need to fetch a job it just failed — the opposite direction
/// of the same race: with a real delay the job may or may not be ready by the
/// time the test fetches it, and the attempt under test would then silently not
/// happen. Zero is deterministic in both directions, because the fetch clock
/// only ever moves forward past an already-passed deadline.
pub const RETRY_IMMEDIATELY: Duration = Duration::ZERO;

/// A queue on a throwaway database, with production defaults.
///
/// For tests that never look at a backoff deadline.
pub fn test_queue() -> (Queue, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = QueueConfig {
        db_path: dir.path().join("test.db"),
        ..Default::default()
    };
    (Queue::open(config).unwrap(), dir)
}

/// A queue on a throwaway database whose first retry is `backoff` away.
///
/// One knob for both fields: a test that wants "never expires" or "expires now"
/// means both the base and the ceiling, and making them independent would let a
/// fixture cap its own window by accident.
pub fn test_queue_with_backoff(backoff: Duration) -> (Queue, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = QueueConfig {
        db_path: dir.path().join("test.db"),
        base_delay: backoff,
        max_backoff: backoff,
    };
    (Queue::open(config).unwrap(), dir)
}
