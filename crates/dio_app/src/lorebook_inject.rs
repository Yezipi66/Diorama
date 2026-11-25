//! Slice 2: injecting the lorebook into a character's opening rounds.
//!
//! # The decision this module makes
//!
//! Whether a turn carries the world's rules. It is one question with a narrow
//! answer: **the first five rounds of the character about to speak, and never a
//! later one.**
//!
//! # Why "fewer than five of the character's rounds" is the whole rule
//!
//! The obvious implementations are both wrong here.
//!
//! - A process-local turn counter resets when the CLI restarts, so a resumed
//!   session would be told it was turn one and get a second injection.
//! - A stored flag needs a field, a migration, and an answer to "what if the
//!   flag and the window disagree" — which is a question that only exists
//!   because the flag was introduced.
//!
//! `WindowedHistory` answers it from data that is already there: a window with
//! fewer than five of the character's rounds means the character is still in
//! their opening, and the window is read from the store every turn, so it
//! survives a restart by construction. No counter, no column, no migration —
//! and the property being checked is literally the thing that decides it.
//!
//! # What "the character's round" is
//!
//! One complete turn of that character: every tool call and the reply. The
//! character's own turns in the window are the round count — **not** the user's
//! turns. A character can be named twice in one user input (two rounds) or not
//! at all across several, and the world's opening belongs to the character, not
//! to the person typing.
//!
//! # Why the opening injections are worth their cost
//!
//! Because they stop. The lorebook is rendered into these turns and nothing
//! does anything to keep it there; as the conversation grows it leaves the
//! sliding window on its own and stops costing tokens. The bound is five
//! rounds, after which the character is expected to have formed their own
//! reading of the world — the background role-world pass lands on the
//! fifth round (`role_world_counter::FIRST_INTERVAL`). That is the whole
//! mechanism — no summarising, no pinning, no retention. A later pass that
//! tries to keep it in the window would be a different design and should not
//! be added quietly.

use dio_core::axes::Annotated;
use dio_core::scope::WorldScope;
use dio_core::window::WindowedHistory;
use dio_lorebook::lorebook::{LoreError, Lorebook, LorebookStore};
use std::path::Path;

/// Whether there is a past worth answering.
///
/// The caller is responsible for handing over a *past*. The window the chat
/// loop reads from the store includes the line it just persisted, so the loop
/// strips that turn before asking — see `said_turn_id` in `chat.rs`. Deciding
/// it here instead would have meant this function second-guessing a window it
/// does not know the provenance of, and every attempt to guess cost an
/// injection test.
#[must_use]
pub fn history_is_empty(history: &WindowedHistory) -> bool {
    history.turns.is_empty()
}

/// Whether this turn is inside the opening window, and so whether the
/// lorebook goes in.
///
/// The window is five **rounds of the character about to speak**, which is a
/// property of the sliding window rather than of the lorebook: a character that
/// has not yet spoken five times is still in their opening, and the rules are
/// still cheap to re-send because they are still on screen. Past five the rules
/// have begun to leave, and re-sending them is what the sliding window exists to
/// avoid.
///
/// A round is one complete turn of that character — every tool call and the
/// reply — so the character's own turns are the round count. It is deliberately
/// **not** the user's turns: a character can be named twice in one user input
/// (two rounds) or not at all across several, and the world's opening belongs to
/// the character, not to the person typing.
///
/// `history_is_empty` is the degenerate case of this — an empty window is the
/// first round — and is kept beside it because a caller that only wants "is this
/// the opening turn" should not have to know the window's size.
#[must_use]
pub fn should_inject_lorebook(
    history: &WindowedHistory,
    character: &dio_core::session::CharacterId,
) -> bool {
    history
        .turns
        .iter()
        .filter(|t| matches!(&t.speaker, dio_core::scope::TurnSpeaker::Character { id } if id == character))
        .count()
        < OPENING_WINDOW
}

/// How many rounds of window count as a session's opening.
///
/// Named rather than inlined so the injector and its test read the same number,
/// and so a change to the window is one edit rather than two that can drift.
const OPENING_WINDOW: usize = 5;

/// The world's rules as a renderable scope, or `None` when there is no world.
///
/// A project with no lorebook is a real state, not a failure: the prompt is
/// simply built without a world scope, exactly as it was before this feature
/// existed. Turning `NoLorebook` into an error would make an empty lorebook
/// look like a broken install.
///
/// # Why there is no `enabled` filter here
///
/// `world_scope` renders the book it is handed and knows nothing about the
/// store. The caller [`inject_lorebook_for`] applies the runtime overrides
/// first, so the entries that reach this function are exactly the ones that
/// should be read. Keeping the filter out of the renderer is what lets a test
/// (and the page) build a scope from a book directly without a database.
///
/// # Chapters and entries render into the two slots `WorldScope` has
///
/// [`WorldScope`] has exactly two strings — a baseline and optional detail —
/// and the lorebook now has an arbitrary number of entries. They are joined
/// rather than truncated: every enabled entry is the world's rules, and
/// dropping all but two would make the number of chapters a silent token
/// budget the author cannot see.
///
/// `world_canon` carries the entries, each as its own labelled line;
/// `world_rules` carries the `keys` of those same entries, because the slot
/// exists for "detail that is true but not universally held" and the trigger
/// words are exactly that. The split is by content, not by chapter: chapters
/// are the author's organisation and nothing here has a use for a boundary.
#[must_use]
pub fn world_scope(lore: &Lorebook) -> Option<WorldScope> {
    let entries: Vec<&dio_lorebook::lorebook::LoreEntry> = lore.entries().collect();
    // A book of blank entries says nothing, and the model would read an empty
    // `world_canon` as "the world has rules and they are this". `Lorebook::is_empty`
    // is the check; an empty chapter list is the same case with a cheaper path.
    if entries.is_empty() || lore.is_empty() {
        return None;
    }
    let canon = render_entries(&entries);
    let rules = render_keys(&entries);
    Some(WorldScope {
        world_canon: Annotated::new(
            canon,
            dio_core::axes::Priority::HeadP1,
            dio_core::axes::Compressibility::Compressible,
        ),
        world_rules: rules.map(|r| {
            Annotated::new(
                r,
                dio_core::axes::Priority::HeadP1,
                dio_core::axes::Compressibility::Compressible,
            )
        }),
    })
}

/// One entry as a line of the world's rules.
///
/// The name is the heading and the content the rule, so a chapter of entries
/// reads as a list rather than a wall of prose. An entry with no name renders
/// as its content alone — a blank heading would be a line of punctuation.
fn render_entry(entry: &dio_lorebook::lorebook::LoreEntry) -> String {
    let content = entry.content.trim();
    if entry.name.trim().is_empty() {
        content.to_owned()
    } else {
        format!("【{}】{}", entry.name.trim(), content)
    }
}

/// Every entry, one per line, in chapter order.
fn render_entries(entries: &[&dio_lorebook::lorebook::LoreEntry]) -> String {
    entries
        .iter()
        .map(|e| render_entry(e))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The trigger words of every entry, as the optional detail slot.
///
/// `None` when no entry has keys, so the scope does not carry an empty string
/// where the model would read "there is detail, and it says nothing". A
/// `keys`-less book is the common case — `lore set --text` writes none — and
/// this is what keeps it from looking like a book with an empty second half.
fn render_keys(entries: &[&dio_lorebook::lorebook::LoreEntry]) -> Option<String> {
    let lines: Vec<String> = entries
        .iter()
        .filter_map(|e| {
            let keys = e
                .keys
                .iter()
                .map(|k| k.trim())
                .filter(|k| !k.is_empty())
                .collect::<Vec<_>>()
                .join("、");
            if keys.is_empty() {
                return None;
            }
            let name = e.name.trim();
            if name.is_empty() {
                Some(keys)
            } else {
                Some(format!("{name}：{keys}"))
            }
        })
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Read the current lorebook, treating "none written" as no world.
///
/// Taking a path rather than a repository keeps the policy — *an absent world
/// is not an error* — in one place instead of at every call site, where one of
/// them would eventually turn it into one.
pub fn current_world(db_path: &Path, session: &dio_core::session::SessionId) -> Option<Lorebook> {
    let repo = dio_store::SqliteCharacterMemoryRepository::open(db_path).ok()?;
    match repo.read_lorebook(session) {
        Ok(lore) => Some(lore),
        Err(LoreError::NoLorebook) => None,
        // A real storage failure is *not* swallowed. Returning `None` here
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
    session: &dio_core::session::SessionId,
    character: &dio_core::session::CharacterId,
) -> bool {
    inject_lorebook_for(inputs, history, db_path, session, None, character)
}

/// feat/worldview: the same injection, with an explicit replay for one turn.
///
/// `replay` is what `take_lore_replay` returned for this turn — that is, the user
/// ran `/lore` and this is the turn that spends it. It exists because the gate
/// above is the opening window, and a conversation that has run for a hundred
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
    session: &dio_core::session::SessionId,
    replay: Option<Option<String>>,
    character: &dio_core::session::CharacterId,
) -> bool {
    if !should_inject_lorebook(history, character) && replay.is_none() {
        return false;
    }
    // Three states, kept apart. `None` is not armed. `Some(None)` means
    // "inject the lorebook as it stands". `Some(Some(text))` means "inject
    // exactly this, for this turn only".
    //
    // Collapsing the last two into `Option<String>` makes an explicit temporary
    // injection indistinguishable from replaying the world, and the two produce
    // different prompts — which is the entire reason the second exists.
    let payload = replay.and_then(|r| r);
    let lore = match payload.as_deref() {
        Some(text) => payload_world(text),
        None => match current_world(db_path, session) {
            Some(l) => l,
            None => return false,
        },
    };
    // `enabled` is applied here, at the injection, and nowhere else. A query
    // must still see every entry — a page that could not would be unable to
    // offer to switch one back on — so the runtime override is read at the one
    // moment it has an effect.
    //
    // A one-turn payload is the user's own words and is not part of the book, so
    // it is not filtered: there is no id for a toggle to address, and silencing
    // it would make `/lore <id> <text>` depend on a switch nobody set for it.
    let lore = if payload.is_some() {
        lore
    } else {
        apply_enabled(db_path, session, lore)
    };
    let Some(scope) = world_scope(&lore) else {
        return false;
    };
    inputs.world = Some(scope);
    true
}

/// A one-turn payload as a one-entry book.
///
/// The payload is the user's own words for this turn, not part of the world, so
/// it gets no entry id that could be toggled and no chapter: an id would let a
/// later toggle silence an injection that is not in the book at all.
fn payload_world(text: &str) -> Lorebook {
    Lorebook::with_entry(dio_lorebook::lorebook::LoreEntry::new(
        REPLAY_ENTRY_ID,
        "",
        text,
        Vec::new(),
    ))
}

/// The id a one-turn payload's single entry carries.
///
/// Reserved and not stored: nothing reads it, and a value that looks like an
/// entry id would invite a caller to toggle it.
const REPLAY_ENTRY_ID: &str = "*replay*";

/// Drop the entries the author has switched off.
///
/// The overrides are read from the store at injection time rather than passed
/// in, because the store is already open for the world itself and a second
/// read would be a second place the two could disagree. A failure to read the
/// overrides is *not* fatal: it degrades to "all entries on", which is the
/// state a book nobody has toggled is already in, and refusing to inject the
/// world because a switch table could not be read would hide the rules the
/// author did write.
fn apply_enabled(
    db_path: &Path,
    session: &dio_core::session::SessionId,
    mut lore: Lorebook,
) -> Lorebook {
    use dio_lorebook::lorebook::EnabledOverrideStore;
    let Ok(repo) = dio_store::SqliteCharacterMemoryRepository::open(db_path) else {
        return lore;
    };
    let Ok(overrides) = repo.load_entry_enabled(session) else {
        return lore;
    };
    for chapter in &mut lore.chapters {
        chapter
            .entries
            .retain(|entry| overrides.get(&entry.id).copied().unwrap_or(true));
    }
    lore
}
