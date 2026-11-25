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

use std::collections::HashSet;
use std::path::Path;

use dio_core::session::SessionId;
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

/// One chapter as a page sends it to be written.
///
/// The write-side twin of [`WorldChapter`], minus the runtime `enabled` flag:
/// the switch is not part of a version, and a page editing the tree has no
/// business sending it. That is [`set_entry_enabled`], and mixing the two
/// would put a present-tense fact into the chain that answers "what did we
/// change our minds about".
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldChapterInput {
    /// The chapter's stable id, or empty for a chapter the page is adding.
    ///
    /// Empty is the signal for "new", and gets an id from the store. A
    /// non-empty id is kept as sent, so the page's outline addresses the
    /// chapter it means; a duplicate within the same save is minted instead,
    /// because two chapters sharing an id would leave the tree with no way to
    /// address either of them.
    #[serde(default)]
    pub id: String,
    /// The chapter's own heading. Empty for an untitled chapter.
    #[serde(default)]
    pub title: String,
    /// The entries, in the order the author wrote them.
    #[serde(default)]
    pub entries: Vec<WorldEntryInput>,
}

/// One entry as a page sends it to be written.
///
/// The write-side twin of [`WorldEntry`], minus `enabled`, for the reason
/// above.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldEntryInput {
    /// The entry's stable id, or empty for an entry the page is adding.
    ///
    /// Empty is the signal for "new", and gets an id from the store. A
    /// non-empty id is kept as sent, so the runtime switch that addresses the
    /// entry survives the edit; a duplicate within the same save is minted
    /// instead, for the same reason as a duplicate chapter id.
    #[serde(default)]
    pub id: String,
    /// What the rule is called.
    pub name: String,
    /// The rule itself.
    pub content: String,
    /// The words that should bring it to mind.
    #[serde(default)]
    pub keys: Vec<String>,
}

fn open(store_path: &Path) -> Result<SqliteCharacterMemoryRepository, String> {
    SqliteCharacterMemoryRepository::open(store_path).map_err(|e| format!("无法打开存储: {e}"))
}

/// Read the world and its history.
pub fn view_world(store_path: &Path, session: &SessionId) -> Result<WorldView, String> {
    let repo = open(store_path)?;

    // No lorebook is a state, not a failure. `LoreError::NoLorebook` is the
    // store saying the project has no world yet, so it becomes `present: false`
    // rather than an error the page has to special-case. Anything else is a
    // real failure and stays one.
    let lore = match repo.read_lorebook(session) {
        Ok(lore) => lore,
        Err(dio_lorebook::lorebook::LoreError::NoLorebook) => Lorebook::new(),
        Err(e) => return Err(format!("读取设定集失败: {e}")),
    };
    let enabled = repo
        .load_entry_enabled(session)
        .map_err(|e| format!("读取条目开关失败: {e}"))?;

    let history: Vec<WorldVersion> = repo
        .load_lore_revisions(session)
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
    session: &SessionId,
    canon: &str,
    rules: Option<&str>,
    reason: &str,
) -> Result<u64, String> {
    if canon.trim().is_empty() && rules.unwrap_or_default().trim().is_empty() {
        return Err("设定集不能为空".to_owned());
    }
    let repo = open(store_path)?;
    // The current entries, so an id survives an edit. A toggle addresses an
    // entry, and an entry whose id moved would leave the toggle pointing at
    // nothing — which is the failure the whole runtime-override design avoids.
    let current: Vec<LoreEntry> = repo
        .read_lorebook(session)
        .ok()
        .map(|l| l.entries().cloned().collect())
        .unwrap_or_default();
    let mut entries = current.clone();
    if entries.is_empty() {
        entries.push(LoreEntry::new(
            next_entry_id(&entries),
            "设定",
            canon,
            Vec::new(),
        ));
    } else {
        entries[0].content = canon.to_owned();
    }
    match rules.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            if entries.len() > 1 {
                entries[1].content = r.to_owned();
            } else {
                entries.push(LoreEntry::new(
                    next_entry_id(&entries),
                    "细则",
                    r,
                    Vec::new(),
                ));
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
    repo.write_lorebook(session, &lore, reason, now())
        .map(|r| r.version)
        .map_err(|e| format!("写入设定集失败: {e}"))
}

/// Write the whole chapter tree as one new version, and return its number.
///
/// The page sends the tree as it should read, not a diff: this is a replace,
/// not a merge. An id the page sends is kept, so the runtime switch that
/// addresses an entry survives the edit, and a chapter the page collapses and
/// re-adds is still the chapter it was. An empty id is a row the page is
/// adding, and gets an id from the same generator the CLI uses
/// ([`next_entry_id`]), so an id is always the store's to hand out rather than
/// the page's to invent.
///
/// Refuses a book that says nothing, for the same reason [`set_world`] does:
/// a saved-but-blank world and a world that was never written produce the same
/// prompt, and the author would have no way to tell the two apart.
pub fn save_world(
    store_path: &Path,
    session: &SessionId,
    chapters: &[WorldChapterInput],
    reason: &str,
) -> Result<u64, String> {
    let repo = open(store_path)?;
    // The current book, so an id survives an edit. `NoLorebook` is the fresh
    // project, which is an empty current book rather than a failure; any other
    // error is a real one and stays one.
    let current = match repo.read_lorebook(session) {
        Ok(lore) => lore,
        Err(dio_lorebook::lorebook::LoreError::NoLorebook) => Lorebook::new(),
        Err(e) => return Err(format!("读取设定集失败: {e}")),
    };

    let revisions = repo
        .load_lore_revisions(session)
        .map_err(|e| format!("读取版本链失败: {e}"))?;
    // 删除后的 id 仍被历史版本和运行时开关引用，不能发给新条目。
    let mut used_chapter_ids: HashSet<String> = revisions
        .iter()
        .flat_map(|r| &r.lore.chapters)
        .map(|c| c.id.clone())
        .chain(chapters.iter().map(|c| c.id.clone()))
        .collect();
    let mut used_entry_ids: HashSet<String> = revisions
        .iter()
        .flat_map(|r| r.lore.entries())
        .map(|e| e.id.clone())
        .chain(
            chapters
                .iter()
                .flat_map(|c| &c.entries)
                .map(|e| e.id.clone()),
        )
        .collect();
    used_entry_ids.extend(
        repo.load_entry_enabled(session)
            .map_err(|e| format!("读取条目开关失败: {e}"))?
            .into_keys(),
    );
    // The starting point [`next_entry_id_from`] uses: one past the number of
    // entries already on the chain, which is what the CLI's generator does.
    // Kept entries do not raise it — they were already counted when the chain
    // was written, or are new ids the page chose rather than ones we minted.
    let mut entry_id_count = current.entries().count() as u64 + 1;
    let mut seen_chapter_ids = HashSet::new();
    let mut seen_entry_ids = HashSet::new();

    let mut new_chapters = Vec::with_capacity(chapters.len());
    for input in chapters {
        // A non-empty id is kept; an empty one is a row the page is adding.
        // A duplicate is a page bug, and silently writing two chapters with
        // one id would leave the tree with no way to address either of them.
        let keep = !input.id.trim().is_empty() && !seen_chapter_ids.contains(&input.id);
        let chapter_id = if keep {
            input.id.clone()
        } else {
            next_chapter_id(&used_chapter_ids)
        };
        seen_chapter_ids.insert(chapter_id.clone());
        used_chapter_ids.insert(chapter_id.clone());

        let mut entries = Vec::with_capacity(input.entries.len());
        for entry_input in &input.entries {
            // Same rule for an entry, and the reason is stronger: a toggle
            // addresses an entry by id, so an id that moved would leave the
            // switch pointing at nothing.
            let keep =
                !entry_input.id.trim().is_empty() && !seen_entry_ids.contains(&entry_input.id);
            let entry_id = if keep {
                entry_input.id.clone()
            } else {
                let id = next_entry_id_from(entry_id_count, &used_entry_ids);
                entry_id_count += 1;
                id
            };
            seen_entry_ids.insert(entry_id.clone());
            used_entry_ids.insert(entry_id.clone());
            entries.push(LoreEntry::new(
                entry_id,
                entry_input.name.clone(),
                entry_input.content.clone(),
                entry_input.keys.clone(),
            ));
        }

        new_chapters.push(Chapter {
            id: chapter_id,
            title: input.title.clone(),
            entries,
        });
    }

    let lore = Lorebook {
        chapters: new_chapters,
    };
    // 空设定集与「从未写过设定」在提示词里完全一样：模型读不到任何规则。
    // 作者清空正文可能只是想重写，落库后却会变成静默失效，所以在这里拒写。
    if lore.is_empty() {
        return Err("设定集不能为空".to_owned());
    }
    let reason = if reason.trim().is_empty() {
        "未说明原因"
    } else {
        reason
    };
    repo.write_lorebook(session, &lore, reason, now())
        .map(|r| r.version)
        .map_err(|e| format!("写入设定集失败: {e}"))
}

/// An id no current or newly written chapter is using.
///
/// `ch_` rather than `lore_`: a chapter and an entry are different kinds of
/// thing, and sharing a namespace would make their ids comparable when they
/// are not.
fn next_chapter_id(used: &HashSet<String>) -> String {
    let mut n = 1u64;
    loop {
        let id = format!("ch_{n:04}");
        if !used.contains(&id) {
            return id;
        }
        n += 1;
    }
}

/// An id no entry in `used` is using, counting from `n`.
///
/// The one generator both writers go through: [`next_entry_id`] for a slice of
/// entries, and the page's tree save for the set of ids already spoken for.
/// Keeping the shape in one place means a CLI save and a page save mint the
/// same `lore_NNNN` ids from the same sequence.
fn next_entry_id_from(n: u64, used: &HashSet<String>) -> String {
    let mut n = n;
    loop {
        let id = format!("lore_{n:04}");
        if !used.contains(&id) {
            return id;
        }
        n += 1;
    }
}

/// An id no current entry is using.
fn next_entry_id(entries: &[LoreEntry]) -> String {
    let used: HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
    next_entry_id_from(entries.len() as u64 + 1, &used)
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
pub fn set_entry_enabled(
    store_path: &Path,
    session: &SessionId,
    entry_id: &str,
    enabled: bool,
) -> Result<(), String> {
    let repo = open(store_path)?;
    let lore = repo
        .read_lorebook(session)
        .map_err(|e| format!("读取设定集失败: {e}"))?;
    if lore.entry(entry_id).is_none() {
        return Err(format!("设定集里没有条目 {entry_id}"));
    }
    repo.write_entry_enabled(session, entry_id, enabled)
        .map_err(|e| format!("写入条目开关失败: {e}"))
}

/// Restore an earlier version, by appending it as a new one.
///
/// Appends rather than rewinding: the version being replaced stays readable
/// and the revert is itself revertible. A revert that rewound would make the
/// mistake that prompted it unrecoverable, which is the opposite of what a
/// version chain is for.
pub fn revert_world(
    store_path: &Path,
    session: &SessionId,
    to: u64,
    reason: &str,
) -> Result<u64, String> {
    let repo = open(store_path)?;
    // Checked here rather than letting the store's error through, so a page can
    // say "there is no version 9" instead of surfacing a store error string.
    if repo
        .read_lorebook_version(session, to)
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
    repo.rollback_lorebook(session, to, &reason, now())
        .map(|r| r.version)
        .map_err(|e| format!("回退失败: {e}"))
}

/// Arm a one-shot replay of the world into `session`'s next turn.
///
/// The page names the world explicitly: the left column is a world picker, so
/// "which world is this for" is a choice the user made, not a fact to be read
/// off the running config. Arming a world nobody is in is allowed and inert —
/// the flag waits for that world's next turn.
///
/// Arming twice does not queue two replays — the flag is one row, and a second
/// arm overwrites the first. That is why this returns no boolean: there is
/// nothing for a caller to distinguish, and a returned `bool` would invite a
/// page to show "already armed" as a state worth reporting.
pub fn arm_replay(store_path: &Path, session: &SessionId) -> Result<(), String> {
    let repo = open(store_path)?;
    // The session-wide row. The world page is "let this world be seen
    // again", not "let this character see it again" — there is no character on
    // the page to aim at. A per-character caller uses its id instead.
    repo.arm_lore_replay(session, dio_lorebook::lorebook::REPLAY_ALL, None, now())
        .map_err(|e| format!("设定召回失败: {e}"))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 这些用例只关心「一个世界里的读写」，世界 id 只是一个键。
    fn world() -> SessionId {
        SessionId::new("story_00000001")
    }

    /// A fresh store per test, so no test reads another's world.
    fn store() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("world.db");
        (dir, path)
    }

    fn entry(id: &str, name: &str, content: &str, keys: &[&str]) -> WorldEntryInput {
        WorldEntryInput {
            id: id.to_owned(),
            name: name.to_owned(),
            content: content.to_owned(),
            keys: keys.iter().map(|k| k.to_string()).collect(),
        }
    }

    fn chapter(id: &str, title: &str, entries: Vec<WorldEntryInput>) -> WorldChapterInput {
        WorldChapterInput {
            id: id.to_owned(),
            title: title.to_owned(),
            entries,
        }
    }

    #[test]
    fn saving_the_tree_round_trips_at_a_new_version() {
        let (_dir, db) = store();
        let chapters = vec![
            chapter(
                "ch_geo",
                "地理",
                vec![
                    entry("e_mountain", "北境", "北境多山。", &["北境", "山"]),
                    entry("e_river", "南方", "南方水路纵横。", &["南方"]),
                ],
            ),
            chapter(
                "ch_power",
                "势力",
                vec![entry("e_wei", "魏国", "魏国危在旦夕。", &["魏国"])],
            ),
        ];

        let version = save_world(&db, &world(), &chapters, "as authored").expect("save");
        assert_eq!(version, 0, "the first version is 0");

        let v = view_world(&db, &world()).expect("read back");
        assert!(v.present);
        assert_eq!(v.chapters.len(), 2, "both chapters survive");
        assert_eq!(v.chapters[0].id, "ch_geo");
        assert_eq!(v.chapters[0].title, "地理");
        assert_eq!(v.chapters[0].entries[0].id, "e_mountain");
        assert_eq!(v.chapters[0].entries[0].name, "北境");
        assert_eq!(v.chapters[0].entries[0].content, "北境多山。");
        assert_eq!(v.chapters[0].entries[0].keys, vec!["北境", "山"]);
        assert_eq!(v.chapters[0].entries[1].id, "e_river");
        assert_eq!(v.chapters[1].id, "ch_power");
        assert_eq!(v.chapters[1].entries[0].id, "e_wei");

        // A second save is a new version, and the ids the page named survive it.
        let version = save_world(&db, &world(), &chapters, "改主意了").expect("second save");
        assert_eq!(version, 1, "each save is a new version");
        let v = view_world(&db, &world()).expect("read");
        assert_eq!(v.history.len(), 2, "two versions on the chain");
        assert_eq!(v.history[0].version, 1, "newest first");
        assert_eq!(v.chapters[0].entries[0].id, "e_mountain");
    }

    #[test]
    fn a_switch_changes_only_the_switch() {
        let (_dir, db) = store();
        save_world(
            &db,
            &world(),
            &[chapter(
                "ch_geo",
                "地理",
                vec![
                    entry("e_mountain", "北境", "北境多山。", &[]),
                    entry("e_river", "南方", "南方水路纵横。", &[]),
                ],
            )],
            "v0",
        )
        .expect("save");

        set_entry_enabled(&db, &world(), "e_mountain", false).expect("switch off");

        let v = view_world(&db, &world()).expect("read");
        assert_eq!(v.enabled.get("e_mountain"), Some(&false));
        assert_eq!(v.enabled.get("e_river"), None, "untouched reads as on");
        assert_eq!(v.history.len(), 1, "a switch is not a version");
        assert!(
            v.chapters[0].entries.iter().any(|e| e.id == "e_mountain"),
            "a switch is not a deletion"
        );
    }

    #[test]
    fn a_book_that_says_nothing_is_refused() {
        let (_dir, db) = store();
        let err = save_world(&db, &world(), &[], "清空").expect_err("no chapters");
        assert!(err.contains("不能为空"), "the message says why: {err}");
        let err = save_world(
            &db,
            &world(),
            &[chapter(
                "ch_geo",
                "地理",
                vec![entry("", "北境", "   ", &[])],
            )],
            "空白",
        )
        .expect_err("blank content");
        assert!(err.contains("不能为空"), "the message says why: {err}");
        assert!(
            !view_world(&db, &world()).expect("read").present,
            "nothing was written"
        );
    }
}
