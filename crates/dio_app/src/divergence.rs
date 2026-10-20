//! Debt-2 phase 6: the divergence trigger.
//!
//! # The one sentence
//!
//! After a character's state settles, compare each comparable field against that
//! field's card baseline, advance the per-character-per-field counter, and if a
//! counter reaches its configured threshold, **submit one persisted long-term
//! evaluation job and clear that counter**.
//!
//! # The line this module does not cross
//!
//! This file decides *when to look*. It does not decide *what looking finds*, and
//! it does not act on an answer. A [`LongTermEvaluationRequest`] says: this
//! character, this field, this many consecutive divergent observations, against
//! this threshold. It does not say the character is wrong, and nothing here
//! writes a card, a character state, or a relationship.
//!
//! That is not modesty, it is the reason this is testable. A mechanism that both
//! schedules an evaluation and draws the conclusion can only be tested by
//! asserting the conclusion — and a test that asserts its own mechanism's verdict
//! proves nothing. Splitting them means the part that is implemented can be
//! pinned by observable facts (a job exists, a counter is zero, no rows moved),
//! and the part that is not implemented has nothing to get wrong yet.
//!
//! # A queue kind of its own
//!
//! The trigger submits [`JobKind::StateLongTerm`], never
//! [`JobKind::StateLlm`]. The state settlement lane is `strict_order`: an older
//! pending state job blocks every later one. A long-term job that no handler
//! consumes yet would sit at the head of that lane and stop the conversation
//! from ever settling again. A separate kind means an unconsumed long-term job
//! is inert — durable, inspectable, and costing the turn nothing.
//!
//! # Undefined fields
//!
//! A field with no baseline on one side is skipped, not counted as a match. See
//! [`dio_core::divergence`] for why that distinction is load-bearing: counting
//! "the card never said" as "the character matches it" would let a card with no
//! declaration erase a real streak, and would let a field with no runtime writer
//! accumulate forever.

use dio_bg_queue::{JobKind, Queue};
use dio_core::character_card::CharacterCard;
use dio_core::divergence::{
    divergence_of, DivergenceConfig, DivergenceCounter, DivergenceField, DivergenceStore,
    DIVERGENCE_FIELDS,
};
use dio_core::scope::CharacterState;
use dio_core::session::{CharacterId, SessionId};
use serde::{Deserialize, Serialize};

/// The shipped default threshold, re-exported so an app that has not threaded
/// a configured value through still gets a named constant rather than a literal
/// at the call site.
pub use dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD;

/// What a long-term evaluation job is asked to look at.
///
/// Purely descriptive: a pointer, not a verdict. `observations` is the length of
/// the streak the trigger covered — the evidence that something may be worth
/// examining, and nothing more.
///
/// # Why this carries no turn dependency
///
/// A long-term evaluation is about a character's *state* drifting from its card
/// baseline — not about a turn. Its evidence is the divergence counter, the
/// card, the character's state and its history, and the dialogue window it
/// reads when it runs. The dialogue window is read **live** (see
/// `long_term::gather_context`), so the job does not rest on any frozen
/// version of a turn.
///
/// So it declares no `depends_on_turns`, and a turn edit does not invalidate
/// it. That is the same rule the write lane follows, for the same reason: a
/// job that reads live has no frozen premise to invalidate.
///
/// The counter is the thing that *is* invalidated by an edit — a counter that
/// counted an observation from a text the user has since replaced is counting
/// something that did not happen — but the counter's repair is a separate
/// question, and the owner deferred the memory-side invalidation (清单第 3 项)
/// on purpose. Nothing here is built in anticipation of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongTermEvaluationRequest {
    /// The session the streak was counted in.
    pub session_id: String,
    /// Whose field drifted.
    pub character: String,
    /// Which field, by its storage key.
    pub field: String,
    /// Consecutive divergent observations in the interval that just ended.
    pub observations: u32,
    /// The configured threshold that ended the interval.
    pub threshold: u32,
    /// The card baseline and the current value, as text. Evidence for the
    /// evaluator; not a claim about either.
    pub detail: String,
}

impl LongTermEvaluationRequest {
    /// Build a request from a fired trigger and the divergence detail that
    /// produced it.
    #[must_use]
    pub fn from_trigger(
        session: &SessionId,
        trigger: &dio_core::divergence::DivergenceTrigger,
        threshold: u32,
        detail: String,
    ) -> Self {
        Self {
            session_id: session.as_str().to_string(),
            character: trigger.character.as_str().to_string(),
            field: trigger.field.clone(),
            observations: trigger.observations,
            threshold,
            detail,
        }
    }

    /// Read a request back out of a job payload.
    ///
    /// # Errors
    ///
    /// Returns a message when the payload is not a long-term request, so a
    /// misrouted job is a visible error rather than a silently empty request.
    pub fn from_payload(value: &serde_json::Value) -> Result<Self, String> {
        serde_json::from_value(value.clone())
            .map_err(|e| format!("not a long-term evaluation payload: {e}"))
    }
}

/// The per-character-per-field counter for one session, plus its threshold.
#[derive(Debug, Clone)]
pub struct DivergenceWatcher {
    config: DivergenceConfig,
    counter: DivergenceCounter,
}

impl DivergenceWatcher {
    /// A watcher with empty counters.
    #[must_use]
    pub fn new(config: DivergenceConfig) -> Self {
        Self {
            config,
            counter: DivergenceCounter::new(config),
        }
    }

    /// Read a session's stored streaks back in, so a streak survives a restart.
    ///
    /// A store that cannot be read is not fatal: the watcher starts from zero and
    /// a lost streak is a lost interval, not a broken conversation.
    ///
    /// The config is an argument rather than [`DivergenceConfig::default`],
    /// and that is the whole reason this signature is not
    /// `restore(store, session)`. A restore that rebuilt the default config
    /// would hand the caller a watcher running the *shipped* threshold no matter
    /// what the user configured — so a threshold set to 5 in the settings page
    /// would work until the next restart, and then silently stop working, with
    /// nothing logged. The streak survives the restart; so must the setting that
    /// gives the streak meaning.
    #[must_use]
    pub fn restore<S: DivergenceStore + ?Sized>(
        store: &S,
        session: &SessionId,
        config: DivergenceConfig,
    ) -> Self {
        let mut watcher = Self::new(config);
        // The config is handed to `restore` rather than patched in afterwards.
        // It used to be a `set_config` on the next line, which is a step every
        // caller has to remember and no compiler mentions — and forgetting it
        // resets the threshold to the default without saying so.
        watcher.counter = DivergenceCounter::restore(store, session, config);
        watcher
    }

    /// The configured threshold.
    #[must_use]
    pub const fn config(&self) -> DivergenceConfig {
        self.config
    }

    /// The underlying counter, for inspection and tests.
    #[must_use]
    pub const fn counter(&self) -> &DivergenceCounter {
        &self.counter
    }

    /// The current streak for one `(character, field)`.
    #[must_use]
    pub fn streak(&self, character: &CharacterId, field: &str) -> u32 {
        self.counter.get(character, field)
    }
}

/// Observe one character's state against its card, persist the counters, and
/// submit a long-term evaluation job for every field that just crossed its
/// threshold.
///
/// Returns the requests submitted, which is empty below threshold — the normal
/// case, and the case that must stay silent.
///
/// # Errors
///
/// Returns a message when the store or the queue refuses. A failed persist or
/// submit propagates rather than being swallowed: a silently dropped trigger
/// would leave a character drifting with no record that anything was due, which
/// is the one failure mode this mechanism cannot have.
#[allow(clippy::too_many_arguments)]
pub fn observe_divergence<S: DivergenceStore + ?Sized>(
    store: &S,
    queue: &mut Queue,
    session: &SessionId,
    character: &CharacterId,
    card: &CharacterCard,
    state: &CharacterState,
    watcher: &mut DivergenceWatcher,
    written: &[DivergenceField],
) -> Result<Vec<LongTermEvaluationRequest>, String> {
    let mut submitted = Vec::new();

    // 2026-10-05 user ruling: any state change clears that field's counter.
    //
    // The counter tracks "how many rounds nobody touched it and the state drifted on its own".
    // Whoever wrote this field this round has managed it — Chat LLM writing via tools,
    // State LLM persisting evaluations, or the user manually editing the card, all count
    // the same. The value after writing may still differ from the baseline, but that is
    // a **recorded** difference, not an unknown that needs re-asking. Letting it +1 here
    // would misread "the character repeatedly rewrote itself" as "the character is changing",
    // and once the threshold is reached, trigger a long-term evaluation with no new information.
    //
    // Cleared per-field: a character writing its personality should not also clear its principles.
    // Physically delete the DB row; otherwise persist only writes live entries and old rows
    // remain in the table, so the next restore reads back the old streak.
    for field in written {
        let (ch, key) = watcher.counter.clear_field(character, field.as_key());
        store.delete_divergence_count(session, &ch, &key)?;
    }

    for field in DIVERGENCE_FIELDS {
        // A field written this round is not observed this round either. The
        // clear above stands on its own: observing it immediately afterwards
        // would add one back on the very round that reset it, so a writer that
        // never stopped writing would still climb to its threshold and never
        // look unattended — which is the exact reading this clears it to avoid.
        if written.iter().any(|w| w.as_key() == field.as_key()) {
            continue;
        }
        let observation = divergence_of(*field, card, state);
        // Undefined is not comparable: neither a divergence nor a match. Passing
        // it as either would be a lie the counter would then count.
        if !observation.is_comparable() {
            continue;
        }
        watcher
            .counter
            .observe(character, field.as_key(), observation.diverges());
    }

    // Persist before submitting. If the submit fails, the cleared streak is
    // already on disk, so the worst case is a lost interval — not a streak that
    // re-fires every round until something eventually lands.
    watcher.counter.persist(store, session)?;

    for trigger in watcher.counter.drain_triggers() {
        let field = DivergenceField::from_key(&trigger.field);
        let detail = field
            .map(|f| divergence_of(f, card, state).describe())
            .unwrap_or_default();
        let request = LongTermEvaluationRequest::from_trigger(
            session,
            &trigger,
            watcher.config.threshold(),
            detail,
        );
        queue
            .submit(
                JobKind::StateLongTerm,
                serde_json::to_value(&request).map_err(|e| e.to_string())?,
                None,
            )
            .map_err(|e| format!("failed to queue a long-term evaluation: {e}"))?;
        submitted.push(request);
    }

    Ok(submitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_round_trips() {
        let request = LongTermEvaluationRequest {
            session_id: "s1".to_string(),
            character: "char_00000101".to_string(),
            field: "relationship_state".to_string(),
            observations: 50,
            threshold: 50,
            detail: "card baseline: x".to_string(),
        };
        let value = serde_json::to_value(&request).expect("serializable");
        assert_eq!(
            LongTermEvaluationRequest::from_payload(&value).expect("round trip"),
            request
        );
    }

    #[test]
    fn a_foreign_payload_is_an_error_rather_than_an_empty_request() {
        let err = LongTermEvaluationRequest::from_payload(&serde_json::json!({"nope": 1}))
            .expect_err("a foreign payload must not parse");
        assert!(
            err.contains("long-term"),
            "the message must say what failed"
        );
    }
}
