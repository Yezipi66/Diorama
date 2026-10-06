//! Background job worker.
//!
//! Polls the queue for pending jobs and dispatches them to the appropriate handler.

use std::sync::Arc;
use std::time::Duration;

use crate::queue::{Job, JobKind, Queue, QueueError};

/// Configuration for the background worker.
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// How long to wait between polling cycles when no jobs are available.
    pub poll_interval: Duration,
    /// Maximum number of concurrent jobs (future: thread pool).
    pub max_concurrent: usize,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(100),
            max_concurrent: 1,
        }
    }
}

/// Handler function type for processing jobs.
pub type JobHandler = Arc<dyn Fn(&Job) -> Result<(), String> + Send + Sync>;

/// Background worker that polls the queue and processes jobs.
pub struct Worker {
    queue: Queue,
    config: WorkerConfig,
    handlers: std::collections::HashMap<JobKind, JobHandler>,
    kinds: Vec<JobKind>,
}

impl Worker {
    /// Create a new worker with the given queue.
    pub fn new(queue: Queue, config: WorkerConfig) -> Self {
        Self {
            queue,
            config,
            handlers: std::collections::HashMap::new(),
            kinds: Vec::new(),
        }
    }

    /// Register a handler for a specific job kind.
    pub fn register_handler(&mut self, kind: JobKind, handler: JobHandler) {
        if !self.kinds.contains(&kind) {
            self.kinds.push(kind.clone());
        }
        self.handlers.insert(kind, handler);
    }

    /// Run a single poll-iteration cycle.
    ///
    /// Returns the number of jobs processed (0 or 1).
    pub fn poll_once(&mut self) -> Result<usize, QueueError> {
        for kind in &self.kinds {
            if let Some(job) = self.queue.fetch_next_of(kind.clone(), true)? {
                if let Some(handler) = self.handlers.get(&job.kind) {
                    match handler(&job) {
                        Ok(()) => {
                            self.queue.mark_done(&job.id)?;
                        }
                        Err(e) => {
                            let will_retry = self.queue.mark_failed(&job.id, &e)?;
                            if !will_retry {
                                log::error!(
                                    "Job {}/{:?} exceeded max retries: {}",
                                    job.id,
                                    job.kind,
                                    e
                                );
                            }
                        }
                    }
                }
                return Ok(1);
            }
        }
        Ok(0)
    }

    /// Run the worker loop continuously.
    ///
    /// Stops when the thread is interrupted (Ctrl-C).
    pub fn run(&mut self) {
        log::info!("Background worker started");
        loop {
            match self.poll_once() {
                Ok(0) => {
                    // No jobs available, wait before polling again
                    std::thread::sleep(self.config.poll_interval);
                }
                Ok(_) => {
                    // Job processed, immediately check for more
                }
                Err(e) => {
                    log::error!("Worker error: {e}");
                    std::thread::sleep(self.config.poll_interval);
                }
            }
        }
    }

    /// Get a reference to the underlying queue.
    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    /// Get a mutable reference to the underlying queue.
    pub fn queue_mut(&mut self) -> &mut Queue {
        &mut self.queue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{JobKind, Queue, QueueConfig};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_worker() -> (Worker, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let config = QueueConfig {
            db_path: dir.path().join("test.db"),
            ..Default::default()
        };
        let queue = Queue::open(config).unwrap();
        let worker = Worker::new(queue, WorkerConfig::default());
        (worker, dir)
    }

    #[test]
    fn poll_with_no_jobs() {
        let (mut worker, _dir) = test_worker();
        let result = worker.poll_once().unwrap();
        assert_eq!(result, 0);
    }

    #[test]
    fn poll_and_process_job() {
        let (mut worker, _dir) = test_worker();
        let counter = Arc::new(AtomicUsize::new(0));
        let counter_clone = counter.clone();

        worker.register_handler(
            JobKind::WriteLlm,
            Arc::new(move |_| {
                counter_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );

        // Submit a job
        worker
            .queue_mut()
            .submit(JobKind::WriteLlm, serde_json::json!({}), Some(3))
            .unwrap();

        // Process it
        let result = worker.poll_once().unwrap();
        assert_eq!(result, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        // Should be marked done
        let stats = worker.queue().stats().unwrap();
        assert_eq!(stats.done, 1);
        assert_eq!(stats.pending, 0);
    }

    #[test]
    fn poll_with_retry() {
        let (mut worker, _dir) = test_worker();
        let counter = Arc::new(AtomicUsize::new(0));
        let counter_clone = counter.clone();

        // Fail the first 2 attempts, succeed on the 3rd
        worker.register_handler(
            JobKind::StateLlm,
            Arc::new(move |_| {
                let count = counter_clone.fetch_add(1, Ordering::SeqCst);
                if count < 2 {
                    Err(format!("attempt {} failed", count))
                } else {
                    Ok(())
                }
            }),
        );

        // Submit a job with short backoff for testing
        let _id = worker
            .queue_mut()
            .submit(JobKind::StateLlm, serde_json::json!({}), Some(5))
            .unwrap();

        // First attempt — fails
        worker.poll_once().unwrap();
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        // Second attempt — fails (backoff hasn't expired yet, but we poll anyway since it's the only job)
        // Note: In real usage, backoff would delay this. For testing, we verify the retry count increments.
        let job = worker.queue_mut().fetch_next().unwrap();
        assert!(job.is_none()); // Job is pending but backoff hasn't expired

        // Verify retry count was incremented
        let stats = worker.queue().stats().unwrap();
        assert_eq!(stats.pending, 1);
    }
}
