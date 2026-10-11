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
use crate::session::SessionId;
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

/// How many of the most recent turns reach the prompt.
///
/// A plain count, deliberately: this is the cheap, deterministic bound that
/// exists *before* any tokenizer does. It is not a token budget and does not
/// pretend to be one — two windows of the same size can carry very different
/// amounts of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConversationWindow {
    max_turns: usize,
}

impl ConversationWindow {
    /// A window keeping at most `max_turns` of the most recent turns.
    ///
    /// `0` is legal and means "no history at all". It is not an error case but a
    /// useful one: it is the control arm for measuring what the history is
    /// actually buying, and it is what a deliberately stateless session wants.
    #[must_use]
    pub const fn new(max_turns: usize) -> Self {
        Self { max_turns }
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
        }
    }

    /// `n` turns, oldest first, alternating speakers starting with the user.
    fn history(n: u64) -> Vec<TurnRecord> {
        (0..n)
            .map(|i| record(i, i % 2 == 0, &format!("t{i}")))
            .collect()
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
