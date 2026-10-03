//! The extraction **watermark**: how far "turn a conversation into memory" has
//! got in one `(session, character)` scope, and the arithmetic that reads it.
//!
//! # Why a watermark and not a queue of owed work
//!
//! ⭐⭐⭐ The write-side model fails. When it does, the turns it was going to be
//! shown are not lost — the transcript is on disk, and extraction is not
//! real-time and never needed to be. The only thing lost is *the extraction*,
//! and the only question afterwards is **which turns it never saw**.
//!
//! The obvious answer is a to-do list: when a call fails, write down what is
//! owed. That answer is wrong, and it is wrong in a specific way: **the list is
//! a second thing that can fail.** Writing it can fail. It can disagree with
//! what actually happened. And then something has to reconcile the list against
//! reality — a repair mechanism, which can also fail.
//!
//! So nothing here records what is *owed*. One number per scope records what is
//! **done**:
//!
//! > `extraction_watermark` = the [`TurnSeq`] through which extraction has run
//! > and its proposals are on disk.
//!
//! The arrears are then **computed**, never stored: everything after the
//! watermark is owed, by definition. A failure writes nothing, so
//! "I forgot to record that I owe this" is not a bug that can happen — there is
//! no record of owing to forget. Re-running is safe for the same reason:
//! extraction always starts from the watermark.
//!
//! # ⚠ Why the watermark cannot be advanced by a second call
//!
//! The watermark is only true if it moves **with** the proposals it describes.
//! Two calls — insert the proposals, then advance the watermark — has a window
//! between them, and a crash inside that window leaves proposals on disk that
//! the watermark says were never extracted. The next run extracts the same
//! turns again and files a second copy of every memory in them.
//!
//! Turning the order around does not help, it only swaps which half is lost:
//! advance first, crash, and those turns are marked done with nothing to show
//! for it — the memories are gone silently, which is worse.
//!
//! ⛔ Nor can the number be derived instead of stored (`max` over the batches
//! recorded so far, say). A proposal must belong to a batch, so the batch row
//! has to be written *first* — which puts the derived watermark ahead of the
//! proposals, i.e. exactly the losing case above.
//!
//! ⇒ There is no ordering that avoids it: the proposals and the watermark must
//! commit **together or not at all**. That is why
//! [`CharacterMemoryRepository::record_extraction`] exists as one method taking
//! one [`ExtractionPass`], instead of this module offering a
//! `set_watermark(..)` that a caller could pair with `insert_proposal` in the
//! wrong order.
//!
//! [`CharacterMemoryRepository::record_extraction`]:
//! super::repository::CharacterMemoryRepository::record_extraction
//!
//! # Why the scope is `(session, character)` and not the session
//!
//! Because a memory's scope is. `memories` and `proposals` are both keyed
//! `(session, character)` and `idx_memories_scope` says so on disk. A
//! per-session watermark would claim "these turns have been extracted" on
//! behalf of every character in the story, so adding a second character to an
//! existing session would silently mark the whole backlog as already done for
//! them — the one case where being wrong is invisible, because nothing is
//! missing that anyone can point at.
//!
//! # ⚠ What this module knowingly does not do
//!
//! [`visible_turns`] returns **every** turn. That is not a claim that every
//! character was present for every turn — it is a claim that nothing on disk
//! records presence, so there is nothing to filter by. `turns` has eight
//! columns and none of them is an audience.
//!
//! The failure that leaves in place is real and has been observed in a live
//! session: a player who follows a character offstage and overhears something,
//! then *tells* someone about it later. If extraction files the overheard turn
//! into the listener's memory, the moment they are told it is meaningless —
//! they already knew.
//!
//! It is deliberate rather than overlooked, and it is deferred rather than
//! denied, for one reason: unlike provenance, **it can be fixed later without
//! data loss.** A single-character session's presence relation is derivable
//! after the fact (there was only one of them), so no irreversible damage
//! accrues while the column is missing. The pinning test in
//! `tests/extraction_gate.rs` exists so that this stays a decision somebody
//! made rather than a fact nobody noticed.

use serde::{Deserialize, Serialize};

use super::batch::{RawProposal, RecorderBatchInput};
use super::error::{MemoryError, MemoryResult};
use super::ids::{MemoryProposalId, RecorderBatchId};
use super::proposal::NewProposal;
use super::scope::CharacterMemoryScope;
use crate::session::position::CharacterPosition;
use crate::session::CharacterId;
use crate::transcript::TurnRecord;

/// How many **user** turns may go unextracted before extraction is due.
///
/// ⭐ Not only a cost knob. A batch is the unit the write model reads *at
/// once*, so this number is the **granularity of memory**: six turns seen
/// together and six turns seen one at a time do not yield the same memories,
/// because a change of attitude spread over an exchange is only visible when
/// the exchange is read whole. Five is about one complete exchange.
pub const GATE_USER_TURNS: usize = 5;

/// How many turns of **any** kind may go unextracted before extraction is due.
///
/// The second half of the gate exists because the first half can be starved:
/// a scene that is mostly the character speaking accumulates very few user
/// turns while accumulating plenty of story. Fifteen is three times
/// [`GATE_USER_TURNS`], i.e. it fires when an exchange has been unusually
/// one-sided rather than in ordinary back-and-forth, where the user half
/// always trips first.
pub const GATE_TOTAL_TURNS: usize = 15;

/// A position in the store-wide transcript order.
///
/// A newtype over the `seq` stamp [`TurnRecord`] already carries, rather than a
/// bare `u64`, because the one thing that must never happen to this number is
/// being confused with a count. "Extracted through turn 12" and "extracted 12
/// turns" are different facts and only one of them is stored.
///
/// ⭐ `seq` is store-wide and unique (the schema says so in as many words), so
/// a watermark taken from one session can be compared with a turn from another
/// without either of them being ambiguous. That is what makes this safe to be
/// a plain scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TurnSeq(u64);

impl TurnSeq {
    /// The position of an already-recorded turn.
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw stamp.
    pub fn value(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for TurnSeq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What one scope owes: the turns after its watermark, counted.
///
/// Computed, never stored — see the module header. Every field is derived from
/// the transcript and the watermark, so there is no state here that can be
/// stale, and none that has to be repaired after a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionArrears {
    /// The watermark these arrears were measured against. `None` = never run.
    pub watermark: Option<TurnSeq>,
    /// Unextracted turns spoken by the human side.
    pub user_turns: usize,
    /// Unextracted turns of every kind.
    pub total_turns: usize,
    /// The furthest unextracted position; `None` when nothing is owed.
    ///
    /// This is what a pass that clears the arrears advances the watermark to.
    pub through: Option<TurnSeq>,
}

impl ExtractionArrears {
    /// Whether anything at all is unextracted.
    ///
    /// ⭐ Distinct from [`Self::is_due`] on purpose, and the distinction is the
    /// whole of the "catch up on the way *in*" rule: the gate decides when
    /// extraction is worth interrupting a live conversation for, and this
    /// decides whether a session that is being **resumed** has a backlog. A
    /// session that ended one turn short of the gate would otherwise carry that
    /// turn unextracted for ever, because the conversation it was waiting for
    /// never resumed in the same process.
    pub fn is_owed(&self) -> bool {
        self.total_turns > 0
    }

    /// Whether the gate has tripped.
    ///
    /// Either half suffices; see [`GATE_USER_TURNS`] and [`GATE_TOTAL_TURNS`]
    /// for why there are two.
    pub fn is_due(&self) -> bool {
        self.user_turns >= GATE_USER_TURNS || self.total_turns >= GATE_TOTAL_TURNS
    }
}

/// Measure what `turns` owes against `watermark`.
///
/// `turns` is the session's transcript; order is irrelevant to the result
/// (every field is a count or a maximum), which is deliberate — a caller that
/// hands these over newest-first gets the same answer rather than a subtly
/// wrong one.
///
/// A turn **at** the watermark is extracted; only turns strictly after it are
/// owed. Off-by-one in this direction is the safe one: the alternative
/// re-extracts the boundary turn on every single pass.
pub fn arrears(turns: &[TurnRecord], watermark: Option<TurnSeq>) -> ExtractionArrears {
    let mark = watermark.map_or(0, TurnSeq::value);
    let mut user_turns = 0usize;
    let mut total_turns = 0usize;
    let mut through: Option<TurnSeq> = None;
    for turn in turns {
        if turn.seq <= mark {
            continue;
        }
        total_turns += 1;
        if turn.is_from_user() {
            user_turns += 1;
        }
        let seq = TurnSeq::new(turn.seq);
        through = Some(match through {
            Some(highest) if highest >= seq => highest,
            _ => seq,
        });
    }
    ExtractionArrears {
        watermark,
        user_turns,
        total_turns,
        through,
    }
}

/// Which of `turns` `character` is allowed to have extracted into their memory.
///
/// ⭐ **Character-perspective filtering (feat/llm-tools Phase 1).** A memory is
/// what the character experienced, not what happened: turns spoken in another
/// scene are filtered out, user turns are always visible (the user is the
/// narrator's voice every character can hear), and turns whose speaker has no
/// recorded position are visible **fail-open** — an absent position means "we
/// don't know", not "definitely elsewhere", and single-character sessions
/// (which never write `character_states`) must keep their old behaviour of
/// seeing everything.
///
/// ⚠ **Known approximation**: `TurnRecord` carries no per-turn position
/// snapshot, so the filter uses the *current* positions of the speakers. A
/// character who moves and is then extracted will have older turns re-judged
/// against the new position. The honest fix is a position column on the turn
/// (or a position-history table); this is deliberately not invented here —
/// see `docs/active/LLM_TOOLS_STATUS.md` (known limitations).
///
/// It is a function rather than the caller simply not filtering, because a
/// function is a place the compiler can point at.
pub fn visible_turns<'a>(
    character: &CharacterId,
    turns: &'a [TurnRecord],
    positions: &std::collections::HashMap<CharacterId, CharacterPosition>,
) -> Vec<&'a TurnRecord> {
    let observer_pos = positions.get(character);
    turns
        .iter()
        .filter(|t| {
            // The user's voice is the scene's narration: always audible.
            if t.speaker.is_user() {
                return true;
            }
            // No position recorded for the speaker → fail-open (see above).
            let (Some(observer), Some(speaker)) = (observer_pos, positions.get(&t.speaker)) else {
                return true;
            };
            speaker.shares_scene(observer)
        })
        .collect()
}

/// One extraction pass, offered to the repository as a single unit.
///
/// ⭐ The batch, the proposals it produced, and the watermark it advances are
/// one value because they must be one transaction; see the module header for
/// why no ordering of separate calls works. A caller cannot hold this type and
/// commit half of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionPass {
    /// Whose memory this pass writes into, in which story.
    pub scope: CharacterMemoryScope,
    /// The position the watermark moves to if the pass commits.
    pub through: TurnSeq,
    /// The batch that owns the source set and the knowledge visibility.
    ///
    /// Authority lives here and not in the proposals: the extractor is a
    /// **hint** producer and may not widen either set (G2).
    pub batch: RecorderBatchInput,
    /// What the extractor proposed. **Empty is a valid pass** — "these turns
    /// contained nothing worth recording" is an answer, and the watermark must
    /// advance for it or the same turns are re-read for ever.
    pub proposals: Vec<RawProposal>,
}

impl ExtractionPass {
    /// Build a pass.
    pub fn new(
        scope: CharacterMemoryScope,
        through: TurnSeq,
        batch: RecorderBatchInput,
        proposals: Vec<RawProposal>,
    ) -> Self {
        Self {
            scope,
            through,
            batch,
            proposals,
        }
    }
}

/// Bind one extractor hint to the pass's scope, or refuse it.
///
/// ⭐ Shared by every [`super::repository::CharacterMemoryRepository`]
/// implementation rather than written once per backend. The rule it enforces —
/// *an extractor may propose content, never a recipient* — is the one place
/// where two implementations drifting apart would not look like a bug: the
/// permissive one simply files a memory into somebody else's head and reports
/// success.
///
/// The remaining G2 checks (cites non-empty, cites ⊆ batch sources, storable,
/// owner authorized per cite) are deliberately **not** repeated here; they live
/// in `insert_proposal`, which every backend already routes through.
pub fn bind_proposal(
    scope: &CharacterMemoryScope,
    batch: RecorderBatchId,
    raw: RawProposal,
) -> MemoryResult<NewProposal> {
    if raw.proposed_owner != scope.character {
        return Err(MemoryError::UnauthorizedOwner {
            owner: raw.proposed_owner,
        });
    }
    Ok(NewProposal {
        batch,
        scope: scope.clone(),
        content: raw.content,
        cites: raw.cites,
        provenance: raw.provenance,
    })
}

/// What a committed (or declined) [`ExtractionPass`] produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionReceipt {
    /// The batch, when one was recorded.
    ///
    /// `None` exactly when [`Self::stale`] is set: a pass the watermark has
    /// already passed records nothing at all.
    pub batch: Option<RecorderBatchId>,
    /// The proposals filed, in the order they were offered.
    pub proposals: Vec<MemoryProposalId>,
    /// Where the watermark stands **after** this call.
    ///
    /// For a stale pass this is the existing watermark, not the offered one:
    /// the number never goes backwards.
    pub watermark: TurnSeq,
    /// Whether the pass was declined because the watermark was already at or
    /// beyond `through`.
    ///
    /// ⭐ Not an error. A pass arriving twice is the normal shape of recovery —
    /// a process that crashed after committing and before reporting will offer
    /// the same pass again on the next run, and the correct response is to do
    /// nothing and say so.
    pub stale: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::SourceType;
    use crate::session::SessionId;
    use crate::transcript::TurnId;

    fn turn(seq: u64, speaker: &str) -> TurnRecord {
        TurnRecord {
            id: TurnId::new(format!("T-{seq}")),
            session: SessionId::new("s1"),
            speaker: CharacterId::new(speaker),
            kind: if speaker.starts_with("user_") {
                SourceType::UserMessage
            } else {
                SourceType::CharacterMessage
            },
            body: format!("turn {seq}"),
            attempt: None,
            seq,
            created_at: None,
            superseded_by: String::new(),
        }
    }

    /// One exchange: a user turn then a character turn.
    fn exchange(from: u64, count: u64) -> Vec<TurnRecord> {
        let mut out = Vec::new();
        for i in 0..count {
            out.push(turn(from + i * 2, "user_00000001"));
            out.push(turn(from + i * 2 + 1, "char_00000002"));
        }
        out
    }

    #[test]
    fn an_empty_transcript_owes_nothing() {
        let a = arrears(&[], None);
        assert!(!a.is_owed());
        assert!(!a.is_due());
        assert_eq!(a.through, None);
    }

    #[test]
    fn everything_is_owed_when_extraction_has_never_run() {
        let a = arrears(&exchange(1, 3), None);
        assert_eq!(a.total_turns, 6);
        assert_eq!(a.user_turns, 3);
        assert_eq!(a.through, Some(TurnSeq::new(6)));
    }

    #[test]
    fn the_turn_at_the_watermark_is_already_extracted() {
        // Six turns, watermark at 6: nothing is owed. The off-by-one in the
        // other direction re-reads turn 6 on every pass, for ever.
        let a = arrears(&exchange(1, 3), Some(TurnSeq::new(6)));
        assert_eq!(a.total_turns, 0);
        assert!(!a.is_owed());
    }

    #[test]
    fn only_turns_after_the_watermark_are_counted() {
        let a = arrears(&exchange(1, 5), Some(TurnSeq::new(4)));
        assert_eq!(a.total_turns, 6);
        assert_eq!(a.user_turns, 3);
    }

    #[test]
    fn five_user_turns_trip_the_gate_and_four_do_not() {
        let four = arrears(&exchange(1, 4), None);
        assert_eq!(four.user_turns, 4);
        assert!(!four.is_due(), "four user turns must not be due");
        assert!(four.is_owed(), "but they are still owed");

        let five = arrears(&exchange(1, 5), None);
        assert_eq!(five.user_turns, 5);
        assert!(five.is_due());
    }

    #[test]
    fn a_one_sided_scene_trips_the_total_half_instead() {
        // One user turn and fourteen character turns: the user half is nowhere
        // near five, and without the second half of the gate this scene would
        // accumulate for ever.
        let mut turns = vec![turn(1, "user_00000001")];
        for seq in 2..=14 {
            turns.push(turn(seq, "char_00000002"));
        }
        let a = arrears(&turns, None);
        assert_eq!(a.user_turns, 1);
        assert_eq!(a.total_turns, 14);
        assert!(!a.is_due(), "fourteen is below the total gate");

        turns.push(turn(15, "char_00000002"));
        let a = arrears(&turns, None);
        assert_eq!(a.total_turns, 15);
        assert!(a.is_due());
    }

    #[test]
    fn owed_and_due_are_different_questions() {
        // The case the "catch up on the way in" rule exists for: a session that
        // ended one exchange short of the gate.
        let a = arrears(&exchange(1, 2), None);
        assert!(a.is_owed(), "four turns are unextracted");
        assert!(!a.is_due(), "but not enough to interrupt a conversation");
    }

    #[test]
    fn the_order_turns_arrive_in_does_not_change_the_answer() {
        let forward = exchange(1, 4);
        let mut backward = forward.clone();
        backward.reverse();
        assert_eq!(arrears(&forward, None), arrears(&backward, None));
    }

    #[test]
    fn a_watermark_beyond_every_turn_owes_nothing_rather_than_underflowing() {
        let a = arrears(&exchange(1, 3), Some(TurnSeq::new(9_999)));
        assert_eq!(a.total_turns, 0);
        assert_eq!(a.through, None);
    }

    #[test]
    fn a_position_is_not_a_count() {
        // `through` is where the watermark goes, and it is a seq, not a length.
        // Six turns numbered 100..=105 are six turns ending at 105.
        let turns: Vec<TurnRecord> = (100..=105).map(|s| turn(s, "user_00000001")).collect();
        let a = arrears(&turns, None);
        assert_eq!(a.total_turns, 6);
        assert_eq!(a.through, Some(TurnSeq::new(105)));
    }
}
