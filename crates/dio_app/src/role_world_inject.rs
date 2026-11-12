//! Slice 5: reading a character's current view of the world, and the rules
//! about when it may be shown.
//!
//! # Why this is not [`crate::lorebook_inject`]
//!
//! The lorebook goes in on the session's first five turns and then rides the
//! sliding window out on its own. A role-world cannot, and the asymmetry is the
//! design rather than an oversight:
//!
//! - The lorebook is an **event**. It is written into the opening turns, becomes
//!   part of the history, and leaves when the history moves past it. After that
//!   it costs nothing, and "not repeated" is a consequence rather than a rule.
//! - A role-world is **standing state**. The window sliding forward does not
//!   carry it away — and it must not, because a character that worked out how
//!   the world runs and then cannot see that conclusion is not the character
//!   that worked it out.
//!
//! So it is read fresh every turn. That makes "exactly once per turn" a real
//! invariant rather than a truism, and `tests/role_world_injection.rs` is where
//! it is pinned.
//!
//! # Why the whole text goes in every time
//!
//! There is no diff against the previous turn and no "since last time" suffix.
//! A role-world is a few hundred characters; machinery to send only what changed
//! would cost more in complexity than the tokens it saves, and would make the
//! prompt depend on which turns a given process happened to witness.

use dio_core::session::{CharacterId, SessionId};
use dio_lorebook::roleworld::{RoleWorldError, RoleWorldStore};

/// The text of a character's current reading, or `None` when they have none.
///
/// Blank is reported as `None`, and a read failure as `None` too — but they
/// are not the same and only the second is worth a line on the terminal. A blank
/// cannot be written through the store (see `role_worlds`), so reaching one here
/// means a row predates that rule or arrived by a path the writer did not see;
/// rendering it would show a model a region that is present and says nothing,
/// which it reads as something being withheld.
///
/// The failure is swallowed rather than returned because there is nothing a
/// caller can do about it except carry on: the turn still works without a
/// reading, and ending a conversation over a few hundred characters of
/// supplementary context is the worse trade. It is still printed, so the
/// swallowing is visible rather than silent.
#[must_use]
pub fn current_reading(
    store: &impl RoleWorldStore,
    session: &SessionId,
    character: &CharacterId,
) -> Option<String> {
    match store.read_role_world(session, character) {
        Ok(Some(reading)) => {
            let text = reading.content;
            (!text.trim().is_empty()).then_some(text)
        }
        // No reading is the ordinary case and says nothing. A failure says the
        // store is broken, which is worth one line — printed here rather than
        // returned so a caller cannot silently drop it, and matching how
        // `chat.rs` already reports a degraded retrieval backend.
        Ok(None) => None,
        Err(e) => {
            eprintln!("⚠ {}", explain(&e));
            None
        }
    }
}

/// A store failure rendered for a user-facing line.
///
/// Bilingual-ready. Without this, a character quietly stops holding an
/// opinion and nothing says why.
#[must_use]
pub fn explain(err: &RoleWorldError) -> String {
    match err {
        RoleWorldError::Empty => "角色立场的存储内容为空".to_owned(),
        RoleWorldError::Store(e) => format!("读取角色立场失败：{e}"),
    }
}
