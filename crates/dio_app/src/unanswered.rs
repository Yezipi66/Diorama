//! Which line `/retry` and `/edit` act on.
//!
//! # What the marker is
//!
//! One row per session: the user's line that nobody has answered yet. The
//! chat loop writes it when the user speaks and clears it the moment a
//! character answers — so it is the record of "the line the user is looking
//! at because nothing came back".
//!
//! # Why it is not enough on its own
//!
//! The marker is cleared by the **answer** path, so a user who was answered
//! and is unhappy with the answer has no marker to point at. `/retry` and
//! `/edit` act on a whole *round* — the user's line plus every reply the
//! director drove out of it — and the round is found from the transcript's
//! own grouping. See `dio_app::chat::latest_round`.
//!
//! What the marker still decides is the one case the grouping cannot: a line
//! that **nobody answered**. A round with no answer in it is a different
//! thing from a round the user is unhappy with, and only one of them is
//! "still waiting".

use dio_core::session::SessionId;
use dio_core::transcript::{TranscriptResult, TranscriptStore, TurnId};

/// Record `turn_id` as the line nothing has answered yet.
///
/// Replacing whatever was there before is deliberate. A user who typed a
/// second line after a failure is now looking at the second one; if they then
/// want to edit, they mean that one, not the one before it.
pub fn mark(
    repo: &mut impl TranscriptStore,
    session: &SessionId,
    turn_id: &TurnId,
) -> TranscriptResult<()> {
    repo.remember_unanswered_user_turn(session, turn_id)
}

/// The line nothing answered, if there is one — and if it is still the line.
///
/// # Why the row is read back
///
/// The marker is a **pointer**, and a pointer can outlive what it points at.
/// `/retry` and `/edit` rewrite the user's line *in place*: the old row stays
/// on disk as the evidence of what was typed, and the new row takes its
/// position. A marker that still names the old row therefore names a row the
/// conversation no longer consists of — and acting on it would rewrite a line
/// that is already history.
///
/// So the row is read back, and a marker that names a superseded row is
/// treated as no marker at all. That is the same rule the window applies
/// when it decides what to show: a superseded row is not part of the
/// conversation any more.
pub fn current(repo: &impl TranscriptStore, session: &SessionId) -> Option<TurnId> {
    let id = repo.unanswered_user_turn(session).ok().flatten()?;
    match repo.turn(&id) {
        // Current: still the line the user is looking at.
        Ok(record) if record.superseded_by.is_empty() => Some(id),
        // Superseded, or unreadable: the marker says nothing about the
        // conversation as it is now.
        _ => None,
    }
}

/// Forget the marker.
///
/// Called on the answer path, not only on a command. A marker that outlived
/// the reply it was waiting for would let `/edit` supersede a line the
/// conversation had already answered, and the window would then drop a line
/// somebody did answer.
pub fn clear(repo: &mut impl TranscriptStore, session: &SessionId) -> TranscriptResult<()> {
    repo.clear_unanswered_user_turn(session)
}
