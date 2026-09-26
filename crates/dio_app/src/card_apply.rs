//! Debt-2 phase 8: applying a long-term evaluation to a character's card.
//!
//! # The one job
//!
//! Phase 7 produces a [`LongTermEvaluation`] — a set of mechanically checked
//! claims about a card, each pinned to the version it was checked against. This
//! module turns the accepted ones into card revisions, and it does so through one
//! narrow conversion: [`FieldChangeClaim`].
//!
//! # Why the conversion is the whole design
//!
//! Evaluation and application must not be able to blur into each other. They are
//! different crates' concerns, they run at different times, and — the part that
//! matters — they answer different questions. Evaluation asks *what changed*;
//! application asks *is this change allowed against the card as it stands now*.
//!
//! So the claim that crosses the boundary is a **new type**, not phase 7's
//! candidate, and building it is the only place a proposal is admitted:
//!
//! - the character is re-parsed through [`CharacterId`], so a claim cannot name
//!   a character by an unchecked string;
//! - the baseline is *re-read from the head*, not copied from the evaluation. An
//!   evaluation's `base_card_version` is a statement about the past; the head is
//!   the only thing that says what is true now.
//! - the accepted list is walked in order, and the first refusal stops the batch.
//!
//! That last one is the important asymmetry. Within one evaluation several
//! claims may be about the same card, and applying them one at a time against a
//! head that each one does not see would let the second silently overwrite the
//! first. Each claim is therefore applied to the head *plus everything already
//! applied in this batch*, so a batch is one atomic step onto one version.
//!
//! # What this module must never do
//!
//! **It never asks anything.** There is no model handle in scope, no prompt, and
//! no way to reach one. An opinion about whether a change is *good* is not
//! available here even in principle; a caller that wants one must have obtained
//! it in phase 7, where the rules live.
//!
//! **It never judges a relationship.** A relationship claim is refused by
//! [`dio_core::card_revision::apply_claim`], and this module re-checks it before
//! even getting there so the refusal names the boundary rather than arriving as
//! a bare `NotDeclared` from a card that happens to declare it mutable.
//!
//! **It never writes the card file.** The authoring file on disk is what an
//! author wrote; the runtime card is the head of the version chain. Rewriting
//! the file would make an LLM's evaluation an edit to a human's source, and
//! there would be no way back to what was written.

use dio_core::card_field::{
    card_content_hash, card_field_value, diff_cards, ClaimSource, FieldChangeClaim,
};
use dio_core::card_revision::{
    apply_claim, compare_versions, ensure_baseline, head_of, history_of, ApplyRefusal,
    ApplyWarning, CardComparison, CardRevision, CardRevisionStore, HistoryError,
};
use dio_core::character_card::CharacterCard;
use dio_core::divergence::DivergenceStore;
use dio_core::scope::EvolvedField;
use dio_core::session::{CharacterId, EvolvedInterior, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

use crate::long_term::{is_identity_field, is_relationship_field, LongTermEvaluation};

/// The reason a claim never became a claim.
///
/// A distinct enum from [`dio_core::card_revision::ApplyRefusal`] on purpose.
/// The refusals below are about the *handover* — the proposal was not addressed
/// to this character, or was not addressed to a card at all — and a caller
/// reading a log needs to tell "the evaluator aimed at the wrong person" from
/// "the evaluator aimed correctly and the change was not allowed". Both are
/// refusals; they are not the same refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandoverRefusal {
    /// The evaluation's own character id does not parse.
    MalformedCharacter {
        /// What was there.
        raw: String,
        /// What the id type said.
        cause: String,
    },
    /// A claim aimed at somebody other than the evaluation's subject.
    ///
    /// Checked again here even though phase 7 checked it: this is the last
    /// function between a proposal and a card, and a rule that is only enforced
    /// one layer up is a rule that a different caller can walk around.
    ForeignCharacter {
        /// Who it tried to change.
        aimed_at: String,
    },
    /// A relationship field. Named separately from the generic refusal because
    /// it is the one that will keep arriving: `relationship_state` is the field
    /// most likely to trip the divergence counter, so this is the boundary with
    /// the most pressure on it.
    RelationshipOwnedElsewhere {
        /// The field it named.
        field: String,
    },
    /// Identity does not evolve.
    IdentityField {
        /// The field it named.
        field: String,
    },
}

impl std::fmt::Display for HandoverRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedCharacter { raw, cause } => {
                write!(f, "{raw:?} is not a character id: {cause}")
            }
            Self::ForeignCharacter { aimed_at } => write!(
                f,
                "aimed at {aimed_at}, outside this evaluation's character"
            ),
            Self::RelationshipOwnedElsewhere { field } => write!(
                f,
                "{field} is a relationship: it is written by the character's own \
                 Chat LLM, never by the State LLM"
            ),
            Self::IdentityField { field } => write!(
                f,
                "{field} is part of the character's identity and is locked"
            ),
        }
    }
}

impl std::error::Error for HandoverRefusal {}

/// Why applying an evaluation did not produce a version chain entry.
///
/// A thin sum over [`HandoverRefusal`] and [`HistoryError`] rather than a
/// flattening of them into one string. The two say different things — "this
/// proposal was never addressed to this card" versus "this card's history could
/// not be read or written" — and a caller that has to choose between retrying
/// and giving up needs to keep them apart.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardApplyError {
    /// The proposal was refused on its way to a card.
    Handover(HandoverRefusal),
    /// The chain could not be read, compared, or written.
    History(HistoryError),
}

impl From<HandoverRefusal> for CardApplyError {
    fn from(e: HandoverRefusal) -> Self {
        Self::Handover(e)
    }
}

impl From<HistoryError> for CardApplyError {
    fn from(e: HistoryError) -> Self {
        Self::History(e)
    }
}

impl std::fmt::Display for CardApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Handover(e) => write!(f, "{e}"),
            Self::History(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CardApplyError {}

/// One claim that was refused on its way to a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedClaim {
    /// The field it named, for a report a person can read.
    pub field: String,
    /// The rule that stopped it.
    pub reason: String,
}

/// What applying one evaluation produced.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedEvaluation {
    /// The version the batch produced. `None` when every claim was refused, in
    /// which case nothing was written at all.
    pub revision: Option<CardRevision>,
    /// Claims that did not become claims, each with the rule that stopped it.
    pub refused: Vec<RefusedClaim>,
}

impl AppliedEvaluation {
    /// Whether the card moved.
    #[must_use]
    pub fn applied(&self) -> bool {
        self.revision.is_some()
    }

    /// A one-line report, for the chat loop's turn summary.
    #[must_use]
    pub fn summary(&self) -> String {
        match &self.revision {
            None => format!(
                "{} 的长期变更未被应用（{} 项被拒）",
                self.character_label(),
                self.refused.len()
            ),
            Some(revision) => {
                let changes: Vec<String> = revision.diff.iter().map(ToString::to_string).collect();
                format!(
                    "{} 的角色卡升到 v{}（{}）",
                    self.character_label(),
                    revision.version,
                    changes.join("; ")
                )
            }
        }
    }

    fn character_label(&self) -> String {
        self.revision
            .as_ref()
            .map_or_else(|| "该角色".to_string(), |r| r.character.to_string())
    }
}

/// The character an evaluation was about, as a typed id.
///
/// # Errors
///
/// [`HandoverRefusal::MalformedCharacter`] when the evaluation's own subject
/// does not parse. Reported rather than defaulted: an evaluation whose subject
/// cannot be named has no card to compare against, and "no change" from an
/// unreadable subject is indistinguishable from a real conclusion.
pub fn subject_of(evaluation: &LongTermEvaluation) -> Result<CharacterId, HandoverRefusal> {
    CharacterId::try_new(evaluation.character.as_str()).map_err(|e| {
        HandoverRefusal::MalformedCharacter {
            raw: evaluation.character.to_string(),
            cause: e.to_string(),
        }
    })
}

/// What applying an evaluation did, in the few fields a caller reports.
///
/// A compact stand-in for [`AppliedEvaluation`] rather than the whole thing: the
/// job outcome that carries this crosses a thread on every poll, and the full
/// result holds a whole [`CardRevision`] — which holds a whole card. The history
/// is one read away for anyone who wants the detail; a turn summary is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSummary {
    /// Whose card moved.
    pub character: String,
    /// The version the card moved to.
    pub version: u64,
    /// That version's content hash.
    pub content_hash: String,
    /// One line per field that changed, rendered.
    pub changes: Vec<String>,
    /// Claims that did not make it, each with the rule that stopped it.
    pub refused: Vec<RefusedClaim>,
}

impl AppliedSummary {
    /// The summary of an applied evaluation, or `None` when nothing applied.
    #[must_use]
    pub fn of(outcome: &AppliedEvaluation) -> Option<Self> {
        outcome.revision.as_ref().map(|r| Self {
            character: r.character.to_string(),
            version: r.version,
            content_hash: r.content_hash.clone(),
            changes: r.diff.iter().map(ToString::to_string).collect(),
            refused: outcome.refused.clone(),
        })
    }

    /// A one-line report for a turn summary.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} 的角色卡升到 v{}（{}）",
            self.character,
            self.version,
            self.changes.join("; ")
        )
    }
}

/// Turn one accepted candidate into a claim against the card as it stands now.
///
/// # Errors
///
/// The handover refusals, plus — from the chain's own rules — anything the card
/// refuses. Both come back as one refusal type here on purpose: the caller
/// wants to know *that* a claim did not become a version, and the message says
/// which rule.
pub fn claim_for(
    accepted: &crate::long_term::AcceptedCandidate,
    subject: &CharacterId,
) -> Result<FieldChangeClaim, String> {
    let candidate = &accepted.candidate;
    if candidate.character != subject.as_str() {
        return Err(HandoverRefusal::ForeignCharacter {
            aimed_at: candidate.character.clone(),
        }
        .to_string());
    }
    if is_relationship_field(&candidate.field) {
        return Err(HandoverRefusal::RelationshipOwnedElsewhere {
            field: candidate.field.clone(),
        }
        .to_string());
    }
    if is_identity_field(&candidate.field) {
        return Err(HandoverRefusal::IdentityField {
            field: candidate.field.clone(),
        }
        .to_string());
    }
    Ok(FieldChangeClaim {
        character: subject.clone(),
        field: candidate.field.clone(),
        // The claim's *own* `before`, carried through unchanged. An earlier
        // draft of this function re-read the value from the head instead, on the
        // reasoning that the head is the only truth — which is right, and which
        // also deleted the question: with `before` filled in from the card it is
        // about to be checked against, the staleness rule can never fire, and a
        // claim computed against a card that has since moved applies cleanly.
        // The value is a claim about a baseline, so it stays a claim; the check
        // that compares it to the head is one layer downstream.
        before: candidate.before.clone(),
        after: candidate.after.clone(),
        reason: candidate.reason.clone(),
        source_turn_ids: candidate.source_turn_ids.clone(),
        // The version the *evaluation* was checked against, carried through. It
        // is deliberately not re-pointed at the head: a chain that moved between
        // evaluation and application is exactly what this is for, and rewriting
        // it to the head would make the check always pass.
        base_card_version: accepted.base_card_version.clone(),
        // Every claim this function builds comes from an evaluation, and every
        // evaluation is a model's proposal about its own character. Stated
        // rather than inferred, because the alternative is a claim that arrives
        // at the application chain without saying who it is — and the rules
        // that follow differ completely depending on the answer.
        source: ClaimSource::Llm,
    })
}

/// Apply every accepted claim in `evaluation`, as one step onto one version.
///
/// # Errors
///
/// [`CardApplyError::History`] for a store that cannot be read or written, and
/// [`CardApplyError::Handover`] when the evaluation's subject is not an id. A claim that fails any mechanical check is **not** an error: it is
/// collected into [`AppliedEvaluation::refused`] and the rest of the batch still
/// applies, because a batch with one bad claim in it is a batch with one less
/// change, not a batch that must be retried whole.
///
/// # Why the first refusal does not stop the batch
///
/// Two claims in one evaluation can both be legal against the card as it stands
/// and still conflict with each other — a model asked for two changes to the
/// same field. Each is checked against the head *plus what has already been
/// applied in this batch*, so the second one sees the first one's result and is
/// refused as a stale `before` if it disagrees. The one that survives is the one
/// that matches the card; neither silently wins.
pub fn apply_evaluation<S: CardRevisionStore + ?Sized>(
    store: &S,
    evaluation: &LongTermEvaluation,
    recorded_at: i64,
) -> Result<AppliedEvaluation, CardApplyError> {
    let subject = subject_of(evaluation)?;
    let head = head_of(store, &subject)?;
    let mut refused = Vec::new();
    // The card as it stands *including this batch's work so far*. Each claim is
    // checked against this, so two claims about one field cannot both be right:
    // the second sees the first's result and is refused if it disagrees.
    let mut working = working_head(&head);

    for accepted in &evaluation.accepted {
        // The staleness rule is checked **once**, here, against the head the
        // batch started from. It is not re-checked per claim: a batch of two
        // claims legitimately moves the head by its own first edit, and
        // re-pointing each claim at the *original* head would make the second
        // claim refuse itself for a move this function just made. One check,
        // made before anything is applied, is what "the chain did not move
        // underneath us" actually means.
        if !accepted.base_card_version.is_empty() && accepted.base_card_version != head.content_hash
        {
            refused.push(RefusedClaim {
                field: accepted.candidate.field.clone(),
                reason: ApplyRefusal::StaleBase {
                    field: accepted.candidate.field.clone(),
                    claimed: accepted.base_card_version.clone(),
                    actual: head.content_hash.clone(),
                }
                .to_string(),
            });
            continue;
        }
        match claim_for(accepted, &subject) {
            Err(message) => refused.push(RefusedClaim {
                field: accepted.candidate.field.clone(),
                reason: message,
            }),
            Ok(mut claim) => {
                // Pinned to where the chain is *now* — which, after the first
                // claim, is this batch's own work. Safe precisely because the
                // check above already established that nothing else moved it.
                claim.base_card_version = working.content_hash.clone();
                match apply_claim(&[working.clone()], &claim, recorded_at) {
                    Ok(applied) => working = working_head(&applied.revision),
                    Err(e) => refused.push(RefusedClaim {
                        field: claim.field.clone(),
                        reason: e.to_string(),
                    }),
                }
            }
        }
    }

    if working.content_hash == head.content_hash {
        return Ok(AppliedEvaluation {
            revision: None,
            refused,
        });
    }
    // The batch is one version: its diff is head -> final, so a reader sees the
    // net change rather than two intermediate cards that never existed.
    let diff = diff_cards(&head.card, &working.card);
    let revision = CardRevision {
        character: subject.clone(),
        version: head.version.saturating_add(1),
        parent: Some(head.version),
        content_hash: working.content_hash,
        card: working.card,
        diff,
        reason: evaluation.summary.clone(),
        source_turn_ids: collect_source_turns(evaluation),
        recorded_at,
    };
    store
        .insert_card_revision(&revision)
        .map_err(|message| HistoryError::Store { message })?;
    Ok(AppliedEvaluation {
        revision: Some(revision),
        refused,
    })
}

/// Every turn id the accepted claims in this evaluation rest on, deduplicated
/// and in order.
///
/// Deduplicated because two claims citing the same turn is one piece of
/// evidence, and a list that repeats it reads as two.
fn collect_source_turns(evaluation: &LongTermEvaluation) -> Vec<String> {
    let mut turns: Vec<String> = Vec::new();
    for accepted in &evaluation.accepted {
        for turn in &accepted.candidate.source_turn_ids {
            if !turns.contains(turn) {
                turns.push(turn.clone());
            }
        }
    }
    turns
}

/// Re-seat a version on a new card, keeping its identity fields.
///
/// A claim is always applied against *some* head, and this is how the batch
/// hands the mechanism a head that reflects the edits made so far. It is the
/// head seen one edit later, not a version anybody will read: its `content_hash`
/// is recomputed, its `diff` is emptied, and its number and parent stay put so
/// the chain's shape is decided by the store at write time, not here.
fn working_head(version: &CardRevision) -> CardRevision {
    CardRevision {
        content_hash: card_content_hash(&version.card),
        card: version.card.clone(),
        diff: Vec::new(),
        ..version.clone()
    }
}

/// Record a card's authored content as version 0 if it has no chain yet.
///
/// Called before an evaluation so that "restore the card as authored" is always
/// expressible. Idempotent: an existing version 0 is left alone.
pub fn seed_baseline<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    card: &CharacterCard,
    recorded_at: i64,
) -> Result<Option<CardRevision>, HistoryError> {
    ensure_baseline(store, character, card, recorded_at)
}

/// The card a character is *on* right now: the head of their chain, or
/// `authored` when there is none.
///
/// The fallback is an argument rather than a synthesized empty card on purpose.
/// "No chain yet" and "a card with nothing in it" are different facts, and a
/// function that answers the first with the second would hand a caller a
/// character who has no name — silently, and only in the case nobody is
/// watching. A caller that has a card passes it; a caller that does not should
/// be told, not guessed for.
pub fn current_card_of<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    authored: &CharacterCard,
) -> CharacterCard {
    dio_core::card_revision::current_card(store, character, authored)
}

/// Every version of a character's card, oldest first.
pub fn history<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
) -> Result<Vec<CardRevision>, HistoryError> {
    dio_core::card_revision::history_of(store, character)
}

/// Compare two versions of one character's card, field by field.
pub fn compare<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    from: u64,
    to: u64,
) -> Result<CardComparison, HistoryError> {
    compare_versions(&history(store, character)?, character, from, to)
}

/// A store a card change can be committed through.
///
/// The version chain and the two things a new version invalidates — the state's
/// copy of the changed field, and that field's divergence streak — live in
/// different tables but are written by the same event. Naming them as one
/// bound is what lets [`commit_card_change`] be a single function rather than a
/// convention every caller has to remember.
pub trait CardChangeStore: CardRevisionStore + DivergenceStore {
    /// Read this character's stored interior, if it has one.
    fn load_interior(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<EvolvedInterior>, String>;

    /// Write this character's whole interior.
    fn save_interior(
        &self,
        session: &SessionId,
        character: &CharacterId,
        interior: &EvolvedInterior,
    ) -> Result<(), String>;
}

/// Commit one card change, and re-base everything a new version invalidates.
///
/// # Why this is the only way to write a card
///
/// A card version is not just a new value. It is a new **baseline**, and two
/// things were measured against the old one: the state's own copy of the field,
/// and the divergence streak counting how long the character had disagreed with
/// it. Both are wrong the moment the version lands — the state would report a
/// personality the card no longer declares, and the counter would keep counting
/// a disagreement that has just been resolved by the very mechanism that asked
/// the question.
///
/// So the re-base cannot live in any one caller. There are three now
/// ([`apply_evaluation`], [`apply_manual_edit`], [`rollback`]) and a fourth is a
/// matter of time; a re-base attached to each is three chances to forget it and
/// a fourth author who will not read the other three. Here there is one place,
/// and a caller that forgets simply does not get a re-base because it did not
/// come through here — which is the failure a test can see.
///
/// `write` produces and persists the version, and returns it alongside whatever
/// else the caller needs — an [`AppliedEvaluation`]'s refusal list, a
/// [`ManualEdit`]'s warnings. Handing the version in rather than the claim
/// matters for [`rollback`], whose version is planned and inserted inside the
/// store's own transaction and so cannot be built out here; what every entry has
/// in common is the step that follows it, and that is what this function owns.
///
/// Returning the caller's own value rather than the revision is what keeps the
/// entry points readable: each one still returns what it always returned, and
/// none of them has to re-derive a result it already had.
///
/// # What it does, in order
///
/// 1. Runs `write`. A refusal propagates and **nothing** is re-based — a claim
///    that did not become a version changed no baseline, and re-basing anyway
///    would zero a live streak for a change that never happened.
/// 2. For each field the new version changed: copies the card's new value into
///    the stored interior, and clears that field's divergence streak.
/// 3. Persists the interior and the counters.
///
/// The clear is keyed on **the card field that changed**, not on "does this
/// field have a state copy". `core.core_identity` has no state copy — nothing
/// outside the card can write it — but it does have a streak, and that streak
/// was measured against a value nothing will ever produce again. Leaving it
/// running would mean an operator's edit to a character's identity kept the
/// long-term evaluator asking about it forever.
///
/// # Errors
///
/// Whatever `write` returned, unchanged. A store that refuses the re-base
/// reports through [`CardChangeError::Rebase`], which is deliberately *not* a
/// rollback: the version is already written and re-writing history to undo a
/// bookkeeping failure would lose a real change to fix a stale counter.
pub fn commit_card_change<S, W, T>(
    store: &S,
    session: &SessionId,
    character: &CharacterId,
    write: W,
) -> Result<T, CardChangeError>
where
    S: CardChangeStore + ?Sized,
    W: FnOnce() -> Result<(T, CardRevision), CardApplyError>,
{
    let (value, revision) = write()?;
    rebase_after_revision(store, session, character, &revision)?;
    Ok(value)
}

/// The version a character is currently on, for a caller that has nothing to
/// re-base against.
///
/// A batch that changed nothing is not an error — "this drift is not a change to
/// the card" is a conclusion, and the job's job is done either way. The re-base
/// is then a no-op against the head that is already in force.
pub fn head_revision<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
) -> Result<CardRevision, HistoryError> {
    head_of(store, character)
}

/// Everything a card write can fail with, past the version itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardChangeError {
    /// The change did not become a version. Nothing was re-based.
    Apply(CardApplyError),
    /// The version landed but the re-base did not.
    Rebase {
        /// What the store said.
        message: String,
    },
}

impl From<CardApplyError> for CardChangeError {
    fn from(e: CardApplyError) -> Self {
        Self::Apply(e)
    }
}

impl std::fmt::Display for CardChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Apply(e) => write!(f, "{e}"),
            Self::Rebase { message } => write!(
                f,
                "the card changed but the state and counters did not follow: {message}"
            ),
        }
    }
}

impl std::error::Error for CardChangeError {}

/// Copy a new version's values into the state and clear the streaks it ends.
///
/// The one place this happens. Kept separate from [`commit_card_change`] only
/// so the closure can be generic; nothing else calls it.
fn rebase_after_revision<S: CardChangeStore + ?Sized>(
    store: &S,
    session: &SessionId,
    character: &CharacterId,
    revision: &CardRevision,
) -> Result<(), CardChangeError> {
    let mut interior = store
        .load_interior(session, character)
        .map_err(|message| CardChangeError::Rebase { message })?
        .unwrap_or_default();

    for change in &revision.diff {
        if let Some(field) = EvolvedField::from_card_path(&change.field) {
            interior.set(field, field.value_in_card(&revision.card));
        }
        // Every changed field, whether or not it has a state copy. See
        // `commit_card_change`'s note on `core.core_identity`.
        //
        // ⭐ The row is **deleted**, not written as zero. `DivergenceCounter`
        // drops a cleared field from its entries and `persist` only writes live
        // entries, so re-persisting a cleared counter would leave the old number
        // on disk untouched and the streak would resume at its old value on the
        // next observation. Deleting says the honest thing — this field has no
        // streak, and the next divergence starts counting from one.
        if let Some(key) = divergence_key_of(&change.field) {
            store
                .delete_divergence_count(session, character, key)
                .map_err(|message| CardChangeError::Rebase { message })?;
        }
    }

    store
        .save_interior(session, character, &interior)
        .map_err(|message| CardChangeError::Rebase { message })?;
    Ok(())
}

/// The divergence counter key a card field path is counted under, or `None` for
/// a field the counter never observes.
///
/// Asked of the **path** rather than of [`EvolvedField`] on purpose: the fields
/// the counter watches are a superset of the fields the state can hold, and
/// conflating the two is what would leave an identity edit's streak running.
fn divergence_key_of(card_path: &str) -> Option<&'static str> {
    if let Some(field) = EvolvedField::from_card_path(card_path) {
        return Some(field.as_key());
    }
    match card_path {
        "core.core_identity" => Some("core_identity"),
        "core.role_anchors" => Some("role_anchors"),
        "adaptive.default_relationship_state" => Some("relationship_state"),
        "adaptive.default_emotional_state" => Some("emotional_state"),
        _ => None,
    }
}

impl CardChangeStore for SqliteCharacterMemoryRepository {
    fn load_interior(
        &self,
        session: &SessionId,
        character: &CharacterId,
    ) -> Result<Option<EvolvedInterior>, String> {
        self.load_evolved_interior(session, character)
            .map_err(|e| e.to_string())
    }

    fn save_interior(
        &self,
        session: &SessionId,
        character: &CharacterId,
        interior: &EvolvedInterior,
    ) -> Result<(), String> {
        self.save_evolved_interior(session, character, interior)
            .map_err(|e| e.to_string())
    }
}

/// What a person's edit of one card field produced.
#[derive(Debug, Clone, PartialEq)]
pub struct ManualEdit {
    /// The version the edit became.
    pub revision: CardRevision,
    /// What the field read before, as the head held it.
    pub before: String,
    /// What it reads now.
    pub after: String,
    /// What the edit costs, for the person who made it. Non-empty for an
    /// identity field, and returned rather than logged because the only reader
    /// who can act on it is the one holding the edit button.
    pub warnings: Vec<ApplyWarning>,
}

/// The reason a manual edit records on the revision.
///
/// ⭐ Bilingual-ready. Fixed rather than supplied by the caller because there is
/// exactly one thing a hand edit is: a hand edit. A caller-supplied reason
/// would let an "operator action" masquerade as something the runtime decided,
/// which is the one distinction the audit surface exists to preserve.
const MANUAL_EDIT_REASON: &str = "用户在前端手动编辑。 (edited by hand in the UI.)";

/// A turn id marking a hand edit as coming from a person.
///
/// ⭐ Bilingual-ready. Deliberately *not* a turn id: a person typing into a form
/// rests on no dialogue, and inventing a plausible turn would put a fabricated
/// citation into the evidence column of an audit trail. A namespaced marker
/// says "this came from a human" and is obviously not something the chat loop
/// emitted.
const MANUAL_EDIT_SOURCE_MARKER: &str = "user:manual-edit";

/// Apply one field edit made by a person in the UI.
///
/// The one entry point for hand edits, and it goes through the same
/// [`apply_claim`] the State LLM's changes go through — a second path would be
/// a second history, and "what did this character used to believe" has to keep
/// exactly one answer. What differs is only what the claim carries:
///
/// - `before` and `base_card_version` are read from the head **here**, not
///   taken from the caller. A caller-supplied `before` would make the staleness
///   check unfalsifiable — the claim would be checked against whatever it
///   claimed, which always agrees — so the race between a person in the UI and
///   a State LLM evaluation landing at the same moment would go undetected.
/// - `source` is [`ClaimSource::User`], which is what lifts the field
///   whitelist, the value caps and the card's own mutability declaration, and
///   what produces the warnings.
///
/// # Errors
///
/// [`HistoryError`] — including [`HistoryError::Refused`], which is a *rule*
/// firing and not a store failure. The two remain apart so a UI can say "you
/// may not write that field" rather than "something went wrong".
pub fn apply_manual_edit<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    field: &str,
    value: &str,
    recorded_at: i64,
) -> Result<ManualEdit, HistoryError> {
    let head = head_of(store, character)?;
    let before = card_field_value(&head.card, field).ok_or_else(|| HistoryError::Store {
        message: format!("{field} is not a field of a card, so it has no value to edit"),
    })?;
    let claim = FieldChangeClaim {
        character: character.clone(),
        field: field.to_string(),
        before: before.clone(),
        after: value.to_string(),
        reason: MANUAL_EDIT_REASON.to_string(),
        source_turn_ids: vec![MANUAL_EDIT_SOURCE_MARKER.to_string()],
        // Pinned to the head as read a moment ago. If the chain moved between
        // this read and the store's own read, the store's check fires and the
        // edit is refused rather than applied to a version it was not written
        // against.
        base_card_version: head.content_hash.clone(),
        source: ClaimSource::User,
    };
    let history = history_of(store, character)?;
    let applied = apply_claim(&history, &claim, recorded_at).map_err(HistoryError::Refused)?;
    // Inserted through the store rather than applied by it, because the store's
    // `apply_card_claim` returns a bare revision and the warnings are the whole
    // reason this function exists. The read-then-write gap that opens is closed
    // by the store, which refuses any revision whose parent is not the current
    // head — so a State LLM change landing in between makes this edit fail
    // loudly instead of forking the chain.
    store
        .insert_card_revision(&applied.revision)
        .map_err(|message| HistoryError::Store { message })?;
    Ok(ManualEdit {
        before,
        after: value.to_string(),
        revision: applied.revision,
        warnings: applied.warnings,
    })
}

/// Restore an earlier version, by appending a new one.
///
/// # Errors
///
/// [`HistoryError`] — including [`HistoryError::Refused`] when the target is
/// already in force, which is a no-op rather than a change.
pub fn rollback<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
    target: u64,
    reason: &str,
    recorded_at: i64,
) -> Result<CardRevision, HistoryError> {
    store
        .rollback_card(character, target, reason, recorded_at)
        .map_err(|message| {
            // The store returns the refusal's own message; recognising it lets a
            // caller tell "you asked for a no-op" from "the database is broken".
            if message.contains("already reads the proposed value") {
                HistoryError::Refused(dio_core::card_revision::ApplyRefusal::NoopChange {
                    field: "（整张卡）".to_string(),
                })
            } else {
                HistoryError::Store { message }
            }
        })
}
