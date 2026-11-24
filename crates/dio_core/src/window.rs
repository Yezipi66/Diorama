//! Conversation window — the verbatim sliding window over the transcript.
//!
//! This module is the **producer** that `ConversationScope::recent_context` has
//! been missing: [`crate::transcript`] stores every utterance append-only and
//! deliberately refuses to hold any windowing policy ("putting them here would
//! make every consumer inherit a policy it did not ask for"), while the
//! Composer consumes a `Vec<ConversationTurn>` it never had a source for. The
//! window is the policy in between.
//!
//! ## Verbatim sliding window, not a rolling summary
//!
//! The kept turns are carried through **unchanged**. A rolling summary would
//! need an extra model call per turn, is lossy by construction, and collapses
//! the history into one blob — which destroys the three properties
//! [`crate::scope::ConversationScope`] was reshaped to obtain: real provider
//! message boundaries (so prefix caching can hit), user text kept out of the
//! system message (an injection surface), and per-turn granularity for the
//! `Compressibility` axis to select on. Summarisation is a **later** stage that
//! acts on what this window drops, not a replacement for it.
//!
//! ## Two windows: whole-conversation and per-observer
//!
//! [`ConversationWindow::apply`] keeps the newest *records*, for readers that
//! answer "what does the transcript look like" (summary, audit). The chat loop
//! uses [`ConversationWindow::apply_for_observer`], which counts **that
//! character's own turns** and aligns the boundary to a user round, because the
//! prompt is assembled once per speaker: the same record count covers ten user
//! rounds with one character on stage and five with three, and a window that
//! shrinks as the cast grows is not a window.
//!
//! Counting own turns alone is not a bound, though: a round is several records,
//! so a budget spent long ago reaches back over every round since. The observer
//! window is therefore the tightest of three boundaries — its turn budget, a cap
//! in rounds, and a cap in records — and each of those bottoms out somewhere that
//! keeps a silent character's window useful instead of costly: ten rounds, and
//! ten records per configured turn. See
//! [`ConversationWindow::apply_for_observer`].
//!
//! ## The window counts turns, not exchanges
//!
//! One unit is one [`TurnRecord`] — one utterance. Counting "exchanges"
//! (user + reply) would require a pairing rule the transcript deliberately does
//! not have: a user may send two messages in a row, a generation may fail and
//! produce no reply, and a multi-character scene has no 1:1 structure at all.
//! Inventing the pairing here would make the window's size mean different
//! amounts of text in different sessions.
//!
//! ## Fetching one more than the window keeps
//!
//! [`ConversationWindow::fetch_limit`] is `max_turns + 1` on purpose. A bare
//! `LIMIT n` cannot distinguish "there were exactly n" from "there were more and
//! I silently cut them", so a window built on it would drop history without ever
//! being able to say so. One extra row costs a single utterance of I/O and turns
//! that silence into [`WindowedHistory::more_before`].
//!
//! Out of scope here: token counting, budget arithmetic, and the A2 §8
//! degradation order. Those act on the *rendered* node list, after this window
//! has already decided which turns exist at all.

use crate::axes::{Annotated, Compressibility, Priority};
use crate::scope::ConversationTurn;
use crate::session::{CharacterId, SessionId};
use crate::transcript::{TranscriptResult, TranscriptStore, TurnRecord};

/// The `Priority` the static Composer table (A2 §7 row 11) assigns to
/// `conversation.recent_context`.
///
/// Restated here so a window-built node can be annotated without reaching into
/// the Composer's private table. The two are pinned together by a test that
/// composes a window-built history and asserts no `AnnotationConflict` — if the
/// table ever moves, that test fails rather than this constant drifting.
pub const RECENT_CONTEXT_PRIORITY: Priority = Priority::Low;

/// The `Compressibility` the static Composer table assigns to
/// `conversation.recent_context`. See [`RECENT_CONTEXT_PRIORITY`].
pub const RECENT_CONTEXT_COMPRESSIBILITY: Compressibility = Compressibility::Compressible;

/// How many extra rows [`ConversationWindow::fetch_limit`] reads to cover
/// turns that the window will drop.
///
/// Not a guess about how often `/retry` or `/edit` is used. A window that
/// silently shows four turns when it was asked for five is a bug that only
/// appears on sessions where somebody edited a line, which is exactly the kind
/// of bug that ships.
const SUPERSEDED_SLACK: usize = 8;

/// Ceiling on [`ConversationWindow::fetch_span`].
///
/// A roster is data that came from cards, and a card is data that came from
/// somewhere else. Without a ceiling, a session with an absurd cast turns one
/// reply into a full-table scan; with it, the worst case is a read whose size is
/// still chosen by this module rather than by the roster.
const MAX_FETCH_SPAN: usize = 4096;

/// How many of the most recent turns reach the prompt.
///
/// A plain count, deliberately: this is the cheap, deterministic bound that
/// exists *before* any tokenizer does. It is not a token budget and does not
/// pretend to be one — two windows of the same size can carry very different
/// amounts of text, which is the whole reason `records_per_turn` sits beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConversationWindow {
    max_turns: usize,
    /// See [`RECORDS_PER_WINDOW_TURN`]. Carried rather than read from the
    /// constant so that the number can come from `Settings`; a policy this
    /// module owns but a value it does not.
    records_per_turn: usize,
}

impl ConversationWindow {
    /// A window keeping at most `max_turns` of the most recent turns.
    ///
    /// `0` is legal and means "no history at all". It is not an error case but a
    /// useful one: it is the control arm for measuring what the history is
    /// actually buying, and it is what a deliberately stateless session wants.
    ///
    /// The message ceiling starts at [`RECORDS_PER_WINDOW_TURN`] and is moved by
    /// [`Self::with_records_per_turn`].
    #[must_use]
    pub const fn new(max_turns: usize) -> Self {
        Self {
            max_turns,
            records_per_turn: RECORDS_PER_WINDOW_TURN,
        }
    }

    /// Move the message ceiling to `records_per_turn` records per kept turn.
    ///
    /// Clamped at one rather than rejected: a multiplier of zero multiplies the
    /// window to nothing, which reads as "no history" while the setting still
    /// says twenty — a mistyped box, and the one value here that cannot mean what
    /// it says. One record per turn is the smallest ceiling that still lets a
    /// window exist.
    #[must_use]
    pub const fn with_records_per_turn(self, records_per_turn: usize) -> Self {
        Self {
            max_turns: self.max_turns,
            records_per_turn: if records_per_turn == 0 {
                1
            } else {
                records_per_turn
            },
        }
    }

    /// How many records per kept turn this window allows.
    #[must_use]
    pub const fn records_per_turn(self) -> usize {
        self.records_per_turn
    }

    /// How many turns this window keeps at most.
    #[must_use]
    pub const fn max_turns(self) -> usize {
        self.max_turns
    }

    /// How many rows a caller must fetch for [`apply`](Self::apply) to be able
    /// to report [`WindowedHistory::more_before`] correctly.
    ///
    /// Fetching fewer than this silently under-reports `more_before`: the
    /// window cannot see history that was never handed to it. Callers should
    /// pass this value straight to the store rather than picking their own
    /// limit, so that the store executes a bound the window chose instead of
    /// making a truncation decision of its own (A2 §2 — the Composer side owns
    /// the only truncation policy).
    #[must_use]
    pub const fn fetch_limit(self) -> usize {
        // Slack beyond the one row `more_before` needs.
        //
        // `/retry` and `/edit` leave superseded rows in the store, and the
        // window drops them. Fetching only `max_turns + 1` would then show the
        // model fewer turns than the window was asked for — quietly, with no
        // error, and only on sessions where a replacement has happened.
        // Over-fetching costs a few rows and cannot produce a short window.
        self.max_turns.saturating_add(1)
    }

    /// How many rows to read so that an **observer** window has its own turns
    /// in hand.
    ///
    /// [`fetch_limit`](Self::fetch_limit) answers this question for
    /// [`apply`](Self::apply): `max_turns` records plus one probe. It is the
    /// wrong answer for [`apply_for_observer`](Self::apply_for_observer), and
    /// the reason is arithmetic rather than caution — between two of this
    /// character's turns, every other participant may speak once. Twenty of its
    /// turns therefore occupy anywhere between twenty and
    /// twenty-times-the-cast records. Read twenty and a scene with three others
    /// on stage hands it the last five of its own lines and cuts the
    /// conversation back to five rounds, which is the exact failure this window
    /// was reshaped to remove.
    ///
    /// `participants` is how many voices can take a slot in a round: the user
    /// plus every character on the roster.
    ///
    /// The message cap puts a floor under this that no cast can lower: the window
    /// may now hold [`RECORDS_PER_WINDOW_TURN`] records per turn, so reading
    /// "one per participant" would truncate it before the cap it is supposed to
    /// enforce ever applied. `max(participants, RECORDS_PER_WINDOW_TURN)` is the
    /// larger of the two answers, which is why a cast of four and a cast of one
    /// now read the same number of rows — at ten records per turn the cast stops
    /// mattering until there are more than ten voices in a round.
    ///
    /// This is a bound, not a proof: a scene where one character speaks twice
    /// between two of this character's turns overflows it. What it cannot do is
    /// corrupt the window — the surplus rows are dropped like any other, no turn
    /// is ever shown out of order, and no turn from before the observer arrived
    /// gets in. Making it exact means anchoring on a seq in SQL; that is
    /// recorded as the follow-up in
    /// `data/e2e/context_window/SCENE_AWARE_WINDOW.md` §8.4.
    #[must_use]
    pub const fn fetch_span(self, participants: usize) -> usize {
        let per_round = if participants > self.records_per_turn {
            participants
        } else {
            self.records_per_turn
        };
        let span = self
            .max_turns
            .saturating_mul(per_round)
            .saturating_add(1)
            .saturating_add(SUPERSEDED_SLACK);
        if span > MAX_FETCH_SPAN {
            MAX_FETCH_SPAN
        } else {
            span
        }
    }

    /// 先数后筛的切点：在**未筛**的行上数轮数与预算，返回窗口起点的下标
    /// （`rows.len()` = 空窗口）。
    ///
    /// 取数顺序（owner 2026-11-19）：**窗口判定范围，经历判定看不看，取交集**。
    /// 这一步只做前者——轮数、消息帽都在未筛的流上数（别人在另一间屋子的话
    /// 占范围的名额，但不给内容）；调用方拿返回的下标与 `judge_turns` 的结果
    /// 取交集，得到这个角色真正看到的行。
    ///
    /// `rows` 必须已去作废行、按 seq 升序。边界数学与 [`Self::apply_for_observer`]
    /// 同一份（[`observer_window_start`]），只是喂的是未筛的流。
    #[must_use]
    pub fn window_start_index(&self, rows: &[&TurnRecord], observer: &CharacterId) -> usize {
        observer_window_start(rows, observer, self.max_turns, self.records_per_turn)
    }

    /// Apply the window to turns fetched **oldest first**.
    ///
    /// Keeps the newest `max_turns` and preserves their recorded order. Any
    /// surplus means older history exists beyond the window, which is reported
    /// rather than swallowed.
    #[must_use]
    pub fn apply(self, fetched: &[TurnRecord]) -> WindowedHistory {
        // A replaced turn is not part of what the conversation is.
        //
        // `/retry` and `/edit` keep the original row — a memory's source_excerpt
        // quotes it — and point it at its replacement. Skipping happens here,
        // where the window decides what the model is shown, so every reader that
        // wants the raw record still gets it.
        //
        // An *unanswered* turn is not skipped. The user said it; nothing came
        // back; saying something else afterwards does not un-say it. What the
        // user typed next is an addition, and the window shows both.
        let current: Vec<&TurnRecord> = fetched
            .iter()
            .filter(|t| t.superseded_by.is_empty())
            .collect();
        let more_before = current.len() > self.max_turns;
        let start = current.len().saturating_sub(self.max_turns);
        let turns = current[start..]
            .iter()
            .map(|t| (*t).to_conversation_turn())
            .collect();
        // first_seq is the seq of the oldest *kept* turn (the first one in the window)
        let first_seq = current.get(start).map(|t| t.seq);
        WindowedHistory {
            turns,
            more_before,
            first_seq,
            summary: None,
        }
    }

    /// The window for **one observer**, measured in that observer's own turns.
    ///
    /// # Why this exists beside [`Self::apply`]
    ///
    /// `apply` counts records. A record is one utterance and a user message is
    /// one of them, so the same `20` covers ten user rounds with one character
    /// on stage and five with three — the window silently halves as the cast
    /// grows. This method counts what the scene is actually made of: **how many
    /// times *this* character has spoken.** Twenty of those is the same amount
    /// of this character's presence no matter who else is present.
    ///
    /// # Why the boundary is pulled back to a user turn
    ///
    /// A window that starts on a character's line opens with a reply whose
    /// prompt is missing — the user asked something and the question was cut.
    /// The anchor is therefore moved back to the user message that opened its
    /// round, so the window is a whole number of rounds. The cost is that it
    /// may hold more than `keep` of this character's turns; the benefit is that
    /// every kept turn reads in order without a missing antecedent.
    ///
    /// # Why silence costs turns
    ///
    /// 2026-11-17 owner: `窗口 = 20 - (静默轮数 // 20)`. A character that has
    /// not spoken for sixty rounds is not what the recent conversation is
    /// carrying; giving it the full twenty turns reaches back past the point
    /// where it was last relevant and costs the most for the least. The penalty
    /// shaves one turn per [`SILENCE_ROUNDS_PER_TURN`] rounds of silence, never
    /// below one.
    ///
    /// # Why the budget is not the whole story
    ///
    /// A budget of one turn spent four hundred rounds ago is not a one-turn
    /// window — it is a four-hundred-round one, because the boundary is a
    /// round, not a line. Shrinking the budget therefore used to *enlarge* the
    /// reach, which is the opposite of what a penalty is for; owner found it:
    /// "380 轮没有说过话，按算法，他也获得了这 380 轮的上下文". The window is
    /// consequently bounded in rounds as well and takes the tighter boundary —
    /// where the budget reaches, and no further than
    /// `max(keep, MIN_WINDOW_ROUNDS)` rounds back. That is the whole of
    /// [`observer_window_start`].
    #[must_use]
    pub fn apply_for_observer(
        self,
        fetched: &[TurnRecord],
        observer: &CharacterId,
    ) -> WindowedHistory {
        let current: Vec<&TurnRecord> = fetched
            .iter()
            .filter(|t| t.superseded_by.is_empty())
            .collect();
        let start =
            observer_window_start(&current, observer, self.max_turns, self.records_per_turn);
        let turns = current[start..]
            .iter()
            .map(|t| (*t).to_conversation_turn())
            .collect();
        WindowedHistory {
            turns,
            more_before: start > 0,
            first_seq: current.get(start).map(|t| t.seq),
            summary: None,
        }
    }
}

/// How many rounds of silence cost one turn of the window.
///
/// Chosen so that a character silent for a whole window (20 rounds) loses
/// exactly one turn — the penalty is a slow shave, not a cliff.
pub const SILENCE_ROUNDS_PER_TURN: usize = 20;

/// The fewest user rounds any observer's window may carry.
///
/// The bottom of the round boundary (see [`observer_window_start`]). A character
/// silent for four hundred rounds is down to a budget of one turn, but one turn
/// is not a place in the story — without a floor the window would either reach
/// four hundred rounds back (what the budget spends to) or stop at a single
/// round (what the cap would allow). Ten rounds is enough to know who is present
/// and what is being discussed, and it is the reason a silent character still
/// answers about the current scene instead of a scene four hundred rounds old.
pub const MIN_WINDOW_ROUNDS: usize = 10;

/// Most records one window may carry, **per configured turn** — the shipped
/// default for [`ConversationWindow::with_records_per_turn`].
///
/// The first two boundaries count rounds, and rounds are not a cost: twenty
/// rounds is eighty records with three other people on stage and three hundred
/// and twenty with fifteen. Both windows are "twenty rounds" and one of them
/// costs four times as much to send. This is the boundary that counts the thing
/// that is actually paid for.
///
/// Ten records per turn is owner's number (2026-11-17: "最多 200 条消息，默认
/// 是轮数 10 倍"). It is derived from the configured window rather than fixed at
/// two hundred so that the two numbers cannot disagree: raising the window to
/// forty rounds raises the message ceiling to four hundred, which is what
/// somebody who raised it meant. At the default window of twenty it is exactly
/// the two hundred he asked for.
///
/// Owner, same day: "默认是倍数而不是写死的 200，当然你完全应该开放给用户修改".
/// So it is a constant here and a setting in `dio_app::config` — the default this
/// module ships, not the value a session necessarily runs with.
pub const RECORDS_PER_WINDOW_TURN: usize = 10;

/// The number of that character's own turns the window may keep.
///
/// `base` is the configured window. `silent_rounds` is how many user rounds
/// have passed since the character last spoke. The result never drops below
/// one: a window of zero would mean "this character gets no history at all",
/// which is a different feature (and a different setting) than a penalty.
///
/// This is the **budget**, not the boundary. It says how many of its own lines
/// the character may keep; where that reaches back to is decided by
/// [`observer_window_start`], which caps the reach in rounds as well — a budget
/// of one turn, spent four hundred rounds ago, used to mean "read four hundred
/// rounds".
#[must_use]
pub fn effective_turns(base: usize, silent_rounds: usize) -> usize {
    if base == 0 {
        return 0;
    }
    let penalty = silent_rounds / SILENCE_ROUNDS_PER_TURN;
    base.saturating_sub(penalty).max(1)
}

/// Where one observer's window starts, as an index into `current`.
///
/// `current` must already have superseded turns removed and be oldest-first.
/// Returns `current.len()` for an empty window, which only happens when the
/// configured base is zero.
///
/// # Three boundaries, and the latest one wins
///
/// The window is the tightest of:
///
/// 1. **the turn budget** — back to the user round holding this character's
///    `keep`-th-from-last line;
/// 2. **the round cap** — back `max(keep, MIN_WINDOW_ROUNDS)` user rounds;
/// 3. **the message cap** — back `base × records_per_turn` records.
///
/// None alone is enough, and each on its own fails a case the others catch.
///
/// The budget alone is not a bound on *span*. A character that has not spoken
/// for four hundred rounds still has a budget, and spending it reaches back to
/// where it last spoke — so the window would carry four hundred rounds of other
/// people's conversation for a character that has been furniture for most of
/// the story. Worse, the smaller the budget the further back it reaches, so the
/// penalty pointed the wrong way: the longer the silence, the more context.
///
/// The first two both count *rounds*, and a round is not a unit of cost: twenty
/// rounds is eighty records with three other people on stage and three hundred
/// and twenty with fifteen. Both of those windows are "twenty rounds" and one of
/// them is four times the prompt. The message cap is the one that counts what is
/// actually sent.
///
/// And the message cap alone is not a bound on *coherence*: two hundred records
/// can start halfway through a reply, which is why the boundary is pushed
/// forward to the next user message rather than taken where the arithmetic lands.
///
/// # Why the floor is ten rounds and not one
///
/// The round cap has to bottom out somewhere, or a character silent for four
/// hundred rounds gets a single round and answers about nothing.
fn observer_window_start(
    current: &[&TurnRecord],
    observer: &CharacterId,
    base: usize,
    records_per_turn: usize,
) -> usize {
    let keep = effective_turns(base, silent_rounds_after_last_turn(current, observer));
    if keep == 0 {
        return current.len();
    }
    let by_rounds = rounds_back_start(current, keep.max(MIN_WINDOW_ROUNDS));
    let by_records = records_cap_start(current, base.saturating_mul(records_per_turn));
    let ceiling = by_rounds.max(by_records);
    let mine: Vec<usize> = current
        .iter()
        .enumerate()
        .filter(|(_, t)| &t.speaker == observer)
        .map(|(i, _)| i)
        .collect();
    // Fewer of this character's own turns than the budget: the turn rule has
    // nothing to cut, so the round and message caps are the only things that can
    // shorten the window — and for a character that has just arrived they
    // usually will not, because there is less history than either allows.
    if mine.len() <= keep {
        return ceiling;
    }
    // The anchor is the `keep`-th turn **from the end**, i.e. the boundary is
    // inclusive: at exactly `keep` turns nothing is dropped, at `keep + 1` the
    // oldest one goes.
    let anchor = mine[mine.len() - keep];
    round_start(current, anchor).max(ceiling)
}

/// The index the message cap allows, moved forward to a user message.
///
/// Straight arithmetic gives `len - cap`, which lands wherever it lands — often
/// on the third line of a reply whose question was cut off. Cutting there is
/// cheaper and worse: the model completes a sentence it never saw the start of.
/// The boundary is therefore pushed **forward** to the next user message, which
/// can only shorten the window further and so cannot break the cap.
///
/// A slice with no user message at or after the boundary keeps the raw index.
/// That cannot happen in a real session — rounds are opened by user messages, so
/// a run that long would need twenty-five consecutive rounds without one — and
/// preferring the cap to the invariant is the right way to be wrong: an
/// over-long prompt is a cost, a dangling reply is a wrong answer.
fn records_cap_start(current: &[&TurnRecord], cap: usize) -> usize {
    if current.len() <= cap {
        return 0;
    }
    let raw = current.len() - cap;
    current[raw..]
        .iter()
        .position(|t| t.is_from_user())
        .map_or(raw, |off| raw + off)
}

/// The index of the user message that opened the `rounds`-th-from-last round.
///
/// One round is one user message plus every reply it drew, so counting rounds is
/// counting user messages. Fewer rounds than asked for means the history starts
/// later than the cap, and the whole of it is inside.
fn rounds_back_start(current: &[&TurnRecord], rounds: usize) -> usize {
    let opens: Vec<usize> = current
        .iter()
        .enumerate()
        .filter(|(_, t)| t.is_from_user())
        .map(|(i, _)| i)
        .collect();
    match opens.len().checked_sub(rounds) {
        Some(at) => opens[at],
        None => 0,
    }
}

/// How many user rounds have passed since the observer last spoke.
///
/// **Read from `user_round`, not by counting rows.** Counting `is_from_user()`
/// answers the same question only while the slice reaches back to the
/// observer's last line. The slice has a span ceiling
/// ([`ConversationWindow::fetch_span`]) and is capped at
/// [`MAX_FETCH_SPAN`]; once it truncates, the rows in hand are fewer than the
/// rounds that actually passed, and the count comes out **small** — which is
/// the wrong direction for a penalty. A character silent for a hundred rounds
/// would read as silent for twenty and keep a window it did not earn.
///
/// The frozen column cannot truncate: it is the round number the store wrote
/// when the line went in. `end_round − last_own_round` is the same answer as
/// counting rows when everything is present, and the right answer when it is
/// not.
fn silent_rounds_after_last_turn(current: &[&TurnRecord], observer: &CharacterId) -> usize {
    let end_round = current.iter().map(|t| t.user_round).max().unwrap_or(0);
    if end_round == 0 {
        // No round numbers on these rows: either a cold start with no user
        // line yet, or rows written before v32. Both fall back to counting,
        // which is what this function always did.
        let user_rounds = current.iter().filter(|t| t.is_from_user()).count();
        return match current.iter().rposition(|t| &t.speaker == observer) {
            Some(last) => current[last + 1..]
                .iter()
                .filter(|t| t.is_from_user())
                .count(),
            None => user_rounds,
        };
    }
    let silent = match current.iter().rposition(|t| &t.speaker == observer) {
        Some(last) => end_round.saturating_sub(current[last].user_round),
        // The observer has not spoken inside the slice. Its last line is
        // somewhere before it, so the true gap is larger than what is on
        // hand; `end_round` is the honest lower bound and it errs toward the
        // penalty rather than away from it.
        None => end_round,
    };
    // A round number beyond `usize` — nine quintillion user turns — is not a
    // case to design for; saturating keeps the arithmetic total rather than
    // wrapping into a small window.
    usize::try_from(silent).unwrap_or(usize::MAX)
}

/// The index of the user message that opened the round containing `index`.
///
/// Walks back because the anchor may be any turn in a round — a character that
/// speaks twice will land the anchor on its second line, and cutting there
/// would hand the model a reply with no question in front of it.
fn round_start(current: &[&TurnRecord], index: usize) -> usize {
    let mut i = index;
    while i > 0 {
        if current[i].is_from_user() {
            return i;
        }
        i -= 1;
    }
    0
}

/// The result of windowing: what reaches the prompt, and whether anything did
/// not.
///
/// `more_before` is kept as a separate field rather than folded into the turn
/// list because it is **not** prompt content. Rendering an "earlier history was
/// omitted" line into the conversation would put engine bookkeeping inside the
/// fiction, which is exactly the layer confusion the Scope model exists to
/// prevent. It is here for the caller to observe, log, or use as the trigger for
/// a later summarisation stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowedHistory {
    /// The kept turns, oldest first, verbatim.
    pub turns: Vec<ConversationTurn>,
    /// Whether older turns existed beyond what the window kept.
    ///
    /// Only as truthful as the fetch: see
    /// [`ConversationWindow::fetch_limit`].
    pub more_before: bool,
    /// The seq of the first turn in the window (the oldest kept turn).
    ///
    /// `None` when the window is empty. This is the boundary for
    /// [`super::older_turns_for_summary`]: turns with seq < first_seq
    /// are the ones the window dropped.
    pub first_seq: Option<u64>,
    /// A summary of the turns that fell before the window, if any.
    ///
    /// This is the "rolling summary" — a compressed representation of the
    /// conversation the window dropped. It is placed in `conversation_cue`
    /// so the roleplay model can see the shape of the conversation it is
    /// walking into. `None` when `more_before` is false.
    pub summary: Option<String>,
}

impl WindowedHistory {
    /// Whether the window kept nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }

    /// How many turns the window kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.turns.len()
    }

    /// The value to place in `ConversationScope::recent_context`.
    ///
    /// Empty history yields `None`, not `Some(vec![])`: an absent slot is how
    /// this codebase says "there is nothing here" (JI-8), and the Composer
    /// already treats an empty turn list as contributing no nodes. Returning
    /// `Some` of an empty vector would encode the same fact twice and invite the
    /// two encodings to disagree.
    #[must_use]
    pub fn recent_context(&self) -> Option<Annotated<Vec<ConversationTurn>>> {
        if self.turns.is_empty() {
            return None;
        }
        Some(Annotated::new(
            self.turns.clone(),
            RECENT_CONTEXT_PRIORITY,
            RECENT_CONTEXT_COMPRESSIBILITY,
        ))
    }
}

/// Read one session's history through `window`.
///
/// The only reason this exists rather than leaving callers to pair a store read
/// with [`ConversationWindow::apply`] themselves: the `limit` handed to the
/// store must be [`ConversationWindow::fetch_limit`] and nothing else. A caller
/// free to pass its own number would be making a second, independent truncation
/// decision — precisely what A2 §2 forbids by naming one truncation point — and
/// a limit chosen even one row too small would make `more_before` quietly lie.
/// Deriving it here means the store executes a bound rather than setting a
/// policy.
///
/// Works against any [`TranscriptStore`], so the in-memory oracle and the
/// persistent store window identically.
///
/// This function does NOT generate the rolling summary — that requires a
/// model call and is the caller's responsibility. Use [`WindowedHistory::summary`]
/// to attach one before passing to [`super::composer`].
pub fn windowed_history<S>(
    store: &S,
    session: &SessionId,
    window: ConversationWindow,
) -> TranscriptResult<WindowedHistory>
where
    S: TranscriptStore + ?Sized,
{
    // Over-fetched by `SUPERSEDED_SLACK`, not by `fetch_limit`.
    //
    // `fetch_limit`'s single extra row is the probe that distinguishes "window
    // full" from "window overflowing", and that distinction is the function's
    // whole contract — folding slack into it made every window look overflowing
    // and told the compressor history had been dropped when none had.
    //
    // The slack is for the filter in `apply`: a `/retry` or `/edit` replaces a
    // turn, that turn does not reach the prompt, and without reading further
    // back the window would quietly come up short. Reading more rows is free;
    // misreporting truncation is not.
    let fetched = store.recent_turns(session, window.fetch_limit() + SUPERSEDED_SLACK)?;
    // `apply` decides `more_before` on its own, and it decides it correctly:
    // it counts the turns that survived filtering, so the slack rows — which
    // are reads, not history — are already excluded. Nothing is discounted
    // afterwards.
    //
    // An earlier version overrode the flag with `fetched.len() >
    // fetch_limit()`, on the theory that the slack had to be taken back off.
    // It has not, and `fetch_limit()` is *already* `max_turns + 1` — the probe
    // row. So the override read exactly one row too many and inverted the
    // answer for a single case: a store holding `max_turns + 1` turns reported
    // no truncation while dropping one. That store is the common one. It is the
    // same shape as turning a threshold into `>` where the question was `>=`.
    Ok(window.apply(&fetched))
}

/// Fetch turns that fell before the window for summarization.
///
/// Returns the oldest turns (up to `limit`) that the window dropped, in
/// speaking order. These are passed to [`crate::llm::WriteModel::summarize`]
/// to generate the rolling summary.
pub fn older_turns_for_summary<S>(
    store: &S,
    session: &SessionId,
    before_seq: u64,
    limit: usize,
) -> TranscriptResult<Vec<TurnRecord>>
where
    S: TranscriptStore + ?Sized,
{
    store.turns_before(session, before_seq, limit)
}

/// The turns before the window that `character` could actually hear.
///
/// The window itself is filtered by scene before it is cut (see
/// `ChatEngine`), but the rows *outside* the window used to be handed to the
/// summariser raw. The summary lands in the conversation cue, which the model
/// reads as something it knows — so an unfiltered summary puts lines it never
/// heard back into the prompt, through the one door nobody watches. The two
/// failures point opposite ways and both are silent: filtering the window too
/// aggressively makes it forget, summarising too loosely makes it confabulate.
///
/// Same trail, same rule, both sides of the window boundary. A window that
/// judged by one rule and a summary that judged by another would answer
/// 「窗口里的他不记得，窗口外的他记得」.
///
/// An empty result is a real answer: nothing older was heard, so there is
/// nothing to summarise and the caller should not spend a model call.
pub fn audible_turns_before<S>(
    store: &S,
    session: &SessionId,
    character: &crate::session::CharacterId,
    before_seq: u64,
    limit: usize,
    trail: &crate::memory::SceneTrail,
) -> TranscriptResult<Vec<TurnRecord>>
where
    S: TranscriptStore + ?Sized,
{
    let older = older_turns_for_summary(store, session, before_seq, limit)?;
    Ok(crate::memory::visible_turns(character, &older, trail)
        .into_iter()
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::SourceType;
    use crate::scope::TurnSpeaker;
    use crate::session::{CharacterId, SessionId};
    use crate::transcript::{InMemoryTranscript, NewTurn, TurnId};

    fn record(seq: u64, from_user: bool, body: &str) -> TurnRecord {
        let speaker = if from_user {
            CharacterId::new("user_00000001")
        } else {
            CharacterId::new("char_00000002")
        };
        TurnRecord {
            id: TurnId::new(format!("turn_{seq:08}")),
            session: SessionId::new("s1"),
            speaker,
            kind: if from_user {
                SourceType::UserMessage
            } else {
                SourceType::CharacterMessage
            },
            body: body.to_string(),
            attempt: None,
            seq,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: vec![],
            // The window never reads the three frozen coordinates: perspective
            // filtering runs before `apply_for_observer`, and the store is the
            // only thing that can write them. Zero here is "not a record the
            // store made", which is what these fixtures are.
            scene_id: String::new(),
            user_round: 0,
            actor_round: 0,
        }
    }

    /// `n` turns, oldest first, alternating speakers starting with the user.
    fn history(n: u64) -> Vec<TurnRecord> {
        (0..n)
            .map(|i| record(i, i % 2 == 0, &format!("t{i}")))
            .collect()
    }

    const USER: &str = "user_00000001";
    const A: &str = "char_00000002";
    const B: &str = "char_00000003";

    /// A transcript written as a list of speakers, `seq` assigned in order.
    ///
    /// A script rather than a loop, because the shape of the scene *is* the
    /// thing under test: two rounds where A speaks twice, three of B alone, and
    /// forty rounds of silence are all easier to read off a list than to infer
    /// from nested counters. `user_` prefix decides the kind, exactly as
    /// [`CharacterId::is_user`] does in production.
    fn script(steps: &[&str]) -> Vec<TurnRecord> {
        // The two round columns are filled the way the store fills them: a
        // running count, including the line being written. Leaving them at zero
        // would send every silence test down the pre-v32 fallback and leave the
        // branch that actually ships untested.
        let mut user_round = 0u64;
        let mut actor_round: std::collections::HashMap<String, u64> =
            std::collections::HashMap::new();
        steps
            .iter()
            .enumerate()
            .map(|(i, speaker)| {
                let seq = i as u64;
                let speaker = CharacterId::new(*speaker);
                let from_user = speaker.is_user();
                if from_user {
                    user_round += 1;
                }
                let own = actor_round.entry(speaker.as_str().to_string()).or_insert(0);
                *own += 1;
                TurnRecord {
                    id: TurnId::new(format!("turn_{seq:08}")),
                    session: SessionId::new("s1"),
                    speaker,
                    kind: if from_user {
                        SourceType::UserMessage
                    } else {
                        SourceType::CharacterMessage
                    },
                    body: format!("s{seq}"),
                    attempt: None,
                    seq,
                    created_at: None,
                    superseded_by: String::new(),
                    tool_calls: vec![],
                    scene_id: String::new(),
                    user_round,
                    actor_round: *own,
                }
            })
            .collect()
    }

    /// `rounds` user rounds in which only `speaker` gets a line.
    fn solo_rounds(rounds: usize, speaker: &str) -> Vec<&str> {
        (0..rounds).flat_map(|_| [USER, speaker]).collect()
    }

    /// Character ids that exist only to fill a round.
    ///
    /// Written as numbers rather than listed, because the tests that need them
    /// are about *counts* — fourteen extra voices — and a literal array of
    /// fourteen ids would make the count something the reader has to recount.
    fn filler(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("char_{:08}", 20 + i)).collect()
    }

    /// `rounds` rounds of the user, A, and every voice in `cast`, in order.
    ///
    /// The scene that makes records-per-round a variable: with `cast` empty it is
    /// a solo scene, with fourteen it is sixteen records a round and the message
    /// cap is the only boundary that has anything to say.
    fn chorus(rounds: usize, cast: &[String]) -> Vec<TurnRecord> {
        let mut steps: Vec<String> = Vec::new();
        for _ in 0..rounds {
            steps.push(USER.to_owned());
            steps.push(A.to_owned());
            steps.extend_from_slice(cast);
        }
        let refs: Vec<&str> = steps.iter().map(String::as_str).collect();
        script(&refs)
    }

    fn observer(id: &str) -> CharacterId {
        CharacterId::new(id)
    }

    #[test]
    fn the_window_counts_the_observers_own_turns_not_records() {
        // Twenty-one rounds with one character on stage. `apply` would keep the
        // newest twenty *records* — ten rounds — and the character would watch
        // its own memory halve the moment a second character walked in. The
        // observer window keeps twenty of A's lines, which here is twenty rounds
        // minus one: 40 records, because the dropped round takes the user
        // message with it.
        let records = script(&solo_rounds(21, A));
        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));

        assert_eq!(
            seen.first_seq,
            Some(2),
            "drops the first whole round, not the first line"
        );
        assert!(seen.more_before);
        assert_eq!(seen.len(), 40, "20 of A's lines + the 20 questions");
    }

    #[test]
    fn a_character_that_has_spoken_exactly_the_window_is_not_truncated() {
        // The boundary is inclusive on purpose. If "at the window" and "past the
        // window" were the same case, the window would really be nineteen and
        // nobody would notice until a scene needed the twentieth.
        let records = script(&solo_rounds(20, A));
        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));

        assert_eq!(seen.first_seq, Some(0));
        assert!(!seen.more_before, "twenty lines is full, not overflowing");
        assert_eq!(seen.len(), 40);
    }

    #[test]
    fn two_characters_read_the_same_records_differently() {
        // Twenty rounds of `user, A, A, B`: both characters are present the whole
        // time, so the only thing that separates their windows is how much they
        // said. A spoke forty times and has a budget of twenty, which is ten
        // rounds; B spoke twenty times and fits inside the round cap, so it keeps
        // all twenty rounds. `apply` hands both the same twenty records — five
        // rounds — which is the bug this method exists to not have.
        let mut steps = Vec::new();
        for _ in 0..20 {
            steps.extend([USER, A, A, B]);
        }
        let records = script(&steps);
        let own = |history: &WindowedHistory, who: &str| {
            history
                .turns
                .iter()
                .filter(|t| t.speaker == TurnSpeaker::Character { id: observer(who) })
                .count()
        };

        let a = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        let b = ConversationWindow::new(20).apply_for_observer(&records, &observer(B));
        let by_records = ConversationWindow::new(20).apply(&records);

        assert_eq!(a.first_seq, Some(40), "A drops its first ten rounds");
        assert_eq!(a.len(), 40, "ten rounds of four records");
        assert_eq!(own(&a, A), 20, "and keeps exactly its budget");
        assert_eq!(
            b.first_seq,
            Some(0),
            "B fits in twenty rounds; nothing to drop"
        );
        assert_eq!(b.len(), 80);
        assert_eq!(own(&b, B), 20);
        assert!(a.len() < b.len(), "one window, two honest answers");
        assert_eq!(
            by_records.len(),
            20,
            "the record window cannot tell them apart"
        );
    }

    #[test]
    fn four_hundred_rounds_of_silence_gets_ten_rounds_not_four_hundred() {
        // owner, 2026-11-17: "380 轮没有说过话，按算法，他也获得了这 380 轮的上下文".
        // Exactly right, and the penalty made it worse: a budget of one turn
        // spent four hundred rounds ago reaches back four hundred rounds, because
        // the boundary is a round. The window is now capped in rounds, and the cap
        // bottoms out at `MIN_WINDOW_ROUNDS`.
        let mut steps = solo_rounds(20, A);
        steps.extend(solo_rounds(400, B));
        let records = script(&steps);

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));

        assert_eq!(
            seen.first_seq,
            Some(820),
            "the last ten rounds, not the last four hundred"
        );
        assert_eq!(seen.len(), 20, "ten rounds, two records each");
        let own = seen
            .turns
            .iter()
            .filter(|t| t.speaker == TurnSpeaker::Character { id: observer(A) })
            .count();
        assert_eq!(
            own, 0,
            "it sees the scene it is standing in and none of its own lines — \
             which is what being absent for four hundred rounds means"
        );
    }

    #[test]
    fn the_round_cap_never_expands_a_talkative_window() {
        // The cap is a ceiling, not a quota: four lines per round already fit in
        // five rounds, and handing that character twenty rounds would give it
        // eighty of its own lines against a budget of twenty.
        let mut steps = Vec::new();
        for _ in 0..10 {
            steps.extend([USER, A, A, A, A]);
        }
        let records = script(&steps);

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        let own = seen
            .turns
            .iter()
            .filter(|t| t.speaker == TurnSpeaker::Character { id: observer(A) })
            .count();

        assert_eq!(seen.first_seq, Some(25), "five rounds back, not ten");
        assert_eq!(seen.len(), 25);
        assert_eq!(own, 20, "the budget, not the cap");
    }

    #[test]
    fn a_character_that_has_never_spoken_is_capped_in_rounds_not_given_the_story() {
        // A newcomer has no anchor, so the turn budget has nothing to shave —
        // but "nothing to shave" is not "everything that exists". Forty rounds of
        // other people talking is not this character's context; what it was
        // actually present for is `arrived_at_seq`'s business, and the cap is
        // this module's. Neither one may be replaced by "the whole table".
        let records = script(&solo_rounds(40, B));
        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));

        assert_eq!(
            seen.first_seq,
            Some(44),
            "eighteen rounds: the budget after forty rounds of silence"
        );
        assert_eq!(seen.len(), 36);
        assert!(seen.more_before, "and it says the rest exists");
    }

    #[test]
    fn the_fetch_span_covers_the_message_cap_not_just_the_cast() {
        // `fetch_limit` is enough for `apply` and a fifth of enough here. The
        // span is per kept turn per voice — floored at the message cap, because
        // reading fewer rows than the cap allows would truncate the window
        // before the cap it is meant to enforce ever applied. Above ten voices a
        // round the cast takes over again, which is the only place it still
        // matters.
        assert_eq!(
            ConversationWindow::new(20).fetch_span(1),
            209,
            "20 × 10 records + probe + slack"
        );
        assert_eq!(
            ConversationWindow::new(20).fetch_span(4),
            209,
            "ten dominates"
        );
        assert_eq!(
            ConversationWindow::new(20).fetch_span(15),
            309,
            "fifteen voices a round outgrow the message cap"
        );
        assert_eq!(ConversationWindow::new(0).fetch_span(4), 9, "still probes");
        assert_eq!(
            ConversationWindow::new(1000).fetch_span(100),
            MAX_FETCH_SPAN,
            "an absurd cast must not turn one reply into a full scan"
        );
        assert!(
            ConversationWindow::new(20).fetch_span(4) > ConversationWindow::new(20).fetch_limit(),
            "the point: an observer window needs far more rows than a record window"
        );
    }

    #[test]
    fn two_hundred_messages_is_the_ceiling_whatever_the_cast() {
        // Twenty rounds of sixteen voices: 320 records. Both round boundaries say
        // "all twenty rounds" and that is 320 records of prompt — the cap is the
        // only rule that notices. It cuts at 200 and then backs up to the next
        // user message, because a window that opens on the second half of a reply
        // is cheaper and worse.
        let records = chorus(20, &filler(14));
        assert_eq!(records.len(), 320);

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));

        assert_eq!(
            seen.len(),
            192,
            "≤ 200 records, and a whole number of rounds"
        );
        assert_eq!(seen.first_seq, Some(128), "backed up to round eight");
        assert_eq!(
            seen.turns[0].speaker,
            TurnSpeaker::User {
                id: CharacterId::new(USER)
            },
            "the cap may cut, but not mid-reply"
        );
    }

    #[test]
    fn the_message_cap_scales_with_the_window() {
        // The cap is derived, not fixed: `base × 10`. Raising the window to forty
        // rounds raises the ceiling to four hundred records, which is what
        // somebody raising it meant. Here the same twenty-five rounds are read
        // twice at two window sizes, and each run stops inside its own ceiling.
        let records = chorus(25, &filler(9));
        assert_eq!(records.len(), 275);

        let wide = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        let narrow = ConversationWindow::new(10).apply_for_observer(&records, &observer(A));

        assert_eq!(wide.len(), 198, "≤ 200, opened on round seven");
        assert_eq!(wide.first_seq, Some(77));
        assert_eq!(narrow.len(), 99, "≤ 100, opened on round sixteen");
        assert_eq!(narrow.first_seq, Some(176));
        assert!(
            narrow.len() < wide.len(),
            "a smaller window must not send a bigger prompt"
        );
    }

    #[test]
    fn a_configured_multiplier_moves_the_message_ceiling() {
        // The multiplier is a setting, not this module's opinion: `dio_app`
        // reads it from `Settings` and hands it over through the builder. Four
        // records per turn on the same scene cuts at eighty instead of two
        // hundred, which is the whole point of exposing it — the person paying
        // for the prompt decides how much text a turn is worth.
        let records = chorus(25, &filler(9));

        let tight = ConversationWindow::new(20)
            .with_records_per_turn(4)
            .apply_for_observer(&records, &observer(A));

        assert_eq!(tight.len(), 77, "≤ 80 records, opened on round eighteen");
        assert!(tight.len() <= 20 * 4);
        assert_eq!(ConversationWindow::new(20).records_per_turn(), 10);
    }

    #[test]
    fn a_zero_multiplier_is_clamped_rather_than_emptying_the_window() {
        // Zero would multiply the window to nothing while the configured window
        // still reads twenty — a mistyped box, not a request. `dio_app` treats it
        // as unset; this is the second guard, for callers that build a window
        // without going through `Settings` at all.
        let window = ConversationWindow::new(20).with_records_per_turn(0);
        assert_eq!(window.records_per_turn(), 1);

        let records = script(&solo_rounds(3, A));
        let seen = window.apply_for_observer(&records, &observer(A));
        assert!(
            !seen.is_empty(),
            "one record per turn still leaves a window"
        );
    }

    #[test]
    fn a_cast_of_four_exhausts_the_record_bound_and_the_span_covers_it() {
        // The failure the span exists to prevent, measured. Four voices take a
        // slot per round, so a twenty-record window is five rounds and five of
        // A's twenty lines: the character would be handed a fifth of the memory
        // it was configured with, and nothing would say so.
        const C: &str = "char_00000004";
        let mut steps = Vec::new();
        for _ in 0..21 {
            steps.extend([USER, A, B, C]);
        }
        let records = script(&steps);
        assert_eq!(records.len(), 84);
        let window = ConversationWindow::new(20);
        let own = |history: &WindowedHistory| {
            history
                .turns
                .iter()
                .filter(|t| t.speaker == TurnSpeaker::Character { id: observer(A) })
                .count()
        };

        let short = window.apply(&records[records.len() - (window.fetch_limit() + 8)..]);
        assert_eq!(
            own(&short),
            5,
            "twenty kept records of a four-voice scene is five of A's lines"
        );

        let seen = window.apply_for_observer(&records, &observer(A));
        assert_eq!(own(&seen), 20, "the span reaches all twenty");
        assert_eq!(seen.len(), 80, "twenty rounds, whole");
        assert_eq!(seen.first_seq, Some(4), "and it opens on a user message");
        assert!(
            window.fetch_span(4) >= records.len(),
            "the span has to be big enough to hold the scene it was sized for"
        );
    }

    #[test]
    fn silence_shaves_one_turn_per_twenty_rounds() {
        // owner's formula: `window = 20 - (silence // 20)`. Sixty to
        // seventy-nine rounds of silence cost three turns, so the character
        // remembers seventeen — still in the scene, no longer paid for as if it
        // were still on stage.
        assert_eq!(effective_turns(20, 0), 20);
        assert_eq!(effective_turns(20, 19), 20, "not yet a full twenty");
        assert_eq!(effective_turns(20, 20), 19);
        assert_eq!(effective_turns(20, 60), 17);
        assert_eq!(effective_turns(20, 79), 17);
        assert_eq!(effective_turns(20, 80), 16);
    }

    #[test]
    fn a_long_silence_never_takes_the_window_to_zero() {
        // Zero means "no history at all" and is a deliberate setting, not
        // something a penalty can reach by accident. A character gone for ten
        // thousand rounds still gets the last round it can see.
        assert_eq!(effective_turns(20, 10_000), 1);
        assert_eq!(effective_turns(1, 10_000), 1);
        // And zero stays zero: the switch is not a value the formula may lift.
        assert_eq!(effective_turns(0, 10_000), 0);
    }

    #[test]
    fn silence_shortens_the_window_in_rounds_not_just_in_lines() {
        // The formula on its own proves nothing; this drives it through the
        // window. Twenty rounds with A, then sixty without it: the budget drops
        // to 17, and because the budget is spent in rounds the window is
        // seventeen rounds — *fewer* records than the character had when it was
        // speaking every round, which is the penalty actually landing.
        let mut steps = solo_rounds(20, A);
        steps.extend(solo_rounds(60, B));
        let records = script(&steps);

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        let unpenalised = ConversationWindow::new(20)
            .apply_for_observer(&script(&solo_rounds(20, A)), &observer(A));

        assert_eq!(
            seen.first_seq,
            Some(126),
            "80 - 17 rounds, two records each"
        );
        assert_eq!(seen.len(), 34);
        assert!(
            seen.len() < unpenalised.len(),
            "silence costs: 34 records against the 40 it would have had"
        );
        assert!(seen.more_before);
    }

    #[test]
    fn a_truncated_slice_still_counts_the_rounds_that_passed() {
        // 只读到最近 21 个用户回合，观察者在这段里一句话没说 —— 它上一句在
        // 切片之外。数行数只能数到 21；冻结的轮号说这一段结束在第 121 轮，
        // 于是静默 121 轮、惩罚按 6 折。少算的那部分是惩罚的分子，少算就等于
        // 把窗口还给了已经不在场的角色。
        let mut records = script(&solo_rounds(21, B));
        for record in records.iter_mut() {
            if record.user_round > 0 {
                record.user_round += 100;
            }
        }

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        assert_eq!(
            seen.turns.len(),
            28,
            "twenty minus 121//20 keeps fourteen rounds"
        );
        assert_eq!(seen.first_seq, Some(14), "and it opens on a user message");
        assert!(seen.more_before);
    }

    #[test]
    fn with_the_last_line_in_view_rounds_and_rows_agree() {
        // A speaks for three rounds, then B keeps the floor for forty. The
        // column and the row count are the same answer here — which is what
        // makes the truncation case above a difference in the *data*, not in
        // the rule.
        let mut steps = solo_rounds(3, A);
        steps.extend(solo_rounds(40, B));
        let records = script(&steps);

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        assert_eq!(
            seen.turns.len(),
            36,
            "forty rounds of silence cost two turns"
        );
    }

    #[test]
    fn the_kept_window_always_opens_on_a_user_message() {
        // An anchor can land on any of a character's lines — a character that
        // speaks twice in a round lands on its second — and cutting there hands
        // the model a reply whose question was never shown. The window is pulled
        // back to the user message that opened the round, whatever the anchor.
        let shapes: [&[&str]; 4] = [
            // A speaks twice per round
            &[
                USER, A, A, USER, A, A, USER, A, A, USER, A, A, USER, A, A, USER, A, A,
            ],
            // two characters alternating
            &[
                USER, A, USER, B, USER, A, USER, B, USER, A, USER, B, USER, A,
            ],
            // the user sends two in a row
            &[USER, USER, A, USER, USER, A, USER, USER, A, USER, USER, A],
            // a round where nobody but the user spoke at all
            &[USER, A, USER, USER, USER, A, USER, USER, A, USER, A],
        ];

        for steps in shapes {
            let records = script(steps);
            for keep in [1usize, 2, 3] {
                let seen = ConversationWindow::new(keep).apply_for_observer(&records, &observer(A));
                if seen.is_empty() {
                    continue;
                }
                assert_eq!(
                    seen.turns[0].speaker,
                    TurnSpeaker::User {
                        id: CharacterId::new(USER)
                    },
                    "window {keep} over {steps:?} opened on {:?}",
                    seen.turns[0].speaker
                );
            }
        }
    }

    #[test]
    fn a_replaced_line_is_not_counted_as_one_of_the_observers_turns() {
        // `/retry` leaves the original row behind and it never reaches the
        // model, so it must not spend a unit of the window either. Counting it
        // would mean a character that retried twenty times remembers less than
        // one that never did — for a reason invisible in the prompt.
        //
        // Fifteen rounds of two lines each, with the newest line replaced: the
        // budget of twenty buys eleven rounds (it is spent by live lines only),
        // and the boundary is pulled back to the round that opened the eleventh.
        // Counting the dead line would move the boundary one round later, which
        // is what the start index below pins down.
        let mut records = script(&{
            let mut steps = Vec::new();
            for _ in 0..15 {
                steps.extend([USER, A, A]);
            }
            steps
        });
        let dead = records.len() - 1;
        records[dead].superseded_by = "turn_99999999".to_owned();

        let seen = ConversationWindow::new(20).apply_for_observer(&records, &observer(A));
        let own = seen
            .turns
            .iter()
            .filter(|t| t.speaker == TurnSpeaker::Character { id: observer(A) })
            .count();

        assert_eq!(
            seen.first_seq,
            Some(12),
            "eleven rounds back — the dead line bought no round"
        );
        assert_eq!(own, 21, "20 live lines plus the half-round alignment gives");
        assert!(
            !seen.turns.iter().any(|t| t.text == format!("s{dead}")),
            "and the replaced row is not in the window at all"
        );
    }

    #[test]
    fn a_zero_window_keeps_nothing_for_any_observer() {
        let records = script(&solo_rounds(10, A));
        let seen = ConversationWindow::new(0).apply_for_observer(&records, &observer(A));

        assert!(seen.is_empty());
        assert!(
            seen.more_before,
            "a zero window drops, it does not start empty"
        );
        assert_eq!(seen.first_seq, None);
        assert_eq!(seen.recent_context(), None);
    }

    #[test]
    fn a_window_keeps_the_newest_turns_in_recorded_order() {
        let kept = ConversationWindow::new(3).apply(&history(10));

        assert_eq!(kept.len(), 3);
        let texts: Vec<&str> = kept.turns.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["t7", "t8", "t9"], "newest three, oldest first");
    }

    #[test]
    fn history_shorter_than_the_window_is_kept_whole_and_reports_no_loss() {
        let kept = ConversationWindow::new(10).apply(&history(3));

        assert_eq!(kept.len(), 3);
        assert!(!kept.more_before, "nothing was dropped");
    }

    #[test]
    fn exactly_filling_the_window_is_not_reported_as_truncation() {
        // The fetch returns exactly `max_turns` rows even though `fetch_limit`
        // asked for one more: that surplus row is what distinguishes "full" from
        // "overflowing", and its absence must not be read as overflow.
        let kept = ConversationWindow::new(3).apply(&history(3));

        assert_eq!(kept.len(), 3);
        assert!(!kept.more_before);
    }

    #[test]
    fn one_row_past_the_window_is_what_reveals_dropped_history() {
        let window = ConversationWindow::new(3);
        assert_eq!(window.fetch_limit(), 4);

        // What a store honouring `fetch_limit` hands back when more exists.
        let fetched = &history(10)[6..];
        assert_eq!(fetched.len(), 4);

        let kept = window.apply(fetched);
        assert_eq!(kept.len(), 3, "the extra row is a probe, not content");
        assert!(kept.more_before);
    }

    #[test]
    fn a_zero_window_keeps_nothing_but_still_notices_the_history() {
        let window = ConversationWindow::new(0);
        assert_eq!(window.fetch_limit(), 1, "still one probe row");

        let kept = window.apply(&history(1));
        assert!(kept.is_empty());
        assert!(
            kept.more_before,
            "a zero window drops, it does not start empty"
        );
    }

    #[test]
    fn an_empty_transcript_is_empty_not_truncated() {
        let kept = ConversationWindow::new(5).apply(&[]);

        assert!(kept.is_empty());
        assert!(!kept.more_before);
        assert_eq!(kept.recent_context(), None, "absent, not present-and-empty");
    }

    #[test]
    fn kept_turns_are_verbatim_and_keep_their_attribution() {
        let kept = ConversationWindow::new(2).apply(&history(2));

        assert_eq!(
            kept.turns[0].speaker,
            TurnSpeaker::User {
                id: CharacterId::new("user_00000001"),
            }
        );
        assert_eq!(
            kept.turns[1].speaker,
            TurnSpeaker::Character {
                id: CharacterId::new("char_00000002"),
            }
        );
        assert_eq!(kept.turns[0].text, "t0", "no prefix, no rewrite");
    }

    fn stocked(n: u64) -> InMemoryTranscript {
        let mut store = InMemoryTranscript::new();
        for i in 0..n {
            let from_user = i % 2 == 0;
            let (speaker, kind) = if from_user {
                (CharacterId::new("user_00000001"), SourceType::UserMessage)
            } else {
                (
                    CharacterId::new("char_00000002"),
                    SourceType::CharacterMessage,
                )
            };
            let turn = NewTurn::new(SessionId::new("s1"), speaker, kind, format!("t{i}"))
                .expect("a non-blank body with a real kind is a valid turn");
            store.append_turn(turn).expect("append");
        }
        store
    }

    #[test]
    fn windowing_a_real_store_keeps_the_tail_of_a_long_session() {
        let store = stocked(50);
        let kept = windowed_history(&store, &SessionId::new("s1"), ConversationWindow::new(10))
            .expect("read");

        assert_eq!(kept.len(), 10);
        assert!(
            kept.more_before,
            "40 turns were left behind, and it says so"
        );
        let texts: Vec<&str> = kept.turns.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"t40"));
        assert_eq!(texts.last(), Some(&"t49"));
    }

    #[test]
    fn a_session_shorter_than_the_window_reports_no_loss_through_the_store() {
        let store = stocked(4);
        let kept = windowed_history(&store, &SessionId::new("s1"), ConversationWindow::new(10))
            .expect("read");

        assert_eq!(kept.len(), 4);
        assert!(!kept.more_before);
    }

    #[test]
    fn an_unknown_session_windows_to_nothing_rather_than_failing() {
        let store = stocked(4);
        let kept = windowed_history(&store, &SessionId::new("s2"), ConversationWindow::new(10))
            .expect("an empty session is not an error");

        assert!(kept.is_empty());
        assert!(!kept.more_before);
    }

    #[test]
    fn recent_context_carries_the_axes_the_static_table_expects() {
        let kept = ConversationWindow::new(2).apply(&history(2));
        let annotated = kept.recent_context().expect("history is not empty");

        assert_eq!(annotated.priority, Priority::Low);
        assert_eq!(annotated.compressibility, Compressibility::Compressible);
        assert_eq!(annotated.node.len(), 2);
    }

    #[test]
    fn a_replaced_turn_does_not_make_the_window_look_short() {
        // The reason the fetch over-reads at all.
        //
        // A `/retry` replaces its line and the replacement does not reach the
        // prompt. Read exactly `fetch_limit` rows and the window comes up short
        // by however many lines were replaced — and a character who remembers
        // nothing of the last exchange is a bug that only appears on sessions
        // where somebody edited a line.
        let window = ConversationWindow::new(4);
        let mut raw: Vec<TurnRecord> = (0..20)
            .map(|i| record(i, i % 2 == 0, &format!("line {}", i + 1)))
            .collect();
        // the newest three of the fetched rows were each replaced by something later
        for r in raw.iter_mut().skip(20 - 3) {
            r.superseded_by = "T-99".to_owned();
        }

        let take = window.fetch_limit() + SUPERSEDED_SLACK;
        let fetched = &raw[raw.len() - take..];
        let applied = window.apply(fetched);

        assert_eq!(
            applied.len(),
            4,
            "the window must still hold its full complement: {applied:?}"
        );
    }

    #[test]
    fn truncation_is_reported_for_every_offset_past_the_window() {
        // The case that was wrong, and it was wrong for exactly one row.
        //
        // An override read `fetched.len() > fetch_limit()`, and
        // `fetch_limit()` is `max_turns + 1` already — the probe. So the
        // override needed *two* spare rows before it agreed with `apply`, and a
        // store holding `max_turns + 1` turns — the ordinary store, one line
        // past full — was reported as complete while a turn was dropped.
        //
        // Why nothing caught it: every other truncation test hands `apply` a
        // slice of exactly `fetch_limit()` rows, so the code that reads from a
        // store was never exercised at this boundary. These drive the same
        // arithmetic `windowed_history` drives, from the fetched length.
        for max_turns in [0usize, 1, 4, 20] {
            let fetch_limit = ConversationWindow::new(max_turns).fetch_limit();
            for fetched in [fetch_limit, fetch_limit + 1, fetch_limit + 4] {
                let applied = ConversationWindow::new(max_turns).apply(&history(fetched as u64));
                let dropped = fetched.saturating_sub(max_turns);
                assert_eq!(
                    applied.more_before,
                    dropped > 0,
                    "window {max_turns} fetched {fetched}: keeps {} and drops \
                     {dropped}, but reported no truncation",
                    max_turns.min(fetched)
                );
            }
        }
    }

    #[test]
    fn the_fetch_reads_far_enough_back_to_fill_the_window_after_a_replacement() {
        // Why the slack exists, checked against the real number.
        //
        // Without it, a `/retry` near the tail costs the window a turn: the
        // replaced row is fetched, filtered, and the window comes up short on a
        // conversation long enough to have more behind it.
        let window = ConversationWindow::new(4);
        let mut rows: Vec<TurnRecord> = (0..30)
            .map(|i| record(i, i % 2 == 0, &format!("line {}", i + 1)))
            .collect();
        // three of the newest rows were replaced
        for r in rows.iter_mut().skip(27) {
            r.superseded_by = "T-99".to_owned();
        }

        let fetched_len = window.fetch_limit() + SUPERSEDED_SLACK;
        let applied = window.apply(&rows[rows.len() - fetched_len..]);

        assert!(
            fetched_len >= window.fetch_limit() + 3,
            "the slack has to cover the replacements or the window comes up short"
        );
        assert_eq!(
            applied.len(),
            4,
            "the window must still hold its full complement: {applied:?}"
        );
    }
}
