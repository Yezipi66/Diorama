//! The four operations a world page needs, as functions a UI can call.
//!
//! # Why this file exists separately from the CLI
//!
//! `lore.rs` answers to arguments on a command line: it parses subcommands,
//! formats prose for a terminal, and returns a `String` meant to be printed.
//! None of that is usable from a page, and the interesting parts — refusing a
//! blank world, appending rather than rewinding on a revert, keeping the reason
//! — are buried in private functions between the parsing and the printing.
//!
//! So a UI would either re-implement those rules (and drift) or parse the
//! terminal output back (and lose every error). This file exposes them directly.
//!
//! # What is deliberately the same as the CLI
//!
//! Same store, same validation, same append-on-revert. `/lore set` and this
//! write the same world through the same code path; a rule changed here is
//! changed for both. What differs is only the shape of what comes back: a
//! value the page can render, rather than a sentence a terminal shows.
//!
//! # Not a permission layer
//!
//! Nothing here takes or checks an owner, and the plan's reason still stands:
//! a lorebook author is the person holding the project, not a character inside
//! it. What is missing is a *second* reader — a server, another user — and
//! until one exists there is nobody to refuse. Adding a local owner field here
//! would be a permission system that checks nothing, and worse than none: the
//! next reader would take it for one.

use std::path::Path;

use dio_lorebook::lorebook::{
    Chapter, EnabledOverrideStore, LoreEntry, LoreRevision, Lorebook, LorebookStore,
};
use dio_store::SqliteCharacterMemoryRepository;

// Bilingual-ready: every string here is user-visible in the page, so the
// wording lives in one place and is written to be translatable.

/// One version in the world's history, shaped for a list row.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldVersion {
    /// Position in the world's single line of versions, from 0.
    pub version: u64,
    /// The version this one replaced. `None` only for version 0.
    pub parent: Option<u64>,
    /// The entries as they read at this version, in chapter order.
    pub chapters: Vec<WorldChapter>,
    /// Why this version exists, in the author's own words.
    pub reason: String,
    /// When it was recorded, in seconds since the epoch.
    pub recorded_at: i64,
}

/// One chapter of a past version, shaped for a list row.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldChapter {
    /// The chapter's stable id, so a page can address it without its title.
    pub id: String,
    /// The chapter's own heading. Empty for an untitled chapter.
    pub title: String,
    /// The entries, in the order they were written.
    pub entries: Vec<WorldEntry>,
}

/// One entry of a past version.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldEntry {
    /// The entry's stable id, so a page can address it without its name.
    pub id: String,
    /// What the rule is called.
    pub name: String,
    /// The rule itself.
    pub content: String,
    /// The words that should bring it to mind.
    pub keys: Vec<String>,
    /// Whether the author has this entry switched on.
    ///
    /// A **query** field, reported as stored: it does not filter the list. A
    /// page that could not see a disabled entry could not offer to turn it back
    /// on, which is the one action that needs it visible.
    pub enabled: bool,
}

impl From<&LoreEntry> for WorldEntry {
    fn from(e: &LoreEntry) -> Self {
        Self {
            id: e.id.clone(),
            name: e.name.clone(),
            content: e.content.clone(),
            keys: e.keys.clone(),
            enabled: e.enabled,
        }
    }
}

impl From<&Chapter> for WorldChapter {
    fn from(c: &Chapter) -> Self {
        Self {
            id: c.id.clone(),
            title: c.title.clone(),
            entries: c.entries.iter().map(WorldEntry::from).collect(),
        }
    }
}

impl From<&LoreRevision> for WorldVersion {
    fn from(r: &LoreRevision) -> Self {
        Self {
            version: r.version,
            parent: r.parent,
            chapters: r.lore.chapters.iter().map(WorldChapter::from).collect(),
            reason: r.reason.clone(),
            recorded_at: r.recorded_at,
        }
    }
}

/// The world as a page needs it: what it says now, and how it got here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldView {
    // Reported separately from an empty book because they are different
    // states with different consequences: "the author has not started" is
    // something a page can offer to fix, while "the author wrote a blank
    // world" is a world. Collapsing them makes the first look like the second.
    /// `false` when no world has been written.
    pub present: bool,
    /// The chapters as they read now, entries included. Empty when there is no
    /// world.
    pub chapters: Vec<WorldChapter>,
    /// The runtime switches, as entry id → enabled.
    ///
    /// Kept beside the book rather than folded into it because the two have
    /// different lifetimes: a chapter is history, a switch is now. A page that
    /// read `chapters[].entries[].enabled` as the switch would be unable to
    /// tell "this version had it off" from "the author has it off".
    pub enabled: std::collections::HashMap<String, bool>,
    /// Newest first, so a page renders the current version at the top without
    /// reversing. Empty when there is no world.
    pub history: Vec<WorldVersion>,
}

fn open(store_path: &Path) -> Result<SqliteCharacterMemoryRepository, String> {
    SqliteCharacterMemoryRepository::open(store_path).map_err(|e| format!("无法打开存储: {e}"))
}

/// Read the world and its history.
pub fn view_world(store_path: &Path) -> Result<WorldView, String> {
    let repo = open(store_path)?;

    // No lorebook is a state, not a failure. `LoreError::NoLorebook` is the
    // store saying the project has no world yet, so it becomes `present: false`
    // rather than an error the page has to special-case. Anything else is a
    // real failure and stays one.
    let lore = match repo.read_lorebook() {
        Ok(lore) => lore,
        Err(dio_lorebook::lorebook::LoreError::NoLorebook) => Lorebook::new(),
        Err(e) => return Err(format!("读取设定集失败: {e}")),
    };
    let enabled = repo
        .load_entry_enabled()
        .map_err(|e| format!("读取条目开关失败: {e}"))?;

    let history: Vec<WorldVersion> = repo
        .load_lore_revisions()
        .map_err(|e| format!("读取版本链失败: {e}"))?
        .iter()
        .rev()
        .map(WorldVersion::from)
        .collect();

    Ok(WorldView {
        present: !history.is_empty(),
        chapters: lore.chapters.iter().map(WorldChapter::from).collect(),
        enabled,
        history,
    })
}

/// Write a new version of the world, and return the version number written.
///
/// Refuses blank text, for the same reason the CLI does: an author who
/// clears the box to "start over" would otherwise get a project that silently
/// stops telling the model anything, and the resulting prompt is identical to
/// one that never had rules. The author would have no way to tell that from
/// having emptied it on purpose, and a page gives no second chances.
pub fn set_world(
    store_path: &Path,
    canon: &str,
    rules: Option<&str>,
    reason: &str,
) -> Result<u64, String> {
    if canon.trim().is_empty() && rules.unwrap_or_default().trim().is_empty() {
        return Err("设定集不能为空：没有规则的世界不是世界".to_owned());
    }
    let repo = open(store_path)?;
    // The current entries, so an id survives an edit. A toggle addresses an
    // entry, and an entry whose id moved would leave the toggle pointing at
    // nothing — which is the failure the whole runtime-override design avoids.
    let current: Vec<LoreEntry> = repo
        .read_lorebook()
        .ok()
        .map(|l| l.entries().cloned().collect())
        .unwrap_or_default();
    let mut entries = current.clone();
    if entries.is_empty() {
        entries.push(LoreEntry::new(next_entry_id(&entries), "设定", canon, Vec::new()));
    } else {
        entries[0].content = canon.to_owned();
    }
    match rules.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            if entries.len() > 1 {
                entries[1].content = r.to_owned();
            } else {
                entries.push(LoreEntry::new(next_entry_id(&entries), "细则", r, Vec::new()));
            }
        }
        // A rules field the page left empty means "no rules", which is a world
        // with one entry — not a world with a blank second one.
        None => entries.truncate(1),
    }
    let lore = Lorebook {
        chapters: vec![Chapter {
            id: "ch_world".to_owned(),
            title: String::new(),
            entries,
        }],
    };
    let reason = if reason.trim().is_empty() {
        "未说明原因"
    } else {
        reason
    };
    repo.write_lorebook(&lore, reason, now())
        .map(|r| r.version)
        .map_err(|e| format!("写入设定集失败: {e}"))
}

/// An id no current entry is using.
fn next_entry_id(entries: &[LoreEntry]) -> String {
    let mut n = entries.len() as u64 + 1;
    loop {
        let id = format!("lore_{n:04}");
        if entries.iter().all(|e| e.id != id) {
            return id;
        }
        n += 1;
    }
}

/// Switch one entry on or off, without writing a version.
///
/// # Why this is not a write
///
/// A toggle is not an edit. Nothing was rewritten, and putting it in the chain
/// would put "author switched 地理 off" beside "author rewrote 地理" in the one
/// list that answers "what did we change our minds about" — and it would advance
/// the version number, so every `revert --to` the author counted would move.
///
/// The flag is keyed by entry id and lives in its own table, so it survives a
/// write and a rollback: a restored version keeps the author's switches. An id
/// that does not exist is refused rather than stored — a switch for an entry
/// nobody wrote is a row that can never take effect, and it would read as
/// "off" for whatever entry later took that id.
pub fn set_entry_enabled(store_path: &Path, entry_id: &str, enabled: bool) -> Result<(), String> {
    let repo = open(store_path)?;
    let lore = repo
        .read_lorebook()
        .map_err(|e| format!("读取设定集失败: {e}"))?;
    if lore.entry(entry_id).is_none() {
        return Err(format!("设定集里没有条目 {entry_id}"));
    }
    repo.write_entry_enabled(entry_id, enabled)
        .map_err(|e| format!("写入条目开关失败: {e}"))
}

/// Restore an earlier version, by appending it as a new one.
///
/// Appends rather than rewinding: the version being replaced stays readable
/// and the revert is itself revertible. A revert that rewound would make the
/// mistake that prompted it unrecoverable, which is the opposite of what a
/// version chain is for.
pub fn revert_world(store_path: &Path, to: u64, reason: &str) -> Result<u64, String> {
    let repo = open(store_path)?;
    // Checked here rather than letting the store's error through, so a page can
    // say "there is no version 9" instead of surfacing a store error string.
    if repo
        .read_lorebook_version(to)
        .map_err(|e| format!("读取版本失败: {e}"))?
        .is_none()
    {
        return Err(format!("没有版本 {to} 可以回退"));
    }
    let reason = if reason.trim().is_empty() {
        format!("回退到版本 {to}")
    } else {
        format!("回退到版本 {to}：{reason}")
    };
    repo.rollback_lorebook(to, &reason, now())
        .map(|r| r.version)
        .map_err(|e| format!("回退失败: {e}"))
}

/// Arm a one-shot replay of the world into `session`'s next turn.
///
/// A page has no business naming the session: the config already holds the
/// conversation the user is looking at, and a session passed in from the
/// frontend would let the page arm a replay for a conversation nobody is in.
/// The session is read from the running config, the same rule `get_role_world`
/// follows.
///
/// Arming twice does not queue two replays — the flag is one row, and a second
/// arm overwrites the first. That is why this returns no boolean: there is
/// nothing for a caller to distinguish, and a returned `bool` would invite a
/// page to show "already armed" as a state worth reporting.
pub fn arm_replay(store_path: &Path, session: &str) -> Result<(), String> {
    let repo = open(store_path)?;
    // The session-wide row. The world page is "let this world be seen
    // again", not "let this character see it again" — there is no character on
    // the page to aim at. A per-character caller uses its id instead.
    repo.arm_lore_replay(
        &dio_core::session::SessionId::new(session),
        dio_lorebook::lorebook::REPLAY_ALL,
        None,
        now(),
    )
    .map_err(|e| format!("设定召回失败: {e}"))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}
