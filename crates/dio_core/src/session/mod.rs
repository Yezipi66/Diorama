//! B5a — Session and per-character turn runtime kernel.
//!
//! This module owns the authoritative, in-memory runtime state that B4 assumed
//! but nothing produced: session identity and phase, `(Session, Character)`
//! bindings, per-character completed turns, the output-attempt lifecycle with
//! atomic finalization, frozen cold-start lifecycle modes, manual state, the
//! branch snapshot/provenance contract, and the minimal continuous-recording
//! cursor a branch must inherit.
//!
//! It deliberately does **not**: derive [`crate::projection::ColdStartRuntime`],
//! assemble a [`crate::runtime_input::RuntimeInput`], invoke projection/Composer,
//! store any message/chunk text, run Memory/Relationship/Custom evaluators, or
//! schedule concurrent multi-character output. Those are B5b or later tasks.
//!
//! ## Ownership
//!
//! The completed-turn counter lives only inside [`CharacterBinding`]; there is
//! no session-global character counter. Only [`SessionKernel::complete_output`]
//! advances it, and nothing decrements it.
//!
//! ## Scheduling scope
//!
//! The kernel holds a single [`OutputState`], so only one character-output
//! attempt is in flight per session at a time. This is an intentional B5a
//! *limitation* to keep the state machine deterministic — not a claim that the
//! product can never run concurrent multi-character outputs. A future keyed
//! output map can lift it without disturbing the per-binding turn/ledger
//! contract.

pub mod binding;
pub mod branch;
pub mod companion;
pub mod error;
pub mod ids;
pub mod instance;
pub mod lifecycle;
pub mod output;
pub mod phase;
pub mod position;
pub use position::{CharacterPosition, HealthStatus};
pub mod recording;
pub mod scene_map;
pub mod world_name;

use std::collections::BTreeMap;

use crate::scope::{CharacterState, DirectedRelationship, EvolvedField};

pub use binding::{CharacterBinding, ColdStartFacts, EvolvedInterior};
pub use branch::{BranchProvenance, SessionSnapshot};
pub use companion::{CompanionBook, CompanionError, CompanionState};
pub use error::{InvalidBranchReason, ManualOpError, SessionError, SessionResult};
pub use ids::{
    ChapterNodeId, CharacterId, CharacterIdError, IdSource, OutputAttemptId, SequentialIds,
    SessionId,
};
pub use instance::{CardInstance, InstanceTag};
pub use lifecycle::{LifecycleMode, ManualRuntime};
pub use output::{AttemptRecord, FailureReason, OutputOutcome, OutputState};
pub use phase::SessionPhase;
pub use recording::ContinuousRecordingState;
pub use world_name::next_world_name;

/// The authoritative runtime-state kernel for a single session.
///
/// Only `PartialEq`, not `Eq`: a binding may carry a card instance, whose card
/// is not `Eq`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionKernel {
    id: SessionId,
    display_name: String,
    phase: SessionPhase,
    bindings: BTreeMap<CharacterId, CharacterBinding>,
    output: OutputState,
    recording: ContinuousRecordingState,
    provenance: Option<BranchProvenance>,
}

impl SessionKernel {
    /// Create a new session in the `Prewarm` phase with a system-generated id.
    pub fn new(display_name: impl Into<String>, ids: &mut impl IdSource) -> Self {
        Self {
            id: ids.next_session(),
            display_name: display_name.into(),
            phase: SessionPhase::Prewarm,
            bindings: BTreeMap::new(),
            output: OutputState::Idle,
            recording: ContinuousRecordingState::Inactive,
            provenance: None,
        }
    }

    /// The stable internal session id.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// The editable display name (may duplicate another session's).
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// Rename the session's display name.
    pub fn rename(&mut self, name: impl Into<String>) {
        self.display_name = name.into();
    }

    /// The current phase.
    pub fn phase(&self) -> SessionPhase {
        self.phase
    }

    /// Branch provenance, if this session is a branch.
    pub fn provenance(&self) -> Option<&BranchProvenance> {
        self.provenance.as_ref()
    }

    /// The current output-attempt state.
    pub fn output_state(&self) -> &OutputState {
        &self.output
    }

    /// The current continuous-recording cursor.
    pub fn recording(&self) -> &ContinuousRecordingState {
        &self.recording
    }

    /// Whether a character is bound to this session.
    pub fn is_bound(&self, character: &CharacterId) -> bool {
        self.bindings.contains_key(character)
    }

    /// Iterate bound characters in deterministic order.
    pub fn bound_characters(&self) -> impl Iterator<Item = &CharacterId> {
        self.bindings.keys()
    }

    /// Bind a character with a frozen lifecycle mode. Errors if already bound.
    pub fn bind_character(
        &mut self,
        character: CharacterId,
        mode: LifecycleMode,
        position: CharacterPosition,
    ) -> SessionResult<()> {
        if self.bindings.contains_key(&character) {
            return Err(SessionError::DuplicateBinding { character });
        }
        let binding = CharacterBinding::new(character.clone(), mode, position);
        self.bindings.insert(character, binding);
        Ok(())
    }

    /// Perform the single explicit `Prewarm -> Active` transition. Entering
    /// `Active` advances no turn.
    pub fn start(&mut self) -> SessionResult<()> {
        match self.phase {
            SessionPhase::Prewarm => {
                self.phase = SessionPhase::Active;
                Ok(())
            }
            SessionPhase::Active => Err(SessionError::InvalidPhase {
                expected: SessionPhase::Prewarm,
                actual: SessionPhase::Active,
            }),
        }
    }

    /// Begin a new output attempt owned by `owner`. Requires the `Active` phase,
    /// a bound owner, and no attempt already in flight. Returns the new id.
    pub fn begin_output(
        &mut self,
        owner: CharacterId,
        ids: &mut impl IdSource,
    ) -> SessionResult<OutputAttemptId> {
        if self.phase != SessionPhase::Active {
            return Err(SessionError::InvalidPhase {
                expected: SessionPhase::Active,
                actual: self.phase,
            });
        }
        if let OutputState::Active { id, .. } = &self.output {
            return Err(SessionError::OutputAlreadyActive {
                active_id: id.clone(),
            });
        }
        if !self.bindings.contains_key(&owner) {
            return Err(SessionError::CharacterNotBound { character: owner });
        }
        let id = ids.next_output();
        self.output = OutputState::Active {
            id: id.clone(),
            owner,
        };
        Ok(id)
    }

    /// Finalize the active attempt as `Completed`: atomically append the
    /// immutable record, advance the owner by one turn, and return to `Idle`.
    pub fn complete_output(&mut self, id: &OutputAttemptId) -> SessionResult<()> {
        self.finalize(id, OutputOutcome::Completed)
    }

    /// Finalize the active attempt as `Failed(reason)`: append the record,
    /// advance no turn, return to `Idle`.
    pub fn fail_output(
        &mut self,
        id: &OutputAttemptId,
        reason: FailureReason,
    ) -> SessionResult<()> {
        self.finalize(id, OutputOutcome::Failed(reason))
    }

    /// Finalize the active attempt as `Interrupted`: append the record, advance
    /// no turn, return to `Idle`.
    pub fn interrupt_output(&mut self, id: &OutputAttemptId) -> SessionResult<()> {
        self.finalize(id, OutputOutcome::Interrupted)
    }

    /// Finalize the active attempt as `UserStopped`: append the record, advance
    /// no turn, return to `Idle`.
    pub fn stop_output(&mut self, id: &OutputAttemptId) -> SessionResult<()> {
        self.finalize(id, OutputOutcome::UserStopped)
    }

    /// Atomic finalization: validate fully *before* any mutation, so no partial
    /// state can remain observable and no attempt is finalized twice (once
    /// `Idle` is restored, a repeat call sees `NoActiveOutput`).
    fn finalize(&mut self, id: &OutputAttemptId, outcome: OutputOutcome) -> SessionResult<()> {
        let (active_id, owner) = match &self.output {
            OutputState::Active { id, owner } => (id.clone(), owner.clone()),
            OutputState::Idle => return Err(SessionError::NoActiveOutput),
        };
        if &active_id != id {
            return Err(SessionError::OutputIdMismatch {
                expected: active_id,
                provided: id.clone(),
            });
        }
        // All checks passed; the mutations below are infallible.
        let binding = self
            .bindings
            .get_mut(&owner)
            .expect("owner is bound: enforced at begin_output and bindings are never removed");
        if outcome.advances_turn() {
            binding.completed_turns += 1;
        }
        binding.attempts.push(AttemptRecord {
            id: active_id,
            owner: owner.clone(),
            outcome,
        });
        self.output = OutputState::Idle;
        Ok(())
    }

    /// Manually advance a character's completed-turn count by one.
    /// Used by the chat loop, which writes turns via `repo.append_turn`
    /// (bypassing the kernel's attempt lifecycle) but still needs the kernel's
    /// cold-start evaluator to see an accurate turn count.
    pub fn record_turn_for(&mut self, character: &CharacterId) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.completed_turns = binding.completed_turns.saturating_add(1);
        Ok(())
    }

    /// Record one interaction (a character reply).
    ///
    /// debt-2 phase 5: this is a **reply tally and nothing more**. It used
    /// to also bump `relation_depth` every ten replies, and that depth was then
    /// mapped to card visibility — so ten replies unlocked a stranger's
    /// personality. Affection is now expressed, not counted: the owning
    /// character's Chat LLM writes it through
    /// [`SessionKernel::set_relationship`].
    ///
    /// `interaction_count` is kept because the Director schedules on it (who
    /// has had the floor) and because old sessions recorded it. The
    /// `relation_depth` bucket it also maintains is legacy: still written so a
    /// stored value round-trips, and read by nothing that decides anything.
    pub fn record_interaction_for(&mut self, character: &CharacterId) -> SessionResult<()> {
        /// Interactions (character replies) needed to deepen one step. Legacy
        /// bucketing only — see the method doc.
        pub const INTERACTIONS_PER_DEPTH: u32 = 10;
        /// Ceiling for the legacy depth bucket.
        pub const MAX_RELATION_DEPTH: u32 = 2;
        let binding = self.binding_mut(character)?;
        binding.interaction_count = binding.interaction_count.saturating_add(1);
        if binding.interaction_count % INTERACTIONS_PER_DEPTH == 0
            && binding.relation_depth < MAX_RELATION_DEPTH
        {
            binding.relation_depth += 1;
        }
        Ok(())
    }

    /// This character's reply tally — how many times it has spoken this
    /// session.
    ///
    /// A scheduling statistic. It is **not** emotional depth and must never be
    /// used as one; see [`SessionKernel::set_relationship`] for what a
    /// character actually feels about whom.
    pub fn reply_tally(&self, character: &CharacterId) -> SessionResult<u32> {
        self.binding(character).map(|b| b.interaction_count)
    }

    /// Set a character's health status. Used by the multi-character chat loop
    /// to initialize health from CLI arguments.
    pub fn set_health(
        &mut self,
        character: &CharacterId,
        health: HealthStatus,
    ) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.health = health;
        Ok(())
    }

    /// Set a character's position. Used by the multi-character chat loop
    /// to update position dynamically (e.g., via /move command).
    pub fn set_position(
        &mut self,
        character: &CharacterId,
        position: CharacterPosition,
    ) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.position = position;
        Ok(())
    }

    /// Get a character's position.
    pub fn position(&self, character: &CharacterId) -> SessionResult<CharacterPosition> {
        self.binding(character).map(|b| b.position.clone())
    }

    /// Get a character's health.
    pub fn health(&self, character: &CharacterId) -> SessionResult<HealthStatus> {
        self.binding(character).map(|b| b.health)
    }

    /// Get all character positions as a HashMap (for composer witness filtering).
    pub fn character_positions(&self) -> std::collections::HashMap<CharacterId, CharacterPosition> {
        self.bindings
            .iter()
            .map(|(id, b)| (id.clone(), b.position.clone()))
            .collect()
    }

    /// The owning character's completed-turn count.
    pub fn completed_turns(&self, character: &CharacterId) -> SessionResult<u32> {
        self.binding(character).map(|b| b.completed_turns)
    }

    /// The immutable attempt ledger for a character.
    pub fn attempts(&self, character: &CharacterId) -> SessionResult<&[AttemptRecord]> {
        self.binding(character).map(|b| b.attempts.as_slice())
    }

    /// The honest cold-start facts for a character (the B5b boundary read).
    pub fn cold_start_facts(&self, character: &CharacterId) -> SessionResult<ColdStartFacts> {
        self.binding(character).map(|b| b.cold_start_facts())
    }

    // -----------------------------------------------------------------------
    // debt-2 phase 1 — the cold-start lifecycle as a persisted fact.
    //
    // Three operations, in the order a session actually needs them: read the
    // card (or the store) to decide whether a cold start is in force, count the
    // rounds it survives, and hand the current value to the store. The kernel
    // owns the value; the store only remembers it.
    // -----------------------------------------------------------------------

    /// Set the cold-start lifecycle from the card, at bind time.
    ///
    /// `enabled` is the card's own `cold_start.enabled`; a card with no cold-start
    /// section passes `false`. It resets the counter to zero — this is a
    /// *declaration*, not an increment, so calling it twice must not advance a
    /// character whose clock has already started. A restart restores instead
    /// (see [`SessionKernel::restore_cold_start_runtime`]).
    pub fn initialize_cold_start(
        &mut self,
        character: CharacterId,
        enabled: bool,
    ) -> SessionResult<()> {
        let binding = self.binding_mut(&character)?;
        binding.cold_start_rounds = 0;
        binding.cold_start_active = enabled;
        Ok(())
    }

    /// Restore a cold-start lifecycle recorded by an earlier run.
    ///
    /// The restart path, and the reason this phase exists: without it, a launch
    /// rebuilds the lifecycle from zero and a character whose `AfterTurns(n)`
    /// cold start already expired gets its introduction handed out again. The
    /// stored pair is applied verbatim — the kernel does not re-derive `active`
    /// from the count, because a reader that can recompute the decision is a
    /// reader that can undo it.
    pub fn restore_cold_start_runtime(
        &mut self,
        character: &CharacterId,
        turns: u32,
        active: bool,
    ) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.cold_start_rounds = turns;
        binding.cold_start_active = active;
        Ok(())
    }

    /// The current cold-start lifecycle, as `(turns, active)`, for writing to
    /// the store.
    pub fn cold_start_runtime(&self, character: &CharacterId) -> SessionResult<(u32, bool)> {
        self.binding(character)
            .map(|b| (b.cold_start_rounds, b.cold_start_active))
    }

    /// Count one round for a character, and retire its cold start if the round
    /// reached the threshold.
    ///
    /// Called **per participating character** at the end of a round, never once
    /// for the round: a character that did not speak has not lived through it,
    /// and retiring its cold start on someone else's schedule would end
    /// initialization material it never got the chance to use.
    ///
    /// The threshold is applied here, at the only moment the kernel both holds
    /// the count and knows the mode, and the result is a stored value rather than
    /// a comparison a reader repeats.
    ///
    /// `Manual` is untouched: it has no threshold, and it ends only through
    /// [`SessionKernel::retire_manual`]. Counting a manual binding must never
    /// retire it.
    pub fn record_cold_start_round(&mut self, character: &CharacterId) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.cold_start_rounds = binding.cold_start_rounds.saturating_add(1);
        if binding.cold_start_active {
            if let LifecycleMode::AfterTurns(n) = binding.mode {
                if binding.cold_start_rounds >= n {
                    binding.cold_start_active = false;
                }
            }
        }
        Ok(())
    }

    /// This character's cold-start round counter.
    pub fn cold_start_rounds(&self, character: &CharacterId) -> SessionResult<u32> {
        self.binding(character).map(|b| b.cold_start_rounds)
    }

    /// Whether this character's cold start is still in force.
    pub fn cold_start_is_active(&self, character: &CharacterId) -> SessionResult<bool> {
        self.binding(character).map(|b| b.cold_start_active)
    }

    /// Notify the kernel that a relationship memory has been recorded for a
    /// character. Transitions `OnFirstRelationshipMemory` bindings from
    /// `formed: false` to `formed: true`, which causes the cold-start evaluator
    /// to return `Omit(Expired)` on the next render.
    pub fn notify_relationship_memory(&mut self, character: &CharacterId) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        if binding.mode.is_on_first_relationship_memory() {
            binding.relationship_memory_formed = Some(true);
            // debt-2 phase 1: this is the same kind of event as reaching an
            // `AfterTurns` threshold — the cold start stops being in force. It
            // has to reach the stored flag too, or a restart would find the flag
            // still active while the binding's own fact says it expired.
            binding.cold_start_active = false;
        }
        Ok(())
    }

    /// Explicitly retire a `Manual` binding (`Active -> Retired`), stopping cold
    /// start. Errors if the mode is not `Manual` or it is already retired.
    pub fn retire_manual(&mut self, character: &CharacterId) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        match binding.manual {
            None => Err(SessionError::InvalidManualOperation {
                character: character.clone(),
                reason: ManualOpError::NotManualMode,
            }),
            Some(ManualRuntime::Retired) => Err(SessionError::InvalidManualOperation {
                character: character.clone(),
                reason: ManualOpError::AlreadyRetired,
            }),
            Some(ManualRuntime::Active) => {
                binding.manual = Some(ManualRuntime::Retired);
                // debt-2 phase 1: the manual state is the decision, and the
                // stored flag is what a restart reads. Retire both, so the next
                // launch does not find an active cold start behind a retired
                // manual state.
                binding.cold_start_active = false;
                Ok(())
            }
        }
    }

    /// Get a character's relation depth (controls card visibility).
    pub fn relation_depth(&self, character: &CharacterId) -> SessionResult<u32> {
        self.binding(character).map(|b| b.relation_depth)
    }

    /// This character's current state, assembled from its binding.
    ///
    /// The kernel is the single live source: `health` and `position` are the
    /// authoritative values `set_health` / `set_position` wrote, and the
    /// relationship rows are the owner's own. Nothing here reads the character
    /// card, and nothing here writes to it — the state is the card's projection
    /// onto this moment, not a new card.
    ///
    /// `position` is `None` when the binding carries no place. The field's
    /// `Option` means "not known", so an unplaced binding has to come out as
    /// `None`; handing it on as `Some` would let every renderer downstream
    /// choose between printing `//` and re-deriving the rule.
    pub fn character_state(&self, character: &CharacterId) -> SessionResult<CharacterState> {
        let binding = self.binding(character)?;
        let mut state = CharacterState::new(
            binding.health,
            binding
                .position
                .is_placed()
                .then(|| binding.position.clone()),
        );
        state.relationships = binding.relationships.clone();
        state.emotional_state = binding.emotional_state.clone();
        if let Some(evolved) = &binding.evolved {
            for field in EvolvedField::ROSTER {
                field.apply(&mut state, evolved.get(field).to_vec());
            }
        }
        Ok(state)
    }

    /// This character's state with the four card-only identity fields filled in.
    ///
    /// Replaces the old `character_state_projected`, which re-projected all
    /// seven card fields on every call and therefore guaranteed that the
    /// divergence comparison was a copy against its own source. The three
    /// [`EvolvedField`]s are **not** touched: they are the state's own values,
    /// baselined once at bind time and written since only by the character's own
    /// Chat LLM or by a card revision re-basing the field that changed.
    ///
    /// The card is whatever the caller is holding; callers that can see the
    /// revision chain read its head first
    /// ([`crate::card_revision::current_card`]).
    pub fn character_state_with_identity(
        &self,
        character: &CharacterId,
        card: &crate::character_card::CharacterCard,
    ) -> SessionResult<CharacterState> {
        let mut state = self.character_state(character)?;
        state.apply_card_identity(card);
        // A roster field added after this character was bound reads
        // `Undefined` forever without a fill-in — see [`Self::backfill_evolved`],
        // which the bind path calls because this one only has `&self`.
        Ok(state)
    }

    /// Baseline this character's evolvable interior fields from `card`.
    ///
    /// Returns whether it wrote. It writes **once**: a binding that already has
    /// an [`EvolvedInterior`] is left alone, because re-seeding would restore
    /// the card's values over a character that has already moved, zeroing a
    /// divergence streak for a reason that has nothing to do with the
    /// character. A restart therefore resumes the state the character was in
    /// rather than starting it over.
    pub fn initialize_evolved(
        &mut self,
        character: &CharacterId,
        card: &crate::character_card::CharacterCard,
    ) -> SessionResult<bool> {
        let binding = self.binding_mut(character)?;
        if binding.evolved.is_some() {
            return Ok(false);
        }
        let mut evolved = binding::EvolvedInterior::default();
        for field in EvolvedField::ROSTER {
            evolved.set(field, field.value_in_card(card));
        }
        binding.evolved = Some(evolved);
        Ok(true)
    }

    /// Seed a field that a *later version* added to the roster, without
    /// disturbing the fields that already have values.
    ///
    /// [`initialize_evolved`] writes once and refuses to write again, which is
    /// what keeps a restart from restoring the card's values over a character
    /// that has moved. That refusal has a consequence when the roster grows: a
    /// character bound before the new field existed has an interior without it,
    /// so every comparison of that field reads `Undefined` forever — the
    /// counter is not stuck at zero, it is absent, and no amount of running the
    /// story will ever produce a value for it.
    ///
    /// So the fill-in is per field rather than per interior: a field with
    /// nothing in it takes the card's value, and a field that has something is
    /// left alone. Re-running it is harmless, which is why it can sit on the
    /// path that already runs rather than on a migration that cannot know what
    /// the card said.
    ///
    /// Returns the fields it wrote.
    pub fn backfill_evolved(
        &mut self,
        character: &CharacterId,
        card: &crate::character_card::CharacterCard,
    ) -> SessionResult<Vec<crate::scope::EvolvedField>> {
        let binding = self.binding_mut(character)?;
        let Some(evolved) = binding.evolved.as_mut() else {
            // Never baselined. `initialize_evolved` owns that case and writes
            // the whole roster; doing it here would answer a question this
            // method was not asked.
            return Ok(Vec::new());
        };
        let mut written = Vec::new();
        for field in crate::scope::EvolvedField::ROSTER {
            if evolved.get(field).is_empty() {
                evolved.set(field, field.value_in_card(card));
                written.push(field);
            }
        }
        Ok(written)
    }

    /// Restore a stored interior over this binding, replacing whatever baseline
    /// the bind path wrote.
    ///
    /// Separate from [`Self::initialize_evolved`] because they answer opposite
    /// questions. Initialize asks "has this character ever had an interior?" and
    /// writes the card's values when the answer is no. Restore asks "what did
    /// this character last say it had become?" — and a character that has said
    /// something must not be answered with the card's values, or a restart
    /// silently returns a moved character to its baseline and zeroes a live
    /// divergence streak.
    pub fn restore_evolved(
        &mut self,
        character: &CharacterId,
        interior: Option<&binding::EvolvedInterior>,
    ) -> SessionResult<()> {
        let Some(interior) = interior else {
            return Ok(());
        };
        let binding = self.binding_mut(character)?;
        binding.evolved = Some(interior.trimmed());
        Ok(())
    }

    /// Record the owner's own current value for one evolvable field.
    ///
    /// Ownership is the signature's job rather than a checked parameter, exactly
    /// as in [`Self::set_emotional_state`]: there is no way to pass "the other
    /// one", and only the owner's own Chat LLM holds a `&mut SessionKernel` for
    /// a character it speaks as. A State LLM, the Director and every other
    /// character have no path in here.
    pub fn set_evolved(
        &mut self,
        character: &CharacterId,
        field: EvolvedField,
        values: Vec<String>,
    ) -> SessionResult<()> {
        let values = values
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let binding = self.binding_mut(character)?;
        binding
            .evolved
            .get_or_insert_with(binding::EvolvedInterior::default)
            .set(field, values);
        Ok(())
    }

    /// The owner's own current interior, if it has one.
    ///
    /// The whole triple rather than one field, because a caller that persists
    /// it must write all three in one statement — three separate writes would
    /// let a reader observe a combination no writer ever held.
    #[must_use]
    pub fn evolved_interior(&self, character: &CharacterId) -> Option<binding::EvolvedInterior> {
        self.binding(character).ok()?.evolved.clone()
    }

    /// The owner's own current value for one evolvable field, if it has one.
    #[must_use]
    pub fn evolved(&self, character: &CharacterId, field: EvolvedField) -> Option<&[String]> {
        self.binding(character)
            .ok()?
            .evolved
            .as_ref()
            .map(|e| e.get(field))
    }

    /// Take this session's card snapshot for a character, once.
    ///
    /// Returns whether it wrote. Like [`Self::initialize_evolved`], it writes
    /// **once**: a binding that already holds a [`CardInstance`] is left alone,
    /// because re-taking the snapshot would move the session's card back under
    /// a conversation that has already been talking to the old one. Replacing
    /// the content is [`Self::replace_instance_card`]'s job, and it reports what
    /// changed instead of doing it silently.
    pub fn initialize_instance(
        &mut self,
        character: &CharacterId,
        instance: CardInstance,
    ) -> SessionResult<bool> {
        let binding = self.binding_mut(character)?;
        if binding.instance.is_some() {
            return Ok(false);
        }
        binding.instance = Some(instance);
        Ok(true)
    }

    /// This session's card snapshot for a character, if one has been taken.
    ///
    /// `Ok(None)` is a bound character that has not been snapshotted yet — a
    /// different fact from an unbound one, which is the error case.
    pub fn instance(&self, character: &CharacterId) -> SessionResult<Option<&CardInstance>> {
        Ok(self.binding(character)?.instance.as_ref())
    }

    /// Replace the card portion of this session's instance, leaving everything
    /// else the binding holds alone.
    ///
    /// `Some(v)` rebases the instance onto chain version `v`; `None` keeps the
    /// current base, which is the honest choice for an edit that did not come
    /// from the chain. The content hash is recomputed from the new card, and
    /// the changed card field paths are returned so a caller can report the
    /// edit rather than re-derive it.
    ///
    /// The runtime is deliberately out of reach: `evolved`, health, position
    /// and every other binding field are the character's own state, and a card
    /// replacement is not a reason to move them. A binding with no instance is
    /// an error — taking the first snapshot is [`Self::initialize_instance`]'s
    /// job, because a replacement cannot invent the provenance a snapshot must
    /// carry.
    pub fn replace_instance_card(
        &mut self,
        character: &CharacterId,
        card: crate::character_card::CharacterCard,
        base_version: Option<u64>,
    ) -> SessionResult<Vec<String>> {
        let binding = self.binding_mut(character)?;
        let Some(instance) = binding.instance.as_mut() else {
            return Err(SessionError::CardInstanceMissing {
                character: character.clone(),
            });
        };
        let changed = crate::card_field::diff_cards(&instance.card, &card)
            .into_iter()
            .map(|d| d.field)
            .collect();
        instance.content_hash = crate::card_field::card_content_hash(&card);
        instance.card = card;
        if let Some(version) = base_version {
            instance.base_version = version;
        }
        Ok(changed)
    }

    /// Record the owner's own emotional state.
    ///
    /// Ownership is the signature's job rather than a checked parameter: there
    /// is no way to pass "the other one". Only the owner's own Chat LLM has a
    /// path in here, because a State LLM or a Director holds no `&mut
    /// SessionKernel` for a character it does not speak as.
    ///
    /// A blank value clears the record rather than storing an empty feeling —
    /// see [`CharacterBinding::emotional_state`] for why `None` and `""` are
    /// kept apart.
    pub fn set_emotional_state(
        &mut self,
        character: &CharacterId,
        emotional_state: impl Into<String>,
    ) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        binding.emotional_state = Some(emotional_state.into())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(())
    }

    /// Record `owner`'s own relationship toward `target`.
    ///
    /// Direction is enforced by the signature rather than checked later: there
    /// is no way to pass "the other one". Only the owner's own Chat LLM is
    /// allowed to call this — a State LLM or the Director has no path into it,
    /// because neither holds a `&mut SessionKernel` for a character it does not
    /// speak as.
    ///
    /// `target` must be a bound character or the player: a relationship toward
    /// somebody the session has never heard of has no referent, and storing it
    /// would defer the error to whoever reads it next. The player is never
    /// bound (the user speaks for them, no lifecycle), yet is the person a
    /// character most often has feelings about (2026-12-26).
    pub fn set_relationship(
        &mut self,
        owner: &CharacterId,
        target: &CharacterId,
        summary: impl Into<String>,
    ) -> SessionResult<()> {
        if owner == target {
            return Err(SessionError::RelationshipSelfReference {
                character: owner.clone(),
            });
        }
        if !self.is_bound(target) && !target.is_user() {
            return Err(SessionError::RelationshipTargetUnbound {
                owner: owner.clone(),
                target: target.clone(),
            });
        }
        let binding = self.binding_mut(owner)?;
        let relationship = DirectedRelationship::new(owner.clone(), target.clone(), summary);
        match binding
            .relationships
            .iter_mut()
            .find(|r| &r.target_id == target)
        {
            Some(existing) => *existing = relationship,
            None => binding.relationships.push(relationship),
        }
        Ok(())
    }

    /// Drop `owner`'s relationship toward `target`, if it holds one.
    ///
    /// The store is the durable record and a deleted line can take a
    /// relationship back (the state journal recomputes it to "no row"); this is
    /// how the live kernel follows. Returns whether anything was removed.
    pub fn remove_relationship(
        &mut self,
        owner: &CharacterId,
        target: &CharacterId,
    ) -> SessionResult<bool> {
        let binding = self.binding_mut(owner)?;
        let before = binding.relationships.len();
        binding.relationships.retain(|r| &r.target_id != target);
        Ok(binding.relationships.len() != before)
    }

    /// Experimental, auditable reactivation of a retired `Manual` binding
    /// (`Retired -> Active`). It does not reset history, turns, or mode, and
    /// does not return the session to `Prewarm`.
    pub fn reactivate_manual(&mut self, character: &CharacterId) -> SessionResult<()> {
        let binding = self.binding_mut(character)?;
        match binding.manual {
            None => Err(SessionError::InvalidManualOperation {
                character: character.clone(),
                reason: ManualOpError::NotManualMode,
            }),
            Some(ManualRuntime::Active) => Err(SessionError::InvalidManualOperation {
                character: character.clone(),
                reason: ManualOpError::AlreadyActive,
            }),
            Some(ManualRuntime::Retired) => {
                binding.manual = Some(ManualRuntime::Active);
                // debt-2 phase 1: reactivation is the one auditable way back,
                // and it has to reach the stored flag as well, or a restart would
                // undo what the user just did.
                binding.cold_start_active = true;
                Ok(())
            }
        }
    }

    /// Start (or retarget) continuous recording into `target`.
    pub fn start_continuous_recording(&mut self, target: ChapterNodeId) {
        self.recording = ContinuousRecordingState::Active { target };
    }

    /// Stop continuous recording.
    pub fn stop_continuous_recording(&mut self) {
        self.recording = ContinuousRecordingState::Inactive;
    }

    /// Capture the current inheritable state as a snapshot for branching/audit.
    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            source_session: self.id.clone(),
            display_name: self.display_name.clone(),
            phase: self.phase,
            bindings: self.bindings.values().cloned().collect(),
            recording: self.recording.clone(),
        }
    }

    /// Construct a branch from a *trusted* snapshot of `parent`.
    ///
    /// Validates self-consistency and parent identity (it cannot prove genuine
    /// history — see [`branch`]). The branch gets a new session id and
    /// provenance, deep-copies the branch-point state, and starts with no
    /// attempt in flight. Parent and branch evolve independently.
    pub fn branch(
        parent: &SessionKernel,
        snapshot: SessionSnapshot,
        branch_point_label: Option<String>,
        ids: &mut impl IdSource,
    ) -> SessionResult<SessionKernel> {
        snapshot.validate_against(parent.id())?;
        let mut bindings = BTreeMap::new();
        for binding in snapshot.bindings {
            bindings.insert(binding.character.clone(), binding);
        }
        Ok(SessionKernel {
            id: ids.next_session(),
            display_name: snapshot.display_name,
            phase: snapshot.phase,
            bindings,
            output: OutputState::Idle,
            recording: snapshot.recording,
            provenance: Some(BranchProvenance {
                parent: parent.id().clone(),
                branch_point_label,
            }),
        })
    }

    /// Get a character's binding (for turn_render).
    pub fn binding(&self, character: &CharacterId) -> SessionResult<&CharacterBinding> {
        match self.bindings.get(character) {
            Some(b) => Ok(b),
            None => Err(SessionError::CharacterNotBound {
                character: character.clone(),
            }),
        }
    }

    fn binding_mut(&mut self, character: &CharacterId) -> SessionResult<&mut CharacterBinding> {
        match self.bindings.get_mut(character) {
            Some(b) => Ok(b),
            None => Err(SessionError::CharacterNotBound {
                character: character.clone(),
            }),
        }
    }
}

#[cfg(test)]
mod tests;
