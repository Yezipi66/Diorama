//! When the active world last made an LLM call (#53).
//!
//! # The question this answers
//!
//! The queue may work on another world's backlog only when the world the user
//! is talking to has been quiet for five minutes
//! ([`dio_bg_queue::MAIN_WORLD_IDLE`]). "Quiet" is a fact about the chat
//! process — it is the process that makes the calls — so it has to be recorded
//! *in* that process, by the code that makes them.
//!
//! # Why a process-global clock rather than a field on the chat loop
//!
//! The LLM calls that count are made from four places: the director's
//! decision, the chat reply, the State lane and the Write extraction. Only the
//! first two are on the chat loop's own stack; the lanes run on their own
//! threads, and the Write extraction runs in the standalone worker binary.
//! Threading an `Instant` through all of that would mean either a parameter on
//! every one of them or a lock shared across threads — for a value whose only
//! consumer reads it once per polling interval and only cares whether it is
//! old.
//!
//! So: one atomic millisecond stamp, written by whoever just talked to a
//! model, read by whoever wants to know if the world is quiet. A stale read
//! costs one extra poll interval; the value is a monotonic-ish timestamp whose
//! exact freshness never gates correctness, only timing.
//!
//! # What this deliberately does not do
//!
//! It does not say *which* world was active, and it is not per-session state
//! that survives a restart. Both are answered elsewhere: the world's own queue
//! file names it (`dio_app::store::resolve_bg_queue_path_for`), and a restart
//! starts with `None` — which [`dio_bg_queue::main_world_is_idle`] treats as
//! idle, because a freshly started process has no recent activity to protect.
//!
//! A per-world map keyed by session would be more precise and would also be
//! wrong for the question being asked: the user is talking to *one* world right
//! now, and that is the world whose quiet period has to be measured.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch, at the moment of the most recent LLM
/// call in this process. 0 means "no call has been made since this process
/// started" — see [`last_llm_call`], which reports that as `None` rather than
/// as the epoch.
static LAST_LLM_CALL_MS: AtomicU64 = AtomicU64::new(0);

/// Record that an LLM call just happened.
///
/// One line at each call site, and every lane's call counts: the owner's
/// ruling is that *any* of the four lanes firing restarts the five-minute
/// clock, so there is deliberately no argument saying which lane this was.
/// Taking one would make it possible to record only the lanes a caller
/// remembers, which is exactly how a rule gets quietly narrowed.
///
/// Cheap enough to call on a hot path: one relaxed atomic store, no lock, no
/// allocation. `Relaxed` is sufficient because the value carries no
/// happens-before relationship with anything else — the reader only compares
/// it against a clock, and a slightly stale read delays a decision it was
/// going to make anyway.
pub fn record_llm_activity() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    LAST_LLM_CALL_MS.store(now.as_millis() as u64, Ordering::Relaxed);
}

/// When the process last talked to a model, or `None` if it has not.
///
/// `None` is not "never in this process's lifetime" in any meaningful sense —
/// it is "nothing recorded since startup", which is the same thing as far as
/// [`dio_bg_queue::main_world_is_idle`] is concerned.
#[must_use]
pub fn last_llm_call() -> Option<Instant> {
    let ms = LAST_LLM_CALL_MS.load(Ordering::Relaxed);
    if ms == 0 {
        return None;
    }
    // A stamp from before this process started (another process wrote it —
    // impossible, this is process-global — or the clock jumped) converts to a
    // duration that cannot be represented, which surfaces as an error. Treat
    // that as "no activity recorded" rather than panicking in a getter.
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH + Duration::from_millis(ms))
        .ok()?;
    // Rebase onto the monotonic clock: comparing two `Instant`s is immune to
    // the wall clock moving underneath us, which a 300-second threshold has
    // five minutes of exposure to.
    Some(Instant::now().checked_sub(elapsed)?)
}

/// Reset the stamp, so a test can ask "what does a fresh process look like?"
///
/// Test-only in intent: production code has no reason to forget that it just
/// made a call. Exposed as `pub` rather than `#[cfg(test)]` so that an
/// integration test in `dio_app/tests/` can use it too — that is where the
/// chat-loop call sites actually live.
///
/// # Why tests that call this must run serially
///
/// The stamp is process-global, and `cargo test` runs the tests of one binary
/// in parallel threads of one process. Two tests that both reset and then
/// record are racing on the same word: whichever runs second sees the first
/// one's stamp, or erases it. That is not a bug in the code under test — it is
/// the reason these tests are grouped into a single `#[test]` that exercises
/// the sequence in order, rather than three `#[test]`s that each assume they
/// have the process to themselves.
pub fn reset_for_test() {
    LAST_LLM_CALL_MS.store(0, Ordering::Relaxed);
}

/// Record a call as having happened `ago` before now.
///
/// Test-only, and the reason the tests can ask about four minutes and six
/// minutes without sleeping. Writing the stamp directly would be equivalent,
/// but a test that does arithmetic on `SystemTime` is a test that reimplements
/// [`last_llm_call`]'s conversion — which is the very thing under test.
#[doc(hidden)]
pub fn record_llm_activity_ago_for_test(ago: Duration) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    let stamp = now.saturating_sub(ago);
    LAST_LLM_CALL_MS.store(stamp.as_millis() as u64, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, in order, because the stamp is process-global and `cargo test`
    /// runs these in parallel threads of one process. See [`reset_for_test`].
    #[test]
    fn the_stamp_records_the_most_recent_call() {
        // 1. A fresh process has no activity — and reads as `None`, not as
        //    the epoch, which would make everything look ancient.
        reset_for_test();
        assert_eq!(
            last_llm_call(),
            None,
            "nothing recorded yet must read as no activity, not as the epoch"
        );

        // 2. Recording makes it visible. The comparison is deliberately
        //    coarse: the stamp is stored as whole milliseconds
        //    (`as_millis()` truncates), so the recovered instant can sit up to
        //    a millisecond before `before` — asking for microsecond equality
        //    would be testing the resolution of the storage, not the code.
        let before = Instant::now();
        record_llm_activity();
        let after = Instant::now();
        let recorded = last_llm_call().expect("the stamp is there");
        let skew = Duration::from_millis(2);
        assert!(
            recorded + skew >= before && recorded <= after + skew,
            "recorded {recorded:?} not within {skew:?} of {before:?}..={after:?}"
        );

        // 3. A recent call means the world is NOT idle — the ruling's whole
        //    point. Asked through the real predicate rather than by
        //    re-deriving the comparison here.
        assert!(
            !dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
            "a call one instruction ago must not read as five quiet minutes"
        );

        // 4. Five minutes and one second of quiet IS idle.
        record_llm_activity_ago_for_test(Duration::from_secs(301));
        assert!(
            dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
            "301s quiet must drain another world's backlog"
        );

        // 5. Both directions of the five-minute rule: 299s is busy, 301s is
        //    idle.
        //
        //    Note what this test canNOT do: place a stamp exactly on the
        //    300s boundary. It writes a wall-clock stamp and reads it back a
        //    few microseconds later, so the measured age is always slightly
        //    more than what was written — a `>=` vs `>` mutation in
        //    `main_world_is_idle` is invisible here (verified: it was not
        //    caught). The exact boundary is covered where it can be covered
        //    honestly, by `dio_bg_queue::pause`'s tests, which construct both
        //    `Instant`s themselves and do catch that mutation.
        record_llm_activity_ago_for_test(Duration::from_secs(299));
        assert!(
            !dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
            "299s must not drain another world's backlog"
        );
        record_llm_activity_ago_for_test(Duration::from_secs(301));
        assert!(
            dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
            "301s must drain another world's backlog"
        );

        // 6. The second call wins: "when did it LAST fire", not "when did it
        //    first". Record six minutes ago, then now — the world is busy.
        record_llm_activity_ago_for_test(Duration::from_secs(360));
        record_llm_activity();
        assert!(
            !dio_bg_queue::main_world_is_idle(last_llm_call(), Instant::now()),
            "a newer call must restart the quiet count, not be averaged in"
        );
    }
}
