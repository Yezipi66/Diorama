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
    /// The session id (`story_XXXXXXXX`).
    pub session_id: String,
    /// Transcript rows in this session — rows, not user turns.
    pub turn_count: usize,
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

/// 下一个不撞名的默认世界名「世界N」。
///
/// 规则本身在 [`dio_core::session::next_world_name`]：`dio_store` 的
/// `append_turn` 无行兜底也要用同一条规则，而 `dio_store` 不依赖本 crate，
/// 所以规则下沉到两边都依赖的 `dio_core`，这里只是再导出，保证写入端、
/// 迁移 backfill、读端兜底、store 兜底四处是同一个函数。
pub use dio_core::session::next_world_name;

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
    //  **以 `session_rows()` 为主**，不是 `sessions()`。
    //
    //  `sessions()` 只列**有发言**的会话（它是从 `turns` 推出来的），
    //  而 `session_rows()` 读的是 `sessions` 表 —— **沉默世界也在里面**。
    //
    //  # 为什么这条重要（Hark 在 #27 验收时提的）
    //
    //  「开了世界没说话就关掉」的那个世界，`sessions` 表里有它这一行，
    //  但 `sessions()` 不列它 —— 于是**下次打开列表它就不见了**。
    //  用户明明开过局，世界却凭空消失。
    //
    //  判据的差别就是「这张表里有没有它的行」与「它说过话没有」的差别 ——
    // 跟清单第 3 项踩过的坑是同一族（那边是 `sessions().len()` 只数有 turn 的会话）。
    let rows = store
        .session_rows()
        .map_err(|e| AppError::Memory(format!("cannot read session rows: {e}")))?;
    let by_session: std::collections::HashMap<_, _> = rows
        .into_iter()
        .map(|(sid, title, created_at, user_at, reply_at)| {
            (sid, (title, created_at, user_at, reply_at))
        })
        .collect();
    //  `sessions()` 仍然要看 —— 它带来的是**有发言但没有 `sessions` 行**的孤儿
    //  （内存 oracle、v26 之前的旧库）。那些会话在列表里也该出现。
    let spoken = store
        .sessions()
        .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
    //  列表的每一项：表里的行（有沉默的）∪ 有发言的孤儿。
    let mut all: Vec<dio_core::session::SessionId> = by_session.keys().cloned().collect();
    for session in spoken.into_iter() {
        if !by_session.contains_key(&session) {
            all.push(session);
        }
    }
    // 无行兜底与写入端（`ensure_session_row`）、store 兜底、迁移 backfill
    // 用同一条规则 `next_world_name`（已用名字集合上取最小空位），所以兜底
    // 显示的名字不可能和任何已存的名字撞车。
    //
    // 但「已用」必须包括**这一轮刚分配出去的兜底名**。
    //
    // # 为什么：两个都没有 `sessions` 行的会话
    //
    // `used_names` 一开始只装着**表里已有的**名字，于是两个兜底会话会
    // 各自算出同一个「世界1」—— 列表里两个世界同名，用户分不出哪个是哪个。
    // 第一次分配完必须把名字放回集合，第二次才会去找「世界2」。
    //
    // 这跟清单第 3 项踩过的坑是同一族：**判据得是「这个名字已经被占了」**，
    // 不是「表里有没有它」或「分到第几个」。
    let mut used_names: Vec<String> = by_session
        .values()
        .map(|(title, _, _, _)| title.clone())
        .collect();
    let mut summaries = Vec::with_capacity(all.len());
    for session in all.into_iter() {
        let turns = store
            .recent_turns(&session, usize::MAX)
            .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;
        let turn_count = turns.len();
        let (title, last_user_message_at, last_reply_at) = match by_session.get(&session) {
            Some((title, _, user_at, reply_at)) => (title.clone(), *user_at, *reply_at),
            // No row: use the same `next_world_name` rule as the writer.
            // This is a read-only path — we do not write the name back to
            // the store, we only pick a display name that cannot collide
            // with any stored name. `next_world_name` guarantees that.
            None => {
                let name = next_world_name(&used_names);
                //  记下这一轮分配的：下一个兜底会话必须避开它。
                used_names.push(name.clone());
                (name, None, None)
            }
        };
        summaries.push(SessionSummary {
            session_id: session.as_str().to_string(),
            turn_count,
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
) -> Result<Option<String>, AppError>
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
        // 把刚写进去的标题一起交出去，而不是只说「建过了」。
        //
        // 调用方拿它做一次性初始化（#60 的地图骨架）：地图根必须与
        // `sessions` 行同名。让调用方自己再算一次 `next_world_name` 会出事 ——
        // 那一行已经在表里，重算会跳过它（世界1 → 世界2），于是世界叫
        // 「世界1」、场景根叫「世界2」。
        //
        // 判据仍是「这一行本来不存在」，不是「这一轮是 --new」：`--new` 之外
        // 还有一条路会走到这里（自动挑最近的世界），那条路对已存在的世界
        // 也必须返回 None，否则每次开局都会重写一次骨架。
        return Ok(Some(world_name));
    }
    // 行已存在 → 不碰 title。用户可能改过名，覆盖它是错的。
    Ok(None)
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
    fn a_session_with_turns_reports_its_count() {
        let mut store = InMemoryTranscript::new();
        say(&mut store, "story_00000001", "一");
        say(&mut store, "story_00000001", "二");
        say(&mut store, "story_00000001", "三");

        let summaries = summarize_sessions(&store).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].session_id, "story_00000001");
        assert_eq!(summaries[0].turn_count, 3);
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
}
