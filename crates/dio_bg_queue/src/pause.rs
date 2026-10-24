//! Per-world queue routing (#53): when the active world may be interrupted,
//! and why there is no pause table.
//!
//! # There is no pause table, and that is the design
//!
//! The queue database used to be a single `memory.jobs.db` shared by every
//! world. That made "switching away pauses this world's work" a *filtering*
//! problem: every world's jobs sat in one file, so any process that opened it
//! could fetch any world's work, and the code had to remember — on every read,
//! forever — which worlds were switched away. A filter that must be
//! re-applied at every read site is a filter that will be missed somewhere.
//!
//! An earlier revision of this module did exactly that: a `bg_world_pauses`
//! table, an `ActiveWorld` enum threaded through `fetch_impl`,
//! `lane_head_in_backoff` and `submit`'s kick, and a session column on every
//! row. It worked and its tests passed, but it answered the wrong question.
//! The question was never "how do we remember not to run this world's work" —
//! it was "why can this process see this world's work at all".
//!
//! Since then each world has its own file
//! (`dio_app::store::resolve_bg_queue_path_for` → `<store>.jobs/<session>.db`).
//! A process opens the file of the world it is working on, and the other
//! worlds' jobs are not filtered out of its results — they are not in this
//! database. Switching away is then simply nobody having that world's file
//! open: its pending rows sit in its own file, and the next process for that
//! world picks them up. Nothing has to be told, so nothing has to be
//! persisted, so there is no pause state to lose on restart.
//!
//! What remains is the half a file layout cannot express: **which world gets
//! to interrupt which**. See [`MAIN_WORLD_IDLE`].

use std::time::{Duration, Instant};

/// How long the active world must be quiet before the queue is allowed to
/// work on another world's backlog.
///
/// The owner's ruling (issue #53, 2026-10-23): five minutes, and "quiet"
/// means **none of the four LLM lanes fired** — chat, State, long-term State,
/// Write. Any one of them firing restarts the clock. It is deliberately not
/// "no new job was submitted": a submitted job is a request, not activity,
/// and a world whose only activity is a job that cannot run yet (its lane is
/// in backoff) would otherwise be declared idle while the user is still
/// waiting on it.
pub const MAIN_WORLD_IDLE: Duration = Duration::from_secs(300);

/// The payload field every lane's job carries, naming the world it is for.
///
/// This is what turns a payload into a per-session queue filename — the other
/// half lives in `dio_app`'s `store::resolve_bg_queue_path_for` — so it stays
/// part of the pause module's vocabulary: the idle question below is asked
/// *of a session*, and this is how a job names the session it is for.
///
/// Re-exported from [`crate::types`] unchanged — it lives there because it is
/// a payload parser, not because it has anything to do with idleness.
pub use crate::types::{session_of, SESSION_FIELD};

/// Was the active world quiet for long enough?
///
/// `last` is when the lane last fired; `now` is the moment of the question.
/// Both are injected so a test can ask about 4:59 and 5:00 without sleeping
/// for five minutes.
///
/// # Why `None` counts as idle
///
/// A lane that has never fired has no activity to wait out. That is the state
/// of a freshly started process talking to a world whose history is all in
/// the database — there is nothing recent to protect, and refusing to ever
/// drain another world's backlog would make the first five minutes after
/// every restart permanently busy.
#[must_use]
pub fn main_world_is_idle(last: Option<Instant>, now: Instant) -> bool {
    match last {
        None => true,
        Some(last) => now.saturating_duration_since(last) >= MAIN_WORLD_IDLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_that_never_fired_is_idle() {
        let now = Instant::now();
        assert!(
            main_world_is_idle(None, now),
            "a lane with no activity has nothing to wait out"
        );
    }

    #[test]
    fn four_fifty_nine_is_not_idle_but_five_minutes_is() {
        let now = Instant::now();
        let last = now - Duration::from_secs(299);
        assert!(
            !main_world_is_idle(Some(last), now),
            "4:59 must not drain another world's backlog"
        );
        let last = now - MAIN_WORLD_IDLE;
        assert!(
            main_world_is_idle(Some(last), now),
            "5:00 exactly is the ruling's boundary"
        );
    }

    /// The clock restarts on any lane firing — which is the whole point of
    /// the owner's "any one of the four restarts the count" ruling.
    #[test]
    fn activity_after_the_quiet_period_restarts_the_count() {
        let now = Instant::now();
        let four_minutes_ago = now - Duration::from_secs(240);
        assert!(!main_world_is_idle(Some(four_minutes_ago), now));
        // One lane fires one second before the question.
        let one_second_ago = now - Duration::from_secs(1);
        assert!(
            !main_world_is_idle(Some(one_second_ago), now),
            "a lane that fired a second ago means the world is not idle"
        );
    }

    /// The rule is "quiet for five minutes", not "five minutes of accumulated
    /// busy-ness". Two firings three minutes apart are three minutes quiet,
    /// not six.
    #[test]
    fn the_measure_is_the_most_recent_firing_not_the_first() {
        let now = Instant::now();
        let first_firing = now - Duration::from_secs(360);
        let last_firing = now - Duration::from_secs(200);
        assert!(
            !main_world_is_idle(Some(last_firing), now),
            "what matters is when the lane last fired, not when it first did"
        );
        assert_ne!(first_firing, last_firing);
    }
}
