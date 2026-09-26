//! Debt-2 phase 8: the character-card revision chain.
//!
//! # What this is
//!
//! A card that changes is a card somebody will want to look at afterwards: what
//! did it say, who said it should say that, and can it be undone. So an applied
//! change is not an in-place edit — it is a new [`CardRevision`] whose parent is
//! the version it replaced, carrying the field-level diff, the reason, the
//! turns it rests on, a timestamp, and a content hash.
//!
//! # What this is deliberately not
//!
//! **No branches, no merges.** There is one line of versions per character, and
//! a new version's parent is always the current head. That is the whole of the
//! Git-shaped part: a parent pointer, a content hash, and a diff. There is no
//! `checkout`, no detached head, no rebase, no three-way merge, and no second
//! line to reconcile. A divergent version is refused
//! ([`ApplyRefusal::StaleBase`]) rather than parked on a side branch, because a
//! card that has two live versions is a card with two answers to "what does this
//! character believe", and the code that reads it has no way to choose.
//!
//! **Rollback is a new version, not a deletion.** Undoing version 4 does not
//! remove versions 4 and 5; it appends version 6 whose content is version 3's.
//! History stays complete and append-only, so "how did we get here" survives
//! having been here before. This is why [`CardRevisionStore::rollback`] returns
//! a new revision rather than a unit.
//!
//! **No model, ever.** This module validates mechanically and applies. It has no
//! LLM handle, builds no prompt, and cannot form an opinion about whether a
//! change is *good*. The evaluation that produced a claim is a different
//! module in a different crate, and the boundary between them is a value
//! crossing a function call.
//!
//! # Why application re-checks everything validation checked
//!
//! Phase 7 validates a candidate against the card it showed the model. Phase 8
//! applies it later, possibly after the card moved, and — critically — a claim
//! can arrive from anywhere, including a queue payload, a hand-written test, or
//! a person editing a character in the UI. So [`apply_claim`] re-runs every
//! mechanical check against the *current* head and refuses on its own
//! authority. The rule is the same in both places because the rules live in
//! [`crate::card_field`] and are called from both, but the decision is made
//! twice, and the second time is the one that matters.
//!
//! # Two writers, one chain
//!
//! A card is written by two kinds of writer with very different standing: a
//! State LLM proposing changes to the character it is attached to, and a person
//! correcting their own character in the UI. [`apply_claim`] serves both, and
//! [`FieldChangeClaim::source`] is what tells them apart — one function, one
//! history, one answer to "what did this character used to believe". The tiers
//! are documented on [`apply_claim`] itself; the short version is that a model
//! is confined to a whitelist of fields with bounded values, and a person is
//! confined to neither but is told, in [`ApplyWarning`], what their edit
//! costs.

use crate::card_field::{
    card_content_hash, card_field_value, declares_mutable, diff_cards, is_lifecycle_field,
    is_relationship_field, is_user_editable_identity_field, set_card_field_value,
    validate_machine_value, CardFieldDiff, ClaimSource, FieldChangeClaim, FieldWriteError,
    LLM_WRITABLE_FIELDS, WARN_IDENTITY_FIELD,
};
use crate::character_card::CharacterCard;
use crate::session::CharacterId;
use serde::{Deserialize, Serialize};

/// One version of one character's card.
///
/// Only `PartialEq` is derived, not `Eq`: [`CharacterCard`] is not `Eq` (its
/// `ExpiryPolicy` may hold a `serde_json::Value`).
///
/// `version` is a per-character sequence starting at 0. 0 is not special beyond
/// being first: it has `parent: None`, and every later version names the
/// version it replaced. There is no "current" flag on a row — the head is the
/// greatest `version`, which is a fact about the data rather than a claim stored
/// beside it that could disagree.
#[derive(Debug, Clone, PartialEq)]
pub struct CardRevision {
    /// Whose long-term model this is a version of.
    pub character: CharacterId,
    /// Position in this character's single line of versions, from 0.
    pub version: u64,
    /// The version this one replaced. `None` only for version 0.
    pub parent: Option<u64>,
    /// The card as it read at this version.
    pub card: CharacterCard,
    /// Content hash of [`Self::card`], so "did anything change" needs no diff.
    pub content_hash: String,
    /// What changed relative to the parent, field by field.
    ///
    /// Empty for version 0, which has no parent to differ from.
    pub diff: Vec<CardFieldDiff>,
    /// Why this version exists, in the proposer's own words.
    pub reason: String,
    /// Turn ids the change rests on. Empty for version 0 and for a rollback,
    /// which rests on the version it restores rather than on dialogue.
    pub source_turn_ids: Vec<String>,
    /// When it was recorded, as epoch milliseconds.
    pub recorded_at: i64,
}

impl CardRevision {
    /// The first version of a card: the card as authored, with no parent and no
    /// reason beyond "this is how they were written".
    ///
    /// Recorded rather than implied so that a card's history starts at the card
    /// and not at the first thing that happened to it. Without it, "restore the
    /// card as authored" is not expressible — there would be no version holding
    /// the authored content.
    #[must_use]
    pub fn baseline(character: CharacterId, card: CharacterCard, recorded_at: i64) -> Self {
        Self {
            character,
            version: 0,
            parent: None,
            content_hash: card_content_hash(&card),
            card,
            diff: Vec::new(),
            reason: "初始版本：角色卡作者所写的样子。\
                     (v0: the card as its author wrote it.)"
                .to_string(),
            source_turn_ids: Vec::new(),
            recorded_at,
        }
    }

    /// Whether this version is the head of its line.
    ///
    /// A property of a *set* of versions, not of one, so it is asked of a
    /// history rather than of a row.
    #[must_use]
    pub fn is_head(&self, history: &[CardRevision]) -> bool {
        history
            .iter()
            .filter(|r| r.character == self.character)
            .map(|r| r.version)
            .max()
            == Some(self.version)
    }

    /// A one-line rendering, for a log or a report.
    #[must_use]
    pub fn summary(&self) -> String {
        let changes = if self.diff.is_empty() {
            "无字段变更".to_string()
        } else {
            self.diff
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        };
        format!(
            "{} v{} (parent {}) {} @{} — {changes}",
            self.character,
            self.version,
            self.parent
                .map_or_else(|| "-".to_string(), |p| p.to_string()),
            self.content_hash,
            self.recorded_at
        )
    }
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// Why one claim was not applied.
///
/// Every variant is a mechanical fact. A refusal that said "this change did not
/// seem right" would be a model's opinion wearing a system's clothes, and the
/// reader would have no way to tell a policy from a model's opinion.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApplyRefusal {
    /// The character has no version chain at all, so there is no baseline to
    /// apply against.
    NoBaseline {
        /// Who was named.
        character: CharacterId,
    },
    /// The claim was computed against a version that is no longer the head.
    StaleBase {
        /// The field it named.
        field: String,
        /// The version the claim was validated against.
        claimed: String,
        /// The head's content hash now.
        actual: String,
    },
    /// The claim aims at a different character than the chain it arrived on.
    ForeignCharacter {
        /// Who it tried to change.
        aimed_at: String,
    },
    /// A relationship field: written by the owning character's own Chat LLM,
    /// never by the State LLM and never by this mechanism.
    RelationshipOwnedElsewhere {
        /// The field it named.
        field: String,
    },
    /// A field a *model* may not write, whatever else is true of it.
    ///
    /// Not `Identity`, and the difference is the point. "This field is about
    /// who the character is" is a statement about the field; "a machine may not
    /// write this" is a statement about the writer, and it is the one a reader
    /// needs — because a person *can* write this same field. Reporting an
    /// identity field as locked, when the person who authored it is about to be
    /// told it is locked, describes a policy that does not exist.
    NotMachineWritable {
        /// The field it named.
        field: String,
    },
    /// A field whose correctness lives in a state machine, not in its value.
    ///
    /// Distinct from `NotMachineWritable` because no source may write it: the
    /// author is not refused here for being a machine, but because the runtime
    /// advances this field on its own schedule and a hand edit would leave the
    /// stored counters disagreeing with the code that maintains them.
    LifecycleState {
        /// The field it named.
        field: String,
    },
    /// The card never declared this field mutable.
    NotDeclared {
        /// The field it named.
        field: String,
    },
    /// The value is the wrong shape to be worth storing.
    ///
    /// Not `Unwritable`: unwritable means the card has no slot for this value
    /// at all, while this field takes values perfectly well and *this* one is
    /// blank, oversized or a runaway list. Merging them would tell a reader
    /// their field does not exist when the real problem is one number.
    ValueRejected {
        /// The field it named.
        field: String,
        /// ⭐ Bilingual-ready: what is wrong with the value, in prose.
        reason: String,
    },
    /// The head does not hold the value the claim says it holds.
    StaleBefore {
        /// The field it named.
        field: String,
        /// What the claim said.
        claimed: String,
        /// What the head says.
        actual: String,
    },
    /// The proposed value is the value already on file.
    NoopChange {
        /// The field it named.
        field: String,
    },
    /// A claim with no reason or no source turn behind it.
    Unsubstantiated {
        /// The field it named.
        field: String,
        /// What was missing.
        missing: Vec<&'static str>,
    },
    /// The value cannot be written into the card at all.
    Unwritable {
        /// The field it named.
        field: String,
        /// What was wrong with the value.
        cause: String,
    },
}

impl std::fmt::Display for ApplyRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBaseline { character } => write!(
                f,
                "{character} has no card version chain, so there is no baseline to \
                 apply a change against"
            ),
            Self::StaleBase {
                field,
                claimed,
                actual,
            } => write!(
                f,
                "{field} was computed against card version {claimed}, but the head is \
                 now {actual}; the claim is about a version that is no longer current"
            ),
            Self::ForeignCharacter { aimed_at } => {
                write!(f, "aimed at {aimed_at}, outside this chain's character")
            }
            Self::RelationshipOwnedElsewhere { field } => write!(
                f,
                "{field} is a relationship: it is written by the character's own \
                 Chat LLM, never by the State LLM"
            ),
            Self::NotMachineWritable { field } => write!(
                f,
                "{field} is not a field a machine may write: a State LLM proposes \
                 changes to a character's evolving personality, principles and goals, \
                 and a person editing in the UI may write this field"
            ),
            Self::LifecycleState { field } => write!(
                f,
                "{field} is lifecycle state the runtime maintains (thresholds, counters, \
                 an active flag), not card prose, so no source may write it by hand"
            ),
            Self::ValueRejected { field, reason } => {
                write!(f, "{field} cannot take this value: {reason}")
            }
            Self::NotDeclared { field } => write!(
                f,
                "{field} is not declared mutable by this card \
                 (adaptive_interface.dynamic_field_declarations)"
            ),
            Self::StaleBefore {
                field,
                claimed,
                actual,
            } => write!(
                f,
                "{field} no longer reads {claimed:?}; the card now reads {actual:?}"
            ),
            Self::NoopChange { field } => {
                write!(f, "{field} already reads the proposed value")
            }
            Self::Unsubstantiated { field, missing } => write!(
                f,
                "{field} carries no {}",
                missing
                    .iter()
                    .map(|m| format!("a {m}"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
            Self::Unwritable { field, cause } => {
                write!(f, "{field} cannot take the proposed value: {cause}")
            }
        }
    }
}

impl std::error::Error for ApplyRefusal {}

// ---------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------

/// A consequence of an applied change that the person who made it should know.
///
/// ⭐ Bilingual-ready. Not a refusal and not a log line: the change *happened*,
/// and this is the honest report of what it costs. The reason this exists as a
/// value rather than as "don't let them do that" is that the person editing a
/// character in a UI is the character's author. They wrote this being. A rule
/// that refuses them is a rule that says the runtime's accumulated associations
/// outrank the author — and when that rule fires, the author has no way to
/// change their mind, only to work around the tool.
///
/// The cost is real and it is the user's to weigh: memories and observations
/// recorded under the old value stop lining up with the card, and the LLM
/// reading those associations is reading them against a name it no longer
/// recognises. The version chain keeps the old value, so the choice is
/// reversible — which is exactly why warning beats refusing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyWarning {
    /// The field the warning is about.
    pub field: String,
    /// ⭐ Bilingual-ready: the consequence, in prose a person can act on.
    pub message: String,
}

impl std::fmt::Display for ApplyWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

/// What one applied claim produced.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedClaim {
    /// The version that was appended.
    pub revision: CardRevision,
    /// The field it changed.
    pub field: String,
    /// What this change cost, for the person who made it. Empty when the change
    /// has no consequence worth interrupting anybody over — a warning on every
    /// edit is a warning nobody reads.
    pub warnings: Vec<ApplyWarning>,
}

/// The warnings a claim carries, askable without applying it.
///
/// A pure function of the claim so a UI can say "this will orphan your
/// memories" *before* the save button, and then show the same warnings
/// afterwards. Deriving them twice — once for the preview, once inside
/// [`apply_claim`] — is the bug this avoids by having exactly one definition.
#[must_use]
pub fn warnings_for(claim: &FieldChangeClaim) -> Vec<ApplyWarning> {
    let mut warnings = Vec::new();
    if claim.source != ClaimSource::User {
        return warnings;
    }
    if is_user_editable_identity_field(&claim.field) {
        warnings.push(ApplyWarning {
            field: claim.field.clone(),
            message: WARN_IDENTITY_FIELD.to_string(),
        });
    }
    warnings
}

/// Apply one claim to the head of a character's chain.
///
/// # Who may write what
///
/// The same function serves a person in the UI and a State LLM, and the
/// difference between them is carried in [`FieldChangeClaim::source`] rather
/// than in a second code path — because a second path would be a second
/// history, and the chain's whole value is that "what did this character used
/// to believe" has one answer.
///
/// The tiers, in the order they fire:
///
/// - **Either source:** a relationship belongs to the Chat LLM in the moment,
///   a `cold_start` field belongs to the lifecycle state machine, and the
///   staleness checks hold for both writers because a person in a UI races the
///   State LLM exactly as two evaluations would.
/// - **A model only:** the field must be in [`LLM_WRITABLE_FIELDS`] and the
///   value must pass [`validate_machine_value`]. The whitelist exists because
///   a character able to rewrite its own name or its own role is not a
///   character that changed its mind; the value caps exist because this text is
///   re-rendered into the prompt on every turn from here on.
/// - **A person:** the card's `dynamic_field_declarations` does not apply.
///   That list is a statement about what a *model* may evolve on its own, not
///   a permission system for its author, and identity fields are allowed with
///   [`warnings_for`] rather than refused.
///
/// # Errors
///
/// Every refusal is mechanical and every one is checked here rather than
/// upstream, because a claim can arrive from anywhere — a queue payload, a
/// hand-written test, a UI request — and the second decision is the one that
/// matters.
///
/// The order is chosen so the message names the most fundamental problem
/// first: a relationship or lifecycle claim is refused on those grounds even if
/// its baseline has also moved, because "you may not touch that at all" is the
/// more useful thing to say, and a reader who fixed the staleness would still
/// be refused.
///
/// The staleness check is two-layered. `base_card_version` says which version
/// the claim was *computed* against, and is refused if that is no longer the
/// head; `before` says what the field *reads*, and is re-read from the head
/// even after the first check passes. The second check is not redundant: a
/// caller that never went through phase 7 has no base version to be stale
/// against, and the `before` is the only baseline such a claim carries.
pub fn apply_claim(
    history: &[CardRevision],
    claim: &FieldChangeClaim,
    recorded_at: i64,
) -> Result<AppliedClaim, ApplyRefusal> {
    let head = history
        .iter()
        .filter(|r| r.character == claim.character)
        .max_by_key(|r| r.version)
        .ok_or_else(|| ApplyRefusal::NoBaseline {
            character: claim.character.clone(),
        })?;

    if is_relationship_field(&claim.field) {
        return Err(ApplyRefusal::RelationshipOwnedElsewhere {
            field: claim.field.clone(),
        });
    }
    // Checked before the source split, because it is not a question about who
    // is asking: the runtime advances this field itself, so no claim from
    // anybody is a statement about it.
    if is_lifecycle_field(&claim.field) {
        return Err(ApplyRefusal::LifecycleState {
            field: claim.field.clone(),
        });
    }
    if claim.source == ClaimSource::Llm {
        if !LLM_WRITABLE_FIELDS.contains(&claim.field.as_str()) {
            return Err(ApplyRefusal::NotMachineWritable {
                field: claim.field.clone(),
            });
        }
        if let Err(e) = validate_machine_value(&claim.field, &claim.after) {
            return Err(ApplyRefusal::ValueRejected {
                field: e.field,
                reason: e.reason,
            });
        }
    }
    // Staleness is checked *after* authority on purpose. A relationship claim
    // is refused for the same reason whether or not its baseline moved, so
    // reporting "the card moved" for one would name a problem that fixing the
    // move would not fix.
    if !claim.base_card_version.is_empty() && claim.base_card_version != head.content_hash {
        return Err(ApplyRefusal::StaleBase {
            field: claim.field.clone(),
            claimed: claim.base_card_version.clone(),
            actual: head.content_hash.clone(),
        });
    }
    // The card's own declaration is a statement about what a model may evolve
    // on its own. Gating a person on it would mean the card could forbid its
    // own author from typing, which is the opposite of what a declaration is
    // for — so it is a machine-side rule only.
    if claim.source == ClaimSource::Llm && !declares_mutable(&head.card, &claim.field) {
        return Err(ApplyRefusal::NotDeclared {
            field: claim.field.clone(),
        });
    }
    let missing = claim.missing_evidence();
    if !missing.is_empty() {
        return Err(ApplyRefusal::Unsubstantiated {
            field: claim.field.clone(),
            missing,
        });
    }
    let Some(actual) = card_field_value(&head.card, &claim.field) else {
        return Err(ApplyRefusal::NotDeclared {
            field: claim.field.clone(),
        });
    };
    if claim.before != actual {
        return Err(ApplyRefusal::StaleBefore {
            field: claim.field.clone(),
            claimed: claim.before.clone(),
            actual,
        });
    }
    if claim.after.trim().is_empty() || claim.after == actual {
        return Err(ApplyRefusal::NoopChange {
            field: claim.field.clone(),
        });
    }

    let mut card = head.card.clone();
    if let Err(e) = set_card_field_value(&mut card, &claim.field, &claim.after) {
        return Err(ApplyRefusal::Unwritable {
            field: claim.field.clone(),
            cause: e.to_string(),
        });
    }
    let diff = diff_cards(&head.card, &card);
    debug_assert_eq!(diff.len(), 1, "one claim changes one field");

    let revision = CardRevision {
        character: claim.character.clone(),
        version: head.version.saturating_add(1),
        parent: Some(head.version),
        content_hash: card_content_hash(&card),
        card,
        diff,
        reason: claim.reason.clone(),
        source_turn_ids: claim.source_turn_ids.clone(),
        recorded_at,
    };
    Ok(AppliedClaim {
        revision,
        field: claim.field.clone(),
        warnings: warnings_for(claim),
    })
}

// ---------------------------------------------------------------------------
// History, compare, rollback
// ---------------------------------------------------------------------------

/// A field-level comparison of two versions of the same character.
///
/// Answered as a diff rather than "they are equal" / "they are not", because a
/// comparison somebody cannot read is a comparison they will not trust. Two
/// versions with identical content diff to nothing, which *is* the equal answer
/// and says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardComparison {
    /// The older version asked about.
    pub from: u64,
    /// The newer version asked about.
    pub to: u64,
    /// Every field that differs between them.
    pub fields: Vec<CardFieldDiff>,
}

impl CardComparison {
    /// Whether the two versions hold the same content.
    #[must_use]
    pub fn identical(&self) -> bool {
        self.fields.is_empty()
    }
}

/// Everything that can go wrong reading or restoring a version chain.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HistoryError {
    /// The character has no chain at all.
    UnknownCharacter {
        /// Who was asked about.
        character: CharacterId,
    },
    /// That version number does not exist for this character.
    UnknownVersion {
        /// Who was asked about.
        character: CharacterId,
        /// The version that was named.
        version: u64,
        /// The versions that do exist.
        available: Vec<u64>,
    },
    /// Two characters were compared, which is not a comparison.
    CrossCharacter {
        /// The first.
        left: CharacterId,
        /// The second.
        right: CharacterId,
    },
    /// A claim was refused, with the rule that refused it.
    Refused(ApplyRefusal),
    /// The store refused or failed the write.
    ///
    /// The message is the store's, verbatim, because this layer adds no
    /// diagnosis it cannot support.
    Store {
        /// What the store said.
        message: String,
    },
}

impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCharacter { character } => {
                write!(f, "{character} has no card version history")
            }
            Self::UnknownVersion {
                character,
                version,
                available,
            } => write!(
                f,
                "{character} has no version {version}; it has {:?}",
                available
            ),
            Self::CrossCharacter { left, right } => {
                write!(f, "{left} and {right} are two different characters' cards")
            }
            Self::Refused(e) => write!(f, "{e}"),
            Self::Store { message } => write!(f, "the card history store failed: {message}"),
        }
    }
}

impl std::error::Error for HistoryError {}

/// Find one version in a history.
fn version_of(
    history: &[CardRevision],
    character: &CharacterId,
    version: u64,
) -> Result<CardRevision, HistoryError> {
    history
        .iter()
        .find(|r| &r.character == character && r.version == version)
        .cloned()
        .ok_or_else(|| {
            let mut available: Vec<u64> = history
                .iter()
                .filter(|r| &r.character == character)
                .map(|r| r.version)
                .collect();
            available.sort_unstable();
            HistoryError::UnknownVersion {
                character: character.clone(),
                version,
                available,
            }
        })
}

/// Compare two versions of one character's card.
///
/// # Errors
///
/// [`HistoryError::CrossCharacter`] when the two versions belong to different
/// characters — their fields are spelled the same but mean different people —
/// and [`HistoryError::UnknownVersion`] when either does not exist.
pub fn compare_versions(
    history: &[CardRevision],
    character: &CharacterId,
    from: u64,
    to: u64,
) -> Result<CardComparison, HistoryError> {
    let older = version_of(history, character, from)?;
    let newer = version_of(history, character, to)?;
    Ok(CardComparison {
        from,
        to,
        fields: diff_cards(&older.card, &newer.card),
    })
}

/// Build the revision a rollback would append, without touching a store.
///
/// Split from [`CardRevisionStore::rollback`] so the decision — what a rollback
/// *is* — is a pure function of a history, and the persistence is the only
/// thing left to get wrong.
///
/// # Errors
///
/// [`HistoryError::UnknownVersion`] if `target` is not a version of this
/// character, [`HistoryError::CrossCharacter`] if the two disagree about who
/// they belong to, and [`HistoryError::Refused`] carrying
/// [`ApplyRefusal::NoopChange`] when the target already *is* the head — a
/// rollback to the version in force is not a rollback, and appending an
/// identical version would put a row in history that changed nothing.
pub fn plan_rollback(
    history: &[CardRevision],
    character: &CharacterId,
    target: u64,
    reason: &str,
    recorded_at: i64,
) -> Result<CardRevision, HistoryError> {
    let restored = version_of(history, character, target)?;
    let restored_diff_source = restored.card.clone();
    let head = history
        .iter()
        .filter(|r| &r.character == character)
        .max_by_key(|r| r.version)
        .ok_or_else(|| HistoryError::UnknownCharacter {
            character: character.clone(),
        })?;
    if head.content_hash == restored.content_hash {
        return Err(HistoryError::Refused(ApplyRefusal::NoopChange {
            field: "（整张卡）".to_string(),
        }));
    }
    Ok(CardRevision {
        character: character.clone(),
        version: head.version.saturating_add(1),
        parent: Some(head.version),
        content_hash: restored.content_hash.clone(),
        card: restored_diff_source.clone(),
        diff: diff_cards(&head.card, &restored_diff_source),
        reason: if reason.trim().is_empty() {
            format!("回退到 v{target}。 (rolled back to v{target}.)")
        } else {
            format!("回退到 v{target}：{reason} (rolled back to v{target}: {reason})")
        },
        // A rollback rests on the version it restores, not on dialogue, so it
        // cites no turns. Recording the restored version as its source would be
        // the more traceable choice, and it is the one the `parent`-and-diff
        // pair already makes: the diff says what changed, and the target is
        // named in the reason.
        source_turn_ids: Vec::new(),
        recorded_at,
    })
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

/// Where card revisions are read and written.
///
/// Declared in `dio_core` and implemented in `dio_store`, for the same reason
/// [`crate::divergence::DivergenceStore`] is: `dio_core` does no I/O, and the
/// version chain has to be testable as values.
pub trait CardRevisionStore {
    /// Every version of `character`, oldest first.
    fn load_card_revisions(&self, character: &CharacterId) -> Result<Vec<CardRevision>, String>;

    /// Append a version that was built elsewhere.
    ///
    /// Separate from [`Self::apply_card_claim`] so the baseline and a rollback
    /// can be recorded through the same path, and separate from both so that a
    /// caller cannot smuggle an unvalidated version past the checks: a store
    /// that appended blindly would make every refusal in this module optional.
    fn insert_card_revision(&self, revision: &CardRevision) -> Result<(), String>;

    /// Apply `claim` and persist the version it produced.
    ///
    /// Atomic: either the version is stored and returned, or nothing changed.
    /// A store that appended the version and then failed to return it would
    /// leave a caller unable to tell whether to retry, and retrying would
    /// append a second identical version.
    fn apply_card_claim(
        &self,
        claim: &FieldChangeClaim,
        recorded_at: i64,
    ) -> Result<CardRevision, String>;

    /// Append a rollback version restoring `target`.
    fn rollback_card(
        &self,
        character: &CharacterId,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<CardRevision, String>;
}

/// Read a character's history, or report that there is none.
///
/// Distinct from an empty history: a character whose chain was never recorded
/// and a character with no chain at all are the same thing, but a store failure
/// is not, so the two are not folded together.
pub fn history_of<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
) -> Result<Vec<CardRevision>, HistoryError> {
    store
        .load_card_revisions(character)
        .map_err(|message| HistoryError::Store { message })
}

/// The current head of a character's chain.
///
/// # Errors
///
/// [`HistoryError::UnknownCharacter`] when there is no chain at all — "no
/// version" is not "version 0 with nothing after it", because a reader that
/// conflated them would resolve an empty card as a real one.
pub fn head_of<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
) -> Result<CardRevision, HistoryError> {
    let history = history_of(store, character)?;
    if history.is_empty() {
        return Err(HistoryError::UnknownCharacter {
            character: character.clone(),
        });
    }
    Ok(history
        .into_iter()
        .max_by_key(|r| r.version)
        .expect("a non-empty history has a greatest version"))
}

/// The card a character is *on* right now.
///
/// The head's content when a chain exists, and `fallback` when it does not. A
/// caller reading a character must not have to know whether the card has ever
/// been versioned, and must not be handed an empty card because it has not.
#[must_use]
pub fn current_card<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    fallback: &CharacterCard,
) -> CharacterCard {
    head_of(store, character)
        .map(|head| head.card)
        .unwrap_or_else(|_| fallback.clone())
}

/// Record a card's authored content as version 0, if it has no chain yet.
///
/// Idempotent by version number: an existing version 0 is left exactly as it is,
/// and `Ok(None)` says so. A second call must never overwrite the baseline,
/// because a baseline that moves is a baseline nobody can roll back to.
pub fn ensure_baseline<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    card: &CharacterCard,
    recorded_at: i64,
) -> Result<Option<CardRevision>, HistoryError> {
    let history = history_of(store, character)?;
    if history.iter().any(|r| r.version == 0) {
        return Ok(None);
    }
    let revision = CardRevision::baseline(character.clone(), card.clone(), recorded_at);
    store
        .insert_card_revision(&revision)
        .map_err(|message| HistoryError::Store { message })?;
    Ok(Some(revision))
}

// ---------------------------------------------------------------------------
// Errors reachable from a store impl
// ---------------------------------------------------------------------------

/// Render a [`FieldWriteError`] the way a refusal message needs it.
///
/// Lives here rather than in `card_field` because the only thing that wants a
/// `FieldWriteError` as prose is the refusal that wraps it.
///
/// The refusals it feeds are three, and the reason each one needs prose is the
/// same: a value that cannot be stored is reported as "this field has no slot"
/// ([`ApplyRefusal::NotDeclared`], for a path the schema has no value for) or
/// as "this field will not take that" ([`ApplyRefusal::Unwritable`]) or as
/// "this field is not a field a machine may write"
/// ([`ApplyRefusal::NotMachineWritable`]). Without a sentence naming which, a
/// caller retrying a failed write cannot tell whether to shorten the value,
/// pick another field, or give up.
#[must_use]
pub fn describe_write_error(e: &FieldWriteError) -> String {
    e.to_string()
}
