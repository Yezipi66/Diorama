//! Slice 2: injecting the lorebook into the first turn of a session.
//!
//! # The decision this module makes
//!
//! Whether a turn carries the world's rules. It is one question with a narrow
//! answer: **the first turn of a session, and never another.**
//!
//! # Why "the window is empty" is the whole rule
//!
//! The obvious implementations are both wrong here.
//!
//! - A process-local turn counter resets when the CLI restarts, so a resumed
//!   session would be told it was turn one and get a second injection.
//! - A stored flag needs a field, a migration, and an answer to "what if the
//!   flag and the window disagree" — which is a question that only exists
//!   because the flag was introduced.
//!
//! `WindowedHistory` answers it from data that is already there: an empty
//! window means no turn has been recorded in this session yet, and the window
//! is read from the store every turn, so it survives a restart by construction.
//! No counter, no column, no migration — and the property being checked is
//! literally the thing that decides it.
//!
//! # What "first turn" is not
//!
//! It is not "first turn of a *character*". The lorebook is one world's shared
//! canon, so a second character speaking in the same scene is not a reason to
//! inject again: the rules were already in the conversation, and re-sending
//! them would push a second copy into the same window. `history_is_empty`
//! therefore takes no character, and a test that wanted per-character
//! behaviour could not express it through this signature.
//!
//! # Why the first injection is worth its cost
//!
//! Because it is not repeated. The lorebook is rendered into this turn and
//! nothing does anything to keep it there; as the conversation grows it leaves
//! the sliding window on its own and stops costing tokens. That is the whole
//! mechanism — no summarising, no pinning, no retention. A later pass that
//! tries to keep it in the window would be a different design and should not
//! be added quietly.

use dio_core::axes::Annotated;
use dio_core::scope::WorldScope;
use dio_core::window::WindowedHistory;
use dio_lorebook::lorebook::{LoreError, Lorebook, LorebookStore};
use std::path::Path;

/// Whether this turn opens the session, and so whether the lorebook goes in.
///
/// ⭐ The only argument is the window, deliberately. A character id would turn
/// this into a per-character rule, and the lorebook is not per character.
#[must_use]
/// Whether there is a past worth answering.
///
/// ⭐ The caller is responsible for handing over a *past*. The window the chat
/// loop reads from the store includes the line it just persisted, so the loop
/// strips that turn before asking — see `said_turn_id` in `chat.rs`. Deciding
/// it here instead would have meant this function second-guessing a window it
/// does not know the provenance of, and every attempt to guess cost an
/// injection test.
pub fn history_is_empty(history: &WindowedHistory) -> bool {
    history.turns.is_empty()
}

/// The world's rules as a renderable scope, or `None` when there is no world.
///
/// A project with no lorebook is a real state, not a failure: the prompt is
/// simply built without a world scope, exactly as it was before this feature
/// existed. Turning `NoLorebook` into an error would make an empty lorebook
/// look like a broken install.
#[must_use]
pub fn world_scope(lore: &Lorebook) -> Option<WorldScope> {
    if lore.is_empty() {
        return None;
    }
    Some(WorldScope {
        world_canon: Annotated::new(
            lore.canon.clone(),
            dio_core::axes::Priority::HeadP1,
            dio_core::axes::Compressibility::Compressible,
        ),
        world_rules: lore.rules.as_ref().map(|r| {
            Annotated::new(
                r.clone(),
                dio_core::axes::Priority::HeadP1,
                dio_core::axes::Compressibility::Compressible,
            )
        }),
    })
}

/// Read the current lorebook, treating "none written" as no world.
///
/// Taking a path rather than a repository keeps the policy — *an absent world
/// is not an error* — in one place instead of at every call site, where one of
/// them would eventually turn it into one.
pub fn current_world(db_path: &Path) -> Option<Lorebook> {
    let repo = dio_store::SqliteCharacterMemoryRepository::open(db_path).ok()?;
    match repo.read_lorebook() {
        Ok(lore) => Some(lore),
        Err(LoreError::NoLorebook) => None,
        // ⚠ A real storage failure is *not* swallowed. Returning `None` here
        // would render a world as an unwritten one, and the model would then
        // answer from its own knowledge while the user believes their settings
        // were loaded. Loudly wrong beats quietly wrong.
        Err(e) => {
            eprintln!("⚠ 读取设定集失败：{e}");
            None
        }
    }
}

/// Fill the world scope into `inputs` when this turn opens the session.
///
/// Returns whether the lorebook was injected, so a caller (and a test) can tell
/// the difference between "the first turn of a worldless project" and "the
/// first turn of a world".
pub fn inject_lorebook(
    inputs: &mut dio_core::turn_render::TurnInputs,
    history: &WindowedHistory,
    db_path: &Path,
) -> bool {
    inject_lorebook_for(inputs, history, db_path, None)
}

/// ⭐ feat/worldview: the same injection, with an explicit replay for one turn.
///
/// `replay` is what `take_lore_replay` returned for this turn — that is, the user
/// ran `/lore` and this is the turn that spends it. It exists because the gate
/// above is `history_is_empty`, and a conversation that has run for a hundred
/// turns will never satisfy it again, so without a second door the user's only
/// way to get the world back is to start a new story.
///
/// The flag is consumed by the caller *before* it is read here, so a turn that
/// returns early — an error, an interrupt — still spends it. Spending a replay
/// the user will not notice is the small cost; replaying the world on every
/// later turn is not.
pub fn inject_lorebook_for(
    inputs: &mut dio_core::turn_render::TurnInputs,
    history: &WindowedHistory,
    db_path: &Path,
    replay: Option<Option<String>>,
) -> bool {
    if !history_is_empty(history) && replay.is_none() {
        return false;
    }
    // ⭐ Three states, kept apart. `None` is not armed. `Some(None)` means
    // "inject the lorebook as it stands". `Some(Some(text))` means "inject
    // exactly this, for this turn only".
    //
    // Collapsing the last two into `Option<String>` makes an explicit temporary
    // injection indistinguishable from replaying the world, and the two produce
    // different prompts — which is the entire reason the second exists.
    let lore = match replay {
        Some(Some(text)) => Lorebook {
            canon: text,
            rules: None,
        },
        _ => match current_world(db_path) {
            Some(l) => l,
            None => return false,
        },
    };
    let Some(scope) = world_scope(&lore) else {
        return false;
    };
    inputs.world = Some(scope);
    true
}
