//! Debt-2 phase 7: the State LLM's long-term evaluation.
//!
//! # The one sentence
//!
//! When a divergence counter has already said "look at this character now",
//! this module assembles **everything the interval contains** — the dialogue,
//! the character's current state, its own relationships, its own memories, the
//! exact card version it would be compared against, and its state history —
//! asks the State LLM for field-level *candidates*, and mechanically validates
//! them into an accepted / rejected result.
//!
//! # The three lines this module does not cross
//!
//! **It never writes a card.** [`LongTermEvaluation`] is a value. Applying it is
//! phase 8's job, and there is no function here that reaches a card file, a
//! card row, or a card in memory in a mutating position. A candidate that
//! survives validation is a *proposal with provenance*, not a change.
//!
//! **It never judges a relationship.** A relationship is the owning character's
//! own account of its own feeling, written only by its own Chat LLM. This
//! module may *read* those relationships as evidence of what has been living
//! in the story, and may not propose changing one — see
//! [`LockedField::RelationshipOwnedElsewhere`]. This is the boundary with the
//! most pressure on it, because `relationship_state` is the field most likely
//! to trip the counter in the first place.
//!
//! **It never decides when to look.** Phase 6's counter owns that. This module
//! runs only for a `JobKind::StateLongTerm` job, which only exists because a
//! per-character-per-field streak reached a configured threshold.
//!
//! # Why the card version is in the input
//!
//! A candidate is a claim about a specific baseline: "this field should read X
//! instead of Y". If the card moved after the trigger fired, that claim is
//! about a version that no longer exists, and applying it would silently
//! discard whatever changed it. So the evaluation reads the card **now**
//! ([`card_version_of`]), pins every accepted candidate to that version
//! ([`AcceptedCandidate::base_card_version`]), and refuses a candidate whose
//! `before` no longer matches ([`LockedField::StaleBefore`]).
//!
//! # Why validation is separate from asking
//!
//! The same argument phase 6 made about the trigger. A mechanism that both
//! asks a model what to change and decides whether the answer is allowed can
//! only be tested by asserting its own judgment. Splitting them means the
//! prompt/parse half is testable against a scripted model, and the validation
//! half is testable with no model at all — and the part that is not implemented
//! yet (applying the result) has nothing to get wrong.

use dio_core::character_card::CharacterCard;
use dio_core::memory::{ActiveMemoryHeadSource, CharacterMemoryScope};
use dio_core::scope::{CharacterState, DirectedRelationship};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;
use serde::{Deserialize, Serialize};

use crate::cards::CardLibrary;
use crate::divergence::LongTermEvaluationRequest;
use crate::state_llm::StateError;

/// How many dialogue turns the interval's own evidence may contribute.
///
/// The trigger persists *how many* consecutive observations the interval
/// covered, not the turn ids it covered. A round is at most one user turn plus
/// one character turn, so `2 × observations` is a generous bound on the
/// interval's length, plus a small slack for the trigger's own round. Capped,
/// because a 50-round interval at high verbosity is already a very long prompt
/// and an uncapped bound would let one field decide the context size.
pub const MAX_INTERVAL_TURNS: usize = 400;

/// How many memories the prompt may carry.
pub const MAX_MEMORIES: usize = 20;

/// How many state-history rows the prompt may carry.
pub const MAX_STATE_HISTORY: usize = 20;

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

/// Everything one long-term evaluation is allowed to look at.
///
/// # A projection of the interval, not a live model
///
/// Nothing here can be mutated back into the story. `state` is a read of
/// `character_states`, `relationships` is an owner-scoped read of
/// `character_relationships`, `memories` is the character's own active heads,
/// and `dialogue` is the interval's turns. The card is the character's own
/// long-term model, included so a candidate can be compared against a named
/// version rather than an assumed one.
// `PartialEq` but not `Eq`: `CharacterCard` is not `Eq` (its `ExpiryPolicy`
// may hold a `serde_json::Value`), and a context is compared in tests, never
// hashed.
#[derive(Debug, Clone, PartialEq)]
pub struct LongTermContext {
    /// The trigger that scheduled this evaluation. Carried through unchanged so
    /// every accepted candidate stays attributable to the streak that caused it.
    pub request: LongTermEvaluationRequest,
    /// The card, as it reads right now.
    pub card: CharacterCard,
    /// That card's version identity: schema plus a content hash.
    pub card_version: String,
    /// The character's current state, from the store.
    pub state: CharacterState,
    /// This character's own directed relationships. Never anybody else's.
    pub relationships: Vec<DirectedRelationship>,
    /// This character's own active memory bodies.
    pub memories: Vec<String>,
    /// The interval's dialogue, oldest first.
    pub dialogue: Vec<String>,
    /// The character's recent state-history rows, newest first.
    pub state_history: Vec<String>,
}

impl LongTermContext {
    /// A two-message prompt (system, user) for the long-term evaluation.
    ///
    /// Split rather than sent as one system message: strict
    /// OpenAI-compatible providers reject a system-only request with HTTP 400.
    #[must_use]
    pub fn prompt(&self) -> LongTermPrompt {
        let mut system = String::new();
        system.push_str(
            "You are the long-term evaluator of an RPG character. A character's card \
             is their own slow-moving self-model; the state is that model projected \
             onto the current moment. A field has now stayed away from the value its \
             card authored for a long, continuous stretch, and you are the only one \
             asked whether the card is out of date.\n\n",
        );
        system.push_str(&format!(
            "## Context\n\
             - Character: {} ({}), card version {}\n\
             - Divergent field: {}\n\
             - Consecutive divergent observations: {} (threshold {})\n\
             - The trigger's own reading: {}\n\n",
            self.card.core.name,
            self.card.character_id,
            self.card_version,
            self.request.field,
            self.request.observations,
            self.request.threshold,
            self.request.detail,
        ));

        system.push_str(
            "## What you are deciding\n\
             - Whether the CHARACTER'S OWN LONG-TERM MODEL has genuinely changed, or \
             whether one event just moved the current state.\n\
             - Reach for a candidate only when the interval shows a durable change. \
             Drift for a single evening is not a change of self.\n\
             - A counter reaching its threshold is a scheduling fact, not a \
             diagnosis. The card is not presumed wrong.\n\n",
        );

        system.push_str(
            "## Boundaries\n\
             - You must not propose any relationship change. A relationship is the \
             character's own account of its own feeling, written by the character's \
             own words; you read those feelings below as evidence and you may not \
             rewrite them. A divergent `relationship_state` is a reason to look, \
             never a field to edit.\n\
             - You may not propose changing a field the card has not declared \
             mutable (`dynamic_field_declarations`).\n\
             - You may not touch identity: name, species, core identity, \
             cold-start material, and extensions are locked.\n\
             - Every candidate needs a reason in your own words and at least one \
             source turn id from the interval below.\n\
             - You do not write anything. You propose; the system decides whether a \
             proposal is allowed.\n\n",
        );

        system.push_str(
            "## Decision required\n\
             Reply with EXACTLY ONE JSON object and nothing else:\n\n\
             If the long-term model still stands:\n\
             {{\"type\": \"no_change\", \"reason\": \"<one line>\"}}\n\n\
             If it no longer does:\n\
             {{\"type\": \"candidate\", \"summary\": \"<one line>\", \"candidates\": [\n  \
               {{\"character\": \"char_xxxx\", \"field\": \"<declared field path>\",\n   \
                \"before\": \"<the value the card has now>\",\n   \
                \"after\": \"<the value it should have>\",\n   \
                \"reason\": \"<why the interval shows this is durable>\",\n   \
                \"source_turn_ids\": [\"turn_xxxx\"]}}\n]}}\n\n\
             `field` must be one of the declared mutable fields listed below, \
             spelled exactly as listed. `before` must equal the card's current \
             value, quoted exactly.\n",
        );

        let mut user = String::new();
        user.push_str(&format!(
            "## Declared mutable fields (the only fields you may name)\n{}\n",
            render_declared_fields(&self.card)
        ));
        user.push_str(&format!(
            "\n## The card's current content\n{}\n",
            dio_core::projection::core_summary(&self.card.core, 1)
        ));
        user.push_str(&format!(
            "\n## Current state\nhealth={}, position={}\n",
            self.state.health,
            self.state
                .position
                .as_ref()
                .map(crate::state_llm::format_state_position)
                .unwrap_or_else(|| "unknown".to_string())
        ));
        user.push_str(&format!(
            "\n## This character's own relationships (read-only evidence)\n{}\n",
            render_relationships(&self.relationships)
        ));
        user.push_str(&format!(
            "\n## This character's own memories\n{}\n",
            render_list("（无记忆）", &self.memories)
        ));
        user.push_str(&format!(
            "\n## State history (newest first)\n{}\n",
            render_list("（无状态变更）", &self.state_history)
        ));
        user.push_str(&format!(
            "\n## The interval's dialogue (oldest first)\n{}\n",
            render_list("（本区间没有对话记录）", &self.dialogue)
        ));
        user.push_str("\nDecide, and reply with only the JSON object.\n");

        LongTermPrompt { system, user }
    }
}

/// The rendered halves of a long-term prompt.
///
/// A value rather than a borrowed [`ChatRequest`], so a test double can be
/// handed one and call whichever backend it likes without a lifetime threaded
/// through the prompt builder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongTermPrompt {
    /// Role, context, boundaries, and the output contract.
    pub system: String,
    /// The interval's evidence and the ask.
    pub user: String,
}

impl LongTermPrompt {
    /// Render as the two segments the model adapter expects.
    #[must_use]
    pub fn rendered(&self) -> dio_core::render::RenderedInput {
        dio_core::render::RenderedInput {
            segments: vec![
                dio_core::render::RenderedSegment {
                    label: "state.long_term.system".into(),
                    text: self.system.clone(),
                    speaker: None,
                },
                dio_core::render::RenderedSegment {
                    label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                    text: self.user.clone(),
                    speaker: None,
                },
            ],
        }
    }
}

/// Ask a model and parse its answer, sharing one prompt and one parser between
/// the real backend and every test double.
pub fn evaluate_with_prompt<F>(
    prompt: &LongTermPrompt,
    ask: F,
) -> Result<LongTermVerdict, StateError>
where
    F: FnOnce(&dio_llm::ChatRequest<'_>) -> Result<String, StateError>,
{
    let rendered = prompt.rendered();
    let request = dio_llm::ChatRequest::new(&rendered);
    let text = ask(&request)?;
    parse_verdict(&text)
}

// ---------------------------------------------------------------------------
// Verdicts and candidates
// ---------------------------------------------------------------------------

/// One field-level change the evaluator proposes.
///
/// A claim about a baseline, not an instruction: `before` is what the card has
/// to read for the claim to be about anything at all, which is exactly what
/// makes a stale candidate detectable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardChangeCandidate {
    /// Whose long-term model this claims to change.
    pub character: String,
    /// The field path, spelled as the card declares it.
    pub field: String,
    /// The value the card is asserted to hold now.
    pub before: String,
    /// The value it proposes instead.
    pub after: String,
    /// Why the interval shows this is durable.
    pub reason: String,
    /// Turn ids from the interval the claim rests on.
    pub source_turn_ids: Vec<String>,
}

/// What the evaluator concluded about the interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LongTermVerdict {
    /// The long-term model still stands. The common answer.
    NoChange {
        /// One line on why the drift is not durable.
        reason: String,
    },
    /// One or more field-level claims.
    Candidates {
        /// One line summarising the durable change.
        summary: String,
        /// The claims, in the order the model gave them.
        candidates: Vec<CardChangeCandidate>,
    },
}

/// Parse a model's answer into a verdict.
///
/// # Errors
///
/// Returns [`StateError::InvalidResponse`] for anything that is not one of the
/// two documented shapes. Prose is not a verdict: an evaluation that quietly
/// became "no change" because the model wrote a paragraph would be
/// indistinguishable from a real conclusion, and the streak that scheduled it
/// has already been cleared.
pub fn parse_verdict(text: &str) -> Result<LongTermVerdict, StateError> {
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Raw {
        NoChange {
            #[serde(default)]
            reason: String,
        },
        Candidate {
            #[serde(default)]
            summary: String,
            #[serde(default)]
            candidates: Vec<CardChangeCandidate>,
        },
    }

    let trimmed = text.trim();
    let raw: Raw = serde_json::from_str(trimmed).map_err(|e| {
        StateError::InvalidResponse(format!(
            "a long-term verdict must be one JSON object, either \
             {{\"type\":\"no_change\",...}} or {{\"type\":\"candidate\",...}}: {e}"
        ))
    })?;

    Ok(match raw {
        Raw::NoChange { reason } => LongTermVerdict::NoChange {
            reason: if reason.trim().is_empty() {
                "（未说明原因）".to_string()
            } else {
                reason
            },
        },
        Raw::Candidate {
            summary,
            candidates,
        } => LongTermVerdict::Candidates {
            summary: if summary.trim().is_empty() {
                "（未说明原因）".to_string()
            } else {
                summary
            },
            candidates,
        },
    })
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Why one candidate was refused.
///
/// Every variant is a fact about the candidate and the card, never about the
/// model's confidence. A rejection is a rule firing, and a reader who cannot
/// name the rule cannot tell a bug from a boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockedField {
    /// The candidate names a different character than the evaluation's scope.
    ForeignCharacter {
        /// Who it tried to change.
        aimed_at: String,
    },
    /// The field is a relationship, and relationships are the owning
    /// character's own to write.
    RelationshipOwnedElsewhere {
        /// The field it named.
        field: String,
    },
    /// The field is part of the character's identity, which does not evolve.
    Identity {
        /// The field it named.
        field: String,
    },
    /// The card never declared this field mutable.
    NotDeclared {
        /// The field it named.
        field: String,
    },
    /// The field is declared mutable, but it is not the field this evaluation
    /// was triggered for.
    ///
    /// Distinct from [`Self::NotDeclared`] on purpose. "The card does not
    /// allow this field to change" and "this field is allowed to change, but not
    /// on *this* interval's evidence" are different facts, and the second one
    /// has an obvious remedy — wait for that field's own counter — while the
    /// first has none. A reader told only "not allowed" would go looking for a
    /// declaration that is already there.
    OutsideThisInterval {
        /// The field the candidate named.
        field: String,
        /// The field the trigger named, whose interval this is.
        triggered: String,
    },
    /// The field is declared, but the card has no readable value for it, so
    /// there is nothing to compare a `before` against.
    NoReadableValue {
        /// The field it named.
        field: String,
    },
    /// The card moved after the trigger fired.
    StaleBefore {
        /// The field it named.
        field: String,
        /// What the candidate claimed the card said.
        claimed: String,
        /// What the card says.
        actual: String,
    },
    /// A candidate with nothing behind it.
    ///
    /// Carries *every* missing part, not the first one. A candidate that cites
    /// no turns and gives no reason is one defect to fix, and reporting only the
    /// first would make the reader fix the reason, re-run, and be refused again
    /// for the turns.
    Unsubstantiated {
        /// What was missing.
        missing: Vec<&'static str>,
    },
    /// The proposed value is the value already on file.
    NoopChange {
        /// The field it named.
        field: String,
    },
}

impl std::fmt::Display for LockedField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ForeignCharacter { aimed_at } => write!(
                f,
                "aimed at {aimed_at}, outside this evaluation's character"
            ),
            Self::RelationshipOwnedElsewhere { field } => write!(
                f,
                "{field} is a relationship: it is written by the character's own \
                 Chat LLM, never by the State LLM"
            ),
            Self::Identity { field } => {
                write!(
                    f,
                    "{field} is part of the character's identity and is locked"
                )
            }
            Self::NotDeclared { field } => write!(
                f,
                "{field} is not declared mutable by this card \
                 (adaptive_interface.dynamic_field_declarations)"
            ),
            Self::OutsideThisInterval { field, triggered } => write!(
                f,
                "{field} is not the field this evaluation was triggered for \
                 ({triggered}); its own counter owes it an evaluation"
            ),
            Self::NoReadableValue { field } => write!(
                f,
                "{field} has no readable current value on the card, so there is \
                 nothing to compare a `before` against"
            ),
            Self::StaleBefore {
                field,
                claimed,
                actual,
            } => write!(
                f,
                "{field} no longer reads {claimed:?}; the card now reads {actual:?}, \
                 so this candidate was computed against a version that is gone"
            ),
            Self::Unsubstantiated { missing } => {
                write!(
                    f,
                    "a candidate must carry {}",
                    missing
                        .iter()
                        .map(|m| format!("a {m}"))
                        .collect::<Vec<_>>()
                        .join(" and ")
                )
            }
            Self::NoopChange { field } => {
                write!(f, "{field} already reads the proposed value")
            }
        }
    }
}

/// A candidate that passed every mechanical check, pinned to the card version
/// it was checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedCandidate {
    /// The claim.
    pub candidate: CardChangeCandidate,
    /// The card version the claim was validated against.
    ///
    /// Carried so applying it later can refuse a card that has moved since —
    /// the same staleness rule, one phase downstream.
    pub base_card_version: String,
}

/// A candidate that failed a check, with the rule that refused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedCandidate {
    /// The claim, kept verbatim: a rejected proposal is a record of what was
    /// asked, not of what was decided about it.
    pub candidate: CardChangeCandidate,
    /// Which rule fired.
    pub reason: LockedField,
}

/// The validated result of one long-term evaluation.
///
/// # A value, and only a value
///
/// There is no method here that writes a card, a state, or a relationship, and
/// no variant that means "applied". Phase 8 consumes this and produces a card
/// version; until then the accepted list is a set of reviewed proposals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongTermEvaluation {
    /// Which session the streak was counted in.
    pub session: SessionId,
    /// Whose long-term model was evaluated.
    pub character: CharacterId,
    /// The field whose streak triggered this.
    pub divergent_field: String,
    /// How many consecutive divergent observations the interval covered.
    pub observations: u32,
    /// The threshold that ended the interval.
    pub threshold: u32,
    /// The evaluator's own one-line summary.
    pub summary: String,
    /// Candidates that passed every check.
    pub accepted: Vec<AcceptedCandidate>,
    /// Candidates that did not, each with the rule that refused it.
    pub rejected: Vec<RejectedCandidate>,
}

impl LongTermEvaluation {
    /// Whether at least one candidate survived.
    ///
    /// Not the same as "the model proposed something": a verdict with only
    /// rejections proposes nothing actionable.
    #[must_use]
    pub fn proposed_change(&self) -> bool {
        !self.accepted.is_empty()
    }

    /// Whether this result can be traced back to the streak that caused it.
    ///
    /// A long-term evaluation that cannot be traced is indistinguishable from
    /// one that never happened, and the counter that scheduled it has already
    /// been cleared — so the provenance has to live in the result itself.
    #[must_use]
    pub fn traceable(&self) -> bool {
        let has_provenance = !self.divergent_field.is_empty()
            && self.observations > 0
            && self.threshold > 0
            && !self.session.as_str().is_empty();
        let substantiated = self.accepted.iter().all(|a| {
            !a.candidate.reason.trim().is_empty() && !a.candidate.source_turn_ids.is_empty()
        });
        has_provenance && substantiated
    }
}

/// Validate an evaluator's verdict against the card it was shown.
///
/// The only place a candidate can become acceptable, and the only place a
/// rejection reason is produced. Every check is mechanical: field authority,
/// identity locks, the staleness of `before`, and whether there is a reason and
/// a source behind the claim. Nothing here asks whether the change is a *good*
/// idea — that is the model's job, and its opinion is not a rule.
#[must_use]
pub fn validate(context: &LongTermContext, verdict: &LongTermVerdict) -> LongTermEvaluation {
    let character = CharacterId::new(context.request.character.clone());
    let mut evaluation = LongTermEvaluation {
        session: SessionId::new(context.request.session_id.clone()),
        character: character.clone(),
        divergent_field: context.request.field.clone(),
        observations: context.request.observations,
        threshold: context.request.threshold,
        summary: String::new(),
        accepted: Vec::new(),
        rejected: Vec::new(),
    };

    let candidates = match verdict {
        LongTermVerdict::NoChange { reason } => {
            evaluation.summary = reason.clone();
            return evaluation;
        }
        LongTermVerdict::Candidates {
            summary,
            candidates,
        } => {
            evaluation.summary = summary.clone();
            candidates
        }
    };

    for candidate in candidates {
        match check(context, &character, candidate) {
            Ok(()) => evaluation.accepted.push(AcceptedCandidate {
                candidate: candidate.clone(),
                base_card_version: context.card_version.clone(),
            }),
            Err(reason) => evaluation.rejected.push(RejectedCandidate {
                candidate: candidate.clone(),
                reason,
            }),
        }
    }
    evaluation
}

/// The mechanical checks, in the order that makes the message useful.
///
/// Order matters: a candidate aimed at another character gets that refusal even
/// if its field is also undeclared, because "you are not allowed to touch that
/// person" is the more useful thing to say.
fn check(
    context: &LongTermContext,
    character: &CharacterId,
    candidate: &CardChangeCandidate,
) -> Result<(), LockedField> {
    if candidate.character != character.as_str() {
        return Err(LockedField::ForeignCharacter {
            aimed_at: candidate.character.clone(),
        });
    }
    if is_relationship_field(&candidate.field) {
        return Err(LockedField::RelationshipOwnedElsewhere {
            field: candidate.field.clone(),
        });
    }
    if is_identity_field(&candidate.field) {
        return Err(LockedField::Identity {
            field: candidate.field.clone(),
        });
    }
    if !declares_mutable(&context.card, &candidate.field) {
        return Err(LockedField::NotDeclared {
            field: candidate.field.clone(),
        });
    }
    // Scope, after the declaration check so the more fundamental refusal
    // still wins. A trigger carries one field's interval; a candidate about any
    // other field is a conclusion drawn from evidence that never covered it, and
    // if that field's own counter has not moved, nothing else will ever bring
    // the evaluation around to look at it properly.
    //
    // The comparison is made in **card paths** (`core.core_principles`), not in
    // storage keys (`core_principles`), because that is the vocabulary the
    // candidate and the declaration share. The trigger's key is mapped through
    // the same table the divergence roster uses, so a field that has no card
    // path cannot match anything and is refused rather than silently allowed.
    if let Some(triggered) = triggered_card_path(&context.request.field) {
        if candidate.field != triggered {
            return Err(LockedField::OutsideThisInterval {
                field: candidate.field.clone(),
                triggered: triggered.to_string(),
            });
        }
    }
    let mut missing = Vec::new();
    if candidate.reason.trim().is_empty() {
        missing.push("reason");
    }
    if candidate.source_turn_ids.is_empty() {
        missing.push("source turn id");
    }
    if !missing.is_empty() {
        return Err(LockedField::Unsubstantiated { missing });
    }
    let Some(actual) = card_field_value(&context.card, &candidate.field) else {
        return Err(LockedField::NoReadableValue {
            field: candidate.field.clone(),
        });
    };
    if candidate.before != actual {
        return Err(LockedField::StaleBefore {
            field: candidate.field.clone(),
            claimed: candidate.before.clone(),
            actual,
        });
    }
    if candidate.after.trim().is_empty() || candidate.after == actual {
        return Err(LockedField::NoopChange {
            field: candidate.field.clone(),
        });
    }
    Ok(())
}

// The field vocabulary is not defined here. Phase 8 introduced a version chain
// that has to *write* the same fields this module *reads* and validates, and two
// definitions of "how is a field spelled" is two definitions that will drift. So
// these are the core functions, re-exported under the names this module's callers
// already use: `dio_core::card_field` owns the vocabulary, and both sides call it.
pub use dio_core::card_field::{
    card_content_hash as card_version_of, card_field_value, declares_mutable, is_identity_field,
    is_relationship_field,
};

/// The card field path a divergence storage key stands for, or `None` when the
/// key names a field the card has no path for.
///
/// The bridge between the two vocabularies. A trigger speaks in storage keys
/// (`core_principles`, because that is what the counter persists), and a
/// candidate speaks in card paths (`core.core_principles`, because that is what
/// `dynamic_field_declarations` and `card_field_value` speak). The scope check
/// has to compare them, and it must compare them in the candidate's vocabulary
/// so a mismatch is a real disagreement rather than a spelling difference.
///
/// `None` is the answer for a key with no card path — `core_identity` is
/// observed by the counter but is identity, and a field that is not addressable
/// on a card cannot be the target of a candidate. Returning `None` makes the
/// scope check skip, and the identity check refuses it first anyway; the point
/// is that an unmappable key must not be guessed at.
fn triggered_card_path(key: &str) -> Option<&'static str> {
    use dio_core::divergence::DivergenceField as D;
    use dio_core::scope::EvolvedField;
    Some(match D::from_key(key)? {
        D::CoreIdentity => "core.core_identity",
        D::RoleAnchors => "core.role_anchors",
        D::RelationshipState => "adaptive.default_relationship_state",
        D::EmotionalState => "adaptive.default_emotional_state",
        D::CorePersonality => EvolvedField::Personality.card_path(),
        D::CorePrinciples => EvolvedField::Principles.card_path(),
        D::LongTermGoals => EvolvedField::LongTermGoals.card_path(),
        // Never observed, so never a trigger's field. Answering rather than
        // panicking keeps a widened roster from turning a bookkeeping gap into
        // a crash mid-conversation.
        D::Health | D::Position | D::ColdStart => return None,
    })
}

// ---------------------------------------------------------------------------
// Gathering
// ---------------------------------------------------------------------------

/// Assemble the divergence interval's context for one trigger.
///
/// Reads the character the request names, from the card library on disk.
///
/// # Why the card comes only from the library
///
/// Phase 6's trigger submitted a pointer plus some evidence, never a copy of
/// the card. A candidate is a claim about a specific baseline, so the baseline
/// has to be the one that exists when the claim is checked: a card frozen in a
/// payload could have moved, and validating against it would bless a claim
/// about a version that is gone.
///
/// # Errors
///
/// Returns a message when the character id in the request is malformed, or when
/// no card for it is on file. Both are reported rather than evaluated against
/// an empty baseline: an evaluation with no card has no version, no declared
/// fields, and nothing to compare, and "nothing to change" from a missing
/// baseline is not a conclusion.
pub fn gather_context(
    repo: &SqliteCharacterMemoryRepository,
    request: &LongTermEvaluationRequest,
    library: &CardLibrary,
) -> Result<LongTermContext, String> {
    let character =
        CharacterId::try_new(&request.character).map_err(|e| format!("bad character id: {e}"))?;
    // The authoring file is read first, and a character with no card at all is
    // still an error: without a baseline there is nothing to compare, and
    // "nothing to change" from a missing baseline is not a conclusion.
    let authored = library
        .get(&character)
        .map(|loaded| loaded.card.clone())
        .ok_or_else(|| {
            format!(
                "no card on file for {character}: a long-term evaluation needs the \
                 baseline it is comparing against"
            )
        })?;

    let session = SessionId::new(request.session_id.clone());

    // The baseline is this session's card instance when one has been taken.
    //
    // The instance is the card the conversation is actually talking to, so an
    // evaluation compares the character's drift against that snapshot rather
    // than against a global head the session may never have adopted. A job with
    // no instance on file falls back to the chain head — the same baseline the
    // bind would have snapshotted — which keeps evaluations that predate the
    // bind (or run outside one) meaningful instead of baseline-less.
    //
    // `card_version` is the baseline's content hash, the same string a claim is
    // pinned to and the handover re-reads, so whichever source supplied the
    // card the two rules stay in step.
    let card = match repo.load_card_instance(&session, &character)? {
        Some(instance) => instance.card,
        None => dio_core::card_revision::current_card(repo, &character, &authored),
    };

    let state = read_state(repo, &session, &character);
    let relationships = repo
        .load_relationships(&session, &character)
        .unwrap_or_default();
    let memories = read_memories(repo, &session, &character);
    let state_history = read_state_history(repo, &session, &character);
    let dialogue = read_dialogue(repo, &session, request.observations);

    Ok(LongTermContext {
        request: request.clone(),
        card_version: card_version_of(&card),
        card,
        state,
        relationships,
        memories,
        dialogue,
        state_history,
    })
}

fn read_state(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
) -> CharacterState {
    match repo.load_character_state(session, character) {
        //  空三级不是位子：这一行的位置列没写过， evaluator 读到的就应当是
        //  "不知道"，而不是加载器补出来的一个地名。
        Ok(Some((health, position))) => {
            let position = position.is_placed().then_some(position);
            CharacterState::new(health, position)
        }
        // No row is the normal case for a character nobody has touched, not an
        // error: the state is Normal and unknown, and a field with no value is
        // something the evaluator reads rather than something we invent.
        Ok(None) => CharacterState::default(),
        Err(e) => {
            eprintln!(
                "⚠ 长期评估读取 {character} 的当前状态失败，降级为默认值: {e} / \
                 long-term evaluation could not read {character}'s state, \
                 falling back to defaults: {e}"
            );
            CharacterState::default()
        }
    }
}

fn read_memories(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
) -> Vec<String> {
    let scope = CharacterMemoryScope::new(session.clone(), character.clone());
    match repo.active_memory_heads_for(&scope) {
        Ok(heads) => heads
            .into_iter()
            .rev()
            .take(MAX_MEMORIES)
            .map(|head| head.content.body)
            .collect(),
        Err(e) => {
            eprintln!(
                "⚠ 长期评估读取 {character} 的记忆失败，继续不带记忆评估: {e} / \
                 long-term evaluation could not read {character}'s memories, \
                 continuing without them: {e}"
            );
            Vec::new()
        }
    }
}

fn read_state_history(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
) -> Vec<String> {
    match repo.state_history_for(session, character, MAX_STATE_HISTORY) {
        Ok(rows) => rows
            .into_iter()
            .map(|row| {
                format!(
                    "{}:{}:{}:{}:{} ({})",
                    row.health, row.realm, row.zone, row.scene, row.detail, row.reason
                )
            })
            .collect(),
        Err(e) => {
            eprintln!(
                "⚠ 长期评估读取 {character} 的状态历史失败，继续不带历史评估: {e} / \
                 long-term evaluation could not read {character}'s state history, \
                 continuing without it: {e}"
            );
            Vec::new()
        }
    }
}

fn read_dialogue(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    observations: u32,
) -> Vec<String> {
    // The trigger persists the interval's length, not its turn ids, so the
    // window is derived from that length and capped. Documented at
    // `MAX_INTERVAL_TURNS`: a bound derived from a count is an estimate of the
    // interval, not a record of it.
    let wanted = usize::try_from(observations.saturating_mul(2))
        .unwrap_or(MAX_INTERVAL_TURNS)
        .saturating_add(4)
        .min(MAX_INTERVAL_TURNS);
    match repo.recent_turns(session, wanted) {
        Ok(turns) => turns
            .into_iter()
            .map(|turn| format!("{}: {}", turn.speaker, turn.body))
            .collect(),
        Err(e) => {
            eprintln!(
                "⚠ 长期评估读取对话失败，继续不带对话评估: {e} / \
                 long-term evaluation could not read the transcript, \
                 continuing without it: {e}"
            );
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn render_declared_fields(card: &CharacterCard) -> String {
    let declared = &card.adaptive_interface.dynamic_field_declarations;
    if declared.is_empty() {
        return "（这张卡没有声明任何可演化字段，因此本次评估不可能提出候选）\n\
                (this card declares no mutable field, so no candidate is possible)"
            .to_string();
    }
    declared
        .iter()
        .map(|field| match card_field_value(card, field) {
            Some(value) => format!("- {field} = {value}"),
            None => format!("- {field} = (no readable current value)"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_relationships(relationships: &[DirectedRelationship]) -> String {
    if relationships.is_empty() {
        return "（这个角色还没有表达过对任何人的感受）\n\
                (this character has expressed a feeling toward nobody)"
            .to_string();
    }
    relationships
        .iter()
        .map(|r| {
            format!(
                "- {}→{}: {}",
                r.owner_id.as_str(),
                r.target_id.as_str(),
                r.summary
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_list(empty: &str, items: &[String]) -> String {
    if items.is_empty() {
        return empty.to_string();
    }
    items
        .iter()
        .map(|item| format!("- {item}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    // The version a card declares. The library only names the card type now —
    // the field *vocabulary* moved to `dio_core::card_field` — but a card is
    // still written in this schema, and these tests build one.
    use dio_core::character_card::CARD_SCHEMA_VERSION;

    #[test]
    fn a_card_version_changes_when_any_field_changes() {
        let base = card();
        let same = card();
        assert_eq!(card_version_of(&base), card_version_of(&same));

        let mut edited = base.clone();
        edited.core.core_personality.push("记仇".to_string());
        assert_ne!(card_version_of(&base), card_version_of(&edited));

        let mut renamed = base.clone();
        renamed.core.name = "画师乙".to_string();
        assert_ne!(card_version_of(&base), card_version_of(&renamed));
    }

    #[test]
    fn a_card_version_names_its_schema() {
        assert!(card_version_of(&card()).starts_with(CARD_SCHEMA_VERSION));
    }

    #[test]
    fn a_relationship_field_is_refused_however_it_is_spelled() {
        for field in [
            "adaptive.default_relationship_state",
            "relationship_state",
            "core.relations",
        ] {
            assert!(
                is_relationship_field(field),
                "{field} must count as a relationship"
            );
        }
        assert!(!is_relationship_field("core.core_personality"));
    }

    #[test]
    fn identity_fields_are_locked_but_cold_start_and_extensions_are_not() {
        for field in [
            "core.name",
            "core.species",
            "core.core_identity",
            "schema_version",
            "character_id",
        ] {
            assert!(is_identity_field(field), "{field} must be locked");
        }
        // v2 起这两个前缀不再算身份字段：`cold_start` 是作者写的开场设定
        // （放开它才谈得上「开场设定可编辑」），`extensions` 是作者自己的
        // 逃生舱。把它们归进「身份」会让每次编辑都背一条「你在改这个人是谁」
        // 的警告，而那句话对开场白不成立。
        assert!(!is_identity_field("cold_start.relationship_premise"));
        assert!(!is_identity_field("extensions.rule_hooks"));
        assert!(!is_identity_field("core.role_anchors"));
    }

    #[test]
    fn only_a_card_declaration_makes_a_field_mutable() {
        let mut card = card();
        assert!(!declares_mutable(&card, "core.role_anchors"));
        card.adaptive_interface
            .dynamic_field_declarations
            .push("core.role_anchors".to_string());
        assert!(declares_mutable(&card, "core.role_anchors"));
    }

    #[test]
    fn an_unknown_field_has_no_value_rather_than_an_empty_one() {
        assert_eq!(
            card_field_value(&card(), "core.role_anchors"),
            Some("画师".into())
        );
        assert_eq!(card_field_value(&card(), "core.nope"), None);
    }

    #[test]
    fn prose_is_not_a_verdict() {
        let err = parse_verdict("我觉得他变了。").expect_err("prose must not parse");
        assert!(format!("{err}").contains("JSON"), "{err}");
    }

    #[test]
    fn a_verdict_with_a_missing_reason_still_parses_with_a_stated_default() {
        // Parsing is about shape. A reasonless verdict is still the model's
        // answer; the emptiness is reported in the result, not invented over.
        let verdict = parse_verdict(r#"{"type": "no_change"}"#).expect("parses");
        match verdict {
            LongTermVerdict::NoChange { reason } => assert!(!reason.trim().is_empty()),
            other => panic!("expected no_change, got {other:?}"),
        }
    }

    fn card() -> CharacterCard {
        CharacterCard {
            schema_version: CARD_SCHEMA_VERSION.to_string(),
            character_id: CharacterId::new("char_00000101"),
            core: dio_core::character_card::CharacterCore {
                name: "画师".into(),
                species: "human".into(),
                core_identity: "沉默的画师".into(),
                core_personality: vec!["寡言".into()],
                core_principles: vec!["不欠人情".into()],
                role_anchors: vec!["画师".into()],
                long_term_goals: Vec::new(),
                gender: dio_core::character_card::Gender::Unspecified,
            },
            cold_start: None,
            adaptive_interface: dio_core::character_card::AdaptiveInterface {
                dynamic_field_declarations: vec!["core.core_personality".into()],
                default_relationship_state: Some("与所有人保持距离".into()),
                default_emotional_state: None,
                state_ownership: Default::default(),
            },
            extensions: Default::default(),
        }
    }
}
