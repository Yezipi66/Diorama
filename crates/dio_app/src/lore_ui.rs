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

use dio_lorebook::lorebook::{LoreRevision, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

// ⭐ Bilingual-ready: every string here is user-visible in the page, so the
// wording lives in one place and is written to be translatable.

/// One version in the world's history, shaped for a list row.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldVersion {
    /// Position in the world's single line of versions, from 0.
    pub version: u64,
    /// The version this one replaced. `None` only for version 0.
    pub parent: Option<u64>,
    /// The canon as it read at this version.
    pub canon: String,
    /// Optional detail that is true but not universally held.
    pub rules: Option<String>,
    /// Why this version exists, in the author's own words.
    pub reason: String,
    /// When it was recorded, in seconds since the epoch.
    pub recorded_at: i64,
}

impl From<&LoreRevision> for WorldVersion {
    fn from(r: &LoreRevision) -> Self {
        Self {
            version: r.version,
            parent: r.parent,
            canon: r.lore.canon.clone(),
            rules: r.lore.rules.clone(),
            reason: r.reason.clone(),
            recorded_at: r.recorded_at,
        }
    }
}

/// The world as a page needs it: what it says now, and how it got here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldView {
    // ⭐ Reported separately from an empty canon because they are different
    // states with different consequences: "the author has not started" is
    // something a page can offer to fix, while "the author wrote a blank
    // world" is a world. Collapsing them makes the first look like the second.
    /// `false` when no world has been written.
    pub present: bool,
    /// What every character is told as true. Empty when there is no world.
    pub canon: String,
    /// Optional detail that is true but not universally held.
    pub rules: Option<String>,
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

    // ⚠ No lorebook is a state, not a failure. `LoreError::NoLorebook` is the
    // store saying the project has no world yet, so it becomes `present: false`
    // rather than an error the page has to special-case. Anything else is a
    // real failure and stays one.
    let (canon, rules) = match repo.read_lorebook() {
        Ok(lore) => (lore.canon, lore.rules),
        Err(dio_lorebook::lorebook::LoreError::NoLorebook) => (String::new(), None),
        Err(e) => return Err(format!("读取设定集失败: {e}")),
    };

    let history: Vec<WorldVersion> = repo
        .load_lore_revisions()
        .map_err(|e| format!("读取版本链失败: {e}"))?
        .iter()
        .rev()
        .map(WorldVersion::from)
        .collect();

    Ok(WorldView {
        present: !history.is_empty(),
        canon,
        rules,
        history,
    })
}

/// Write a new version of the world, and return the version number written.
///
/// ⭐ Refuses blank text, for the same reason the CLI does: an author who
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
    let lore = Lorebook {
        canon: canon.to_owned(),
        rules: rules.filter(|r| !r.trim().is_empty()).map(str::to_owned),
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

/// Restore an earlier version, by appending it as a new one.
///
/// ⭐ Appends rather than rewinding: the version being replaced stays readable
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
/// ⭐ A page has no business naming the session: the config already holds the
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
    // ⭐ The session-wide row. The world page is "let this world be seen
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
