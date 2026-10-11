//! Session management — creating and resolving stories.

use dio_core::session::SessionId;
use dio_core::transcript::TranscriptStore;
use serde::Serialize;

use crate::AppError;
use crate::ChatArgs;

/// The prefix for user-facing session ids.
pub const SESSION_PREFIX: &str = "story_";

/// A concise summary of one story, for the frontend's session list.
#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub turn_count: usize,
    /// The in-world time of the last turn, if one was recorded.
    pub last_active: Option<String>,
}

/// Summarize every session that has at least one turn, most recently spoken
/// first — the same order [`TranscriptStore::sessions`] returns.
pub fn summarize_sessions<S>(store: &S) -> Result<Vec<SessionSummary>, AppError>
where
    S: TranscriptStore + ?Sized,
{
    let sessions = store
        .sessions()
        .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
    let mut summaries = Vec::with_capacity(sessions.len());
    for session in sessions {
        let turns = store
            .recent_turns(&session, usize::MAX)
            .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
        let turn_count = turns.len();
        let last_active = turns
            .last()
            .and_then(|t| t.created_at.as_ref())
            .map(|t| t.as_str().to_string());
        summaries.push(SessionSummary {
            session_id: session.as_str().to_string(),
            turn_count,
            last_active,
        });
    }
    Ok(summaries)
}

/// Which story this run is in, and whether it had to be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    /// The story.
    pub session: SessionId,
    /// Whether nothing had ever been spoken in it before this run.
    pub is_new: bool,
}

/// Decide which story to enter.
///
/// The whole of the `--session` rule lives here:
///
/// | given | result |
/// |---|---|
/// | `--session ID` | that one, existing or not |
/// | `--new` | a freshly minted id |
/// | neither | the most recently spoken-in story, or a fresh one if there are none |
pub fn mint_session(existing: &[SessionId]) -> SessionId {
    let highest = existing
        .iter()
        .filter_map(|s| s.as_str().strip_prefix(SESSION_PREFIX))
        .filter_map(|tail| tail.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    SessionId::new(format!("{SESSION_PREFIX}{:08}", highest.saturating_add(1)))
}

/// Decide which story to enter.
///
/// The whole of the `--session` rule lives here:
///
/// | given | result |
/// |---|---|
/// | `--session ID` | that one, existing or not |
/// | `--new` | a freshly minted id |
/// | neither | the most recently spoken-in story, or a fresh one if there are none |
pub fn resolve_session<S>(store: &S, args: &ChatArgs) -> Result<ResolvedSession, AppError>
where
    S: TranscriptStore + ?Sized,
{
    let known = store
        .sessions()
        .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;

    if let Some(explicit) = &args.session {
        if explicit.trim().is_empty() {
            return Err(AppError::Usage("--session must not be blank".to_owned()));
        }
        let session = SessionId::new(explicit.as_str());
        let is_new = !known.contains(&session);
        return Ok(ResolvedSession { session, is_new });
    }

    if args.new_story {
        return Ok(ResolvedSession {
            session: mint_session(&known),
            is_new: true,
        });
    }

    match known.first() {
        Some(latest) => Ok(ResolvedSession {
            session: latest.clone(),
            is_new: false,
        }),
        None => Ok(ResolvedSession {
            session: mint_session(&known),
            is_new: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::SourceType;
    use dio_core::session::CharacterId;
    use dio_core::transcript::turn::NewTurn;
    use dio_core::transcript::InMemoryTranscript;

    fn user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    fn say(store: &mut InMemoryTranscript, session: &str, body: &str) {
        let turn = NewTurn::new(
            SessionId::new(session),
            user(),
            SourceType::UserMessage,
            body,
        )
        .unwrap();
        store.append_turn(turn).unwrap();
    }

    #[test]
    fn an_empty_store_yields_no_sessions() {
        let store = InMemoryTranscript::new();
        let summaries = summarize_sessions(&store).unwrap();
        assert!(summaries.is_empty());
    }

    #[test]
    fn a_session_with_turns_reports_its_count_and_last_active() {
        let mut store = InMemoryTranscript::new();
        say(&mut store, "story_00000001", "一");
        say(&mut store, "story_00000001", "二");
        say(&mut store, "story_00000001", "三");

        let summaries = summarize_sessions(&store).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].session_id, "story_00000001");
        assert_eq!(summaries[0].turn_count, 3);
        // No created_at was set on these turns, so last_active is None.
        assert_eq!(summaries[0].last_active, None);
    }

    #[test]
    fn multiple_sessions_are_ordered_most_recent_first() {
        let mut store = InMemoryTranscript::new();
        say(&mut store, "story_00000001", "older");
        say(&mut store, "story_00000002", "newer");

        let summaries = summarize_sessions(&store).unwrap();
        assert_eq!(summaries.len(), 2);
        // story_00000002 was spoken in last, so it comes first.
        assert_eq!(summaries[0].session_id, "story_00000002");
        assert_eq!(summaries[0].turn_count, 1);
        assert_eq!(summaries[1].session_id, "story_00000001");
        assert_eq!(summaries[1].turn_count, 1);
    }

    #[test]
    fn last_active_reflects_the_most_recent_turn() {
        use dio_core::memory::GameTime;
        use dio_core::transcript::turn::NewTurn;

        let mut store = InMemoryTranscript::new();
        let turn = NewTurn::new(
            SessionId::new("story_00000001"),
            user(),
            SourceType::UserMessage,
            "with time",
        )
        .unwrap()
        .with_created_at(GameTime::new("2026-01-01T00:00:00Z").unwrap());
        store.append_turn(turn).unwrap();

        let summaries = summarize_sessions(&store).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(
            summaries[0].last_active.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
    }
}
