//! Background worker binary — polls the queue and processes jobs.
//!
//! Run standalone: `cargo run -p dio_bg_worker`
//! Or spawn in-process from dio app.
//!
//! # Which queue the standalone binary opens
//!
//! **Not the interactive app's.** Since #53 the app's jobs live beside the world
//! they belong to, at `<store-dir>/<stem>.jobs/<session>.db` — built by
//! `dio_app::store::resolve_bg_queue_path_for` and drained by the app's own
//! lanes. This binary's default is its **own** single file,
//! `<data root>/background_jobs.db`, for a worker run by hand against jobs queued
//! by hand. Someone reading this main as "the app's worker" would conclude it is
//! watching a queue nothing writes to; it is not, and it never was.
//!
//! `--db <PATH>`, then `DIORAMA_BG_DB`, then that default. There is no fallback
//! to the working directory: a worker that silently opened
//! `./background_jobs.db` would process whichever queue the shell happened to be
//! standing in, and report an idle one while the real queue filled up somewhere
//! else — the failure is a healthy-looking process doing nothing, which is the
//! slowest kind to notice.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dio_bg_queue::queue::{JobKind, Queue, QueueConfig};
use dio_bg_queue::worker::{Worker, WorkerConfig};

mod handlers;
use handlers::JobHandlers;

/// This binary's own queue file, inside the data root.
const DEFAULT_DB_FILE: &str = "background_jobs.db";

/// Environment variable naming the queue database.
const ENV_BG_DB: &str = "DIORAMA_BG_DB";

fn main() {
    env_logger::init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let db_path = match queue_db_path(&args) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("dio_bg_worker: {e}");
            std::process::exit(1);
        }
    };

    let queue_config = QueueConfig {
        db_path: db_path.clone(),
        ..Default::default()
    };

    let queue = match Queue::open(queue_config) {
        Ok(q) => q,
        Err(e) => {
            eprintln!("Failed to open queue database at {db_path:?}: {e}");
            std::process::exit(1);
        }
    };

    let worker_config = WorkerConfig {
        poll_interval: Duration::from_millis(100),
        max_concurrent: 1,
    };

    let mut worker = Worker::new(queue, worker_config);

    // Register handlers
    let handlers = Arc::new(JobHandlers::new());
    let write_handlers = handlers.clone();
    worker.register_handler(
        JobKind::WriteLlm,
        Arc::new(move |job| write_handlers.handle_write_llm(job)),
    );
    let state_handlers = handlers.clone();
    worker.register_handler(
        JobKind::StateLlm,
        Arc::new(move |job| state_handlers.handle_state_llm(job)),
    );

    // Print initial stats
    if let Ok(stats) = worker.queue().stats() {
        log::info!(
            "Worker started. Queue: {} pending, {} running, {} failed, {} done",
            stats.pending,
            stats.running,
            stats.failed,
            stats.done
        );
    }

    worker.run();
}

/// This worker's queue database: `--db <PATH>`, then [`ENV_BG_DB`], then the
/// data root.
///
/// A failure to resolve the data root is an `Err` and therefore exit 1, not a
/// directory picked out of thin air: a worker pointed at the wrong database is a
/// worker that reports an idle queue forever while the real one fills up, which
/// looks like a healthy process and is the slowest failure to notice.
fn queue_db_path(args: &[String]) -> Result<PathBuf, String> {
    let mut explicit: Option<String> = None;
    let mut iter = args.iter().cloned();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--db" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--db needs a <PATH>".to_owned())?;
                if value.trim().is_empty() {
                    return Err("--db must not be blank".to_owned());
                }
                if explicit.is_some() {
                    return Err("--db was given twice".to_owned());
                }
                explicit = Some(value);
            }
            other => {
                // A typo here is not harmless: `--dbb /path` would leave the
                // worker on its default database, reading a different queue from
                // the one the operator meant.
                return Err(format!(
                    "unrecognised argument '{other}' (this worker takes --db <PATH>)"
                ));
            }
        }
    }
    if let Some(path) = explicit {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = std::env::var_os(ENV_BG_DB).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    Ok(dio_core::paths::data_dir()
        .map_err(|e| e.to_string())?
        .join(DEFAULT_DB_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_explicit_db_wins_without_consulting_the_environment() {
        let path = queue_db_path(&argv(&["--db", "/srv/queue.db"])).expect("--db answers");
        assert_eq!(path, PathBuf::from("/srv/queue.db"));
    }

    #[test]
    fn a_missing_or_blank_db_value_is_refused() {
        assert!(
            queue_db_path(&argv(&["--db"]))
                .unwrap_err()
                .contains("needs")
        );
        assert!(
            queue_db_path(&argv(&["--db", "   "]))
                .unwrap_err()
                .contains("blank")
        );
    }

    #[test]
    fn a_repeated_db_is_refused_rather_than_the_second_one_winning() {
        let err = queue_db_path(&argv(&["--db", "/a.db", "--db", "/b.db"])).unwrap_err();
        assert!(err.contains("twice"), "{err}");
    }

    /// Silently ignoring a mistyped flag would put the worker on its default
    /// database while the operator believed it was watching another queue.
    #[test]
    fn an_unrecognised_argument_is_an_error_naming_what_the_worker_takes() {
        let err = queue_db_path(&argv(&["--data", "/x.db"])).unwrap_err();
        assert!(err.contains("--db"), "{err}");
    }

    #[test]
    fn no_arguments_resolves_a_root_or_says_which_variable_is_missing() {
        // Deterministic either way: an absolute path, or a message naming a knob.
        match queue_db_path(&argv(&[])) {
            Ok(path) => assert!(path.is_absolute(), "{path:?}"),
            Err(message) => assert!(message.contains('$'), "{message}"),
        }
    }
}
