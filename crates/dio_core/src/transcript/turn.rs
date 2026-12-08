//! One utterance, stored verbatim — the record layer the session ledger was
//! always waiting for.
//!
//! [`crate::session::AttemptRecord`] says it plainly: B5a stores *no* message
//! text, and "the ledger is the identity spine a later record store attaches
//! text to via `OutputAttemptId`". [`TurnRecord`] is that record store's row.
//! Nothing here re-decides scheduling, outcomes, or turn counting; a turn is
//! written down **after** the runtime has already decided what happened.
//!
//! # What a turn is deliberately not
//!
//! It is not a context window. This module has no token budget, no trimming, no
//! summarisation, and no multi-character broadcast ordering — those are
//! explicitly out of scope, and a "recent turns" read is the whole of what the
//! goal sentence *"it remembers what I just said"* asks for. Adding a budget
//! here would be building a context manager under another name.
//!
//! # Why the speaker is a plain `CharacterId`
//!
//! Because the user already has one. [`CharacterId`] carries a namespace, and
//! [`CharacterId::is_user`] is the existing way to ask which side spoke; the
//! `user_` namespace exists precisely so the two are one type. Introducing a
//! `Speaker { User, Character }` enum here would create a second, parallel
//! answer to a question the identity layer already answers — and would then
//! have to be kept in agreement with [`crate::memory::SourceRef`]'s `speaker`,
//! which is a `CharacterId`.
//!
//! # Why `attempt` is optional, and why that is the interesting part
//!
//! An [`OutputAttemptId`] identifies a *generation*. A user typing a line does
//! not generate anything, so a user turn has no attempt and can never be given
//! one. This is the exact reason a memory cannot be sourced by attempt id
//! alone: memories written by a slash command come from a **user** turn, which
//! has no attempt. [`TurnId`] is the identity that covers both sides, which is
//! why provenance points at a turn rather than at an attempt.

use serde::{Deserialize, Serialize};

use crate::memory::{GameTime, SourceType};
use crate::scope::{ConversationTurn, TurnSpeaker};
use crate::session::{CharacterId, OutputAttemptId, SessionId};

/// Identity of one recorded utterance.
///
/// Minted by the store (`"{prefix}T-{n}"`, mirroring the memory ids) so it is
/// unique across process restarts. Callers never invent one for a turn they did
/// not write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TurnId(String);

impl TurnId {
    /// Wrap a raw string as a turn id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a turn was refused.
///
/// Every variant names the offending value: turns arrive from a command line
/// and from model output, and a rejection that does not say *what* was wrong
/// makes the caller guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnError {
    /// The body was empty or whitespace only.
    ///
    /// Not stored as an empty row: a turn that says nothing is not a turn,
    /// and admitting it would put a blank line into every later replay.
    BlankBody,
    /// The turn kind was [`SourceType::Unspecified`].
    ///
    /// A stored memory may legitimately not know where it came from (the v4
    /// columns are all optional). A turn being written *right now* always
    /// knows, so `Unspecified` here means the caller forgot rather than that
    /// the fact is unavailable.
    UnspecifiedKind,
    /// A user turn was given an [`OutputAttemptId`].
    ///
    /// The `user_` namespace does not generate output, so an attempt id on that
    /// side is a mix-up of two different turns, not extra information.
    UserTurnHasAttempt {
        /// The attempt that was wrongly attached.
        attempt: OutputAttemptId,
    },
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BlankBody => write!(f, "a turn body cannot be empty or whitespace only"),
            Self::UnspecifiedKind => write!(
                f,
                "a turn being recorded must state its source type; \
                 Unspecified is for memories whose origin was never captured"
            ),
            Self::UserTurnHasAttempt { attempt } => write!(
                f,
                "a user-namespace speaker cannot own output attempt {:?}: \
                 the user side generates nothing",
                attempt.as_str()
            ),
        }
    }
}

impl std::error::Error for TurnError {}

/// A turn as submitted, before the store gives it an identity and an order.
///
/// Separate from [`TurnRecord`] for the same reason `NewRevision` is separate
/// from `Revision`: the id and the sequence stamp are the store's to mint, and a
/// caller that could supply them could also collide with one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTurn {
    /// The session this utterance belongs to.
    pub session: SessionId,
    /// Who spoke. `user_`-namespace ids are the human side.
    pub speaker: CharacterId,
    /// Which of the source types this utterance is.
    pub kind: SourceType,
    /// The utterance, **verbatim**. Never parsed, scored, trimmed, or
    /// sanitized here — the same discipline `MemoryContent` bodies get.
    pub body: String,
    /// The generation this utterance came out of, when there was one.
    ///
    /// `None` for every user turn, and that absence is enforced.
    pub attempt: Option<OutputAttemptId>,
    /// The in-world calendar instant, when the caller actually has one.
    ///
    /// Never filled in from the wall clock. Same rule as the v4
    /// `RevisionProvenance` `created_at`: an invented in-world time is worse
    /// than a missing one, because time travel makes a wrong anchor drift
    /// silently.
    pub created_at: Option<GameTime>,
    /// Tool calls made by the model during this turn.
    ///
    /// Captured before `strip_tool_lines` removes protocol text from the
    /// character's speech. Empty for user turns and turns with no tool use.
    pub tool_calls: Vec<ToolCallMeta>,
}

/// Event emitted when tool calls are recorded for a turn.
///
/// The front-end listens for this to show which tools were called during
/// each character reply. Carries the turn id so the listener can correlate
/// the event with the reply it belongs to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallEvent {
    /// The turn these tool calls belong to.
    pub turn_id: String,
    /// The tool calls made during this turn, in order.
    pub calls: Vec<ToolCallMeta>,
}

/// Metadata for one tool call made by a model during a turn.
///
/// Captured *before* `strip_tool_lines` removes protocol text from the
/// character's speech, so the front-end can show what tools were called
/// with what arguments and what result came back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallMeta {
    /// Which tool was called.
    pub name: String,
    /// The arguments the model supplied.
    pub arguments: serde_json::Value,
    /// The result text returned to the model.
    pub result: String,
    /// Whether the tool reported success.
    pub success: bool,
}

impl NewTurn {
    /// Build a turn, rejecting the shapes that must not reach storage.
    pub fn new(
        session: SessionId,
        speaker: CharacterId,
        kind: SourceType,
        body: impl Into<String>,
    ) -> Result<Self, TurnError> {
        let body = body.into();
        if body.trim().is_empty() {
            return Err(TurnError::BlankBody);
        }
        if kind == SourceType::Unspecified {
            return Err(TurnError::UnspecifiedKind);
        }
        Ok(Self {
            session,
            speaker,
            kind,
            body,
            attempt: None,
            created_at: None,
            tool_calls: vec![],
        })
    }

    /// Attach the generation this turn came out of.
    ///
    /// Refused for a `user_`-namespace speaker.
    pub fn with_attempt(mut self, attempt: OutputAttemptId) -> Result<Self, TurnError> {
        if self.speaker.is_user() {
            return Err(TurnError::UserTurnHasAttempt { attempt });
        }
        self.attempt = Some(attempt);
        Ok(self)
    }

    /// Attach an in-world calendar instant.
    pub fn with_created_at(mut self, created_at: GameTime) -> Self {
        self.created_at = Some(created_at);
        self
    }

    /// Attach tool call metadata for a turn.
    ///
    /// Captured *before* `strip_tool_lines` removes protocol text from the
    /// character's speech. Empty for user turns and turns with no tool use.
    pub fn with_tool_calls(mut self, tool_calls: Vec<ToolCallMeta>) -> Self {
        self.tool_calls = tool_calls;
        self
    }
}

/// One recorded utterance, immutable once written.
///
/// Turns are appended and never edited: a transcript that can be rewritten is
/// not evidence, and a memory's `source_excerpt` would then be quoting
/// something that no longer exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecord {
    /// This turn's identity.
    pub id: TurnId,
    /// The session it belongs to.
    pub session: SessionId,
    /// Who spoke.
    pub speaker: CharacterId,
    /// Which source type it is.
    pub kind: SourceType,
    /// The utterance, verbatim.
    pub body: String,
    /// The generation it came out of, if any.
    pub attempt: Option<OutputAttemptId>,
    /// Monotonic append order within the whole store.
    ///
    /// Store-wide rather than per-session so two sessions can never claim the
    /// same stamp, and so ordering never depends on a timestamp that may be
    /// absent by design.
    pub seq: u64,
    /// The turn that replaced this one, if any.
    ///
    /// Empty for every current turn — which is all of them unless `/retry` or
    /// `/edit` acted on this one.
    ///
    /// The row is not modified when this is set. A transcript that can be
    /// rewritten is not evidence, and a memory's `source_excerpt` quotes these
    /// bodies: the text first typed stays readable, it just stops being part of
    /// what the conversation *is*. The window skips it; nothing else does.
    pub superseded_by: String,
    /// The in-world instant, if one was supplied.
    pub created_at: Option<GameTime>,
    /// Tool calls made by the model during this turn.
    ///
    /// Empty for user turns and turns with no tool use. Serialized as JSON
    /// in the SQLite store.
    pub tool_calls: Vec<ToolCallMeta>,
    /// Where the **speaker** stood when it said this, as `realm/zone/scene`.
    ///
    /// The speaker's own scene, not the player's: a line belongs to whoever
    /// said it, and in a scene where nobody can hear the player the player is
    /// not speaking to anybody. Empty when the speaker had no position on
    /// record — a character that was never bound to the session, or a row
    /// written before v32 existed. **Empty is not "everywhere"**: absence is
    /// not presence, and no reader may treat it as agreement.
    ///
    /// Frozen at append time. A character that moves does not move its past.
    #[serde(default)]
    pub scene_id: String,
    /// How many user turns the session had, **including this one if it is a
    /// user turn**, at the moment this was written.
    ///
    /// The window's own unit, and the axis a scene question is asked on. Frozen
    /// for the same reason `superseded_by` marks rather than deletes: a
    /// transcript records what happened, so `/retry` must not renumber the
    /// rounds that already happened. The *current* round is a different number,
    /// counted on read (`turn_groups.round_index`).
    #[serde(default)]
    pub user_round: u64,
    /// How many turns this speaker had, including this one, when it was
    /// written. `1` is the speaker's first line in the session.
    #[serde(default)]
    pub actor_round: u64,
}

impl TurnRecord {
    /// Whether the human side spoke this turn.
    pub fn is_from_user(&self) -> bool {
        self.speaker.is_user()
    }

    /// Render this stored turn as the prompt-side shape
    /// [`crate::scope::ConversationScope`] already expects.
    ///
    /// This is the join that makes *"it remembers what I just said"* real:
    /// `recent_context` has been a `Vec<ConversationTurn>` since B1 with no
    /// producer behind it, and this is that producer. Note what is dropped —
    /// id, session, sequence, attempt, in-world time. `ConversationTurn`'s own
    /// documentation refuses those on purpose, so carrying them across would
    /// create the "second, competing history" it warns about.
    ///
    /// `scene_id` is carried across, and it is the one exception worth stating:
    /// it is not a second history, it is the place the line was said, and the
    /// prompt needs it to tell "I said that in the alley" from "I said that
    /// here". Dropping it was the reason a character could not explain why it
    /// had missed something said in another room.
    ///
    /// The speaker collapses from a namespaced [`CharacterId`] to the two-armed
    /// [`TurnSpeaker`] because a prompt only needs to know which side spoke;
    /// the namespace is exactly the information that decides the arm, so no
    /// judgement is being made here that the identity layer did not already
    /// make.
    pub fn to_conversation_turn(&self) -> ConversationTurn {
        ConversationTurn {
            speaker: if self.speaker.is_user() {
                TurnSpeaker::User {
                    id: self.speaker.clone(),
                }
            } else {
                TurnSpeaker::Character {
                    id: self.speaker.clone(),
                }
            },
            text: self.body.clone(),
            scene: self.scene_id.clone(),
            scene_opened_by: String::new(),
            cluster_id: String::new(),
        }
    }
}

/// 一条发言附带的图片。
///
/// 附件不是独立实体：它没有自己的场景、簇或轮次，可见性完全继承所属的那条发言。
/// 这样「这条消息能不能被这个角色看到」只有一处判定，不会出现「文字被挡住、图
/// 却漏过去」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnAttachment {
    /// 所属发言。
    pub turn: TurnId,
    /// 同一发言内第几张，从 0 开始 —— 用户贴图的先后有意义。
    pub ordinal: u32,
    /// 相对世界目录的路径。绝对路径在便携包搬移后失效，所以只存相对路径。
    pub path: String,
    /// 内容哈希，用于去重与校验。
    pub sha256: String,
    /// MIME 类型，如 `image/png`。
    pub media_type: String,
    /// 像素宽；未知为 0。
    pub width: u32,
    /// 像素高；未知为 0。
    pub height: u32,
}

/// 一张待写入的图：还没有归属，由写入方指定挂在哪条发言上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    /// 相对世界目录的路径。
    pub path: String,
    /// 内容哈希。
    pub sha256: String,
    /// MIME 类型。
    pub media_type: String,
    /// 像素宽；未知为 0。
    pub width: u32,
    /// 像素高；未知为 0。
    pub height: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    fn character() -> CharacterId {
        CharacterId::new("char_00000002")
    }

    fn session() -> SessionId {
        SessionId::new("s1")
    }

    #[test]
    fn a_blank_body_is_refused_rather_than_stored_as_an_empty_row() {
        for blank in ["", "   ", "\n\t "] {
            assert_eq!(
                NewTurn::new(session(), user(), SourceType::UserMessage, blank),
                Err(TurnError::BlankBody)
            );
        }
    }

    #[test]
    fn a_turn_being_recorded_must_state_its_kind() {
        assert_eq!(
            NewTurn::new(session(), user(), SourceType::Unspecified, "在的"),
            Err(TurnError::UnspecifiedKind)
        );
    }

    #[test]
    fn a_user_turn_cannot_own_an_output_attempt() {
        let turn = NewTurn::new(session(), user(), SourceType::UserMessage, "你还好吗").unwrap();
        let err = turn
            .with_attempt(OutputAttemptId::new("A-1"))
            .expect_err("the user side generates nothing");
        assert_eq!(
            err,
            TurnError::UserTurnHasAttempt {
                attempt: OutputAttemptId::new("A-1")
            }
        );
    }

    #[test]
    fn a_character_turn_carries_the_attempt_it_came_out_of() {
        let turn = NewTurn::new(
            session(),
            character(),
            SourceType::CharacterMessage,
            "我很好",
        )
        .unwrap()
        .with_attempt(OutputAttemptId::new("A-1"))
        .unwrap();
        assert_eq!(turn.attempt, Some(OutputAttemptId::new("A-1")));
    }

    #[test]
    fn a_body_is_kept_verbatim_including_its_inner_whitespace() {
        // Only the blank check trims; the stored body never is.
        let turn = NewTurn::new(session(), user(), SourceType::UserMessage, "  你好  ").unwrap();
        assert_eq!(turn.body, "  你好  ");
    }

    #[test]
    fn a_new_turn_records_no_time_unless_it_was_given_one() {
        let turn = NewTurn::new(session(), user(), SourceType::UserMessage, "喂").unwrap();
        assert!(turn.created_at.is_none());
        let stamped = turn.with_created_at(GameTime::new("元祐三年秋").unwrap());
        assert_eq!(stamped.created_at.unwrap().as_str(), "元祐三年秋");
    }

    #[test]
    fn the_speaking_side_is_read_off_the_identity_namespace() {
        let rec = TurnRecord {
            id: TurnId::new("T-1"),
            session: session(),
            speaker: user(),
            kind: SourceType::UserMessage,
            body: "喂".into(),
            attempt: None,
            seq: 1,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: vec![],
            scene_id: String::new(),
            user_round: 1,
            actor_round: 1,
        };
        assert!(rec.is_from_user());
    }

    fn record(speaker: CharacterId, body: &str) -> TurnRecord {
        TurnRecord {
            id: TurnId::new("T-1"),
            session: session(),
            speaker,
            kind: SourceType::UserMessage,
            body: body.into(),
            attempt: None,
            seq: 1,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: vec![],
            scene_id: String::new(),
            user_round: 1,
            actor_round: 1,
        }
    }

    #[test]
    fn a_user_turn_renders_as_the_user_arm_of_the_prompt_shape() {
        assert_eq!(
            record(user(), "你好").to_conversation_turn(),
            ConversationTurn {
                speaker: TurnSpeaker::User { id: user() },
                text: "你好".into(),
                scene: String::new(),
                scene_opened_by: String::new(),
                cluster_id: String::new(),
            }
        );
    }

    #[test]
    fn a_character_turn_keeps_its_id_so_multi_character_history_stays_attributable() {
        assert_eq!(
            record(character(), "我在").to_conversation_turn(),
            ConversationTurn {
                speaker: TurnSpeaker::Character { id: character() },
                text: "我在".into(),
                scene: String::new(),
                scene_opened_by: String::new(),
                cluster_id: String::new(),
            }
        );
    }

    #[test]
    fn rendering_never_prefixes_a_speaker_name_onto_the_text() {
        // Attribution travels beside the text, not inside it.
        let rendered = record(character(), "我在").to_conversation_turn();
        assert_eq!(rendered.text, "我在");
    }
}
