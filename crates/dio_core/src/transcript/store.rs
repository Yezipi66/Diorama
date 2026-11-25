//! The append-and-read contract over recorded turns, plus a pure in-memory
//! implementation that the persistent store is held to by parity tests.
//!
//! # Why this is not `MemoryError`
//!
//! [`crate::memory::MemoryError`] enumerates memory-domain verdicts —
//! `UnknownProposal`, `InvalidRollbackTarget`, `NonForceWriteAuthority`. A
//! transcript can produce none of them, and a transcript failure is none of
//! them either. Borrowing that enum would force every transcript caller to
//! match on a dozen variants that can never occur, and would let a future
//! memory verdict silently become a transcript verdict.
//!
//! # The three reads, and why there are only three
//!
//! [`TranscriptStore::recent_turns`] answers *"what was just said"*,
//! [`TranscriptStore::turn`] resolves a provenance pointer back to its
//! utterance, and [`TranscriptStore::sessions`] answers *"which conversations
//! are there"* -- the question anything that resumes a conversation has to ask
//! before it can ask either of the others.
//!
//! `sessions` belongs here rather than in a layer above, because the
//! `turns` table is the **only** record that a session was ever spoken in.
//! There is nowhere else the question could be answered from without inventing
//! a second source of truth about which stories exist -- and a second source of
//! truth about that is a pointer file that can disagree with the log.
//!
//! Still no search, no windowing by token count, no summarisation: those
//! belong to a context manager, which is explicitly out of scope. The line was
//! never the number of methods -- it is that every read here is answerable from
//! the append-only log by identity or by recency, and that none of them looks
//! *inside* a body.

use std::collections::BTreeMap;

use super::turn::{NewTurn, TurnError, TurnId, TurnRecord};
use crate::memory::SourceType;
use crate::session::{CharacterId, SessionId};

/// Why a transcript operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptError {
    /// The submitted turn was structurally invalid; the inner error says how.
    Rejected(TurnError),
    /// A read referenced a turn id that does not exist.
    ///
    /// Distinct from "a turn with an empty body": a dangling provenance
    /// pointer is a broken link and must not read back as a blank utterance.
    UnknownTurn {
        /// The id that resolved to nothing.
        turn: TurnId,
    },
    /// A persistence-backend failure, reported honestly rather than masked as a
    /// domain verdict. The pure in-memory implementation never produces it.
    Backend(String),
}

impl From<TurnError> for TranscriptError {
    fn from(err: TurnError) -> Self {
        Self::Rejected(err)
    }
}

impl std::fmt::Display for TranscriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(err) => write!(f, "turn rejected: {err}"),
            Self::UnknownTurn { turn } => write!(f, "unknown turn: {}", turn.as_str()),
            Self::Backend(detail) => write!(f, "transcript backend error: {detail}"),
        }
    }
}

impl std::error::Error for TranscriptError {}

/// Result alias for transcript operations.
pub type TranscriptResult<T> = Result<T, TranscriptError>;

/// 一行 `sessions`：`(session_id, title, created_at_ms, last_user_message_at_ms,
/// last_reply_at_ms)`。别名只为让 trait 签名读得出来，不是新契约。
pub type SessionRow = (SessionId, String, i64, Option<i64>, Option<i64>);

/// Append-only storage for recorded turns.
///
/// Implementations must be **append-only**: no update, no delete. The immutable
/// transcript is what makes a memory's `source_excerpt` verifiable later.
pub trait TranscriptStore {
    /// Append one utterance and return the identity it was given.
    fn append_turn(&mut self, turn: NewTurn) -> TranscriptResult<TurnId>;

    /// The last user line nobody answered, if it is still the current one.
    ///
    /// `/retry` and `/edit` act on this and nothing else. One per session, and
    /// cleared the moment a character answers — so a command cannot reach back
    /// past a reply that already landed.
    fn unanswered_user_turn(&self, session: &SessionId) -> TranscriptResult<Option<TurnId>>;

    /// Record `turn_id` as the line nothing has answered yet.
    ///
    /// One per session. A second mark replaces the first, because a user who
    /// typed again after a failure is now looking at the new line.
    fn remember_unanswered_user_turn(
        &mut self,
        session: &SessionId,
        turn_id: &TurnId,
    ) -> TranscriptResult<()>;

    /// Point a turn at its replacement.
    ///
    /// The row is not rewritten: a transcript that can be edited is not
    /// evidence, and a memory's `source_excerpt` quotes the original. What
    /// changes is that the window stops showing it.
    ///
    /// Also clears the unanswered marker, since a superseded line is no longer
    /// the one the user is looking at.
    fn supersede_turn(&mut self, old: &TurnId, new: &TurnId) -> TranscriptResult<()>;

    /// Stop naming an unanswered line.
    ///
    /// Called when a character answers, and when the user says something else
    /// without editing anything: the marker names the line `/retry` and `/edit`
    /// would act on, and after a new utterance that is no longer what the user
    /// is thinking about.
    fn clear_unanswered_user_turn(&mut self, session: &SessionId) -> TranscriptResult<()>;

    /// Read one turn by id.
    ///
    /// This is how a stored provenance pointer is resolved back to what was
    /// actually said.
    fn turn(&self, id: &TurnId) -> TranscriptResult<TurnRecord>;

    /// The most recent `limit` turns of one session, **oldest first**.
    ///
    /// Chronological rather than newest-first because every consumer replays
    /// them in speaking order; returning them reversed would make each caller
    /// re-reverse and eventually one of them would forget.
    ///
    /// A `limit` of `0` yields an empty vector rather than everything.
    fn recent_turns(&self, session: &SessionId, limit: usize) -> TranscriptResult<Vec<TurnRecord>>;

    /// Read turns older than `before_seq`, **oldest first**, up to `limit`.
    ///
    /// This is the "rolling summary" read: it fetches the conversation that
    /// fell before the sliding window so it can be summarized. Returns turns
    /// with `seq < before_seq`, ordered oldest first.
    fn turns_before(
        &self,
        session: &SessionId,
        before_seq: u64,
        limit: usize,
    ) -> TranscriptResult<Vec<TurnRecord>>;

    /// Every session with at least one recorded turn, **most recently
    /// spoken in first**.
    ///
    /// The ordering is the useful half. `turns.seq` is unique across the
    /// whole store rather than per session -- the schema says in as many
    /// words that this is so ordering never has to fall back on
    /// `created_at` -- and that is exactly what makes "which of these was
    /// spoken in last" answerable at all.
    ///
    /// A session with no turns in it is **not** here, because nothing
    /// on disk records that it exists. A caller that needs an empty session
    /// to be real needs a session table, not a different answer from this
    /// method.
    fn sessions(&self) -> TranscriptResult<Vec<SessionId>>;

    /// Create or update the `sessions` row for a session.
    ///
    /// The title is a user-facing world name; it is written on create and
    /// updated on subsequent calls (the user may rename the world).
    /// `created_at` is only written on create — it names the moment the
    /// session first existed, and later calls do not move it.
    ///
    /// Wall-clock timestamps (`last_user_message_at`, `last_reply_at`) are
    /// **not** written here; they are updated inside `append_turn`'s
    /// transaction so that a turn and its timestamp commit as one unit.
    fn ensure_session(&mut self, session: &SessionId, title: &str) -> TranscriptResult<()>;

    /// Read every `sessions` row, for the frontend's session list.
    ///
    /// Each tuple is `(session_id, title, created_at_ms,
    /// last_user_message_at_ms, last_reply_at_ms)`. The wall-clock
    /// timestamps are `NULL` when nothing of that kind has happened yet.
    /// A store without a `sessions` table (the in-memory oracle) returns
    /// empty; `summarize_sessions` is responsible for falling back.
    fn session_rows(&self) -> TranscriptResult<Vec<SessionRow>>;
}

/// Reference in-memory transcript, used as the parity oracle for the
/// persistent implementation.
#[derive(Debug, Default)]
pub struct InMemoryTranscript {
    turns: Vec<TurnRecord>,
    by_id: BTreeMap<TurnId, usize>,
    next: u64,
    prefix: String,
    /// Where each speaker stands, keyed `(session, character)`, rendered
    /// `realm/zone/scene`.
    ///
    /// The persistent store reads this from `character_states`; this oracle has
    /// no such table, so a test that needs scenes seeds them here. Unset means
    /// "no position on record", which is the same `''` the column holds.
    positions: BTreeMap<(String, String), String>,
}

impl InMemoryTranscript {
    /// An empty transcript minting unprefixed ids.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty transcript whose minted ids carry `prefix`, mirroring the
    /// prefixing the persistent id source supports.
    pub fn with_prefix(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            ..Self::default()
        }
    }

    /// How many turns are stored, across all sessions.
    pub fn len(&self) -> usize {
        self.turns.len()
    }

    /// Whether nothing has been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }

    /// Put a speaker somewhere, for the next append to snapshot.
    ///
    /// The oracle's stand-in for `character_states`. An empty `scene` means the
    /// speaker is not placed, and the next turn it says gets `scene_id = ''` —
    /// which is what the persistent store writes for a character with no row.
    pub fn set_position(
        &mut self,
        session: &SessionId,
        character: &CharacterId,
        scene: impl Into<String>,
    ) {
        self.positions.insert(
            (session.as_str().to_string(), character.as_str().to_string()),
            scene.into(),
        );
    }
}

impl TranscriptStore for InMemoryTranscript {
    fn sessions(&self) -> TranscriptResult<Vec<SessionId>> {
        // A linear scan and a linear lookup. The oracle is held to being
        // obviously right rather than to being fast, and a map here would
        // put an `Ord` bound on `SessionId` that nothing else asks for.
        let mut newest: Vec<(SessionId, u64)> = Vec::new();
        for turn in &self.turns {
            match newest.iter_mut().find(|(seen, _)| *seen == turn.session) {
                Some((_, seq)) => *seq = (*seq).max(turn.seq),
                None => newest.push((turn.session.clone(), turn.seq)),
            }
        }
        newest.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        Ok(newest.into_iter().map(|(session, _)| session).collect())
    }

    fn unanswered_user_turn(&self, _session: &SessionId) -> TranscriptResult<Option<TurnId>> {
        Ok(None)
    }

    fn remember_unanswered_user_turn(
        &mut self,
        _session: &SessionId,
        _turn_id: &TurnId,
    ) -> TranscriptResult<()> {
        Ok(())
    }

    fn supersede_turn(&mut self, _old: &TurnId, _new: &TurnId) -> TranscriptResult<()> {
        Ok(())
    }

    fn clear_unanswered_user_turn(&mut self, _session: &SessionId) -> TranscriptResult<()> {
        Ok(())
    }

    fn ensure_session(&mut self, _session: &SessionId, _title: &str) -> TranscriptResult<()> {
        // The in-memory oracle has no `sessions` table: its session list is
        // derived from turns, and `summarize_sessions` reads nothing from
        // here either. The wall-clock columns do not exist in the oracle at
        // all, so there is nothing to keep consistent.
        Ok(())
    }

    fn session_rows(
        &self,
    ) -> TranscriptResult<Vec<(SessionId, String, i64, Option<i64>, Option<i64>)>> {
        // The in-memory oracle has no `sessions` table. It returns empty so
        // that `summarize_sessions` falls back to default names and NULL
        // timestamps for every session it lists.
        Ok(Vec::new())
    }

    fn append_turn(&mut self, turn: NewTurn) -> TranscriptResult<TurnId> {
        self.next += 1;
        let id = TurnId::new(format!("{}T-{}", self.prefix, self.next));
        // The same three coordinates the persistent store freezes inside its
        // transaction. Computed before the push, so "including this one" is an
        // increment rather than a subtraction, and so a test comparing the two
        // stores sees the same numbers rather than two conventions.
        let scene_id = self
            .positions
            .get(&(
                turn.session.as_str().to_string(),
                turn.speaker.as_str().to_string(),
            ))
            .cloned()
            .unwrap_or_default();
        let user_round = self
            .turns
            .iter()
            .filter(|t| {
                t.session == turn.session
                    && t.superseded_by.is_empty()
                    && t.kind == SourceType::UserMessage
            })
            .count() as u64
            + u64::from(turn.kind == SourceType::UserMessage);
        let actor_round = self
            .turns
            .iter()
            .filter(|t| {
                t.session == turn.session && t.superseded_by.is_empty() && t.speaker == turn.speaker
            })
            .count() as u64
            + 1;
        let record = TurnRecord {
            id: id.clone(),
            session: turn.session,
            speaker: turn.speaker,
            kind: turn.kind,
            body: turn.body,
            attempt: turn.attempt,
            seq: self.next,
            created_at: turn.created_at,
            // Every appended turn is current. Only `/retry` and `/edit` set
            // this, and they do it by pointing at the *replacement's* id on the
            // old row.
            superseded_by: String::new(),
            tool_calls: turn.tool_calls,
            scene_id,
            user_round,
            actor_round,
        };
        self.by_id.insert(id.clone(), self.turns.len());
        self.turns.push(record);
        Ok(id)
    }

    fn turn(&self, id: &TurnId) -> TranscriptResult<TurnRecord> {
        self.by_id
            .get(id)
            .map(|index| self.turns[*index].clone())
            .ok_or_else(|| TranscriptError::UnknownTurn { turn: id.clone() })
    }

    fn recent_turns(&self, session: &SessionId, limit: usize) -> TranscriptResult<Vec<TurnRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits: Vec<TurnRecord> = self
            .turns
            .iter()
            .filter(|turn| &turn.session == session)
            .cloned()
            .collect();
        if hits.len() > limit {
            hits.drain(..hits.len() - limit);
        }
        Ok(hits)
    }

    fn turns_before(
        &self,
        session: &SessionId,
        before_seq: u64,
        limit: usize,
    ) -> TranscriptResult<Vec<TurnRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits: Vec<TurnRecord> = self
            .turns
            .iter()
            .filter(|turn| &turn.session == session && turn.seq < before_seq)
            .cloned()
            .collect();
        // Oldest first — they're already in insertion order, but sort to be sure
        hits.sort_by_key(|t| t.seq);
        if hits.len() > limit {
            hits.drain(..hits.len() - limit);
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::SourceType;
    use crate::session::CharacterId;
    use crate::transcript::turn::NewTurn;

    fn user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    fn say(store: &mut InMemoryTranscript, session: &str, body: &str) -> TurnId {
        let turn = NewTurn::new(
            SessionId::new(session),
            user(),
            SourceType::UserMessage,
            body,
        )
        .unwrap();
        store.append_turn(turn).unwrap()
    }

    #[test]
    fn an_empty_transcript_recalls_nothing_rather_than_failing() {
        let store = InMemoryTranscript::new();
        assert!(store
            .recent_turns(&SessionId::new("s1"), 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn recent_turns_come_back_oldest_first() {
        let mut store = InMemoryTranscript::new();
        for body in ["一", "二", "三"] {
            say(&mut store, "s1", body);
        }
        let bodies: Vec<String> = store
            .recent_turns(&SessionId::new("s1"), 10)
            .unwrap()
            .into_iter()
            .map(|turn| turn.body)
            .collect();
        assert_eq!(bodies, vec!["一", "二", "三"]);
    }

    #[test]
    fn a_limit_keeps_the_newest_and_still_reads_oldest_first() {
        let mut store = InMemoryTranscript::new();
        for body in ["一", "二", "三", "四"] {
            say(&mut store, "s1", body);
        }
        let bodies: Vec<String> = store
            .recent_turns(&SessionId::new("s1"), 2)
            .unwrap()
            .into_iter()
            .map(|turn| turn.body)
            .collect();
        assert_eq!(bodies, vec!["三", "四"]);
    }

    #[test]
    fn a_zero_limit_yields_nothing_rather_than_everything() {
        let mut store = InMemoryTranscript::new();
        say(&mut store, "s1", "一");
        assert!(store
            .recent_turns(&SessionId::new("s1"), 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn another_session_cannot_see_these_turns() {
        let mut store = InMemoryTranscript::new();
        say(&mut store, "s1", "只属于 s1");
        assert!(store
            .recent_turns(&SessionId::new("s2"), 10)
            .unwrap()
            .is_empty());
        // And the store-wide sequence still separates them when they interleave.
        say(&mut store, "s2", "只属于 s2");
        let s1 = store.recent_turns(&SessionId::new("s1"), 10).unwrap();
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0].body, "只属于 s1");
    }

    #[test]
    fn a_turn_resolves_back_to_what_was_said() {
        let mut store = InMemoryTranscript::new();
        let id = say(&mut store, "s1", "畏光");
        assert_eq!(store.turn(&id).unwrap().body, "畏光");
    }

    #[test]
    fn a_dangling_pointer_is_a_broken_link_not_a_blank_utterance() {
        let store = InMemoryTranscript::new();
        assert_eq!(
            store.turn(&TurnId::new("T-99")),
            Err(TranscriptError::UnknownTurn {
                turn: TurnId::new("T-99")
            })
        );
    }

    #[test]
    fn sequence_stamps_are_store_wide_so_two_sessions_never_share_one() {
        let mut store = InMemoryTranscript::new();
        let a = say(&mut store, "s1", "一");
        let b = say(&mut store, "s2", "二");
        assert_ne!(store.turn(&a).unwrap().seq, store.turn(&b).unwrap().seq);
    }

    #[test]
    fn the_id_prefix_is_carried_into_minted_ids() {
        let mut store = InMemoryTranscript::with_prefix("x/");
        let id = say(&mut store, "s1", "一");
        assert_eq!(id.as_str(), "x/T-1");
    }
}
