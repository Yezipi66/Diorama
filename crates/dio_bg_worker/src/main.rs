//! Background worker binary — polls the queue and processes jobs.
//!
//! Run standalone: `cargo run -p dio_bg_worker`
//! Or spawn in-process from dio app.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dio_bg_queue::queue::{JobKind, Queue, QueueConfig};
use dio_bg_queue::worker::{Worker, WorkerConfig};

mod handlers;
use handlers::JobHandlers;

fn main() {
    env_logger::init();

    let db_path = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".diorama/background_jobs.db");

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
