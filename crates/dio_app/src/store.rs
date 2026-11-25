//! Where the memory database lives.
//!
//! # Why this module exists
//!
//! Until it did, `SqliteCharacterMemoryRepository::open` had four callers in
//! the entire workspace and **every one of them was a test opening a
//! `tempfile::tempdir()`**. The memory module had therefore never outlived the
//! process that wrote to it: the database was deleted when the test ended.
//!
//! That is why "every component is green" and "the module is usable" had come
//! apart without anything noticing. A `tempdir` lets a store prove it is
//! correct while never once proving it is *there*.
//!
//! This module is the missing half-sentence: one durable path, resolved once,
//! by the layer that ships.

use std::path::{Path, PathBuf};

use dio_store::{diagnose, FailureKind, SqliteCharacterMemoryRepository, StoreError};

use crate::AppError;

/// Environment variable naming the memory database.
pub const ENV_STORE: &str = "DIORAMA_STORE";

/// File name inside the data root when nothing else names a database.
///
/// Named in `dio_core::paths` rather than here because that module has to
/// recognise a legacy install by its contents, and the two answers must not be
/// free to disagree.
pub const DEFAULT_STORE_FILE: &str = dio_core::paths::DEFAULT_STORE_FILE;

/// Resolve the database path: `--store`, then [`ENV_STORE`], then the data root.
///
/// The data root is [`dio_core::paths::data_dir`]'s answer, which on a machine
/// that already holds `~/.diorama` is `~/.diorama` — the same place this function
/// has always landed — and on a fresh one is the XDG data directory.
///
/// There is deliberately **no** relative fallback such as `./memory.db`. A
/// store found relative to the working directory would mean `remember` and
/// `recall` reach different databases depending on which directory each was
/// run from — and the second one would report an *empty memory* rather than an
/// error, which is the single most expensive way for this to fail. That is why a
/// failure to resolve says which variables would have helped
/// (`DIORAMA_HOME`, `XDG_DATA_HOME`, `HOME`) rather than picking a directory:
/// a GUI started from a desktop file has no predictable working directory to
/// fall back into.
pub fn resolve(explicit: Option<&str>) -> Result<PathBuf, AppError> {
    if let Some(p) = explicit {
        if p.trim().is_empty() {
            return Err(AppError::Usage("--store must not be blank".to_owned()));
        }
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os(ENV_STORE) {
        if !p.is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    let root = dio_core::paths::data_dir().map_err(|e| {
        AppError::Usage(format!(
            "no memory store: {e} Or pass --store <PATH>, or set {ENV_STORE}."
        ))
    })?;
    Ok(root.join(DEFAULT_STORE_FILE))
}

/// Open (creating if absent) the store at `path`.
///
/// The parent directory is created by the store itself, so a first run on a
/// machine that has never held a Diorama memory succeeds rather than reporting
/// a missing data root.
pub fn open(path: &Path) -> Result<SqliteCharacterMemoryRepository, AppError> {
    SqliteCharacterMemoryRepository::open(path).map_err(|e| {
        AppError::Memory(format!(
            "cannot open the memory store at {}: {e}",
            path.display()
        ))
    })
}

/// Resolve the background job queue database path for **one session**:
/// `--store`'s directory + `<stem>.jobs/<session>.db`.
///
/// This is a completely separate file from the memory database to avoid mixing
/// transient job state with memory data.
///
/// # One file per session (#53)
///
/// The queue file used to be a single `memory.jobs.db` shared by every world.
/// That made "switching away pauses this world's work" a filtering problem:
/// every world's jobs sat in one file, so any process that opened it could
/// fetch any world's work, and the code had to remember, on every read, which
/// worlds were switched away. A filter that has to be re-applied everywhere is
/// a filter that will be missed somewhere.
///
/// One file per session makes the isolation structural instead: a process
/// opens the file of the world it is working on, and the other worlds' work is
/// not merely filtered out of its results, it is absent. Switching away is
/// then simply nobody having that world's file open — the pending rows sit
/// there, in their own database, and the next process for that world picks
/// them up. No pause flag to persist, because nothing needs to be told.
///
/// It also makes "delete a world" cheap: the world's jobs *are* the world's
/// file, so removing the file removes exactly its own jobs and no other
/// world's (#54).
///
/// A subdirectory rather than a filename suffix (`memory.jobs.<session>.db`)
/// because a store directory holding one file per world should look like a
/// directory of worlds, not like a flat list of jobs.
///
/// `session` is expected to be already sanitised by the caller (see
/// [`dio_bg_queue::session_of`]); it is used verbatim as a filename here.
pub fn resolve_bg_queue_path_for(
    explicit: Option<&str>,
    session: &str,
) -> Result<PathBuf, AppError> {
    let stem = store_stem(explicit)?;
    let parent = store_parent(explicit)?;
    Ok(parent
        .join(format!("{stem}.jobs"))
        .join(format!("{session}.db")))
}

/// The stem of the store file `--store` names, or the default store's.
fn store_stem(explicit: Option<&str>) -> Result<String, AppError> {
    let store = match explicit {
        Some(p) => {
            if p.trim().is_empty() {
                return Err(AppError::Usage("--store must not be blank".to_owned()));
            }
            PathBuf::from(p)
        }
        None => resolve(None)?,
    };
    store
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::Usage("store must name a database file".to_owned()))
}

/// The directory the queue subdirectory goes in.
fn store_parent(explicit: Option<&str>) -> Result<PathBuf, AppError> {
    let store = match explicit {
        Some(p) => PathBuf::from(p),
        None => resolve(None)?,
    };
    Ok(store.parent().unwrap_or(Path::new("")).to_path_buf())
}

/// 开局读不到本世界的角色名册时，给用户的那条错误。
///
/// 读名册失败不能退回空名单继续跑：名单一空，每个角色在提示词里都成了
/// 「查无此人」，模型可能把它写进记忆（Hark 验收 #21）。所以中止开局，
/// 并尽量说出**原因和办法**。
///
/// 输出是**一行**：前端的退出提示只显示 stderr 最后几行。开头是稳定标签
/// `[E_STORE_*]`，前端以后可以按它做弹窗；后面是中文说明，括号里是原始
/// 错误，给反馈问题时用。
pub fn roster_unreadable(path: &Path, err: &StoreError) -> AppError {
    let kind = refine(path, err.kind().unwrap_or(FailureKind::Other));
    AppError::Memory(format!(
        "[{}] 无法读取这个世界的角色名册：{}（{err}）",
        kind.tag(),
        advice(kind, path)
    ))
}

/// 错误码说不清时，对库文件做一次只读体检。
fn refine(path: &Path, kind: FailureKind) -> FailureKind {
    if kind.worth_diagnosing() {
        diagnose(path).unwrap_or(kind)
    } else {
        kind
    }
}

/// 每一类失败，用户能做什么。
fn advice(kind: FailureKind, path: &Path) -> String {
    let p = path.display();
    match kind {
        FailureKind::Busy => "数据库正被占用。请关闭其他 Diorama 窗口或正在运行的清库脚本；\
             如果库在网盘同步目录里，先暂停同步，再重新打开这个世界。"
            .to_owned(),
        FailureKind::PermissionDenied => {
            format!("没有读写权限。请检查 {p} 及其所在目录的权限，不要把它放在只读位置。")
        }
        FailureKind::CannotOpen | FailureKind::Missing => {
            format!("找不到数据库文件 {p}。如果你移动或删除了它，请放回原处后重新打开这个世界。")
        }
        FailureKind::Replaced => format!(
            "{p} 是一个空库，原来的库可能被删除或替换了。{}",
            backup_hint(path)
        ),
        FailureKind::NewerSchema => "这个库由更新版本的 Diorama 写入，当前程序较旧\
             （例如切换到了旧分支）。请换回较新的版本再打开。"
            .to_owned(),
        FailureKind::SchemaMismatch => format!(
            "库的表结构与当前程序不一致，请确认运行的是最新版本。{}",
            backup_hint(path)
        ),
        FailureKind::Corrupt => format!("数据库文件已损坏。{}", backup_hint(path)),
        FailureKind::DiskFull => "磁盘空间不足。清理磁盘后重新打开这个世界。".to_owned(),
        FailureKind::Io => "读写磁盘出错。请检查磁盘或存储设备后重新打开这个世界。".to_owned(),
        FailureKind::Pool | FailureKind::Other => {
            "没能确定原因。请重启 Diorama；如果反复出现，请把这条信息反馈给开发者。".to_owned()
        }
    }
}

/// 与库同目录、以 `<库文件名>.bak` 开头的最新备份（清库脚本等留下的）。
fn backup_hint(path: &Path) -> String {
    match newest_backup(path) {
        Some(b) => format!(
            "找到备份 {}：关闭 Diorama 后用它替换 {} 即可恢复。",
            b.display(),
            path.display()
        ),
        None => "没有找到同目录下的备份文件。".to_owned(),
    }
}

fn newest_backup(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    let prefix = format!("{}.bak", path.file_name()?.to_string_lossy());
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, p)| p)
}

#[cfg(test)]
mod roster_failure_tests {
    use super::*;

    const ALL: [FailureKind; 12] = [
        FailureKind::Busy,
        FailureKind::PermissionDenied,
        FailureKind::CannotOpen,
        FailureKind::Missing,
        FailureKind::Replaced,
        FailureKind::NewerSchema,
        FailureKind::SchemaMismatch,
        FailureKind::Corrupt,
        FailureKind::DiskFull,
        FailureKind::Io,
        FailureKind::Pool,
        FailureKind::Other,
    ];

    #[test]
    fn every_kind_has_one_line_of_advice() {
        let path = Path::new("/nowhere/memory.db");
        for kind in ALL {
            let text = advice(kind, path);
            assert!(!text.trim().is_empty(), "{kind:?} has no advice");
            assert!(!text.contains('\n'), "{kind:?} advice spans lines: {text}");
        }
    }

    #[test]
    fn a_missing_store_is_diagnosed_and_tagged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("memory.db");
        let err = StoreError::Pool("timed out waiting for connection".to_owned());

        let msg = roster_unreadable(&path, &err).to_string();

        assert!(msg.contains("[E_STORE_MISSING]"), "got: {msg}");
        assert!(msg.contains("角色名册"), "got: {msg}");
        assert!(!msg.contains('\n'), "must be one line: {msg}");
    }

    #[test]
    fn a_kind_the_code_already_knows_is_not_second_guessed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("memory.db"); // does not exist
        assert_eq!(refine(&path, FailureKind::Busy), FailureKind::Busy);
    }

    #[test]
    fn the_newest_backup_beside_the_store_is_offered() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("memory.db");
        let old = dir.path().join("memory.db.bak-old");
        let new = dir.path().join("memory.db.bak-new");
        std::fs::write(&old, b"x").expect("old");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&new, b"x").expect("new");
        std::fs::write(dir.path().join("other.db.bak"), b"x").expect("unrelated");

        assert_eq!(newest_backup(&path), Some(new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_path_wins_over_everything() {
        let p = resolve(Some("/tmp/x.db")).expect("explicit");
        assert_eq!(p, PathBuf::from("/tmp/x.db"));
    }

    #[test]
    fn a_blank_explicit_path_is_a_usage_error_not_a_fallback() {
        assert!(matches!(resolve(Some("   ")), Err(AppError::Usage(_))));
    }

    #[test]
    fn bg_queue_path_same_dir_as_store() {
        let p = resolve_bg_queue_path_for(Some("/tmp/x.db"), "session_00000001").expect("ok");
        assert_eq!(
            p,
            PathBuf::from("/tmp/x.jobs/session_00000001.db"),
            "one queue file per session (#53): the session names the file, so \
             a process that opens it gets exactly one world's work"
        );
    }

    #[test]
    fn bg_queue_path_default() {
        let p = resolve_bg_queue_path_for(None, "session_00000001").expect("ok");
        assert!(
            p.ends_with("memory.jobs/session_00000001.db"),
            "got {:?}",
            p
        );
    }

    #[test]
    fn two_sessions_never_share_a_queue_file() {
        let a = resolve_bg_queue_path_for(Some("/tmp/x.db"), "session_A").expect("ok");
        let b = resolve_bg_queue_path_for(Some("/tmp/x.db"), "session_B").expect("ok");
        assert_ne!(
            a, b,
            "the whole point of the per-session file is that two worlds \
             cannot reach each other's jobs by opening one database"
        );
        assert_eq!(
            a.parent(),
            b.parent(),
            "they are neighbours in the store's jobs directory, not scattered"
        );
    }
}
