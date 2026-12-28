//! Answering a character's request to move somewhere.
//!
//! # The flow
//!
//! A character asks to stand somewhere (the `set_own_position` tool). If the
//! place is on the map, it goes there. If it is not, the place goes to the
//! user and the character waits. The user answers with one of three words:
//! approve, reject, or edit — and approving a move does two things in that
//! order: the place goes on the map, and then the character goes there.
//!
//! The order matters. A character standing in a place the map does not have
//! is the state this whole flow exists to prevent, and it is also the state
//! the OOC that started it came from: a character that did not know where it
//! was standing, standing somewhere it had invented.
//!
//! # Why this is a module and not a function in `chat`
//!
//! Two callers approve moves: the CLI's `/map approve`, and the desktop
//! app's approval button. They have to do the same thing — create the place,
//! then put the character in it — or the button and the command would
//! disagree about what "approved" means. A function in `chat` would leave the
//! desktop app reaching into a command handler, and the two would drift.

use dio_core::session::position::CharacterPosition;
use dio_core::session::{CharacterId, SessionId};
use dio_store::map_path::ensure_named_path;
use dio_store::sqlite::SqliteCharacterMemoryRepository;
use dio_store::StoreError;

/// What happened to a move request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The place was created and the character is standing in it.
    Moved {
        /// The map node the character now stands in.
        scene_id: String,
        /// The character that moved.
        character: String,
        /// Where they are standing.
        position: CharacterPosition,
    },
    /// The request was rejected, or the character is no longer in the session.
    ///
    /// The place may or may not have been created: a rejected request creates
    /// nothing, and an approved one whose author has left the session creates
    /// the place without putting anyone in it.
    NotMoved {
        /// Why the character did not move.
        reason: NotMovedReason,
    },
}

/// Why a character did not move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotMovedReason {
    /// The user said no.
    Rejected,
    /// The request named no character, or one that is not in the session.
    NoSuchCharacter,
    /// The request's path could not be read.
    UnreadablePath,
    /// The place could not be written.
    StoreFailed(String),
}

/// Approve a move request: create the place, then put the character in it.
///
/// `path` is the three-part path the character named — `realm/zone/scene` —
/// which is what the queue row carries. `author` is the character that asked.
///
/// The place is created first, and the character is moved second. If the
/// character turns out not to be in the session, the place still exists: the
/// user approved a place, and a place they approved does not disappear
/// because the character who asked has left.
pub fn approve_move(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    approval_id: i64,
    path: &str,
    author: &str,
) -> Result<MoveOutcome, StoreError> {
    let segments: Vec<&str> = path.split('/').map(str::trim).collect();
    if segments.len() != 3 || segments.iter().any(|s| s.is_empty()) {
        return Ok(MoveOutcome::NotMoved {
            reason: NotMovedReason::UnreadablePath,
        });
    }
    let scene_id = ensure_named_path(
        repo,
        session,
        segments[0],
        segments[1],
        segments[2],
        approval_id,
    )?;

    let Ok(character) = CharacterId::try_new(author) else {
        return Ok(MoveOutcome::NotMoved {
            reason: NotMovedReason::NoSuchCharacter,
        });
    };
    let position = CharacterPosition::new(segments[0], segments[1], segments[2]);
    Ok(MoveOutcome::Moved {
        scene_id,
        character: character.to_string(),
        position,
    })
}

/// Write the character's new position to the store, and to the state history.
///
/// Separate from [`approve_move`] because the two callers have different
/// kernels: the CLI has the live one, and the desktop app has to reach into
/// the running conversation to get it. The store write is the same either way.
pub fn persist_position(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
    position: &CharacterPosition,
    health: dio_core::session::position::HealthStatus,
    reason: &str,
) -> Result<(), StoreError> {
    //  主人批准了角色要去的地方：提议获批，没有来源发言（地图提议不记出处）。
    repo.save_character_state_by(
        session,
        character,
        Some(position),
        None,
        &dio_store::StateSource::new(dio_store::StateActor::Approved, Vec::<String>::new()),
    )?;
    //  Stamp the move with the transcript's own "now": the newest recorded
    //  turn's `seq`. A perspective later asks "what had been said before this
    //  character arrived", and that question is asked in `turns.seq` — the
    //  one ordering two tables can agree on.
    let at_seq = repo.latest_turn_seq(session).unwrap_or(0);
    repo.append_state_history_at(session, character, health, position, reason, at_seq)
}
