//! The wire between a conversation and the memories it leaves behind (step 6B3).
//!
//! `dio_core::memory::extraction` decided *when* a character owes an extraction
//! and made the write of memories-plus-watermark one transaction. `dio_llm`'s
//! extraction port decided *what* a segment contains. Neither of them was ever
//! called: until this module existed the two halves sat in the tree with no call
//! site at all, and `dio chat` behaved exactly as it had before either landed.
//!
//! This is the call site. It is the moment the program stops being a thing that
//! remembers what you typed and starts being a thing that remembers what
//! happened.
//!
//! # The order of the four steps, and why it is that order
//!
//! 1. **Sweep** — promote any proposal left `PendingGate` by an earlier run.
//! 2. **Measure** — read the transcript, compare it against the watermark.
//! 3. **Extract** — if the gate has tripped, ask the model.
//! 4. **Record, then promote** — one transaction for the batch, the proposals
//!    and the watermark; then a promotion per proposal.
//!
//! The sweep is first rather than last because the thing it repairs is the thing
//! step 4 can leave behind: promotion happens *after* the transaction that moved
//! the watermark, so a process that dies between them leaves proposals on disk
//! that no later pass would otherwise revisit — the watermark has already passed
//! them. Running the sweep on the way *in* is the same "catch up when the
//! conversation resumes" rule [`dio_core::memory::ExtractionArrears::is_owed`]
//! exists for, applied one layer up.
//!
//! That gap is **not** data loss and the distinction is the whole reason this
//! shape is acceptable. The proposal row is durable and carries its content, its
//! cites and its provenance; what is missing is only its promotion, and
//! [`dio_core::memory::CharacterMemoryRepository::promote_proposal`] is
//! idempotent on the proposal id. The failure mode is *pending*, not *lost* —
//! the same thing `record_extraction` says about a replayed pass.
//!
//! The promotion is deliberately **not** folded into the transaction. That
//! would mean changing `record_extraction`, which is already on disk in schema
//! v6 and already carries the one invariant that mattered (memories and
//! watermark commit together or not at all). Widening a landed transaction to
//! swallow a second concern is how a guarantee that was easy to state stops
//! being easy to state.
//!
//! # Why a proposal is promoted at all
//!
//! Under the design the Owner fixed, extraction is **one** model call that
//! produces finished memories, and the gate that decides whether a reply is
//! acceptable is `dio_llm::extract`'s validation — it runs before anything
//! reaches a store, and it rejects a whole reply rather than repairing part of
//! one. By the time a `RawProposal` exists here, the gate has already run.
//!
//! `ProposalStatus::PendingGate` is therefore a way-station in this flow, not a
//! queue awaiting a second opinion. Leaving proposals sitting in it would mean
//! `recall` — which reads Active memory heads — could never see anything the
//! model wrote, and "the character remembers" would remain false while the
//! database filled up with evidence that it should have been true.
//!
//! What the gate checks is **storability**, not truth: that the body parses,
//! names somebody, names nobody who was absent, and cites turns that exist. A
//! body describing something that never happened satisfies every one of those.
//! Hallucinated *content* is not detectable here and this module does not
//! pretend otherwise — see [`crate::dump`], which exists so the question can at
//! least be *looked* at.
//!
//! # What this step makes true for the first time
//!
//! [`dio_core::memory::visible_turns`] returns **every** turn in the session. It
//! has always done that, and until now it did not matter: nothing called it, so
//! the difference between "what this character could have seen" and "everything
//! that was said" had no consequence anywhere in the program.
//!
//! This module calls it. From here on, a segment offered to the extractor is the
//! whole conversation, and if a scene ever has a character step out of the room
//! — or a second character in the same session — that character's memories will
//! be extracted from turns they were not present for. **This step does not fix
//! that**, deliberately: presence has no table, no column and no notion of a
//! scene anywhere in the tree, and inventing one here would be inventing a
//! model of the world inside a wiring cut.
//!
//! What has changed is only that the debt now has teeth. It is written down here
//! rather than left to be discovered, because the failure it produces is quiet:
//! the memory is well-formed, the provenance is real, the cited turn genuinely
//! exists — it simply belongs to somebody else's scene.
//!
//! # Failure is silence, never a lost turn
//!
//! Every failure below is degradable and none of them ends the conversation.
//! Losing an extraction costs nothing that cannot be recovered: the watermark
//! does not move, the turns are on disk, and the next pass reads the same
//! segment again. Failing the user's turn to protect a memory would trade
//! something recoverable for something that is not.

use std::collections::{BTreeMap, BTreeSet};

use dio_core::memory::{
    arrears, visible_turns, ActiveMemoryHeadSource, BatchIdempotencyKey, CharacterMemoryRepository,
    CharacterMemoryScope, ExtractionPass, MemoryContent, MemoryProposalId, ProposalStatus,
    RawProposal, RecorderBatchInput, RevisionProvenance, SceneTrail, SourceRef, SubjectRef,
    TurnSeq, WriteMode,
};
use dio_core::placeholder;
use dio_core::placeholder::CastNames;
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{TranscriptStore, TurnRecord};
use dio_core::CharacterCard;
use dio_llm::{
    Extraction, ExtractionRequest, ProposalAction, ProposedMemory, WriteModel, WriteModelError,
};

use crate::AppError;

/// The content schema version stamped on a body this module writes.
///
/// The same constant `remember` writes, and deliberately a copy rather than a
/// shared import: they are the same number today because nothing has changed the
/// body grammar, not because one path defines the other's meaning.
const CONTENT_SCHEMA_VERSION: u32 = 1;

/// How much of the prompt already-known memories may occupy, in characters.
///
/// A **size** budget and not a count, because the count was never the unit
/// that mattered: thirty short memories and thirty long ones differ by an order
/// of magnitude in the only resource actually at stake. Budgeting by size makes
/// the prompt the same shape either way — a store full of terse facts sends many
/// and a store full of paragraphs sends few, and neither one blows the window.
///
/// This number is a knob and the Owner has not measured it. It is chosen to
/// keep the known-memory block a minority of the request; what it is *not* is a
/// judgement about how many memories are useful to see, which is a question no
/// one can answer before a real conversation has been read.
pub const KNOWN_BUDGET_CHARS: usize = 4000;

/// How far back a single read of the transcript reaches.
///
/// Bounds the read that measures arrears. In a live conversation the gate trips
/// every few turns, so the unextracted tail is tiny and this ceiling is
/// unreachable; it exists for the other case — a store whose watermark is far
/// behind — where it is what stops one read from pulling an entire history into
/// memory.
///
/// When the ceiling *is* hit, this module refuses the pass rather than
/// extracting the part it can see. See [`Extracted::OutOfReach`].
pub const BACKLOG_FETCH_LIMIT: usize = 4096;

/// What one call to [`extract_if_due`] did.
///
/// Every variant is a normal outcome. The error type is reserved for a store
/// that could not be read or written; a model that declined, a gate that had not
/// tripped and a backlog that could not be reached are all answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extracted {
    /// The gate has not tripped: too few turns since the watermark.
    NotDue,
    /// The model was asked and failed. The watermark did not move.
    ///
    /// Carries a user-safe message; the turns are still on disk and the next
    /// pass will read the same segment.
    Declined(String),
    /// A pass ran and committed.
    Committed {
        /// How many memories the model proposed. **Zero is a real answer** —
        /// "nothing here was worth recording" advances the watermark like any
        /// other finding.
        proposed: usize,
        /// How many of them became Active memories in this call.
        promoted: usize,
        /// Where the watermark stands now.
        through: TurnSeq,
    },
    /// The watermark had already passed this segment; nothing was written.
    ///
    /// Not an error — see `ExtractionReceipt::stale`.
    Stale,
    /// The unextracted tail is deeper than one read reaches.
    ///
    /// Refused rather than partially extracted. Advancing the watermark to
    /// the newest turn would mark every turn below it extracted, including the
    /// ones this read never saw — which is not a slow pass, it is silent,
    /// permanent memory loss.
    ///
    /// The real repair is a transcript read that takes a lower bound
    /// (`turns_since(seq)`); that is a store-layer change and deliberately not
    /// this one.
    OutOfReach {
        /// Where the watermark stands.
        watermark: TurnSeq,
        /// The oldest turn this read could see.
        oldest: TurnSeq,
    },
}

/// Watches one pass go by.
///
/// One trait with two methods rather than two closures, for a borrow-checker
/// reason that is really a design reason: both things a caller wants to do here
/// — say "thinking" before the wait and record the answer after it — need the
/// same output handle, and two closures cannot hold it at once. Bundling them
/// into one observer says what is actually true, that this is a single onlooker
/// with a single view of the terminal, rather than two unrelated hooks that
/// happen to be unusable together.
///
/// Neither method may fail the pass. An instrument that can break the thing it
/// is measuring is not an instrument.
pub trait Observer {
    /// A request is about to go to the model. The wait starts here.
    fn asking(&mut self, request: &ExtractionRequest<'_>);

    /// The model answered, or declined with this message.
    fn answered(&mut self, request: &ExtractionRequest<'_>, answer: Result<&Extraction, &str>);
}

/// The observer that watches nothing, for callers that only want the outcome.
impl Observer for () {
    fn asking(&mut self, _request: &ExtractionRequest<'_>) {}
    fn answered(&mut self, _request: &ExtractionRequest<'_>, _answer: Result<&Extraction, &str>) {}
}

/// Promote every proposal an earlier run left `PendingGate` in this scope.
///
/// Returns how many were promoted. Idempotent, and cheap when there is nothing
/// to do: the common case is a scope whose proposals are all `Accepted`, which
/// costs one read and no writes.
pub fn sweep_pending<S>(repo: &mut S, scope: &CharacterMemoryScope) -> Result<usize, AppError>
where
    S: CharacterMemoryRepository,
{
    let pending: Vec<MemoryProposalId> = repo
        .proposals_for(scope)
        .map_err(|e| AppError::Memory(format!("cannot read this character's proposals: {e}")))?
        .into_iter()
        .filter(|p| p.status == ProposalStatus::PendingGate)
        .map(|p| p.id)
        .collect();

    let mut promoted = 0usize;
    for id in &pending {
        repo.promote_proposal(id)
            .map_err(|e| AppError::Memory(format!("cannot file a pending memory: {e}")))?;
        promoted += 1;
    }
    Ok(promoted)
}

/// The bodies already recorded in this scope, newest last, within the budget.
///
/// Ordered by the head source's own `(seq asc, memory asc)` and then trimmed
/// from the **front**, so what survives is the most recent run of memories that
/// fits. Recency rather than relevance is a deliberate first cut: picking the
/// most *relevant* known memories means running a retrieval inside every
/// extraction, which is a second new dependency in the one step that had none,
/// and the swap is a change of one function when there is a reading that asks
/// for it.
pub fn known_bodies<S>(repo: &S, scope: &CharacterMemoryScope) -> Result<Vec<String>, AppError>
where
    S: ActiveMemoryHeadSource,
{
    Ok(known_heads(repo, scope)?
        .into_iter()
        .map(|(_, body)| body)
        .collect())
}

/// [`known_bodies`] 带上每条的记忆 id：给模型看的编号就是这里的下标，
/// 模型说「替换第 i 条」时据此找到要更新的那条记忆。
pub fn known_heads<S>(
    repo: &S,
    scope: &CharacterMemoryScope,
) -> Result<Vec<(dio_core::memory::MemoryId, String)>, AppError>
where
    S: ActiveMemoryHeadSource,
{
    let heads = repo
        .active_memory_heads_for(scope)
        .map_err(|e| AppError::Memory(format!("cannot read this character's memories: {e}")))?;

    let mut kept: Vec<(dio_core::memory::MemoryId, String)> = Vec::new();
    let mut spent = 0usize;
    for head in heads.into_iter().rev() {
        let id = head.memory;
        let body = head.content.body;
        // A single memory longer than the whole budget is skipped rather than
        // truncated: half a sentence read as a known body is a different fact
        // from the one on file, and the model would be shown something nobody
        // ever wrote.
        if body.chars().count() > KNOWN_BUDGET_CHARS {
            continue;
        }
        if spent + body.chars().count() > KNOWN_BUDGET_CHARS {
            break;
        }
        spent += body.chars().count();
        kept.push((id, body));
    }
    kept.reverse();
    Ok(kept)
}

/// The provenance reference for one recorded turn.
///
/// The attempt slot carries the **turn id**. In this runtime no turn has an
/// `OutputAttemptId` at all — `NewTurn` enforces its absence for every user turn
/// and `chat` supplies none for the character's — so the turn is the finest
/// grained source identity that exists here, which is exactly what the slot is
/// documented to hold. Filling it with a minted number instead would produce an
/// identifier that resolves to nothing.
fn source_of(turn: &TurnRecord) -> SourceRef {
    SourceRef::new(
        turn.session.clone(),
        OutputAttemptId::new(turn.id.as_str()),
        turn.speaker.clone(),
    )
}

/// The batch key for one pass.
///
/// Derived from the scope and the position the pass advances to, so the same
/// pass offered twice carries the same key and the store can recognise the
/// replay. It contains nothing drawn from a clock or a counter for that reason.
fn batch_key(scope: &CharacterMemoryScope, through: TurnSeq) -> BatchIdempotencyKey {
    BatchIdempotencyKey::new(format!(
        "extract:{}:{}:{}",
        scope.session.as_str(),
        scope.character,
        through
    ))
}

/// Translate one model proposal into a storable one.
///
/// This is where line numbers become identities. `cites` arrive as indices
/// into the segment because that is all a model can honestly produce — it was
/// shown numbered lines and can echo a number, and it has no way to invent a
/// `TurnId` it was never told. Resolving them is the caller's job precisely
/// because the caller is the one holding the segment, and doing it here means
/// the pairing of index to turn is made once, next to the slice it indexes.
///
/// It is also the last moment the pairing exists. Provenance can only be
/// captured at the write; afterwards there is no record anywhere of which turns
/// a body came out of, and no later pass can reconstruct it.
pub(crate) fn bind(
    proposal: ProposedMemory,
    segment: &[&TurnRecord],
    owner: &CharacterId,
    prompt_version: u32,
    vocab_version: u32,
) -> Option<RawProposal> {
    // `dio_llm::extract` guarantees the indices are non-empty and in range. The
    // check is repeated rather than trusted because the guarantee belongs to one
    // implementation of a public trait, and a different backend is free to be
    // wrong; an out-of-range index here would panic in a chat loop.
    let cited: Vec<&TurnRecord> = proposal
        .cites
        .iter()
        .filter_map(|i| segment.get(*i).copied())
        .collect();
    if cited.len() != proposal.cites.len() || cited.is_empty() {
        return None;
    }

    let excerpt = cited
        .iter()
        .map(|t| t.body.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    let write_mode = match proposal.action {
        ProposalAction::Create => WriteMode::Create,
        ProposalAction::Update => WriteMode::Update,
    };

    let provenance = RevisionProvenance {
        source_excerpt: Some(excerpt),
        source_type: cited[0].kind,
        write_mode,
        write_reason: proposal.reason,
        created_at: None,
        vocab_version: Some(vocab_version),
        prompt_version: Some(prompt_version),
        source_turn: Some(cited[0].id.clone()),
    };

    // Derive subject_ref from the first placeholder in the body.
    // Extraction prompt requires at least one placeholder per memory,
    // and Chinese objective statements naturally place the subject first.
    let subject_ref = placeholder::participants(&proposal.body)
        .ok()
        .and_then(|ids| ids.first().cloned())
        .and_then(|id| SubjectRef::new(id.as_str()).ok());

    Some(RawProposal {
        proposed_owner: owner.clone(),
        content: MemoryContent::with_subject_ref(
            proposal.body,
            CONTENT_SCHEMA_VERSION,
            proposal.categories,
            subject_ref,
        ),
        cites: cited.into_iter().map(source_of).collect(),
        provenance,
    })
}

/// The batch a pass is authorized against: every turn in the segment.
///
/// Authority is the batch's, never the extractor's — a proposal may cite these
/// and nothing else. Visibility grants the segment to the one character whose
/// memory this pass writes into, which is the same set
/// [`dio_core::memory::visible_turns`] said they could have seen.
fn batch_for(
    segment: &[&TurnRecord],
    scope: &CharacterMemoryScope,
    through: TurnSeq,
) -> RecorderBatchInput {
    let mut sources: BTreeSet<SourceRef> = BTreeSet::new();
    let mut visibility: BTreeMap<SourceRef, BTreeSet<CharacterId>> = BTreeMap::new();
    for turn in segment {
        let source = source_of(turn);
        visibility
            .entry(source.clone())
            .or_default()
            .insert(scope.character.clone());
        sources.insert(source);
    }
    RecorderBatchInput::new(batch_key(scope, through), sources, visibility)
}

/// What a pass would be asked to read, or why it would not run.
///
/// Split out of [`extract_if_due`] so the decision can be inspected without a
/// model in hand — the gate, the reach check and the segment are the part worth
/// testing on their own, and they are also the part that has to be right before
/// a request is ever built.
pub enum Segment<'a> {
    /// Nothing to do.
    Skip(Extracted),
    /// These turns, advancing the watermark to this position when committed.
    Read {
        /// The turns to read, oldest first.
        turns: Vec<&'a TurnRecord>,
        /// Where the watermark moves on commit.
        through: TurnSeq,
    },
}

/// Decide what this character owes against `turns`.
///
/// `turns` is a window of the session's transcript, oldest first, as
/// [`dio_core::transcript::TranscriptStore::recent_turns`] returns it.
/// `positions` is the current per-character position map used by
/// [`dio_core::memory::visible_turns`] for perspective filtering.
pub fn segment_for<'a>(
    turns: &'a [TurnRecord],
    watermark: Option<TurnSeq>,
    character: &CharacterId,
    reached_limit: bool,
    trail: &SceneTrail,
) -> Segment<'a> {
    // Checked before the gate, not after. A window that does not reach back
    // to the watermark under-counts the arrears, so both "the gate has not
    // tripped" and "the gate tripped, here is the segment" would be answers
    // about a segment that is missing its beginning.
    if reached_limit {
        if let (Some(mark), Some(oldest)) = (watermark, turns.first()) {
            if oldest.seq > mark.value() + 1 {
                return Segment::Skip(Extracted::OutOfReach {
                    watermark: mark,
                    oldest: TurnSeq::new(oldest.seq),
                });
            }
        } else if watermark.is_none() && !turns.is_empty() {
            // Never extracted, and the window is full: there may be older turns
            // below it that this read never saw.
            return Segment::Skip(Extracted::OutOfReach {
                watermark: TurnSeq::new(0),
                oldest: TurnSeq::new(turns[0].seq),
            });
        }
    }

    let owed = arrears(turns, watermark);
    if !owed.is_due() {
        return Segment::Skip(Extracted::NotDue);
    }
    let Some(through) = owed.through else {
        return Segment::Skip(Extracted::NotDue);
    };

    // Visibility first, then the watermark. Both filters commute, but running
    // `visible_turns` over the whole window is what makes it the same question
    // it answers everywhere else — "what could this character have seen" — and
    // not a question about the tail.
    let mark = watermark.map_or(0, TurnSeq::value);
    let visible: Vec<&TurnRecord> = visible_turns(character, turns, trail)
        .into_iter()
        .filter(|t| t.seq > mark)
        .collect();

    Segment::Read {
        turns: visible,
        through,
    }
}

/// Run one extraction pass for `scope` if the gate has tripped.
///
/// Reads the transcript, asks the model when something is due, and commits the
/// memories together with the watermark. Returns what happened; the caller
/// decides what to show.
///
/// Never fails the caller's turn on a model problem. The only errors here are
/// a store that could not be read or written, which is a different kind of
/// trouble entirely — if the database is unusable the conversation has bigger
/// problems than a missed memory.
///
/// `names` is the cast, and it travels with the request because the prompt
/// that teaches the reference form has to write a **name** beside every
/// identity it shows. The caller is the one holding the cast — the cards live
/// in a directory this module does not know how to read.
#[allow(clippy::too_many_arguments)]
pub fn extract_if_due<S, M, O>(
    repo: &mut S,
    session: &SessionId,
    character: &CharacterId,
    model: &M,
    observer: &mut O,
    card: Option<&CharacterCard>,
    names: &CastNames,
    trail: &SceneTrail,
    marks: &[dio_llm::MarkedSpan],
    dump_chat_path: Option<&std::path::Path>,
) -> Result<Extracted, AppError>
where
    S: CharacterMemoryRepository + ActiveMemoryHeadSource + TranscriptStore,
    M: WriteModel,
    O: Observer + ?Sized,
{
    let scope = CharacterMemoryScope::new(session.clone(), character.clone());

    // Step 1: pay what an earlier run left half-done, before measuring anything.
    sweep_pending(repo, &scope)?;

    // Step 2: measure.
    let watermark = repo
        .extraction_watermark(&scope)
        .map_err(|e| AppError::Memory(format!("cannot read the extraction watermark: {e}")))?;
    let turns = repo
        .recent_turns(session, BACKLOG_FETCH_LIMIT)
        .map_err(|e| AppError::Memory(format!("cannot read the conversation: {e}")))?;
    let reached_limit = turns.len() >= BACKLOG_FETCH_LIMIT;
    //  私语与心声：这个角色没听见的私语不进它的记忆，读不到的心声剥掉。
    //  量完窗口有多满之后再筛 —— `reached_limit` 问的是存储，不是视角。
    let turns = trail.perceive(character, turns);

    let (segment, through) = match segment_for(&turns, watermark, character, reached_limit, trail) {
        Segment::Skip(outcome) => return Ok(outcome),
        Segment::Read { turns, through } => (turns, through),
    };

    // Step 3: ask.
    let known_with_ids = known_heads(repo, &scope)?;
    let known: Vec<String> = known_with_ids
        .iter()
        .map(|(_, body)| body.clone())
        .collect();
    let known_refs: Vec<&str> = known.iter().map(String::as_str).collect();
    // feat/llm-tools Phase 7: the caller supplies this scope's unconsumed
    // chat marks (the generic `S` has no marks store; the concrete SQLite
    // path pre-loads them). They travel into the request below.
    let request = ExtractionRequest {
        scope: &scope,
        turns: &segment,
        known: &known_refs,
        card,
        marks,
        names,
    };

    let (prompt_version, vocab_version) = {
        let m = model.metadata();
        (m.prompt_version, m.vocab_version)
    };

    observer.asking(&request);
    //  The "write" role's record: the exact segment this pass showed the model
    // and what it answered. Built before the call so both the answer and the
    // failure arm carry the same input, and written to the same file the chat
    // prompt goes to — one `--dump-chat`, one section per model.
    //
    //  A dump that cannot be written is reported and swallowed: losing an
    // instrument must not lose a turn.
    let dump_input = dump_chat_path.map(|path| {
        let mut body = String::new();
        body.push_str(&format!("session: {}\n", session.as_str()));
        body.push_str(&format!("character: {}\n", character.as_str()));
        body.push_str(&format!(
            "card: {}\n",
            card.map(|c| c.core.name.clone())
                .unwrap_or_else(|| "(none)".to_owned())
        ));
        body.push_str(&format!(
            "watermark: {}\n",
            watermark
                .as_ref()
                .map_or("(never)".to_owned(), |m| m.value().to_string())
        ));
        body.push_str(&format!("known facts: {}\n", known.len()));
        body.push_str(&format!("marks: {}\n", marks.len()));
        body.push_str(&format!("segment ({} turns):\n", segment.len()));
        for turn in &segment {
            body.push_str(&format!(
                "  #{} {}: {}\n",
                turn.seq,
                turn.speaker,
                turn.body.trim()
            ));
        }
        (path, body)
    });
    let dump_outcome = |outcome: &str| {
        if let Some((path, body)) = &dump_input {
            let written = crate::dump_chat::append_section(
                path,
                "write",
                &format!("{body}--- outcome ---\n{outcome}\n"),
            );
            if let Err(err) = written {
                eprintln!("⚠ write dump write failed: {err}");
            }
        }
    };
    //  #53 activity stamp — the Write lane. This runs in the worker binary as
    //  well as in the chat process, and that is fine: the stamp is per-process
    //  and the rule it feeds ("don't drain another world's backlog until this
    //  one is quiet") is only ever asked by a process that is talking to a
    //  world. A worker that stamps its own clock is answering the same
    //  question for its own process.
    crate::world_activity::record_llm_activity();
    let extraction = match model.extract(&request) {
        Ok(extraction) => {
            observer.answered(&request, Ok(&extraction));
            dump_outcome(&format!(
                "answered: {} proposals",
                extraction.proposals.len()
            ));
            extraction
        }
        Err(err) => {
            let why = classify_extract_error(&err);
            observer.answered(&request, Err(why.as_str()));
            // BUG-13 fix: transport-level errors (503, timeout, DNS) must
            // propagate as Err so the queue's retry mechanism fires. The
            // old code wrapped everything in Ok(Declined), which made the
            // queue mark the job done — "write model unreachable" became
            // "nothing worth remembering" and was never retried.
            dump_outcome(&format!("error: {err}"));
            return Err(AppError::Io(format!("write model transport error: {err}")));
        }
    };

    // Structural dedup: drop proposals that already exist in this scope's
    // recorded memories. The "cool-down" — once a fact is recorded, it won't be
    // re-extracted. This is a whitespace-normalized match against
    // `known_bodies`, which is the same set the model was shown.
    let deduped: Vec<ProposedMemory> = extraction
        .proposals
        .into_iter()
        .filter(|p| {
            let trimmed = p.body.trim();
            !known.iter().any(|k| k.trim() == trimmed)
        })
        .collect();

    // Step 4: record, then promote.
    //
    // 先核对相似条目：模型点名替换的、或字面上就是同一件事的，记成那条旧记忆的
    // 新修订，而不是再存一条（`memory_merge`）。
    let proposed = deduped.len();
    let mut bound: Vec<RawProposal> = Vec::with_capacity(proposed);
    let mut updates: Vec<(dio_core::memory::MemoryId, RawProposal)> = Vec::new();
    for proposal in deduped {
        let target = proposal
            .target
            .as_deref()
            .and_then(|t| known_with_ids.iter().find(|(_, b)| b.trim() == t.trim()))
            .map(|(id, _)| id.clone())
            .or_else(|| {
                crate::memory_merge::update_target(
                    &proposal.body,
                    proposal.replaces,
                    &known_with_ids,
                )
            });
        match bind(proposal, &segment, character, prompt_version, vocab_version) {
            Some(mut raw) => match target {
                Some(id) => {
                    raw.provenance.write_mode = WriteMode::Update;
                    updates.push((id, raw));
                }
                None => bound.push(raw),
            },
            // The whole pass is refused rather than the offending proposal
            // dropped, for the reason `dio_llm::extract` gives for refusing a
            // whole reply: keeping the acceptable part of a malformed answer
            // stores a decision nobody made.
            None => {
                return Ok(Extracted::Declined(
                    "a proposed memory cited a turn that is not in the segment".to_owned(),
                ))
            }
        }
    }

    let pass = ExtractionPass::new(
        scope.clone(),
        through,
        batch_for(&segment, &scope, through),
        bound,
    );
    let receipt = repo
        .record_extraction(pass)
        .map_err(|e| AppError::Memory(format!("the extraction was refused: {e}")))?;

    if receipt.stale {
        return Ok(Extracted::Stale);
    }

    let mut promoted = 0usize;
    for id in &receipt.proposals {
        repo.promote_proposal(id)
            .map_err(|e| AppError::Memory(format!("cannot file an extracted memory: {e}")))?;
        promoted += 1;
    }
    for (id, raw) in updates {
        //  v48：一次更新的来源是它引用的整段发言，删掉其中任何一条都撤回这次更新。
        let evidence: Vec<dio_core::transcript::TurnId> = raw
            .cites
            .iter()
            .map(|c| dio_core::transcript::TurnId::new(c.attempt.as_str()))
            .collect();
        let revision = dio_core::memory::NewRevision::with_provenance(
            raw.content,
            dio_core::memory::WriteAuthority::Lazy,
            raw.provenance,
        )
        .with_evidence(evidence);
        repo.add_revision(&id, revision)
            .map_err(|e| AppError::Memory(format!("cannot update a memory: {e}")))?;
        promoted += 1;
    }

    // feat/llm-tools Phase 7: the pass committed — report the delivered
    // mark count back through `Committed` so the CALLER (which owns the
    // concrete marks store) can flip them to consumed. Declined / NotDue
    // return above leave them pending for the next pass.
    Ok(Extracted::Committed {
        proposed,
        promoted,
        through: receipt.watermark,
    })
}

/// Classify a write-model error into a user-safe message.
///
/// Bilingual-ready: the returned string is a keyed message template, not a
/// raw error. The caller (or a future i18n layer) can render it in any language.
fn classify_extract_error(err: &WriteModelError) -> String {
    match err {
        WriteModelError::Transport(msg) => {
            // Transport = network layer failure (DNS, TLS, connect, timeout).
            // The backend already retried MAX_ATTEMPTS times silently.
            format!(
                "write model unreachable after retries: {msg}. \
                 Check endpoint connectivity and DNS resolution."
            )
        }
        WriteModelError::Rejected { status, message } => {
            let code = status.map_or("unknown".to_owned(), |s| s.to_string());
            format!("write model rejected the request (HTTP {code}): {message}")
        }
        WriteModelError::NotConfigured => {
            "write model is not configured (no endpoint/credential)".to_owned()
        }
        WriteModelError::Busy { role, limit } => {
            format!("write model for role `{role}` is at capacity ({limit})")
        }
        WriteModelError::MalformedReply(msg) => {
            format!("write model reply malformed: {msg}")
        }
        WriteModelError::UnknownCategory(word) => {
            format!("write model returned unknown category: {word}")
        }
        WriteModelError::TooManyCategories { max, actual } => {
            format!("write model returned {actual} categories (max {max})")
        }
        // non_exhaustive — future variants fall here rather than silently
        // inheriting a wrong message.
        other => format!("write model error: {}", other),
    }
}

/// The line shown when a pass has just committed, or `None` when it is not worth
/// interrupting for.
///
/// `NotDue` and `Stale` print nothing: they are the answer on most turns, and
/// a loop that narrates every non-event teaches the reader to stop reading it.
pub fn note(outcome: &Extracted) -> Option<String> {
    match outcome {
        Extracted::NotDue | Extracted::Stale => None,
        Extracted::Declined(why) => Some(format!(
            "!! 记忆提取失败：{why}（这一段仍在盘上，下次会重新读）"
        )),
        Extracted::OutOfReach { watermark, oldest } => Some(format!(
            "!! 未提取的对话比一次能读到的更长（水位 {watermark}，最早读到 {oldest}）；\
             没有推进水位，一条记忆都没有丢"
        )),
        Extracted::Committed {
            proposed: 0,
            through,
            ..
        } => Some(format!("…回想过了，这一段没有值得记的（读到 {through}）")),
        Extracted::Committed {
            promoted, through, ..
        } => Some(format!("…记住了 {promoted} 条（读到 {through}）")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::SourceType;
    use dio_core::transcript::{InMemoryTranscript, NewTurn};

    fn ids() -> (SessionId, CharacterId, CharacterId) {
        (
            SessionId::new("s1"),
            // Eight body symbols, not six: `CHARACTER_ID_BODY_LEN` is fixed
            // and a short body is rejected outright, never zero-padded.
            CharacterId::try_new("char_00000001").expect("cast id"),
            CharacterId::try_new("user_00000001").expect("persona id"),
        )
    }

    /// The scene both fixtures stand in. One room: the tests here are about
    /// how much is owed, not about who could hear whom — that question has its
    /// own tests in `dio_core::memory::visibility`.
    const SCENE: &str = "world/tavern/hall";

    /// A listener that was in `SCENE` from the first line and never moved.
    fn trail() -> SceneTrail {
        SceneTrail::new(vec![], SCENE)
    }

    /// `n` exchanges: one user turn and one reply each, in speaking order.
    fn exchanges(n: usize) -> Vec<TurnRecord> {
        let (session, hero, me) = ids();
        let mut store = InMemoryTranscript::default();
        // Both sides placed, or the perspective filter drops the user's lines
        // and the segment under test would be half of what it claims.
        store.set_position(&session, &hero, SCENE);
        store.set_position(&session, &me, SCENE);
        for i in 0..n {
            for (speaker, kind, body) in [
                (&me, SourceType::UserMessage, format!("问{i}")),
                (&hero, SourceType::CharacterMessage, format!("答{i}")),
            ] {
                let turn = NewTurn::new(session.clone(), speaker.clone(), kind, body.as_str())
                    .expect("a turn with a body");
                store.append_turn(turn).expect("append");
            }
        }
        store.recent_turns(&session, 1000).expect("read back")
    }

    #[test]
    fn the_gate_trips_and_the_whole_conversation_is_the_segment() {
        let (_, hero, _) = ids();
        let turns = exchanges(5);
        match segment_for(&turns, None, &hero, false, &trail()) {
            Segment::Read {
                turns: seg,
                through,
            } => {
                assert_eq!(seg.len(), 10, "nothing below the watermark is skipped");
                assert_eq!(through.value(), 10);
            }
            Segment::Skip(other) => panic!("five exchanges should be due, got {other:?}"),
        }
    }

    #[test]
    fn a_watermarked_conversation_only_offers_what_is_owed() {
        let (_, hero, _) = ids();
        let turns = exchanges(11);
        match segment_for(&turns, Some(TurnSeq::new(12)), &hero, false, &trail()) {
            Segment::Read {
                turns: seg,
                through,
            } => {
                // Turns 13..=22 — the watermarked turn itself is already done.
                assert_eq!(seg.len(), 10);
                assert_eq!(seg[0].seq, 13);
                assert_eq!(through.value(), 22);
            }
            Segment::Skip(other) => panic!("six unextracted exchanges are due, got {other:?}"),
        }
    }

    #[test]
    fn an_update_proposal_sets_write_mode() {
        let (_, hero, _me) = ids();
        let turns = exchanges(1);
        let segment: Vec<&TurnRecord> = turns.iter().collect();

        let proposal = ProposedMemory {
            body: "{{char_00000001:陆迟}}与{{user_00000001:旅人}}结伴同行。".to_owned(),
            categories: dio_core::memory::Categories::empty(),
            cites: vec![0],
            action: ProposalAction::Update,
            target: Some("{{char_00000001:陆迟}}与{{user_00000001:旅人}}成为朋友。".to_owned()),
            replaces: None,
            reason: Some("结伴同行事件新增重要节点".to_owned()),
        };

        let raw = bind(proposal, &segment, &hero, 4, 1).expect("bind succeeds");
        assert_eq!(raw.provenance.write_mode, WriteMode::Update);
        assert_eq!(
            raw.provenance.write_reason.as_deref(),
            Some("结伴同行事件新增重要节点")
        );
    }

    #[test]
    fn a_create_proposal_has_write_mode_create() {
        let (_, hero, _) = ids();
        let turns = exchanges(1);
        let segment: Vec<&TurnRecord> = turns.iter().collect();

        let proposal = ProposedMemory {
            body: "{{char_00000001:陆迟}}住在城南。".to_owned(),
            categories: dio_core::memory::Categories::empty(),
            cites: vec![0],
            action: ProposalAction::Create,
            target: None,
            replaces: None,
            reason: None,
        };

        let raw = bind(proposal, &segment, &hero, 4, 1).expect("bind succeeds");
        assert_eq!(raw.provenance.write_mode, WriteMode::Create);
        assert!(raw.provenance.write_reason.is_none());
    }

    /// The hazard the whole `OutOfReach` variant exists for.
    ///
    /// A window that does not reach back to the watermark under-counts what is
    /// owed. Extracting it anyway would advance the watermark past turns this
    /// read never saw, and those turns would never be offered to a model again —
    /// silent, permanent loss, from a pass that reported success.
    #[test]
    fn a_backlog_deeper_than_one_read_is_refused_rather_than_half_extracted() {
        let (_, hero, _) = ids();
        let all = exchanges(11);
        // Pretend the read was truncated: the caller only got the tail.
        let tail = all[8..].to_vec();
        match segment_for(&tail, Some(TurnSeq::new(2)), &hero, true, &trail()) {
            Segment::Skip(Extracted::OutOfReach { watermark, oldest }) => {
                assert_eq!(watermark.value(), 2);
                assert_eq!(oldest.value(), 9);
            }
            Segment::Skip(other) => panic!("an unreachable backlog must be refused, got {other:?}"),
            Segment::Read { .. } => panic!("an unreachable backlog must not be extracted"),
        }
    }

    #[test]
    fn a_full_window_that_does_reach_the_watermark_is_extracted_normally() {
        let (_, hero, _) = ids();
        let all = exchanges(11);
        let tail = all[8..].to_vec();
        // The watermark sits exactly at the turn below the window: nothing is
        // missing, so a full window is not by itself a reason to refuse.
        assert!(matches!(
            segment_for(&tail, Some(TurnSeq::new(8)), &hero, true, &trail()),
            Segment::Read { .. }
        ));
    }

    #[test]
    fn the_batch_key_is_the_same_for_the_same_pass() {
        let (session, hero, _) = ids();
        let scope = CharacterMemoryScope::new(session, hero);
        let a = batch_key(&scope, TurnSeq::new(10));
        let b = batch_key(&scope, TurnSeq::new(10));
        assert_eq!(a, b, "a replayed pass must be recognisable as one");
        assert_ne!(a, batch_key(&scope, TurnSeq::new(11)));
    }

    #[test]
    fn nothing_worth_saying_is_said() {
        assert_eq!(note(&Extracted::NotDue), None);
        assert_eq!(note(&Extracted::Stale), None);
        assert!(note(&Extracted::Declined("boom".to_owned()))
            .expect("a failure is worth saying")
            .starts_with("!!"));
    }
}
