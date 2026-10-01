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
use dio_lorebook::lorebook::{Lorebook, LorebookStore};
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
    /// ⭐ Separate from `text` because they answer different questions, and a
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
    /// Database path override.
    pub store: Option<String>,
}

impl LoreArgs {
    /// Parse `lore`'s arguments (everything after the subcommand).
    ///
    /// ⭐ Only two flags, both with defaults, and no required ones. The command
    /// takes no content: it replays what the author already wrote, so there is
    /// nothing to pass. A `--text` here would let a conversation edit the world
    /// by accident, and the plan rules that out — the first lorebook is read-only
    /// and the user edits it by hand.
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        // ⭐ The subcommand is read first, and anything unrecognised is *not* a
        // subcommand — it falls through to the flag loop and is refused there as
        // an unknown option. That keeps `lore --typo` reporting the typo rather
        // than silently replaying the world, which is the failure a default
        // action makes easy otherwise.
        let (action, rest) = match args.first().map(String::as_str) {
            None | Some("-h") | Some("--help") => (LoreAction::Replay, &args[0..]),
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
                "--store" => {
                    store_path = Some(crate::value_after(rest, i, "--store")?);
                }
                "--text" => text = Some(crate::value_after(rest, i, "--text")?),
                "--rules" => rules = Some(crate::value_after(rest, i, "--rules")?),
                "--reason" => reason = Some(crate::value_after(rest, i, "--reason")?),
                "--to" => {
                    let raw = crate::value_after(rest, i, "--to")?;
                    // ⚠ Parsed strictly. `--to 0` and `--to 1.5` reaching the store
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
        LoreAction::Log => run_log(&repo),
        LoreAction::Revert => run_revert(&repo, args),
    }
}

/// Write a new version of the world.
fn run_set(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    // ⚠ `--text` alone is no longer the whole write. It used to be required,
    // because there was nothing else to give it. Now that `--rules` exists, a
    // missing `--text` means "leave the canon as it is" — which is what an
    // author adding one detail to a finished world actually wants, and refusing
    // it would make them restate the canon to add a rule and hope they match it.
    let canon = args
        .text
        .clone()
        .or_else(|| {
            // No canon given: read the current one so a rules-only write keeps
            // the world instead of blanking it.
            repo.read_lorebook()
                .ok()
                .map(|l| l.canon)
                .filter(|c| !c.trim().is_empty())
        })
        .ok_or_else(|| {
            AppError::Usage(
                "lore set: this project has no canon yet — pass --text <TEXT>".to_owned(),
            )
        })?;

    // Blank is refused rather than stored. `Lorebook::is_empty` exists so a
    // project with no world renders as no world rather than as an error; an
    // author who clears the text to "start over" would get a project that
    // silently stops telling the model anything, and the prompt would look the
    // same as one that never had rules.
    if canon.trim().is_empty() {
        return Err(AppError::Usage(
            "lore set: --text must not be blank — a world with no rules is not a world".to_owned(),
        ));
    }
    let rules = args
        .rules
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or_else(|| repo.read_lorebook().ok().and_then(|l| l.rules));
    let reason = args.reason.as_deref().unwrap_or("未说明原因").to_owned();
    let text = &canon;

    let revision = repo
        .write_lorebook(
            &Lorebook {
                canon: canon.clone(),
                rules,
            },
            &reason,
            now(),
        )
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已写入设定集版本 {}（{} 字符）：{}\n",
        revision.version,
        text.chars().count(),
        reason
    ))
}

/// List the version chain, newest first.
fn run_log(repo: &SqliteCharacterMemoryRepository) -> Result<String, AppError> {
    let revisions = repo
        .load_lore_revisions()
        .map_err(|e| AppError::Turn(e.to_string()))?;
    if revisions.is_empty() {
        return Ok("这个项目还没有设定集。\n".to_owned());
    }
    let mut out = String::new();
    for r in revisions.iter().rev() {
        out.push_str(&format!(
            "v{:<4} {:>6} 字符  {}\n",
            r.version,
            r.lore.canon.chars().count(),
            r.reason
        ));
    }
    Ok(out)
}

/// Restore an earlier version, by appending it as a new one.
fn run_revert(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let target = args
        .to
        .ok_or_else(|| AppError::Usage("lore revert requires --to <VERSION>".to_owned()))?;
    let reason = args
        .reason
        .as_deref()
        .map(|r| format!("回退到版本 {target}：{r}"))
        .unwrap_or_else(|| format!("回退到版本 {target}"));

    // ⭐ Appends. The version that was current becomes history, so the mistake
    // that prompted the revert is still readable and the revert is itself
    // undoable. A revert that deleted would be one `lore revert` away from
    // unrecoverable.
    let revision = repo
        .rollback_lorebook(target, &reason, now())
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已回退：版本 {} 现在是版本 {}（{} 字符）。\n被回退掉的版本仍在 `diorama lore log` 里。\n",
        target,
        revision.version,
        revision.lore.canon.chars().count()
    ))
}

/// Arm the replay and report what it will do.
fn run_replay(repo: &SqliteCharacterMemoryRepository, args: &LoreArgs) -> Result<String, AppError> {
    let session = SessionId::new(&args.session);

    // ⭐ Checked before arming. Arming a replay for a world that does not exist
    // would spend the next turn's injection on nothing and report success — the
    // user would see a confirmation and no change in the character.
    let world: Lorebook = repo
        .read_lorebook()
        .map_err(|e| AppError::Turn(e.to_string()))?;
    if world.is_empty() {
        return Ok(
            "这个项目还没有设定集，`/lore` 无从重播。\n用 `diorama cards` 之外的写入路径创建后再试。\n"
                .to_owned(),
        );
    }

    repo.arm_lore_replay(&session, now())
        .map_err(|e| AppError::Turn(e.to_string()))?;

    Ok(format!(
        "已设定下一轮重播设定集（{} 字符，session: {}）。\n下一轮对话里，角色会重新看到这个世界的规则。\n",
        world.canon.chars().count(),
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
