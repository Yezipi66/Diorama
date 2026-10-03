//! Which line `/retry` and `/edit` act on.
//!
//! # The three cases, and why two of them are the same case
//!
//! ```text
//! ① the user retries               → the window holds one line (the retry)
//! ② the user says something else   → the window holds two lines
//! ③ the user edits what they said  → the window holds one line (the edit)
//! ```
//!
//! ① is ③ with the same text typed again. Both *name the unanswered line and
//! replace it*; the difference is only whether the replacement happens to equal
//! the original. ② is what happens when the user does not name it.
//!
//! So one marker serves all three, and the two commands differ only in what
//! they put in front of it.
//!
//! ⛔ Not `retry the last turn`, and not `edit turn N`. Both would reach back
//! past a reply that already landed, and the sentence a user wants to change is
//! rarely the one they typed most recently — it is the one nothing answered.

use dio_core::session::SessionId;
use dio_core::transcript::{TranscriptResult, TranscriptStore, TurnId};

/// Record `turn_id` as the line nothing has answered yet.
///
/// ⭐ Replacing whatever was there before is deliberate. A user who typed a
/// second line after a failure is now looking at the second one; if they then
/// want to edit, they mean that one, not the one before it.
pub fn mark(
    repo: &mut impl TranscriptStore,
    session: &SessionId,
    turn_id: &TurnId,
) -> TranscriptResult<()> {
    repo.remember_unanswered_user_turn(session, turn_id)
}

/// The line nothing answered, if there is one.
///
/// ⭐ `None` rather than an error when there is nothing to act on: a user who
/// types `/edit` when nothing failed is not hitting a fault, they are using the
/// command early.
pub fn current(repo: &impl TranscriptStore, session: &SessionId) -> Option<TurnId> {
    repo.unanswered_user_turn(session).ok().flatten()
}

/// Forget the marker.
///
/// ⭐ Called on the answer path, not only on a command. A marker that outlived
/// the reply it was waiting for would let `/edit` supersede a line the
/// conversation had already answered, and the window would then drop a line
/// somebody did answer.
pub fn clear(repo: &mut impl TranscriptStore, session: &SessionId) -> TranscriptResult<()> {
    repo.clear_unanswered_user_turn(session)
}
