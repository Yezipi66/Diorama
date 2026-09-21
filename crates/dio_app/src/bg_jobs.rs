//! In-process consumer for the SQLite background job queue (BUG-3 fix).
//!
//! The chat process is the queue's *only* consumer in the normal case: jobs
//! submitted by the chat loop are processed by a thread spawned right here,
//! so memories and state changes actually happen without any external worker
//! binary. The separate `dio_bg_worker` binary remains as an operator tool
//! for draining a queue while no chat is running.
//!
//! Results flow back over an mpsc channel; the chat loop drains them at the
//! top of each user turn ([`BgJobRunner::drain`]). State changes are applied
//! to the kernel on the main thread — the kernel never crosses a thread
//! boundary.
//!
//! Failure contract (matches the queue rules: no dead-letter, everything is
//! processed):
//! - A job whose *store* broke returns `Err` from its handler, so the queue
//!   schedules an exponential-backoff retry. Nothing is dropped.
//! - A model refusal (`Extracted::Declined`) is a *successful* job: the
//!   watermark did not move, and the next trigger re-reads the same segment.
//! - A state-LLM failure returns `Err` and is retried by the queue.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use dio_bg_queue::queue::Job;
use dio_bg_queue::worker::{Worker, WorkerConfig};
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::session::position::{filter_witness_view, CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_core::CharacterCard;
use dio_llm::WriteModel;
use dio_store::SqliteCharacterMemoryRepository;

use crate::extract::{extract_if_due, Extracted};
use crate::state_llm::{StateChange, StateLlm};

/// What a finished background job reports back to the chat loop.
#[derive(Debug)]
pub enum BgJobOutcome {
    /// A write_llm pass finished. `Declined`/`NotDue` are successes — see the
    /// module docs for why they must not be retried by the queue.
    WriteDone {
        /// Whose memory the pass ran for.
        character: CharacterId,
        /// What the pass found.
        result: Extracted,
    },
    /// A write_llm pass hit a store error; the queue will retry it.
    WriteTrouble {
        /// Whose memory the pass was for.
        character: CharacterId,
        /// User-safe description of the store trouble.
        error: String,
    },
    /// A state_llm pass proposed changes (possibly none).
    StateEvaluated {
        /// Confirmed changes, ready to apply to the kernel.
        changes: Vec<StateChange>,
    },
    /// A state_llm pass failed; the queue will retry it.
    StateTrouble {
        /// User-safe description of the failure.
        error: String,
    },
}

/// The in-process queue consumer. Drop it to stop the thread (in-flight jobs
/// finish first; anything left `running` is recovered on the next open).
pub struct BgJobRunner {
    result_rx: Receiver<BgJobOutcome>,
    stop_tx: Sender<()>,
    handle: Option<JoinHandle<()>>,
}

impl BgJobRunner {
    /// Spawn the consumer thread.
    ///
    /// `queue_path` is the same SQLite file the chat loop submits to; SQLite
    /// admits multiple connections, so the runner opens its own. `repo` is
    /// cloned (the r2d2 pool is shared — the same pattern the old background
    /// extraction thread used). `state_llm` is moved in: after this point the
    /// main loop only *submits* state jobs, it never calls the model itself.
    pub fn spawn<X>(
        queue_path: PathBuf,
        repo: SqliteCharacterMemoryRepository,
        writer: Option<X>,
        state_llm: Option<Box<dyn StateLlm>>,
        poll_interval: Duration,
    ) -> Self
    where
        X: WriteModel + Send + Sync + Clone + 'static,
    {
        let queue = match Queue::open(QueueConfig {
            db_path: queue_path,
            ..Default::default()
        }) {
            Ok(q) => q,
            Err(e) => {
                // ⭐ Bilingual-ready: runner unavailable means jobs stay
                // pending on disk — nothing is lost, but nothing progresses
                // until the next chat starts (or dio_bg_worker is run).
                eprintln!("⚠ 后台队列消费者启动失败（任务将保留在队列中）: {e}");
                return Self::broken();
            }
        };

        let (result_tx, result_rx) = channel::<BgJobOutcome>();
        let (stop_tx, stop_rx) = channel::<()>();

        let mut worker = Worker::new(
            queue,
            WorkerConfig {
                poll_interval,
                max_concurrent: 1,
            },
        );

        if let Some(w) = writer {
            let write_repo = repo.clone();
            let write_tx = result_tx.clone();
            worker.register_handler(JobKind::WriteLlm, Arc::new(move |job| {
                handle_write(job, &write_repo, &w, &write_tx)
            }));
        }
        if let Some(state) = state_llm {
            let state_arc: Arc<dyn StateLlm> = Arc::from(state);
            let state_repo = repo.clone();
            let state_tx = result_tx.clone();
            worker.register_handler(JobKind::StateLlm, Arc::new(move |job| {
                handle_state(job, &state_repo, &state_arc, &state_tx)
            }));
        }

        let handle = std::thread::spawn(move || {
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                match worker.poll_once() {
                    Ok(0) => std::thread::sleep(poll_interval),
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });

        Self {
            result_rx,
            stop_tx,
            handle: Some(handle),
        }
    }

    /// Take every outcome that has arrived so far, without blocking.
    pub fn drain(&self) -> Vec<BgJobOutcome> {
        let mut out = Vec::new();
        while let Ok(o) = self.result_rx.try_recv() {
            out.push(o);
        }
        out
    }

    /// A runner whose thread could not start. `drain` always returns empty;
    /// jobs stay queued on disk.
    fn broken() -> Self {
        let (tx, rx) = channel::<BgJobOutcome>();
        drop(tx);
        let (stop_tx, stop_rx) = channel::<()>();
        drop(stop_rx);
        Self {
            result_rx: rx,
            stop_tx,
            handle: None,
        }
    }
}

impl Drop for BgJobRunner {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Process one WriteLlm job: run the extraction pass for one character.
fn handle_write<X: WriteModel>(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    writer: &X,
    tx: &Sender<BgJobOutcome>,
) -> Result<(), String> {
    let session = job
        .payload
        .get("session_id")
        .and_then(|v| v.as_str())
        .ok_or("missing session_id")?;
    let character = job
        .payload
        .get("character_id")
        .and_then(|v| v.as_str())
        .ok_or("missing character_id")?;
    let character =
        CharacterId::try_new(character).map_err(|e| format!("bad character_id: {e}"))?;
    let card: Option<CharacterCard> = match job.payload.get("card") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("bad card: {e}"))?,
        None => None,
    };

    // A fresh clone per attempt: the handler is `Fn`, and the r2d2 pool is
    // shared, so this is cheap and safe alongside the main thread's repo.
    let mut repo = repo.clone();
    let session = SessionId::new(session);
    match extract_if_due(&mut repo, &session, &character, writer, &mut (), card.as_ref()) {
        Ok(result) => {
            let _ = tx.send(BgJobOutcome::WriteDone { character, result });
            Ok(())
        }
        Err(e) => {
            let _ = tx.send(BgJobOutcome::WriteTrouble {
                character,
                error: e.to_string(),
            });
            Err(e.to_string())
        }
    }
}

/// Process one StateLlm job: evaluate from every character's perspective and
/// report confirmed changes back.
fn handle_state(
    job: &Job,
    repo: &SqliteCharacterMemoryRepository,
    state_llm: &Arc<dyn StateLlm>,
    tx: &Sender<BgJobOutcome>,
) -> Result<(), String> {
    let session = job
        .payload
        .get("session_id")
        .and_then(|v| v.as_str())
        .ok_or("missing session_id")?;
    let characters: Vec<(CharacterId, CharacterCard, HealthStatus, String)> = match job
        .payload
        .get("characters")
    {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("bad characters: {e}"))?,
        None => return Err("missing characters".into()),
    };

    let turns = repo
        .recent_turns(&SessionId::new(session), 20)
        .map_err(|e| format!("cannot read turns: {e}"))?;

    let mut all_changes = Vec::new();
    for (id, _card, _health, pos_str) in &characters {
        let observer_pos = parse_position(pos_str);
        // ⭐ Witness Log: each observer sees user speech and their own speech
        // verbatim; other characters' speech is filtered by co-presence.
        let visible: Vec<String> = turns
            .iter()
            .map(|t| {
                if t.speaker.is_user() || t.speaker == *id {
                    t.body.clone()
                } else {
                    let speaker_pos = characters
                        .iter()
                        .find(|(cid, _, _, _)| cid == &t.speaker)
                        .map(|(_, _, _, p)| parse_position(p));
                    match speaker_pos {
                        Some(sp) => filter_witness_view(&t.body, &sp, &observer_pos),
                        None => t.body.clone(),
                    }
                }
            })
            .collect();

        match state_llm.evaluate_state(id, &characters, &visible) {
            Ok(changes) => {
                for change in changes {
                    if state_llm.confirm_state_change(&change).unwrap_or(false) {
                        all_changes.push(change);
                    }
                }
            }
            Err(e) => {
                let _ = tx.send(BgJobOutcome::StateTrouble {
                    error: e.to_string(),
                });
                return Err(e.to_string());
            }
        }
    }

    let _ = tx.send(BgJobOutcome::StateEvaluated { changes: all_changes });
    Ok(())
}

/// Parse a `realm:zone:scene` payload string back into a position.
fn parse_position(s: &str) -> CharacterPosition {
    let parts: Vec<&str> = s.splitn(3, ':').collect();
    CharacterPosition::new(
        parts.first().copied().unwrap_or(""),
        parts.get(1).copied().unwrap_or(""),
        parts.get(2).copied().unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_round_trips_through_the_payload_form() {
        let pos = parse_position("世界:长安:酒馆");
        assert_eq!(pos.realm.as_str(), "世界");
        assert_eq!(pos.zone.as_str(), "长安");
        assert_eq!(pos.scene.as_str(), "酒馆");
    }

    #[test]
    fn a_malformed_position_still_parses_without_panicking() {
        let pos = parse_position("no-colons-here");
        assert_eq!(pos.realm.as_str(), "no-colons-here");
        assert_eq!(pos.zone.as_str(), "");
    }

    #[test]
    fn a_broken_runner_drains_nothing() {
        let runner = BgJobRunner::broken();
        assert!(runner.drain().is_empty());
    }
}
