//! State LLM: manages dynamic state changes for characters and world.
//!
//! Architecture: Event-driven, asynchronous, per-character perspective.
//!
//! ```text
//! User input / Character response
//!     ↓
//! Keyword extraction (triggers) ──→ State LLM (background thread)
//!                                        ↓
//!                                   Per-character perspective
//!                                        ↓
//!                                   Channel ──→ Kernel (apply)
//! ```
//!
//! Key design:
//! - Non-blocking: evaluation runs in background thread
//! - Per-character: each character sees only what they could witness (Witness Log)
//! - Event-driven: keywords, MCP/harness signals, round-based polling
//! - Circuit breaker: dead endpoints don't block the conversation
//! - Independent switches: each module can be enabled/disabled via config

use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use dio_core::character_card::CharacterCard;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;

/// A state change proposal from the state LLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateChange {
    /// Health transition (Normal → Injured, etc.)
    SetHealth {
        /// Who the change applies to.
        character: CharacterId,
        /// The new health status.
        health: HealthStatus,
    },
    /// Position change (moving through the world)
    SetPosition {
        /// Who moved.
        character: CharacterId,
        /// L1 realm.
        realm: String,
        /// L2 zone.
        zone: String,
        /// L3 scene.
        scene: String,
        /// L4 free-form detail, if any.
        detail: Option<String>,
    },
    /// Character card mutation (rare, significant events)
    MutateCard {
        /// Whose card changes.
        character: CharacterId,
        /// Which field.
        field: CardField,
        /// The new value.
        value: String,
    },
    /// Scene-level event affecting all present characters
    SceneEvent {
        /// What happened, in one line.
        description: String,
        /// Everyone affected.
        affected: Vec<CharacterId>,
    },
}

/// Fields on a character card that the state LLM can mutate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardField {
    /// The personality list.
    CorePersonality,
    /// The current situation blurb.
    CurrentSituation,
    /// What they are wearing.
    Outfit,
    /// Any named extension field.
    Custom(String),
}

impl std::fmt::Display for CardField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CardField::CorePersonality => write!(f, "core_personality"),
            CardField::CurrentSituation => write!(f, "current_situation"),
            CardField::Outfit => write!(f, "outfit"),
            CardField::Custom(s) => write!(f, "{}", s),
        }
    }
}

/// Trigger that initiates a state evaluation pass.
#[derive(Debug, Clone)]
pub enum StateTrigger {
    /// User input contains state-changing keywords
    /// A health/position keyword appeared in the conversation.
    KeywordTrigger {
        /// The keyword that fired.
        keyword: String,
    },
    /// Round-based polling (fallback)
    RoundTrigger {
        /// Which round tripped it.
        round_number: u32,
    },
    /// MCP/harness signal (future extension)
    HarnessSignal {
        /// The signal payload.
        signal: HarnessSignal,
    },
    /// Manual trigger from CLI
    ManualTrigger {
        /// Who the manual evaluation is about.
        character: CharacterId,
    },
}

/// Signal from MCP/harness presence-awareness system.
#[derive(Debug, Clone)]
pub enum HarnessSignal {
    /// One character physically acted on another.
    PhysicalInteraction {
        /// Who acted.
        subject: String,
        /// On whom.
        object: String,
        /// What they did.
        action: String,
    },
    /// Something about the environment changed.
    EnvironmentChange {
        /// L1 realm.
        realm: String,
        /// L2 zone.
        zone: String,
        /// What changed.
        parameter: String,
        /// To what.
        value: String,
    },
}

/// Errors that can occur during state evaluation.
#[derive(Debug, Clone)]
pub enum StateError {
    /// The model call itself failed (transport, timeout).
    LlmFailed(String),
    /// The model answered something we cannot parse.
    InvalidResponse(String),
    /// The parsed change is not applicable.
    InvalidChange(String),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::LlmFailed(msg) => write!(f, "state LLM call failed: {}", msg),
            StateError::InvalidResponse(msg) => write!(f, "invalid state change: {}", msg),
            StateError::InvalidChange(msg) => write!(f, "rejected: {}", msg),
        }
    }
}

impl std::error::Error for StateError {}

/// The state LLM trait — decides when world/character state evolves.
pub trait StateLlm: Send + Sync {
    /// Evaluate current conversation context from ONE character's perspective.
    ///
    /// `observer` is the character whose perspective we're evaluating from.
    /// Returns empty vec when nothing needs to change.
    fn evaluate_state(
        &self,
        observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError>;

    /// Evaluate with prior state history available to read-only tools.
    fn evaluate_state_with_history(
        &self,
        observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        _history: &[(String, Vec<String>)],
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state(observer, characters, visible_turns)
    }

    /// feat/llm-tools Phase 6: evaluate with a chat-LLM proposal attached.
    ///
    /// The chat LLM may propose a state change through its tool; the state LLM
    /// — the god's-eye judge — scans the transcript for evidence and only
    /// applies what the conversation supports. The default implementation
    /// ignores the proposal, so existing implementations (and tests) keep
    /// their behaviour.
    fn evaluate_state_with_proposal(
        &self,
        observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        proposal: &StateProposal,
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state_with_proposal_and_history(
            observer,
            characters,
            visible_turns,
            proposal,
            &[],
        )
    }

    /// Evaluate a proposal with prior state history available to tools.
    fn evaluate_state_with_proposal_and_history(
        &self,
        observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        _proposal: &StateProposal,
        _history: &[(String, Vec<String>)],
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state(observer, characters, visible_turns)
    }

    /// Confirm or reject a proposed state change (two-phase commit).
    fn confirm_state_change(&self, change: &StateChange) -> Result<bool, StateError>;

    /// debt-2 phase 7: evaluate one divergence interval's effect on a
    /// character's own long-term model.
    ///
    /// Reached only from a persisted `JobKind::StateLongTerm` job, which only
    /// exists because a per-character-per-field divergence counter reached its
    /// configured threshold. The verdict is a *claim set*: field-level
    /// candidates, mechanically checked by
    /// [`crate::long_term::validate`] against the card the context carried.
    /// Nothing here writes a card, and nothing here judges a relationship.
    ///
    /// The default implementation refuses rather than guesses. An
    /// implementation that cannot evaluate must not be able to return "no
    /// change", because the counter that scheduled the job has already been
    /// cleared: a silent "nothing to do" would be a conclusion nobody reached.
    fn evaluate_long_term(
        &self,
        _context: &crate::long_term::LongTermContext,
    ) -> Result<crate::long_term::LongTermVerdict, StateError> {
        Err(StateError::LlmFailed(
            "this state LLM cannot evaluate long-term drift: no long-term \
             evaluation is implemented for it"
                .to_string(),
        ))
    }
}

/// A chat-LLM state proposal, as it travels from the chat tool to the state LLM.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StateProposal {
    /// Who the proposal is about.
    pub target: String,
    /// The proposed health value (already validated to the six-value enum).
    pub status: String,
    /// Why the chat LLM thinks it should apply.
    pub reason: String,
}

/// Stub state LLM that proposes no changes.
pub struct StubStateLlm;

impl StateLlm for StubStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        _visible_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError> {
        Ok(Vec::new())
    }

    fn confirm_state_change(&self, _change: &StateChange) -> Result<bool, StateError> {
        Ok(false)
    }
}

/// Apply exactly one self-owned health change, end to end.
///
/// Extracted from [`apply_state_changes`] so the chat LLM's `set_own_state`
/// path and the state-LLM batch path share one implementation of "the kernel
/// moved, therefore the row and the history moved too" — and therefore share
/// its dedup rule: a change to the health value that is already the latest
/// recorded one is a no-op, not a second history line.
///
/// `session` is the *external* session id the caller is replaying into, which
/// is not necessarily `kernel`'s own id (tests and the settle path both
/// replay a stored session into a fresh kernel).
///
/// Returns `Ok(true)` when something changed, `Ok(false)` when the change was
/// suppressed (same health as the newest recorded row) or the kernel refused
/// the transition.
pub fn apply_own_health_change(
    kernel: &mut dio_core::session::SessionKernel,
    repo: &mut dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &dio_core::session::SessionId,
    character: &CharacterId,
    health: HealthStatus,
    reason: &str,
) -> Result<bool, String> {
    // Compare against the *stored* spelling, not `Display`: the row holds
    // "Injured", Display gives "受伤". The old Display comparison never
    // matched, so this dedup silently appended a duplicate history line on
    // every pass — the exact thing it was written to prevent.
    let already_recorded = repo
        .state_history_for(session, character, 1)
        .ok()
        .and_then(|rows| rows.first().cloned())
        .is_some_and(|row| row.health == dio_store::sqlite::health_to_str(health));
    if already_recorded {
        return Ok(false);
    }
    kernel
        .set_health(character, health)
        .map_err(|e| format!("cannot set health for {character}: {e}"))?;
    if let Err(e) = repo.save_character_state(session, character, None, Some(health)) {
        eprintln!("⚠ failed to persist health state: {e}");
    }
    if let Ok(pos) = kernel.position(character) {
        if let Err(e) = repo.append_state_history(session, character, health, &pos, reason) {
            eprintln!("⚠ failed to append state history: {e}");
        }
    }
    Ok(true)
}

/// Apply a batch of state changes to the kernel.
/// Deduplicates: same character + same change type → later ignored.
pub fn apply_state_changes(
    kernel: &mut dio_core::session::SessionKernel,
    repo: &mut dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &dio_core::session::SessionId,
    changes: Vec<StateChange>,
) -> Result<usize, String> {
    let mut applied = 0;
    let mut seen_health = std::collections::HashSet::<String>::new();
    let mut seen_position = std::collections::HashSet::<String>::new();
    let mut seen_card = std::collections::HashSet::<(String, String)>::new();

    for change in changes {
        let (should_apply, desc) = match &change {
            StateChange::SetHealth { character, .. } => {
                let apply = seen_health.insert(character.as_str().to_string());
                (apply, "health")
            }
            StateChange::SetPosition { character, .. } => {
                let apply = seen_position.insert(character.as_str().to_string());
                (apply, "position")
            }
            StateChange::MutateCard {
                character, field, ..
            } => {
                let field_key = match field {
                    CardField::CorePersonality => "personality".to_string(),
                    CardField::CurrentSituation => "situation".to_string(),
                    CardField::Outfit => "outfit".to_string(),
                    CardField::Custom(n) => format!("custom:{}", n),
                };
                let apply = seen_card.insert((character.as_str().to_string(), field_key));
                (apply, "card")
            }
            StateChange::SceneEvent { .. } => {
                continue;
            }
        };

        if !should_apply {
            // Duplicate → ignore
            continue;
        }
        let _ = desc;

        match change {
            StateChange::SetHealth { character, health } => {
                // Same helper the self-owned path uses, so the dedup rule and
                // the row+history writes cannot drift apart.
                match apply_own_health_change(
                    kernel,
                    repo,
                    session,
                    &character,
                    health,
                    "state_llm 判定",
                ) {
                    Ok(true) => applied += 1,
                    Ok(false) => {}
                    Err(e) => eprintln!("skip health change for {character}: {e}"),
                }
            }
            StateChange::SetPosition {
                character,
                realm,
                zone,
                scene,
                detail,
            } => {
                let already_recorded = repo
                    .state_history_for(session, &character, 1)
                    .ok()
                    .and_then(|rows| rows.first().cloned())
                    .is_some_and(|row| {
                        row.realm == realm
                            && row.zone == zone
                            && row.scene == scene
                            && row.detail == detail.clone().unwrap_or_default()
                    });
                if already_recorded {
                    continue;
                }
                let pos =
                    dio_core::session::position::CharacterPosition::new(&realm, &zone, &scene);
                let pos = if let Some(d) = detail {
                    pos.with_detail(d)
                } else {
                    pos
                };
                match kernel.set_position(&character, pos.clone()) {
                    Ok(()) => {
                        if let Err(e) =
                            repo.save_character_state(session, &character, Some(&pos), None)
                        {
                            eprintln!("⚠ failed to persist position state: {e}");
                        }
                        if let Ok(health) = kernel.health(&character) {
                            if let Err(e) = repo.append_state_history(
                                session,
                                &character,
                                health,
                                &pos,
                                "state_llm 判定（位置）",
                            ) {
                                eprintln!("⚠ failed to append state history: {e}");
                            }
                        }
                        applied += 1;
                    }
                    Err(e) => eprintln!("skip position change for {character}: {e}"),
                }
            }
            StateChange::MutateCard { .. } => {
                eprintln!("card mutation deferred: not yet implemented");
            }
            StateChange::SceneEvent { .. } => {
                // SceneEvent is not written to the DB, nor counted as applied
            }
        }
    }

    Ok(applied)
}

/// Message sent to the state evaluation thread.
#[derive(Debug)]
pub struct StateEvalRequest {
    /// What caused this evaluation.
    pub trigger: StateTrigger,
    /// The cast with current health and position strings.
    pub characters: Vec<(CharacterId, CharacterCard, HealthStatus, String)>,
    /// Per-character visible turns (legacy shape; the HTTP path re-reads).
    pub visible_turns: Vec<(CharacterId, Vec<String>)>,
    /// Where the verdict is sent back.
    pub response_tx: Sender<Vec<StateChange>>,
}

/// Background state evaluator — runs in a separate thread, receives triggers
/// via channel, evaluates state per-character, sends results back.
pub struct StateEvalWorker {
    request_tx: Option<Sender<StateEvalRequest>>,
    handle: Option<JoinHandle<()>>,
}

impl StateEvalWorker {
    /// Spawn a new background state evaluation worker.
    pub fn spawn(state_llm: Box<dyn StateLlm>) -> Self {
        let state_arc: Arc<dyn StateLlm> = Arc::from(state_llm);
        let (request_tx, request_rx): (Sender<StateEvalRequest>, Receiver<StateEvalRequest>) =
            channel();

        let handle = std::thread::spawn(move || {
            while let Ok(request) = request_rx.recv() {
                let mut all_changes = Vec::new();

                // Evaluate from each character's perspective (per-character, not omniscient)
                for (character_id, visible_turns) in &request.visible_turns {
                    if visible_turns.is_empty() {
                        continue;
                    }

                    match state_arc.evaluate_state(character_id, &request.characters, visible_turns)
                    {
                        Ok(changes) => {
                            for change in changes {
                                if state_arc.confirm_state_change(&change).unwrap_or(false) {
                                    all_changes.push(change);
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("⚠ State LLM evaluation failed for {character_id}: {e}");
                        }
                    }
                }

                // Send results back (non-blocking — receiver may have moved on)
                let _ = request.response_tx.send(all_changes);
            }
        });

        Self {
            request_tx: Some(request_tx),
            handle: Some(handle),
        }
    }

    /// Submit a state evaluation request asynchronously.
    pub fn submit(&self, request: StateEvalRequest) {
        if let Some(tx) = &self.request_tx {
            let _ = tx.send(request);
        }
    }
}

impl Drop for StateEvalWorker {
    fn drop(&mut self) {
        // Dropping the sender closes the channel: the worker's `recv()`
        // returns Err and the thread exits on its own. Joining WITHOUT this
        // deadlocks forever — `recv()` blocks with no sender left alive
        // (this is what hung the lib test suite).
        drop(self.request_tx.take());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Extract state-changing keywords from text.
///
/// Retained as a compatibility utility for callers that explicitly need
/// keyword classification; it is not used to schedule settlement jobs.
pub fn extract_state_triggers(text: &str) -> Vec<StateTrigger> {
    let mut triggers = Vec::new();
    let lower = text.to_lowercase();

    // Health-related keywords
    // Lightweight trigger: only answers "did a state change occur"; the State LLM judges severity
    let health_keywords = ["受伤", "死亡", "昏迷", "睡眠", "治愈", "中毒"];

    for kw in &health_keywords {
        if lower.contains(&kw.to_lowercase()) {
            triggers.push(StateTrigger::KeywordTrigger {
                keyword: kw.to_string(),
            });
            break;
        }
    }

    // Position-related keywords
    let position_keywords = ["前往", "离开", "到达", "移动"];

    for kw in &position_keywords {
        if lower.contains(&kw.to_lowercase()) {
            triggers.push(StateTrigger::KeywordTrigger {
                keyword: kw.to_string(),
            });
            break;
        }
    }

    triggers
}

/// Deduplicate state changes.
pub fn deduplicate_changes(changes: Vec<StateChange>) -> Vec<StateChange> {
    let mut seen = HashSet::new();
    changes
        .into_iter()
        .filter(|c| seen.insert(format!("{:?}", c)))
        .collect()
}

/// Format a character position for the State LLM settlement payload.
///
/// The state contract has four levels; an empty detail is still a valid
/// fourth level and must not collapse the position to three segments.
pub fn format_state_position(position: &dio_core::session::position::CharacterPosition) -> String {
    format!(
        "{}:{}:{}:{}",
        position.realm,
        position.zone,
        position.scene,
        position
            .detail
            .as_ref()
            .map(|detail| detail.as_str())
            .unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::position::CharacterPosition;
    use dio_core::session::LifecycleMode;
    use dio_core::session::SessionId;
    use dio_store::sqlite::SqliteCharacterMemoryRepository;

    /// A fresh repo/kernel pair. The kernel's own session id is deliberately
    /// *different* from the external id, because that is the real shape of
    /// the chat path: a loaded story replays into a new kernel.
    fn own_change_fixture() -> (
        SqliteCharacterMemoryRepository,
        dio_core::session::SessionKernel,
        SessionId,
        CharacterId,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        std::mem::forget(dir);

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = dio_core::session::SessionKernel::new("kernel-side", &mut ids);
        kernel.start().unwrap();
        let painter = CharacterId::new("char_00000101");
        kernel
            .bind_character(
                painter.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .unwrap();
        (repo, kernel, SessionId::new("s1"), painter)
    }

    #[test]
    fn own_health_change_moves_kernel_row_and_history() {
        let (mut repo, mut kernel, session, painter) = own_change_fixture();

        let applied = apply_own_health_change(
            &mut kernel,
            &mut repo,
            &session,
            &painter,
            HealthStatus::Injured,
            "角色自述：被刀划伤",
        )
        .unwrap();
        assert!(applied, "the first change must apply");
        assert_eq!(kernel.health(&painter).unwrap(), HealthStatus::Injured);

        let history = repo.state_history_for(&session, &painter, 10).unwrap();
        assert_eq!(history.len(), 1, "one history line, not two");
        assert_eq!(
            history[0].health,
            dio_store::sqlite::health_to_str(HealthStatus::Injured)
        );
        assert!(
            history[0].reason.contains("被刀划伤"),
            "reason travels: {:?}",
            history[0].reason
        );
    }

    #[test]
    fn own_health_change_to_the_same_value_writes_no_second_line() {
        let (mut repo, mut kernel, session, painter) = own_change_fixture();
        apply_own_health_change(
            &mut kernel,
            &mut repo,
            &session,
            &painter,
            HealthStatus::Injured,
            "第一次",
        )
        .unwrap();

        let again = apply_own_health_change(
            &mut kernel,
            &mut repo,
            &session,
            &painter,
            HealthStatus::Injured,
            "又来一次",
        )
        .unwrap();
        assert!(!again, "same value is a no-op, not a duplicate");
        assert_eq!(
            repo.state_history_for(&session, &painter, 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn own_health_change_uses_the_external_session_id() {
        let (mut repo, mut kernel, session, painter) = own_change_fixture();
        apply_own_health_change(
            &mut kernel,
            &mut repo,
            &session,
            &painter,
            HealthStatus::Sleeping,
            "睡了",
        )
        .unwrap();

        // The history landed under the session the caller named, not under
        // whatever id the kernel was constructed with.
        assert_eq!(
            repo.state_history_for(&session, &painter, 10)
                .unwrap()
                .len(),
            1
        );
        assert!(
            repo.state_history_for(&SessionId::new("kernel-side"), &painter, 10)
                .unwrap()
                .is_empty(),
            "no rows under the kernel's own id"
        );
    }

    #[test]
    fn state_position_keeps_all_four_levels_including_empty_detail() {
        let position =
            dio_core::session::position::CharacterPosition::new("realm", "zone", "scene");
        assert_eq!(format_state_position(&position), "realm:zone:scene:");

        let detailed = position.clone().with_detail("under the arch");
        assert_eq!(
            format_state_position(&detailed),
            "realm:zone:scene:under the arch"
        );
    }

    #[test]
    fn stub_state_llm_proposes_nothing() {
        let llm = StubStateLlm;
        let result = llm
            .evaluate_state(&CharacterId::new("char_00000001"), &[], &[])
            .unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn card_field_display() {
        assert_eq!(CardField::CorePersonality.to_string(), "core_personality");
        assert_eq!(CardField::Outfit.to_string(), "outfit");
        assert_eq!(CardField::Custom("scars".into()).to_string(), "scars");
    }

    #[test]
    fn extract_health_trigger() {
        let triggers = extract_state_triggers("画师受伤了");
        assert_eq!(triggers.len(), 1);
        match &triggers[0] {
            StateTrigger::KeywordTrigger { keyword } => {
                assert_eq!(keyword, "受伤");
            }
            _ => panic!("expected keyword trigger"),
        }
    }

    #[test]
    fn extract_position_trigger() {
        let triggers = extract_state_triggers("前往酒馆");
        assert!(!triggers.is_empty());
    }

    #[test]
    fn no_trigger_for_neutral_text() {
        let triggers = extract_state_triggers("今天天气真好");
        assert!(triggers.is_empty());
    }

    #[test]
    fn deduplicate_changes_removes_duplicates() {
        let c1 = StateChange::SetHealth {
            character: CharacterId::new("char_00000001"),
            health: HealthStatus::Dead,
        };
        let c2 = StateChange::SetHealth {
            character: CharacterId::new("char_00000001"),
            health: HealthStatus::Dead,
        };
        let result = deduplicate_changes(vec![c1.clone(), c2]);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn state_change_worker_spawns_and_evaluates() {
        let llm: Box<dyn StateLlm> = Box::new(StubStateLlm);
        let worker = StateEvalWorker::spawn(llm);

        let (tx, rx) = channel();
        worker.submit(StateEvalRequest {
            trigger: StateTrigger::ManualTrigger {
                character: CharacterId::new("char_00000001"),
            },
            characters: vec![],
            visible_turns: vec![],
            response_tx: tx,
        });

        let result = rx.recv().unwrap();
        assert!(result.is_empty());
    }
}
