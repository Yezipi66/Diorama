//! The `sessions` table as the app layer sees it: default world names, the
//! `SessionSummary` fields the frontend renders, and the fallback for
//! sessions without a stored row.
//!
//! # What is being tested
//!
//! - `next_world_name` produces 「世界N」 starting from 1, skipping occupied
//!   slots.
//! - `summarize_sessions` reads `title` and the two wall-clock timestamps
//!   from the `sessions` table and surfaces them in `SessionSummary`.
//! - A session that has turns but no `sessions` row falls back to a default
//!   name (via `next_world_name`) and NULL timestamps rather than failing
//!   the whole list.
//! - **Reopening a silent session does not rename it.** `ensure_session_row`
//!   checks whether the row exists, not whether `is_new` is true. A session
//!   with a row but no turns has `is_new == true` (because `sessions()` only
//!   lists sessions with turns) — using `is_new` to decide whether to write
//!   the name would rename the session on every reopen.
//! - **Two silent sessions do not swap names on reopen.** Same root cause:
//!   checking the row, not `is_new`, means the second session keeps its name
//!   too.

use dio_app::session::{ensure_session_row, next_world_name, summarize_sessions};

// ---------------------------------------------------------------------------
// next_world_name: conflict-free naming
// ---------------------------------------------------------------------------

#[test]
fn next_world_name_starts_from_one_when_no_names_exist() {
    let used: Vec<String> = vec![];
    assert_eq!(next_world_name(&used), "世界1");
}

#[test]
fn next_world_name_returns_the_first_available_slot_after_a_deletion() {
    // 世界1 and 世界3 exist (世界2 was deleted), so a new
    // world must get 世界2 (first gap), not 世界4 (count+1).
    let used: Vec<String> = vec!["世界1".to_string(), "世界3".to_string()];
    assert_eq!(next_world_name(&used), "世界2");
}

#[test]
fn next_world_name_skips_all_occupied_names_in_order() {
    let used: Vec<String> = vec![
        "世界1".to_string(),
        "世界2".to_string(),
        "世界3".to_string(),
    ];
    assert_eq!(next_world_name(&used), "世界4");
}

#[test]
fn next_world_name_handles_a_gap_at_the_start() {
    // 世界1 was deleted; the first available is 世界1.
    let used: Vec<String> = vec!["世界2".to_string(), "世界3".to_string()];
    assert_eq!(next_world_name(&used), "世界1");
}

#[test]
fn next_world_name_handles_non_world_names_without_issue() {
    // User-chosen names like 云隐剑冢 don't occupy the 世界N namespace.
    let used: Vec<String> = vec!["云隐剑冢".to_string()];
    assert_eq!(next_world_name(&used), "世界1");
}

#[test]
fn next_world_name_never_returns_an_empty_string() {
    // Invariant: the result is never empty, never a placeholder.
    let used: Vec<String> = vec![];
    let name = next_world_name(&used);
    assert!(!name.is_empty(), "must not be empty");
    assert!(name.starts_with("世界"), "must start with 世界");
}

// ---------------------------------------------------------------------------
// ensure_session_row: the writer's decision function
// ---------------------------------------------------------------------------

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;
use std::path::Path;

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000001")
}

fn open(path: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn say(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    speaker: &CharacterId,
    kind: SourceType,
    body: &str,
) {
    let turn = NewTurn::new(session.clone(), speaker.clone(), kind, body).expect("a turn is valid");
    repo.append_turn(turn).expect("appended");
}

// ---------------------------------------------------------------------------
// Defect 1: Silent session reopened → same name (not renamed)
// ---------------------------------------------------------------------------

#[test]
fn reopening_a_silent_session_does_not_rename_it() {
    // Defect 1: A session with a row but no turns has `is_new == true`
    // (because `sessions()` only lists sessions with turns). If the writer
    // used `is_new` to decide whether to write the name, every reopen would
    // call `next_world_name` again — and since the session's own name is in
    // the `used` set, it would skip to the next slot (世界1 → 世界2 → 世界1).
    //
    // The fix: `ensure_session_row` checks whether the row exists. If it does,
    // it does nothing — the name stays as-is.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");

    // First open: no row → writes 世界1.
    ensure_session_row(&mut repo, &session, "").expect("first ensure");
    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "世界1", "first open writes 世界1");

    // Reopen without speaking: `is_new` is still true (no turns), but the
    // row exists → `ensure_session_row` does nothing → name stays 世界1.
    ensure_session_row(&mut repo, &session, "").expect("reopen");
    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].1, "世界1",
        "reopening a silent session must NOT rename it (defect 1)"
    );

    // Third reopen: still 世界1.
    ensure_session_row(&mut repo, &session, "").expect("third reopen");
    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows[0].1, "世界1", "still 世界1 after third reopen");
}

// ---------------------------------------------------------------------------
// Defect 2: Two silent sessions reopened → names do not swap
// ---------------------------------------------------------------------------

#[test]
fn two_silent_sessions_reopened_keep_their_original_names() {
    // Defect 2: Two silent sessions, each with a row but no turns. Both have
    // `is_new == true`. If the writer used `is_new`, the first reopen would
    // rename session 1 from 世界1 to 世界2 (because 世界1 is in `used`),
    // and session 2 from 世界2 to 世界1 (because 世界2 is now free) — the
    // names would swap.
    //
    // The fix: `ensure_session_row` checks whether each row exists. Both do,
    // so neither is renamed.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let s1 = SessionId::new("story_00000001");
    let s2 = SessionId::new("story_00000002");

    // Open s1: no rows → 世界1.
    ensure_session_row(&mut repo, &s1, "").expect("ensure s1");
    // Open s2: one row (世界1) → 世界2.
    ensure_session_row(&mut repo, &s2, "").expect("ensure s2");

    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows.len(), 2);

    // Reopen both without speaking.
    ensure_session_row(&mut repo, &s1, "").expect("reopen s1");
    ensure_session_row(&mut repo, &s2, "").expect("reopen s2");

    let rows = repo.session_rows().expect("rows");
    let s1_row = rows
        .iter()
        .find(|(sid, _, _, _, _)| sid.as_str() == "story_00000001")
        .expect("s1 row");
    let s2_row = rows
        .iter()
        .find(|(sid, _, _, _, _)| sid.as_str() == "story_00000002")
        .expect("s2 row");
    assert_eq!(
        s1_row.1, "世界1",
        "s1 must keep 世界1 after reopen (defect 2)"
    );
    assert_eq!(
        s2_row.1, "世界2",
        "s2 must keep 世界2 after reopen (defect 2)"
    );
}

// ---------------------------------------------------------------------------
// Defect 3: summarize_sessions fallback does not collide with stored names
// ---------------------------------------------------------------------------

#[test]
fn summarize_sessions_fallback_does_not_collide_with_stored_names() {
    // Defect 3: The old fallback used `default_world_name(index)` (positional),
    // which could produce 「世界1」 even when 「世界1」 was already stored in
    // another row. The fix: use `next_world_name(used_names)` — the same rule
    // as the writer.
    //
    // Setup: one session with a stored row named 「世界1」, and one session
    // with turns but no row (the in-memory oracle pattern, but we simulate it
    // with a raw connection).
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    // Build: v26 database with one session that has a row and one that has
    // turns but no row.
    {
        let mut repo = open(&path);
        let s1 = SessionId::new("story_00000001");
        ensure_session_row(&mut repo, &s1, "").expect("ensure s1");
        say(&mut repo, &s1, &user(), SourceType::UserMessage, "一");
    }

    // Add a second session with turns but no sessions row (simulating an
    // in-memory oracle pattern or a pre-v26 upgrade gap).
    {
        let conn = rusqlite::Connection::open(&path).expect("raw conn");
        // We need a valid turn. The turns table has many NOT NULL columns.
        // Use the same pattern as the v26 test file.
        let seq: i64 = conn
            .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute(
            "INSERT INTO turns (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls) \
             VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, '', '[]')",
            rusqlite::params![
                format!("turn_manual_{seq}"),
                "story_00000002",
                "user_00000001",
                "UserMessage",
                "二",
                seq,
            ],
        )
        .unwrap();
    }

    let repo = open(&path);
    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 2, "two sessions with turns");

    // s1 has a stored row → title is 「世界1」.
    let s1_summary = summaries
        .iter()
        .find(|s| s.session_id == "story_00000001")
        .expect("s1 summary");
    assert_eq!(s1_summary.title, "世界1", "s1 keeps its stored name");

    // s2 has no row → fallback. With the old `default_world_name(index)`,
    // index 0 would give 「世界1」 — a collision. With `next_world_name`,
    // 「世界1」 is in `used_names`, so the fallback gives 「世界2」.
    let s2_summary = summaries
        .iter()
        .find(|s| s.session_id == "story_00000002")
        .expect("s2 summary");
    assert_eq!(
        s2_summary.title, "世界2",
        "fallback must skip occupied 世界1 (defect 3)"
    );
    assert_ne!(
        s1_summary.title, s2_summary.title,
        "no two sessions may share a title"
    );
}

// ---------------------------------------------------------------------------
// Two sessions with no stored row must not share a fallback name either
// ---------------------------------------------------------------------------

#[test]
fn two_sessions_without_a_stored_row_get_different_fallback_names() {
    // The same defect, one level further down: `used_names` starts out holding
    // only the names **already in the table**. Two sessions that have turns
    // but no `sessions` row therefore each computed 「世界1」 — the list showed
    // two worlds with the same name, and there was no way to tell them apart.
    //
    // The fix: the name handed out by the fallback goes back into the set, so
    // the next one looks for the next free slot.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    {
        // 打开即建表；这一句只为副作用，后面全程用裸连接。
        let _ = open(&path);
        // Two sessions, both with turns, neither with a `sessions` row.
        let conn = rusqlite::Connection::open(&path).expect("raw conn");
        for (n, session) in ["story_00000001", "story_00000002"].iter().enumerate() {
            let seq: i64 = conn
                .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns", [], |r| {
                    r.get(0)
                })
                .unwrap();
            conn.execute(
                "INSERT INTO turns (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls) \
                 VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, '', '[]')",
                rusqlite::params![
                    format!("turn_manual_{seq}"),
                    session,
                    "user_00000001",
                    "UserMessage",
                    format!("第{}句", n + 1),
                    seq,
                ],
            )
            .unwrap();
        }
    }

    let repo = open(&path);
    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 2, "two sessions with turns");

    let mut titles: Vec<&str> = summaries.iter().map(|s| s.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(
        titles,
        vec!["世界1", "世界2"],
        "two fallback names must not collide"
    );
}

// ---------------------------------------------------------------------------
// ensure_session_row: existing behavior
// ---------------------------------------------------------------------------

#[test]
fn ensure_session_row_writes_default_name_when_no_row_exists() {
    // A brand-new session (no row) gets a default name.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    ensure_session_row(&mut repo, &session, "").expect("ensure");

    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "世界1", "fresh session gets 世界1");
}

#[test]
fn ensure_session_row_uses_settings_world_name_when_configured() {
    // If DIORAMA_WORLD_NAME is set, use it instead of 世界N.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    ensure_session_row(&mut repo, &session, "云隐剑冢").expect("ensure");

    let rows = repo.session_rows().expect("rows");
    assert_eq!(rows[0].1, "云隐剑冢", "uses configured world name");
}

#[test]
fn ensure_session_row_does_not_overwrite_existing_title() {
    // Blocking case B: the user renames a world. Reopening must not overwrite.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    ensure_session_row(&mut repo, &session, "").expect("first");
    say(&mut repo, &session, &user(), SourceType::UserMessage, "一");

    // Simulate the user renaming the world.
    repo.ensure_session(&session, "云隐剑冢").expect("rename");

    // Reopen: row exists → title must not be overwritten.
    ensure_session_row(&mut repo, &session, "").expect("reopen");
    let rows = repo.session_rows().expect("rows");
    assert_eq!(
        rows[0].1, "云隐剑冢",
        "reopening must not overwrite the user's chosen title"
    );
}

#[test]
fn ensure_session_row_uses_next_world_name_not_count_plus_one() {
    // When 世界1 is already used (by another session), the new session gets
    // 世界2 — not count+1=2 which happens to be the same here, but the
    // point is the function is `next_world_name`, not `default_world_name`.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let s1 = SessionId::new("story_00000001");
    let s2 = SessionId::new("story_00000002");

    ensure_session_row(&mut repo, &s1, "").expect("ensure s1");
    ensure_session_row(&mut repo, &s2, "").expect("ensure s2");

    let rows = repo.session_rows().expect("rows");
    let s2_row = rows
        .iter()
        .find(|(sid, _, _, _, _)| sid.as_str() == "story_00000002")
        .expect("s2 row");
    assert_eq!(s2_row.1, "世界2", "second silent world gets 世界2");
}

// ---------------------------------------------------------------------------
// summarize_sessions: reading from the sessions table
// ---------------------------------------------------------------------------

#[test]
fn a_session_with_a_stored_row_reports_its_title_and_timestamps() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    repo.ensure_session(&session, "云隐剑冢")
        .expect("ensure_session");

    say(&mut repo, &session, &user(), SourceType::UserMessage, "一");

    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].title, "云隐剑冢");
    assert!(
        summaries[0].last_user_message_at.is_some(),
        "last_user_message_at must be set after a user message"
    );
    assert_eq!(
        summaries[0].last_reply_at, None,
        "no reply yet, so last_reply_at must be NULL"
    );
}

#[test]
fn a_session_with_a_reply_reports_last_reply_at() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    repo.ensure_session(&session, "世界1")
        .expect("ensure_session");

    say(&mut repo, &session, &user(), SourceType::UserMessage, "一");
    say(
        &mut repo,
        &session,
        &character(),
        SourceType::CharacterMessage,
        "答一",
    );

    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 1);
    assert!(
        summaries[0].last_user_message_at.is_some(),
        "user message stamped"
    );
    assert!(
        summaries[0].last_reply_at.is_some(),
        "character reply stamped"
    );
}

#[test]
fn a_session_without_a_row_falls_back_to_a_default_name() {
    // The in-memory oracle has no `sessions` table at all, so it exercises
    // the fallback path: turns exist, no stored rows, and summarize_sessions
    // must still return a summary rather than failing.
    use dio_core::transcript::InMemoryTranscript;

    let mut store = InMemoryTranscript::new();
    let session = SessionId::new("story_00000001");
    let turn = NewTurn::new(session.clone(), user(), SourceType::UserMessage, "一")
        .expect("a turn is valid");
    store.append_turn(turn).expect("appended");

    let summaries = summarize_sessions(&store).expect("summarize must not fail");
    assert_eq!(summaries.len(), 1);
    // No stored row → fallback via next_world_name. With no stored names,
    // the first available is 「世界1」.
    assert_eq!(summaries[0].title, "世界1");
    // No stored row → NULL timestamps.
    assert_eq!(summaries[0].last_user_message_at, None);
    assert_eq!(summaries[0].last_reply_at, None);
}

#[test]
fn the_title_of_one_session_does_not_leak_into_another() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let s1 = SessionId::new("story_00000001");
    let s2 = SessionId::new("story_00000002");

    repo.ensure_session(&s1, "世界甲").expect("ensure s1");
    repo.ensure_session(&s2, "世界乙").expect("ensure s2");

    say(&mut repo, &s1, &user(), SourceType::UserMessage, "一");
    say(&mut repo, &s2, &user(), SourceType::UserMessage, "二");

    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 2);
    let titles: Vec<&str> = summaries.iter().map(|s| s.title.as_str()).collect();
    assert!(
        titles.contains(&"世界甲"),
        "世界甲 must appear, got {titles:?}"
    );
    assert!(
        titles.contains(&"世界乙"),
        "世界乙 must appear, got {titles:?}"
    );
}

#[test]
fn turn_count_is_still_reported() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");
    let mut repo = open(&path);

    let session = SessionId::new("story_00000001");
    repo.ensure_session(&session, "世界1").expect("ensure");
    say(&mut repo, &session, &user(), SourceType::UserMessage, "一");
    say(
        &mut repo,
        &session,
        &character(),
        SourceType::CharacterMessage,
        "答一",
    );
    say(&mut repo, &session, &user(), SourceType::UserMessage, "二");

    let summaries = summarize_sessions(&repo).expect("summarize");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].turn_count, 3);
}

// ---------------------------------------------------------------------------
// A silent world is still in the list
// ---------------------------------------------------------------------------

/// 「开了世界没说话就关掉」的那个世界，**下次打开列表它必须还在**。
///
/// Hark 在 #27 验收时提的：`summarize_sessions` 遍历的是 `store.sessions()`，
/// 而它**只含有发言的会话**（从 `turns` 推出来的）—— 于是沉默的世界
/// 从列表里消失，用户明明开过局，世界却凭空不见了。
///
/// 判据：`session_rows()` 读的是 `sessions` 表，**沉默世界也在里面**。
#[test]
fn a_silent_world_is_still_in_the_list() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    {
        let mut repo = open(&path);
        // 开一个世界，但**一句话不说**。
        let silent = SessionId::new("story_00000001");
        ensure_session_row(&mut repo, &silent, "").expect("ensure");
        // 另一个世界说了话，用来对照。
        let spoken = SessionId::new("story_00000002");
        ensure_session_row(&mut repo, &spoken, "").expect("ensure");
        say(&mut repo, &spoken, &user(), SourceType::UserMessage, "一");
    }

    let repo = open(&path);
    let summaries = summarize_sessions(&repo).expect("summarize");

    let ids: Vec<&str> = summaries.iter().map(|s| s.session_id.as_str()).collect();
    assert!(
        ids.contains(&"story_00000001"),
        "沉默的世界必须在列表里：{ids:?}"
    );
    assert!(
        ids.contains(&"story_00000002"),
        "说过话的世界当然也在：{ids:?}"
    );

    // 沉默的那个：0 轮，但有名字、有行。
    let silent = summaries
        .iter()
        .find(|s| s.session_id == "story_00000001")
        .expect("沉默的世界");
    assert_eq!(silent.turn_count, 0, "它没说过话");
    assert!(!silent.title.is_empty(), "但它有名字：{:?}", silent);
}

/// 沉默的世界**不能跟说话的世界重名**。
///
/// 兜底名分配要把表里的名字都算成「已用」—— 而沉默的世界**在表里**，
/// 它的名字同样是已占的。
#[test]
fn a_silent_world_does_not_take_a_name_that_is_taken() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("story.db");

    {
        let mut repo = open(&path);
        let silent = SessionId::new("story_00000001");
        ensure_session_row(&mut repo, &silent, "").expect("ensure");
        // 一个**没有 sessions 行**的孤儿会话（有发言但没行）。
        let conn = rusqlite::Connection::open(&path).expect("raw conn");
        let seq: i64 = conn
            .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute(
            "INSERT INTO turns (id, session, speaker, kind, body, attempt, seq, created_at, tool_calls) \
             VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, '', '[]')",
            rusqlite::params![
                format!("turn_manual_{seq}"),
                "story_00000002",
                "user_00000001",
                "UserMessage",
                "孤儿会话",
                seq,
            ],
        )
        .unwrap();
    }

    let repo = open(&path);
    let summaries = summarize_sessions(&repo).expect("summarize");
    let mut titles: Vec<&str> = summaries.iter().map(|s| s.title.as_str()).collect();
    titles.sort_unstable();
    titles.dedup();
    assert_eq!(
        titles.len(),
        summaries.len(),
        "两个世界不能同名：{titles:?}"
    );
}

#[test]
fn a_new_session_hands_back_the_title_it_wrote() {
    // 地图骨架要用这个标题当 realm 名。调用方若能拿到它，就不该再去
    // 表里算一次 `next_world_name` —— 那一行已经在表里，重算会跳过它，
    // 结果是世界叫「世界1」、场景根叫「世界2」。
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = open(&dir.path().join("story.db"));
    let session = SessionId::new("story_00000001");

    assert_eq!(
        ensure_session_row(&mut repo, &session, "").expect("first ensure"),
        Some("世界1".to_owned()),
        "新建时交出实际写入的标题"
    );
    assert_eq!(
        ensure_session_row(&mut repo, &session, "").expect("reopen"),
        None,
        "已存在的世界不改名，也不交标题"
    );

    let named = SessionId::new("story_00000002");
    assert_eq!(
        ensure_session_row(&mut repo, &named, "自定义世界").expect("named ensure"),
        Some("自定义世界".to_owned())
    );
}
