//! 把存储层的失败归成**用户能处理的几类**。
//!
//! 背景（Hark 验收 #21）：`StoreError::Sqlite(String)` 把 rusqlite 的错误
//! 压成字符串，SQLite 自带的错误码就丢了，上层只能打一行英文日志，无法
//! 告诉用户「是另一个窗口占着库」还是「库坏了，用备份恢复」。
//!
//! 做法参照 rusqlite 自己的 [`rusqlite::Error::sqlite_error_code`] 与常见
//! Tauri 应用把 SQLite 错误码透传到界面的做法：**在失败发生处保留错误码**
//! （[`FailureKind::of`]），已经丢了码的（连接池超时等）再对库文件做一次
//! 只读体检（[`diagnose`]）。
//!
//! 这里只给**分类**和稳定的**标签**（`E_STORE_*`）；给人看的文案在
//! `dio_app`，因为那是产品语言，不是存储层的事。

use std::path::Path;

use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::SCHEMA_VERSION;

/// 存储失败的类别。每一类对应用户能做的一件不同的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// 库被别的连接锁着（另一个 Diorama 进程、清库脚本、同步软件）。
    Busy,
    /// 没有读写权限，或库在只读位置。
    PermissionDenied,
    /// 打不开库文件（路径不可达、目录没了）。
    CannotOpen,
    /// 库文件不存在。
    Missing,
    /// 库文件存在但是空库：被删除后重建，或被替换成了别的文件。
    Replaced,
    /// 库是更新版本的 Diorama 写的（例如切回了旧分支）。
    NewerSchema,
    /// 表或列对不上（缺表、缺列），但不属于上面两种。
    SchemaMismatch,
    /// 库文件损坏，或根本不是 SQLite 库。
    Corrupt,
    /// 磁盘满。
    DiskFull,
    /// 其它磁盘 I/O 错误。
    Io,
    /// 连接池拿不到连接，且体检没查出具体原因。
    Pool,
    /// 认不出来。
    Other,
}

impl FailureKind {
    /// 稳定标签，给日志、stderr 和前端匹配用。**改名等于改协议。**
    pub fn tag(self) -> &'static str {
        match self {
            FailureKind::Busy => "E_STORE_BUSY",
            FailureKind::PermissionDenied => "E_STORE_PERMISSION",
            FailureKind::CannotOpen => "E_STORE_CANNOT_OPEN",
            FailureKind::Missing => "E_STORE_MISSING",
            FailureKind::Replaced => "E_STORE_REPLACED",
            FailureKind::NewerSchema => "E_STORE_NEWER_SCHEMA",
            FailureKind::SchemaMismatch => "E_STORE_SCHEMA",
            FailureKind::Corrupt => "E_STORE_CORRUPT",
            FailureKind::DiskFull => "E_STORE_DISK_FULL",
            FailureKind::Io => "E_STORE_IO",
            FailureKind::Pool => "E_STORE_POOL",
            FailureKind::Other => "E_STORE_OTHER",
        }
    }

    /// 从 rusqlite 的错误里读出类别。
    pub fn of(e: &rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => FailureKind::Busy,
            Some(
                ErrorCode::PermissionDenied
                | ErrorCode::ReadOnly
                | ErrorCode::AuthorizationForStatementDenied,
            ) => FailureKind::PermissionDenied,
            Some(ErrorCode::CannotOpen) => FailureKind::CannotOpen,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => FailureKind::Corrupt,
            Some(ErrorCode::DiskFull) => FailureKind::DiskFull,
            Some(ErrorCode::SystemIoFailure) => FailureKind::Io,
            // 缺表缺列在 SQLite 里是通用的 SQLITE_ERROR，只能看消息。
            _ => {
                let msg = e.to_string();
                if msg.contains("no such table") || msg.contains("no such column") {
                    FailureKind::SchemaMismatch
                } else {
                    FailureKind::Other
                }
            }
        }
    }

    /// 体检能不能比这个类别说得更具体。
    ///
    /// 只有「丢了码」或「只知道表对不上」的类别值得体检：缺表时，空库
    /// （被替换）与新版本库给用户的办法完全不同。
    pub fn worth_diagnosing(self) -> bool {
        matches!(
            self,
            FailureKind::Pool | FailureKind::Other | FailureKind::SchemaMismatch
        )
    }
}

/// 失败后对库文件做一次**只读**体检，尽量说出具体原因。
///
/// 只读打开、不建文件、不迁移、不写任何东西。查不出具体原因时返回
/// `None`，调用方保留原来的类别。
pub fn diagnose(path: &Path) -> Option<FailureKind> {
    if !path.exists() {
        return Some(FailureKind::Missing);
    }
    let conn = match Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(conn) => conn,
        Err(e) => return Some(FailureKind::of(&e)),
    };
    // 体检本身不该拖太久：正常读路径已经等过 busy_timeout 了。
    let _ = conn.busy_timeout(std::time::Duration::from_millis(500));
    let version: i64 = match conn.pragma_query_value(None, "user_version", |r| r.get(0)) {
        Ok(v) => v,
        Err(e) => return Some(FailureKind::of(&e)),
    };
    if version == 0 {
        return Some(FailureKind::Replaced);
    }
    if version > SCHEMA_VERSION {
        return Some(FailureKind::NewerSchema);
    }
    match conn.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)) {
        Ok(ok) if ok == "ok" => None,
        Ok(_) => Some(FailureKind::Corrupt),
        Err(e) => Some(FailureKind::of(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    fn sqlite_failure(code: std::os::raw::c_int) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
    }

    #[test]
    fn busy_and_locked_are_busy() {
        assert_eq!(
            FailureKind::of(&sqlite_failure(ffi::SQLITE_BUSY)),
            FailureKind::Busy
        );
        assert_eq!(
            FailureKind::of(&sqlite_failure(ffi::SQLITE_LOCKED)),
            FailureKind::Busy
        );
    }

    #[test]
    fn corrupt_and_not_a_database_are_corrupt() {
        assert_eq!(
            FailureKind::of(&sqlite_failure(ffi::SQLITE_CORRUPT)),
            FailureKind::Corrupt
        );
        assert_eq!(
            FailureKind::of(&sqlite_failure(ffi::SQLITE_NOTADB)),
            FailureKind::Corrupt
        );
    }

    #[test]
    fn a_missing_table_is_a_schema_mismatch() {
        let conn = Connection::open_in_memory().expect("memory db");
        let e = conn
            .query_row("SELECT 1 FROM character_states", [], |r| r.get::<_, i64>(0))
            .expect_err("no such table");
        assert_eq!(FailureKind::of(&e), FailureKind::SchemaMismatch);
    }

    #[test]
    fn every_tag_is_distinct_and_prefixed() {
        let all = [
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
        let mut tags: Vec<_> = all.iter().map(|k| k.tag()).collect();
        assert!(tags.iter().all(|t| t.starts_with("E_STORE_")));
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), all.len());
    }
}
