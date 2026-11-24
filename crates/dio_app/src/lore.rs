//! `/lore` — replay the world's rules into the next turn.
//!
//! # Not a viewer
//!
//! The lorebook is a document the author wrote, sitting in the file they typed
//! it into. Printing it back to them answers a question they did not have. What
//! they do have is a character that has stopped behaving as if this world
//! exists, and no way to say so. So the command arms a one-shot flag; the next
//! turn of the conversation injects the world scope exactly as the opening turn
//! did, and the sliding window carries it out again afterwards.
//!
//! # Why it is per session
//!
//! The lorebook is not per session — two people in one room read the same laws.
//! But the *need* to replay it is: the user typed this because this
//! conversation drifted, and a flag that outlived the story would put the world
//! back into a conversation nobody asked about it.
//!
//! # No owner, and why that is not a gap
//!
//! The plan asks for permissions to be derived server-side and never taken from
//! client input. This command takes no owner because a lorebook author is the
//! person holding the project, not a character inside it — the user running the
//! CLI *is* the authority, and there is nothing to check. The mechanism that
//! matters for characters is the marker rebinding in `chat_tools`, and it does
//! not apply to a user command. The trait method says so where a later reader
//! would otherwise go looking for a missing check.

use std::path::PathBuf;

use dio_core::session::SessionId;
use dio_lorebook::lorebook::{Chapter, LoreEntry, Lorebook, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

use crate::{store, AppError, DEFAULT_SESSION};

/// What `diorama lore` was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoreAction {
    /// Replay the world into the next turn. The default, so `diorama lore` alone
    /// is the thing a user reaches for mid-conversation — typing a subcommand
    /// they have to remember is the wrong shape for that.
    Replay,
    /// Write a new version of the world.
    Set,
    /// List the version chain.
    Log,
    /// Restore an earlier version by appending it.
    Revert,
    /// Print usage. Never writes, never arms — asking a command what it does
    /// should not change the story.
    Help,
}

/// Arguments for `lore`.
#[derive(Debug, Clone)]
pub struct LoreArgs {
    /// Which operation.
    pub action: LoreAction,
    /// The world's canon, for `Set`: what every character treats as true.
    pub text: Option<String>,
    /// Optional detail that is true but not universally held, for `Set`.
    ///
    /// Separate from `text` because they answer different questions, and a
    /// writer with only `--text` had no way to say the second thing at all. The
    /// field existed in the store, in the composer and on the page.
    pub rules: Option<String>,
    /// Why this version, for `Set` and `Revert`. Kept rather than derived so an
    /// audit can say why the world changed without diffing the prose.
    pub reason: Option<String>,
    /// The version to restore, for `Revert`.
    pub to: Option<u64>,
    /// The story to arm, for `Replay`.
    pub session: String,
    /// Who to put back on the world, for `Replay`. Absent means the whole
    /// session, which is the `'*'` row — the CLI predates per-character replays
    /// and a script arming "the next turn" has no character to name.
    pub character: Option<String>,
    /// Database path override.
    pub store: Option<String>,
}

const USAGE: &str = "\
diorama lore                 下一轮重新读设定集（全部角色）
diorama lore --character ID  只让某个角色重新读
diorama lore set --text T    改写 canon
diorama lore set --rules R   改写 rules
diorama lore log             列出版本链
diorama lore revert --to N   把第 N 版重新追加为最新版
对话内：/lore <角色ID> [@文件|文本]  只让该角色下一轮注入一次";

impl LoreArgs {
    /// Parse `lore`'s arguments (everything after the subcommand).
    ///
    /// Only two flags, both with defaults, and no required ones. The command
    /// takes no content: it replays what the author already wrote, so there is
    /// nothing to pass. A `--text` here would let a conversation edit the world
    /// by accident, and the plan rules that out — the first lorebook is read-only
    /// and the user edits it by hand.
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        // The subcommand is read first, and anything unrecognised is *not* a
        // subcommand — it falls through to the flag loop and is refused there as
        // an unknown option. That keeps `lore --typo` reporting the typo rather
        // than silently replaying the world, which is the failure a default
        // action makes easy otherwise.
        let (action, rest) = match args.first().map(String::as_str) {
            // `--help` used to land here and *replay the world* — asking a
            // command what it does used to change the story. Anyone tabbing
            // through a terminal walked into it.
            // Bare `diorama lore` stays a replay: mid-conversation that is
            // what someone means. Only the explicit help flags print help —
            // those used to fall into the same arm, so asking the command what
            // it does used to change the story.
            None => (LoreAction::Replay, &args[0..]),
            // `rest` is empty, not `&args[0..]`. The flag loop would otherwise
            // see `--help` again on its way through and refuse it as an unknown
            // option, so the help flag would report that help does not exist.
            Some("-h") | Some("--help") => (LoreAction::Help, &args[0..0]),
            Some("replay") => (LoreAction::Replay, &args[1..]),
            Some("set") => (LoreAction::Set, &args[1..]),
            Some("log") | Some("history") => (LoreAction::Log, &args[1..]),
            Some("revert") => (LoreAction::Revert, &args[1..]),
            Some(other) if other.starts_with('-') => (LoreAction::Replay, &args[0..]),
            Some(other) => {
                return Err(AppError::Usage(format!(
                    "unknown lore subcommand '{other}' (try `diorama lore --help`)"
                )))
            }
        };

        let mut session = DEFAULT_SESSION.to_owned();
        let mut character: Option<String> = None;
        let mut store_path: Option<String> = None;
        let mut text: Option<String> = None;
        let mut rules: Option<String> = None;
        let mut reason: Option<String> = None;
        let mut to: Option<u64> = None;

        let mut i = 0;
        while i < rest.len() {
            let flag = rest[i].as_str();
            match flag {
                "--session" => {
                    session = crate::value_after(rest, i, "--session")?;
                }
                // Only `replay` has a character. `lore set --character ID`
                // used to be accepted and silently ignored while still
                // rewriting the *global* canon — which reads as "that
                // character's world was set" and is not. Flags that do not
                // apply to the chosen subcommand are refused rather than
                // dropped, because a silently ignored flag is worse than a
                // loud one: it leaves the user believing something happened.
                // Only `replay` has a character. `lore set --character ID`
                // used to be accepted and silently ignored while still
                // rewriting the *global* canon — which reads as "that
                // character's world was set" and is not. A flag that does not
                // apply to the chosen subcommand is refused rather than
                // dropped, because a silently ignored flag is worse than a
                // loud one: it leaves the user believing something happened.
                "--character" if action == LoreAction::Replay => {
                    character = Some(crate::value_after(rest, i, "--character")?);
                }
                "--character" => {
                    return Err(AppError::Usage(
                        "--character 只对 lore replay 有意义（它决定哪一角色下一轮重新读）"
                            .to_owned(),
                    ));
                }
                "--store" => {
                    store_path = Some(crate::value_after(rest, i, "--store")?);
                }
                "--text" => text = Some(crate::value_after(rest, i, "--text")?),
                "--rules" => rules = Some(crate::value_after(rest, i, "--rules")?),
                "--reason" => reason = Some(crate::value_after(rest, i, "--reason")?),
                "--to" => {
                    let raw = crate::value_after(rest, i, "--to")?;
                    // Parsed strictly. `--to 0` and `--to 1.5` reaching the store
                    // as a truncated integer would restore a version nobody named,
                    // and a rollback is not a thing to guess at.
                    to = Some(raw.parse::<u64>().map_err(|_| {
                        AppError::Usage(format!("--to needs a whole version number, got '{raw}'"))
                    })?);
                }
                other if other.starts_with('-') => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for lore (try --help)"
                    )));
                }
                other => {
                    return Err(AppError::Usage(format!(
                        "unexpected argument '{other}' for lore — set takes --text, revert takes \
                         --to, and replay takes neither"
                    )));
                }
            }
            i += 2;
        }

        Ok(Self {
            action,
            text,
            rules,
            reason,
            to,
            session,
            character,
            store: store_path,
        })
    }
}

/// Run one `lore` subcommand.
pub fn run_lore(args: &LoreArgs) -> Result<String, AppError> {
    let path: PathBuf = store::resolve(args.store.as_deref())?;
    let repo: SqliteCharacterMemoryRepository = store::open(&path)?;

    match args.action {
        LoreAction::Replay => run_replay(&repo, args),
        LoreAction::Set => run_set(&repo, args),
        LoreAction::Log => run_log(&repo, args),
        LoreAction::Revert => run_revert(&repo, args),
        LoreAction::Help => Ok(USAGE.to_owned()),
    }
}

/// Write a new version of the world.
fn run_set(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let session = SessionId::new(&args.session);
    // Neither field given is a no-op that still costs a revision. The write
    // is append-only, so nothing is lost — but the version number moves and
    // every `revert --to` after it is off by one from what the author counted.
    // A typo'd flag name then looks like it edited nothing, which is exactly
    // what it did.
    if args.text.is_none() && args.rules.is_none() {
        return Err(AppError::Usage(
            "lore set 需要 --text 或 --rules 之一（都不给就什么都不写）".to_owned(),
        ));
    }
    // `--text` alone is no longer the whole write. It used to be required,
    // because there was nothing else to give it. Now that `--rules` exists, a
    // missing `--text` means "leave the rules as they are" — which is what an
    // author adding one detail to a finished world actually wants, and refusing
    // it would make them restate the world to add a rule and hope they match it.
    //
    // Both flags name **entries**, so a write keeps the entry ids it is editing
    // and adds one for the field that is new. That is what lets a toggle
    // survive the edit: an entry rewritten in place is the same entry, and a
    // flag pointing at it still points at it.
    let current = repo.read_lorebook(&session).ok();
    let text = args
        .text
        .clone()
        .or_else(|| {
            // No text given: keep the world's first entry so a rules-only write
            // keeps it instead of blanking it.
            current
                .as_ref()
                .and_then(|l| l.entries().next().map(|e| e.content.clone()))
                .filter(|c| !c.trim().is_empty())
        })
        .ok_or_else(|| {
            AppError::Usage(
                "lore set: this project has no world yet — pass --text <TEXT>".to_owned(),
            )
        })?;

    // Blank is refused rather than stored. `Lorebook::is_empty` exists so a
    // project with no world renders as no world rather than as an error; an
    // author who clears the text to "start over" would get a project that
    // silently stops telling the model anything, and the prompt would look the
    // same as one that never had rules.
    if text.trim().is_empty() {
        return Err(AppError::Usage(
            "lore set: --text must not be blank — a world with no rules is not a world".to_owned(),
        ));
    }
    let rules = args
        .rules
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or_else(|| {
            // No rules given: the world's second entry, if it had one. A
            // book with a single entry keeps one, rather than gaining a blank
            // second one the author never asked for.
            current.as_ref().and_then(|l| {
                l.entries()
                    .nth(1)
                    .map(|e| e.content.clone())
                    .filter(|c| !c.trim().is_empty())
            })
        });
    let reason = args.reason.as_deref().unwrap_or("未说明原因").to_owned();

    let lore = build_book(&current, &text, rules.as_deref());
    let revision = repo
        .write_lorebook(&session, &lore, &reason, now())
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已写入设定集版本 {}（{} 字符）：{}\n",
        revision.version,
        lore.entries()
            .map(|e| e.content.chars().count())
            .sum::<usize>(),
        reason
    ))
}

/// The book a `lore set` writes: the current entries with up to two replaced.
///
/// Ids are carried over for the entries that keep their position, and a fresh
/// id is minted for the field that did not exist. Carrying the id is the whole
/// reason a toggle survives an edit — see [`dio_lorebook::lorebook`].
fn build_book(current: &Option<Lorebook>, text: &str, rules: Option<&str>) -> Lorebook {
    let mut entries: Vec<LoreEntry> = current
        .as_ref()
        .map(|l| l.entries().cloned().collect())
        .unwrap_or_default();
    if entries.is_empty() {
        entries.push(LoreEntry::new(
            next_entry_id(&entries),
            "设定",
            text,
            Vec::new(),
        ));
    } else {
        entries[0].content = text.to_owned();
    }
    match rules {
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
        None => {
            // A rules-only write that had no rules leaves the book alone; a
            // write that had them and did not name them keeps them, which is
            // what "leave the rest as it is" means.
        }
    }
    Lorebook {
        chapters: vec![Chapter {
            id: "ch_world".to_owned(),
            title: String::new(),
            entries,
        }],
    }
}

/// An id no current entry is using.
///
/// Derived from the entries present rather than a counter: the CLI is one
/// process per command, and a counter would have to be stored to be stable.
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

/// List the version chain, newest first.
fn run_log(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let session = SessionId::new(&args.session);
    let revisions = repo
        .load_lore_revisions(&session)
        .map_err(|e| AppError::Turn(e.to_string()))?;
    if revisions.is_empty() {
        return Ok("这个项目还没有设定集。\n".to_owned());
    }
    let mut out = String::new();
    for r in revisions.iter().rev() {
        out.push_str(&format!(
            "v{:<4} {:>6} 字符  {}\n",
            r.version,
            book_chars(&r.lore),
            r.reason
        ));
    }
    Ok(out)
}

/// The prose a book holds, across its chapters.
///
/// The number the version list reports, and deliberately not the number of
/// entries: it is what an author compares between versions, and "this version is
/// 4000 characters" is the fact they are asking for.
fn book_chars(lore: &Lorebook) -> usize {
    lore.entries().map(|e| e.content.chars().count()).sum()
}

/// Restore an earlier version, by appending it as a new one.
fn run_revert(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let session = SessionId::new(&args.session);
    let target = args
        .to
        .ok_or_else(|| AppError::Usage("lore revert requires --to <VERSION>".to_owned()))?;
    let reason = args
        .reason
        .as_deref()
        .map(|r| format!("回退到版本 {target}：{r}"))
        .unwrap_or_else(|| format!("回退到版本 {target}"));

    // Appends. The version that was current becomes history, so the mistake
    // that prompted the revert is still readable and the revert is itself
    // undoable. A revert that deleted would be one `lore revert` away from
    // unrecoverable.
    let revision = repo
        .rollback_lorebook(&session, target, &reason, now())
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已回退：版本 {} 现在是版本 {}（{} 字符）。\n被回退掉的版本仍在 `diorama lore log` 里。\n",
        target,
        revision.version,
        book_chars(&revision.lore)
    ))
}

/// Arm the replay and report what it will do.
fn run_replay(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let session = SessionId::new(&args.session);

    // Checked before arming. Arming a replay for a world that does not exist
    // would spend the next turn's injection on nothing and report success — the
    // user would see a confirmation and no change in the character.
    let world: Lorebook = repo
        .read_lorebook(&session)
        .map_err(|e| AppError::Turn(e.to_string()))?;
    if world.is_empty() {
        return Ok(
            "这个项目还没有设定集，`/lore` 无从重播。\n用 `diorama cards` 之外的写入路径创建后再试。\n"
                .to_owned(),
        );
    }

    // `--character` names who to put back on the world; without it the whole
    // session is armed, which is what this command did before per-character
    // replays existed and what a script with no character in hand wants.
    let target = args
        .character
        .clone()
        .unwrap_or_else(|| dio_lorebook::lorebook::REPLAY_ALL.to_owned());
    repo.arm_lore_replay(&session, &target, None, now())
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已设定下一轮重播设定集（{} 字符，session: {}）。\n下一轮对话里，角色会重新看到这个世界的规则。\n",
        book_chars(&world),
        session.as_str()
    ))
}

/// A timestamp for the arm, from the same clock the rest of the store uses.
///
/// Falls back to 0 rather than erroring: the column is `NOT NULL` because a
/// missing timestamp should be conspicuous in a dump, and 0 is conspicuous. A
/// failed clock read is not a reason to refuse to replay a world.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
