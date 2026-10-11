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
