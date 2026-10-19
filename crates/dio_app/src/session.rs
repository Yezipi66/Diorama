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
    ///
    /// **This is story-internal time, not a wall-clock timestamp.** The
    /// transcript's `created_at` is `GameTime`, which is never populated from
    /// the wall clock (the store refuses to invent in-world time). In practice
    /// this is always `None` today — it is kept because the frontend renders
    /// it, and it is documented here so no caller mistakes it for a
    /// "last active" wall-clock time. For that, use `last_user_message_at`
    /// and `last_reply_at`.
    pub last_active: Option<String>,
    /// The world name displayed in the session picker.
    pub title: String,
    /// Millisecond epoch of the last user message in this session, if any.
    ///
    /// **Wall-clock time.** Written in the same transaction as the user turn
    /// itself, so it is never "one turn behind".
    pub last_user_message_at: Option<i64>,
    /// Millisecond epoch of the last character reply in this session, if any.
    pub last_reply_at: Option<i64>,
}

/// Compute the default world name for a newly created session.
///
/// The name is 「世界N」 where N is `existing_count + 1`, so the first world
/// in a store is 「世界1」, the second 「世界2」, and so on. The caller passes
/// the number of sessions already in the store (i.e. `sessions` table rows,
/// or the distinct session ids in `turns` for a pre-v26 store), which
/// guarantees the new name does not collide with any existing one.
///
/// The name is never empty and never a placeholder: it is the actual value
/// written to `sessions.title` and shown to the user.
///
/// **注意**：此函数仅适用于连续创建、从不删除的场景。删除会话后 `count`
/// 可能回落导致重名——生产代码应使用 [`next_world_name`]。
pub fn default_world_name(existing_count: usize) -> String {
    next_world_name_from_count(existing_count, &[])
}

/// 从 `existing_count` 开始找下一个不重名的「世界N」。
///
/// 内部辅助：`next_world_name` 和 `default_world_name` 共用。
fn next_world_name_from_count(existing_count: usize, used: &[String]) -> String {
    let mut n = existing_count + 1;
    loop {
        let name = format!("世界{n}");
        if !used.iter().any(|u| u == &name) {
            return name;
        }
        n += 1;
    }
}

/// Compute the default world name that does not collide with existing names.
///
/// Given the set of names already in the `sessions` table, return 「世界N」
/// where N is the smallest integer ≥ 1 such that 「世界N」 is not in `used`.
/// This is the **production-safe** naming function: it skips over gaps left
/// by deleted worlds, so a freshly created world never reuses a name the user
/// may still see in a saved story.
///
/// When `used` is empty, the result is 「世界1」 (count 0 + 1). When the
/// store already has 世界1 and 世界3 (世界2 deleted), the result is 「世界2」
/// — the first available slot, not count+1=3 which would collide.
pub fn next_world_name(used: &[String]) -> String {
    // 从 1 开始（不是 count+1）：count 在有空洞时会高估，但从 1 开始
    // 线性扫描在名字数量级（几十到几百）下完全够快，且保证找到的 N
    // 是最小的可用编号。
    let mut n = 1usize;
    loop {
        let name = format!("世界{n}");
        if !used.iter().any(|u| u == &name) {
            return name;
        }
        n += 1;
    }
}

/// Summarize every session that has at least one turn, most recently spoken
/// first — the same order [`TranscriptStore::sessions`] returns.
///
/// World names and wall-clock timestamps come from the `sessions` table
/// (v26). A session that has turns but no row there — the in-memory oracle,
/// or a store that predates the migration — falls back to a default name and
/// NULL timestamps rather than failing the whole list.
pub fn summarize_sessions<S>(store: &S) -> Result<Vec<SessionSummary>, AppError>
where
    S: TranscriptStore + ?Sized,
{
    let sessions = store
        .sessions()
        .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
    let rows = store
        .session_rows()
        .map_err(|e| AppError::Memory(format!("cannot read session rows: {e}")))?;
    let by_session: std::collections::HashMap<_, _> = rows
        .into_iter()
        .map(|(sid, title, created_at, user_at, reply_at)| {
            (sid, (title, created_at, user_at, reply_at))
        })
        .collect();
    // Collect the set of names already stored so the no-row fallback can use
    // the same naming rule as the writer (chat.rs) and the migration
    // (schema.rs): `next_world_name` over the used-name set. Using
    // `default_world_name(index)` here would produce a different result from
    // the writer — the migration backfills by MIN(seq) order, the runtime by
    // next_world_name over existing rows — and the two rules would collide.
    // Keeping all three on `next_world_name` means a fallback name can never
    // duplicate a stored name.
    let used_names: Vec<String> = by_session
        .values()
        .map(|(title, _, _, _)| title.clone())
        .collect();
    let mut summaries = Vec::with_capacity(sessions.len());
    for session in sessions.into_iter() {
        let turns = store
            .recent_turns(&session, usize::MAX)
            .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
        let turn_count = turns.len();
        let last_active = turns
            .last()
            .and_then(|t| t.created_at.as_ref())
            .map(|t| t.as_str().to_string());
        let (title, last_user_message_at, last_reply_at) = match by_session.get(&session) {
            Some((title, _, user_at, reply_at)) => (title.clone(), *user_at, *reply_at),
            // No row: use the same `next_world_name` rule as the writer.
            // This is a read-only path — we do not write the name back to
            // the store, we only pick a display name that cannot collide
            // with any stored name. `next_world_name` guarantees that.
            None => (next_world_name(&used_names), None, None),
        };
        summaries.push(SessionSummary {
            session_id: session.as_str().to_string(),
            turn_count,
            last_active,
            title,
            last_user_message_at,
            last_reply_at,
        });
    }
    Ok(summaries)
}

/// v26: 会话行在第一次打开时就写入。
///
/// 判断"要不要写名字"不能看 `is_new`：`is_new` 的定义是"以前没说过话"
/// （本文件 `ResolvedSession::is_new`），而 `sessions()` 只列有 turn 的会话。
/// 一个建了 `sessions` 行但还没说过话的世界，`is_new` 永远是 `true`——若用
/// 它判断，每次重开都会被重新命名（世界1→世界2→世界1，因为 next_world_name
/// 会把这个世界自己已有的名字也算进 used）。
///
/// 正确做法：看 sessions 表里有没有行。
///   行已存在 → 不动 title（用户可能改过名）
///   行不存在 → 写名字：用户配了 DIORAMA_WORLD_NAME 就用它，否则
///             next_world_name(已用名字集合)
///
/// 三处命名规则必须一致：写入端（本函数）、迁移 backfill（schema.rs）、
/// 读端（summarize_sessions 的无行兜底）都用 next_world_name，否则撞车。
pub fn ensure_session_row<S>(
    store: &mut S,
    session: &SessionId,
    settings_world_name: &str,
) -> Result<(), AppError>
where
    S: TranscriptStore + ?Sized,
{
    let row_exists = store
        .session_rows()
        .map_err(|e| AppError::Memory(format!("cannot read session rows: {e}")))?
        .iter()
        .any(|(sid, _, _, _, _)| sid == session);
    if !row_exists {
        let world_name = if settings_world_name.trim().is_empty() {
            let used: Vec<String> = store
                .session_rows()
                .map_err(|e| AppError::Memory(format!("cannot read session rows: {e}")))?
                .into_iter()
                .map(|(_, title, _, _, _)| title)
                .collect();
            next_world_name(&used)
        } else {
            settings_world_name.to_string()
        };
        store
            .ensure_session(session, &world_name)
            .map_err(|e| AppError::Memory(format!("cannot record the session: {e}")))?;
    }
    // 行已存在 → 不碰 title。用户可能改过名，覆盖它是错的。
    Ok(())
}

/// Which story this run is in, and whether it had to be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    /// The story.
    pub session: SessionId,
    /// Whether nothing had ever been spoken in it before this run.
    ///
    /// `true` means the session is fresh — no turns recorded yet. The caller
    /// uses this to decide whether to write a default world name: a returning
    /// session (`false`) may already carry a user-chosen title that must not
    /// be overwritten.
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
