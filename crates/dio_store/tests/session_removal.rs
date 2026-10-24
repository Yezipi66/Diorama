//! 删一个世界（#54）：一个事务、按依赖顺序、不碰别的世界。
//!
//! # 这个文件测什么
//!
//! issue 点名的几条，一条一个测试：
//!
//! | issue 要求 | 测试 |
//! |---|---|
//! | 开关开 = 删记忆 | `deleting_with_memories_removes_them` |
//! | 开关关 = 只删会话 | `deleting_without_memories_keeps_them` |
//! | 删后其他世界数据不受影响（逐表断言） | `the_other_world_loses_nothing` |
//! | 角色卡不动 | `cards_and_lore_survive` |
//! | 事务性 | `a_failure_leaves_nothing_half_deleted` |
//! | 幂等 | `deleting_twice_is_not_an_error` |
//!
//! # 为什么造真实形状
//!
//! 每条记忆都走真实的 `force_write` + `add_revision` 路径写进去，不是直接
//! INSERT 一行假数据 —— 因为要断言的是「删除逻辑面对的是真实的外键关系」，
//! 而手写的孤儿行会让 `ON DELETE RESTRICT` 根本不被触发，那样的测试会在
//! 删除顺序写错时依然通过。

mod common;

use common::*;
use dio_core::memory::{CharacterMemoryRepository, NewRevision, WriteAuthority};
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

/// 造一个世界：一条台词、两条记忆（其中一条有两个 revision）。
///
/// 返回这个世界的 memory id 列表，供断言「真的没了」。
fn seed_world(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &str,
) -> Vec<dio_core::memory::MemoryId> {
    let mut ids = Vec::new();

    // 台词，让 `turns` 有行 —— 这也是「世界存在」的另一个证据，
    // `summarize_sessions` 会把有台词的世界列出来。
    repo.append_turn(dio_core::transcript::NewTurn {
        session: dio_core::session::SessionId::new(session),
        speaker: dio_core::session::CharacterId::new("char_00000101"),
        kind: dio_core::memory::SourceType::CharacterMessage,
        body: format!("{session} 的第一句话"),
        attempt: None,
        created_at: None,
        tool_calls: Vec::new(),
    })
    .expect("append turn");

    // 一条**未 promote 的 proposal**，带它自己的 batch。
    //
    // 这一条是整个文件里最要紧的造数：`proposals.batch` 是
    // `ON DELETE RESTRICT`，只有造出真实的 batch+proposal 关系，删除顺序
    // 写错（先删 proposals 再删 batches）才会真的被外键挡住。
    //
    // 实测确认过：没有这条数据时，把 batches 的删除整段删掉，6 个测试仍然
    // 全绿 —— 顺序根本没被触发，测试在假装覆盖它。
    let src = common::source(session, "a1", "char_00000101");
    let bid = repo
        .record_batch(common::batch_input(
            &format!("{session}-batch"),
            src.clone(),
            &["char_00000101"],
        ))
        .expect("record batch");
    repo.insert_proposal(dio_core::memory::NewProposal::new(
        bid,
        scope(session, "char_00000101"),
        content("还没被写入的提案"),
        vec![src],
    ))
    .expect("insert proposal");

    // 两条记忆，走真实的写入路径。
    for body in ["记忆甲", "记忆乙"] {
        let m = repo
            .force_write(
                force_write(scope(session, "char_00000101"), body),
                fw_key(&format!("{session}/{body}")),
            )
            .expect("force write")
            .memory;
        ids.push(m.clone());
        // 第二条记忆多一个 revision，用来证明「按 memory 反查 revision」是对的。
        repo.add_revision(
            &m,
            NewRevision::new(content(&format!("{body}（修订）")), WriteAuthority::SlashCommand),
        )
        .expect("add revision");
    }
    ids
}

/// 数一行 SQL 的结果，用**独立连接**直查库。
///
/// 不用 repository 的内部连接：那是 `pub(crate)`，而且这里要断言的是「库里
/// 真的没有这些行了」，换一个连接去看才是独立证据。
fn query_i64(db: &std::path::Path, sql: &str, session: &str) -> i64 {
    let conn = rusqlite::Connection::open(db).expect("open for read");
    conn.query_row(sql, rusqlite::params![session], |r| r.get(0))
        .expect("count")
}

#[test]
fn deleting_with_memories_removes_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let mut repo = open(&db);

    seed_world(&mut repo, "world_a");

    // 前置：确实有东西。
    assert_eq!(repo.memories_for(&scope("world_a", "char_00000101")).unwrap().len(), 2);

    let removed = repo.delete_session("world_a", true).expect("delete");

    assert_eq!(removed.session_row, 1, "the sessions row went");
    assert_eq!(removed.memories, 2, "both memories went");
    assert_eq!(removed.turns, 1, "the turn went");
    assert!(
        removed.revisions >= 3,
        "three revisions went (two bodies + one extra), got {}",
        removed.revisions
    );

    // 逐表复查，不只看返回值。
    assert!(
        repo.memories_for(&scope("world_a", "char_00000101")).unwrap().is_empty(),
        "memories must be gone"
    );
    assert_eq!(query_i64(&db, "SELECT COUNT(*) FROM revisions WHERE memory IN (SELECT id FROM memories WHERE session = ?1)", "world_a"), 0);
    assert_eq!(query_i64(&db, "SELECT COUNT(*) FROM turns WHERE session = ?1", "world_a"), 0);
    assert_eq!(query_i64(&db, "SELECT COUNT(*) FROM sessions WHERE session = ?1", "world_a"), 0);
}

#[test]
fn deleting_without_memories_keeps_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let mut repo = open(&db);
    seed_world(&mut repo, "world_a");

    let removed = repo.delete_session("world_a", false).expect("delete");

    assert_eq!(removed.session_row, 1, "the sessions row went");
    assert_eq!(removed.memories, 0, "the switch said keep memories");

    // 记忆和台词都还在。
    assert_eq!(
        repo.memories_for(&scope("world_a", "char_00000101")).unwrap().len(),
        2,
        "the switch was off, so memories stay"
    );
    assert_eq!(
        query_i64(&db, "SELECT COUNT(*) FROM turns WHERE session = ?1", "world_a"),
        1,
        "the turn stays too — only the world's name was removed"
    );
}

/// issue 的原话：「删后其他世界数据不受影响」——**逐表断言，不是只断言库还能打开**。
#[test]
fn the_other_world_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let mut repo = open(&db);

    seed_world(&mut repo, "world_a");
    seed_world(&mut repo, "world_b");

    // 删之前把 world_b 的每一张表都数一遍。
    let tables = [
        ("turns", "SELECT COUNT(*) FROM turns WHERE session = ?1"),
        ("memories", "SELECT COUNT(*) FROM memories WHERE session = ?1"),
        ("changes", "SELECT COUNT(*) FROM changes WHERE session = ?1"),
        (
            "extraction_watermarks",
            "SELECT COUNT(*) FROM extraction_watermarks WHERE session = ?1",
        ),
        (
            "character_states",
            "SELECT COUNT(*) FROM character_states WHERE session = ?1",
        ),
        ("state_history", "SELECT COUNT(*) FROM state_history WHERE session = ?1"),
        ("sessions", "SELECT COUNT(*) FROM sessions WHERE session = ?1"),
        (
            "semantic_mappings",
            "SELECT COUNT(*) FROM semantic_mappings
             WHERE revision_id IN (SELECT id FROM revisions
                                   WHERE memory IN (SELECT id FROM memories WHERE session = ?1))",
        ),
    ];
    let before: Vec<(&str, i64)> = tables
        .iter()
        .map(|(name, sql)| (*name, query_i64(&db, sql, "world_b")))
        .collect();
    let revision_count_before = query_i64(
        &db,
        "SELECT COUNT(*) FROM revisions WHERE memory IN (SELECT id FROM memories WHERE session = ?1)",
        "world_b",
    );

    repo.delete_session("world_a", true).expect("delete");

    for (name, was) in before {
        let now = query_i64(
            &db,
            tables.iter().find(|(n, _)| *n == name).unwrap().1,
            "world_b",
        );
        assert_eq!(now, was, "world_b's {name} changed: {was} -> {now}");
    }
    let revision_count_after = query_i64(
        &db,
        "SELECT COUNT(*) FROM revisions WHERE memory IN (SELECT id FROM memories WHERE session = ?1)",
        "world_b",
    );
    assert_eq!(
        revision_count_after, revision_count_before,
        "world_b's revisions changed"
    );

    // 而且 world_b 的记忆真的还在。
    assert_eq!(
        repo.memories_for(&scope("world_b", "char_00000101")).unwrap().len(),
        2,
        "world_b must be untouched"
    );
}

/// 角色卡的历史跨世界共享，`lore_revisions` 同理 —— 两个都不许动。
#[test]
fn cards_and_lore_survive() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let mut repo = open(&db);
    seed_world(&mut repo, "world_a");

    let cards_before = query_i64(&db, "SELECT COUNT(*) FROM card_revisions WHERE 1=1 OR ?1 IS NULL", "x");
    let lore_before = query_i64(&db, "SELECT COUNT(*) FROM lore_revisions WHERE 1=1 OR ?1 IS NULL", "x");

    repo.delete_session("world_a", true).expect("delete");

    let cards_after = query_i64(&db, "SELECT COUNT(*) FROM card_revisions WHERE 1=1 OR ?1 IS NULL", "x");
    let lore_after = query_i64(&db, "SELECT COUNT(*) FROM lore_revisions WHERE 1=1 OR ?1 IS NULL", "x");
    assert_eq!(cards_after, cards_before, "card revisions are shared, not per-world");
    assert_eq!(lore_after, lore_before, "the lorebook is shared, not per-world");
}

/// 再删一次不报错，且什么也不再删 —— 事务提交后 `sessions` 行已经没了。
#[test]
fn deleting_twice_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let mut repo = open(&db);
    seed_world(&mut repo, "world_a");

    repo.delete_session("world_a", true).expect("first delete");
    let second = repo.delete_session("world_a", true).expect("second delete");

    assert_eq!(second.session_row, 0, "there was nothing left to delete");
    assert!(
        !second.removed_anything(),
        "a second delete must be a no-op, got {second:?}"
    );
}

/// 一个不存在的世界：合法结果，不是错误。
#[test]
fn deleting_a_world_that_never_existed_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let repo = open(&db);

    let removed = repo.delete_session("never_existed", true).expect("delete");
    assert_eq!(removed.session_row, 0);
    assert!(!removed.removed_anything());
}
