//! Debt-2 phase 8: applying a long-term evaluation to a character's card.
//!
//! # The one job
//!
//! Phase 7 produces a [`LongTermEvaluation`] — a set of mechanically checked
//! claims about a card, each pinned to the version it was checked against. This
//! module turns the accepted ones into a card, and it does so through one narrow
//! conversion: [`FieldChangeClaim`].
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
//! - the baseline is *re-read from the base card*, not copied from the
//!   evaluation. An evaluation's `base_card_version` is a statement about the
//!   past; the base card is the only thing that says what is true now.
//! - the accepted list is walked in order, and each claim is applied to the
//!   batch's own work so far.
//!
//! That last one is the important asymmetry. Within one evaluation several
//! claims may be about the same card, and applying them one at a time against a
//! base that each one does not see would let the second silently overwrite the
//! first. Each claim is therefore applied to the base *plus everything already
//! applied in this batch*, so a batch is one atomic step onto one card.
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
//! author wrote; the runtime card is the chain and the session's instance.
//! Rewriting the file would make an LLM's evaluation an edit to a human's
//! source, and there would be no way back to what was written.
//!
//! # The chain and the instance are separate writes
//!
//! The global chain is the character's one shared history, written only by
//! user/author actions — a manual edit, a rollback, an import, a portrait save.
//! A session's [`CardInstance`] is what one conversation talks to, and its card
//! portion moves through exactly three entries: a rebase onto a chain version, a
//! person's manual edit, and the State LLM's long-term evaluation. A global write
//! never touches a session's interior or divergence counters, and an instance
//! write never appends to the global chain. The two are reconciled only when a
//! person explicitly rebases the session onto a version.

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
use dio_core::session::{CardInstance, CharacterId, SessionId};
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

/// What running one evaluation's accepted claims against a base card produced.
///
/// A pure value: no store, no revision, no write. The caller decides what the
/// batch means — a session instance's new content, or nothing when the card did
/// not move. `card` equals the base when every claim was refused, which is a
/// conclusion and not a failure.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedBatch {
    /// The card after every accepted claim.
    pub card: CharacterCard,
    /// Claims that did not become part of the card, each with the rule that
    /// stopped it.
    pub refused: Vec<RefusedClaim>,
    /// Consequences the applied claims carry. Empty for a model's claims, and
    /// the reason a person's hand edit is reported rather than refused.
    pub warnings: Vec<ApplyWarning>,
}

impl AppliedBatch {
    /// Whether the batch moved the card off `base`.
    #[must_use]
    pub fn applied(&self, base: &CharacterCard) -> bool {
        self.card != *base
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

/// What applying an evaluation to one session's instance did, in the few fields
/// a caller reports.
///
/// A compact stand-in for the whole batch rather than the card itself: the job
/// outcome that carries this crosses a thread on every poll, and the card is one
/// read away for anyone who wants the detail; a turn summary is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSummary {
    /// Whose card moved.
    pub character: String,
    /// The chain version the instance is based on. The instance's own content
    /// hash moved; this is the version it still claims provenance from.
    pub version: u64,
    /// The instance's new content hash.
    pub content_hash: String,
    /// One line per field that changed, rendered.
    pub changes: Vec<String>,
    /// Claims that did not make it, each with the rule that stopped it.
    pub refused: Vec<RefusedClaim>,
}

impl AppliedSummary {
    /// A one-line report for a turn summary.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} 的角色卡实例已更新（v{}：{}）",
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

/// Apply every accepted claim in `evaluation` to one base card, as one step.
///
/// Pure: the base is a value, and nothing is read from or written to a store.
/// The batch is what the three instance entries share — a rebase, a hand edit
/// and a model's evaluation all end with "here is the card that should now be in
/// force", and none of them needs a chain to compute it.
///
/// # Errors
///
/// [`CardApplyError::Handover`] when the evaluation's subject is not an id. A
/// claim that fails any mechanical check is **not** an error: it is collected
/// into [`AppliedBatch::refused`] and the rest of the batch still applies,
/// because a batch with one bad claim in it is a batch with one less change, not
/// a batch that must be retried whole.
///
/// # Why a refusal does not stop the batch
///
/// Two claims in one evaluation can both be legal against the card as it stands
/// and still conflict with each other — a model asked for two changes to the
/// same field. Each is checked against the base *plus what has already been
/// applied in this batch*, so the second one sees the first one's result and is
/// refused as a stale `before` if it disagrees. The one that survives is the one
/// that matches the card; neither silently wins.
pub fn apply_claims_against(
    base: &CardInstance,
    evaluation: &LongTermEvaluation,
    recorded_at: i64,
) -> Result<AppliedBatch, CardApplyError> {
    let subject = subject_of(evaluation)?;
    // The base is a session's card, not a chain head, so the batch needs a
    // one-element history for `apply_claim` to read. Its version and parent are
    // provenance only: no revision is written from it, and the claims are
    // checked against the base's content hash rather than its version number.
    let base_revision = CardRevision {
        character: subject.clone(),
        version: base.base_version,
        parent: None,
        content_hash: base.content_hash.clone(),
        card: base.card.clone(),
        diff: Vec::new(),
        reason: String::new(),
        source_turn_ids: Vec::new(),
        recorded_at,
    };
    let mut refused = Vec::new();
    let mut warnings = Vec::new();
    // The card as it stands *including this batch's work so far*. Each claim is
    // checked against this, so two claims about one field cannot both be right:
    // the second sees the first's result and is refused if it disagrees.
    let mut working = working_head(&base_revision);

    for accepted in &evaluation.accepted {
        // The staleness rule is checked **once**, here, against the base the
        // batch started from. It is not re-checked per claim: a batch of two
        // claims legitimately moves the card by its own first edit, and
        // re-pointing each claim at the *original* base would make the second
        // claim refuse itself for a move this function just made. One check,
        // made before anything is applied, is what "the card did not move
        // underneath us" actually means.
        if !accepted.base_card_version.is_empty() && accepted.base_card_version != base.content_hash
        {
            refused.push(RefusedClaim {
                field: accepted.candidate.field.clone(),
                reason: ApplyRefusal::StaleBase {
                    field: accepted.candidate.field.clone(),
                    claimed: accepted.base_card_version.clone(),
                    actual: base.content_hash.clone(),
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
                // Pinned to where the card is *now* — which, after the first
                // claim, is this batch's own work. Safe precisely because the
                // check above already established that nothing else moved it.
                claim.base_card_version = working.content_hash.clone();
                match apply_claim(&[working.clone()], &claim, recorded_at) {
                    Ok(applied) => {
                        warnings.extend(applied.warnings);
                        working = working_head(&applied.revision);
                    }
                    Err(e) => refused.push(RefusedClaim {
                        field: claim.field.clone(),
                        reason: e.to_string(),
                    }),
                }
            }
        }
    }

    Ok(AppliedBatch {
        card: working.card,
        refused,
        warnings,
    })
}

/// What applying an evaluation to one session's instance produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceApply {
    /// The summary when the card moved; `None` when nothing applied.
    pub applied: Option<AppliedSummary>,
    /// Claims that did not make it, whether or not the card moved. A refusal is
    /// a conclusion the job's outcome carries even when the card stands still,
    /// so it is not folded into `applied`'s `None`.
    pub refused: Vec<RefusedClaim>,
}

/// Apply one long-term evaluation to a session's card instance.
///
/// The State LLM's entry into the instance. It never touches the global chain:
/// the evaluation is a session's own conclusion about the card that session is
/// talking to, and appending it to the shared history would make one
/// conversation's drift everybody's baseline.
///
/// The instance's `base_version` is deliberately kept. A model's edit is not a
/// rebase: it moves the content and leaves the provenance claim where it was,
/// so [`dio_core::session::CardInstance::tag`] reports the instance as detached
/// from the version it was taken from — which is exactly the fact a reader
/// needs in order to know the session has drifted off the chain.
///
/// A missing instance is an empty outcome, not an error: the evaluation
/// happened and its verdict is in the job outcome, and a session that never took
/// a snapshot has no card portion to move. The caller reports it, never fails
/// the job.
///
/// # Errors
///
/// A store that cannot be read or written. A refused claim is not an error; it
/// rides [`InstanceApply::refused`].
pub fn apply_evaluation_to_instance(
    store: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
    evaluation: &LongTermEvaluation,
    recorded_at: i64,
) -> Result<InstanceApply, String> {
    let Some(instance) = store.load_card_instance(session, character)? else {
        return Ok(InstanceApply {
            applied: None,
            refused: Vec::new(),
        });
    };
    let batch =
        apply_claims_against(&instance, evaluation, recorded_at).map_err(|e| e.to_string())?;
    if !batch.applied(&instance.card) {
        return Ok(InstanceApply {
            applied: None,
            refused: batch.refused,
        });
    }
    let diff = diff_cards(&instance.card, &batch.card);
    let changed: Vec<String> = diff.iter().map(|d| d.field.clone()).collect();
    let summary = AppliedSummary {
        character: character.to_string(),
        version: instance.base_version,
        content_hash: card_content_hash(&batch.card),
        changes: diff.iter().map(ToString::to_string).collect(),
        refused: batch.refused.clone(),
    };
    let new_instance = CardInstance::new(instance.base_version, batch.card);
    //  v48：来源是被采纳的候选引用的发言（证据窗口），删掉其中任何一条都撤回这次保存。
    let evidence: Vec<String> = evaluation
        .accepted
        .iter()
        .flat_map(|a| a.candidate.source_turn_ids.iter().cloned())
        .collect();
    store.save_card_instance_by(
        session,
        character,
        &new_instance,
        &dio_store::StateSource::new(dio_store::StateActor::Bg, evidence),
    )?;
    clear_divergence_for_fields(store, session, character, &changed)?;
    Ok(InstanceApply {
        applied: Some(summary),
        // The refusals ride here too, not only in the summary: `InstanceApply`
        // is what the job handler reads, and a batch that applied one claim and
        // refused another must still report the refusal.
        refused: batch.refused,
    })
}

/// Re-seat a revision on a new card, keeping its identity fields.
///
/// A claim is always applied against *some* head, and this is how the batch
/// hands the mechanism a head that reflects the edits made so far. It is the
/// head seen one edit later, not a version anybody will read: its
/// `content_hash` is recomputed, its `diff` is emptied, and its number and
/// parent stay put so the shape of the result is decided by the caller, not
/// here.
///
/// Shared with [`crate::instance_edit`], whose hand edit builds the same
/// one-element history from an instance. It is `pub(crate)` rather than `pub`
/// because a caller outside this crate should be building a real base, not
/// re-seating a revision by hand.
pub(crate) fn working_head(version: &CardRevision) -> CardRevision {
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

/// Delete the divergence counters of exactly the card fields that changed.
///
/// The one place an instance card-portion change ends a streak. All three
/// entries — a rebase, a hand edit and a model's evaluation — end with "these
/// fields moved, so the disagreement they were counting is over", and none of
/// them should have to remember how to say it.
///
/// The row is **deleted**, not written as zero. `DivergenceCounter` drops a
/// cleared field from its entries and `persist` only writes live entries, so
/// re-persisting a cleared counter would leave the old number on disk untouched
/// and the streak would resume at its old value on the next observation.
/// Deleting says the honest thing — this field has no streak, and the next
/// divergence starts counting from one.
///
/// The clear is keyed on **the card field that changed**, not on "does this
/// field have a state copy". `core.core_identity` has no state copy — nothing
/// outside the card can write it — but it does have a streak, and that streak
/// was measured against a value nothing will ever produce again.
///
/// # Errors
///
/// Whatever the store's delete returned, verbatim: this layer adds no diagnosis
/// it cannot support.
pub fn clear_divergence_for_fields<S: DivergenceStore + ?Sized>(
    store: &S,
    session: &SessionId,
    character: &CharacterId,
    changed_card_paths: &[String],
) -> Result<(), String> {
    for path in changed_card_paths {
        if let Some(key) = divergence_key_of(path) {
            store.delete_divergence_count(session, character, key)?;
        }
    }
    Ok(())
}

/// The version a character is currently on, for a caller that has nothing to
/// re-base against.
///
/// A batch that changed nothing is not an error — "this drift is not a change to
/// the card" is a conclusion, and the job's job is done either way.
pub fn head_revision<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,
) -> Result<CardRevision, HistoryError> {
    head_of(store, character)
}

/// The divergence counter key a card field path is counted under, or `None` for
/// a field the counter never observes.
///
/// Asked of the **path** rather than of [`EvolvedField`] on purpose: the fields
/// the counter watches are a superset of the fields the state can hold, and
/// conflating the two is what would leave an identity edit's streak running.
pub(crate) fn divergence_key_of(card_path: &str) -> Option<&'static str> {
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
/// Bilingual-ready. Fixed rather than supplied by the caller because there is
/// exactly one thing a hand edit is: a hand edit. A caller-supplied reason
/// would let an "operator action" masquerade as something the runtime decided,
/// which is the one distinction the audit surface exists to preserve.
const MANUAL_EDIT_REASON: &str = "用户在前端手动编辑。 (edited by hand in the UI.)";

/// A turn id marking a hand edit as coming from a person.
///
/// Bilingual-ready. Deliberately *not* a turn id: a person typing into a form
/// rests on no dialogue, and inventing a plausible turn would put a fabricated
/// citation into the evidence column of an audit trail. A namespaced marker
/// says "this came from a human" and is obviously not something the chat loop
/// emitted.
///
/// Shared with [`crate::instance_edit`], whose hand edit carries the same
/// marker so a person's edit is recognizable whether it landed on the chain or
/// on a session's instance.
pub(crate) const MANUAL_EDIT_SOURCE_MARKER: &str = "user:manual-edit";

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
