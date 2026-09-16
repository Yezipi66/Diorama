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

use dio_store::SqliteCharacterMemoryRepository;

use crate::AppError;

/// Environment variable naming the memory database.
pub const ENV_STORE: &str = "DIORAMA_STORE";

/// Path under `$HOME` used when nothing else names a database.
pub const DEFAULT_STORE_SUFFIX: &str = ".diorama/memory.db";

/// Resolve the database path: `--store`, then [`ENV_STORE`], then `$HOME`.
///
/// There is deliberately **no** relative fallback such as `./memory.db`. A
/// store found relative to the working directory would mean `remember` and
/// `recall` reach different databases depending on which directory each was
/// run from — and the second one would report an *empty memory* rather than an
/// error, which is the single most expensive way for this to fail.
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
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            AppError::Usage(format!(
                "no memory store: $HOME is unset, so the default path cannot be built. \
                 Pass --store <PATH> or set {ENV_STORE}."
            ))
        })?;
    Ok(PathBuf::from(home).join(DEFAULT_STORE_SUFFIX))
}

/// Open (creating if absent) the store at `path`.
///
/// The parent directory is created by the store itself, so a first run on a
/// machine that has never held a Diorama memory succeeds rather than reporting
/// a missing `~/.diorama`.
pub fn open(path: &Path) -> Result<SqliteCharacterMemoryRepository, AppError> {
    SqliteCharacterMemoryRepository::open(path).map_err(|e| {
        AppError::Memory(format!(
            "cannot open the memory store at {}: {e}",
            path.display()
        ))
    })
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
}
