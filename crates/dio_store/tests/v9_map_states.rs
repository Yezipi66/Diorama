mod common;

use dio_core::session::{CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn raw_conn(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

fn table_count(conn: &rusqlite::Connection, table: &str) -> i64 {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='{table}'"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn session_id() -> SessionId {
    SessionId::new("s1")
}

/// 建出 `sessions` 行。
///
/// v27 起 `map_states.session` 是 `REFERENCES sessions(session)`，所以地图写入
/// 要求世界先存在 —— 这不是新增的仪式，它是外键本来该有的样子：v9 的表没有这层
/// 约束，往一个不存在的世界写地图只会得到一张永远读不出来的地图。
fn ensure_world(repo: &mut SqliteCharacterMemoryRepository, session: &str) {
    dio_core::transcript::TranscriptStore::ensure_session(
        repo,
        &SessionId::new(session),
        &format!("世界 {session}"),
    )
    .unwrap();
}

fn char_id() -> CharacterId {
    CharacterId::new("char_00000001")
}

#[test]
fn fresh_database_carries_all_tables_through_v9() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");

    let repo = open(&path);
    repo.save_character_state(
        &session_id(),
        &char_id(),
        None,
        Some(dio_core::session::position::HealthStatus::Normal),
    )
    .unwrap();

    let conn = raw_conn(&path);

    // All prior tables still exist.
    assert_eq!(table_count(&conn, "id_counters"), 1);
    assert_eq!(table_count(&conn, "memories"), 1);
    assert_eq!(table_count(&conn, "revisions"), 1);
    assert_eq!(table_count(&conn, "turns"), 1);
    assert_eq!(table_count(&conn, "marked_memories"), 1);
    assert_eq!(table_count(&conn, "state_history"), 1);
    assert_eq!(table_count(&conn, "character_states"), 1);

    // New v9 tables exist.
    assert_eq!(table_count(&conn, "map_states"), 1);
    assert_eq!(table_count(&conn, "pending_map_changes"), 1);
}

#[test]
fn v8_to_v9_upgrade_path_preserves_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");

    // Create a v8 database using cumulative schema up to v8, then stamp version.
    {
        let conn = raw_conn(&path);
        conn.execute_batch(SCHEMA_V8_CUMULATIVE).unwrap();
        conn.pragma_update(None, "user_version", 8).unwrap();
        conn.execute(
            "INSERT INTO character_states (session, character, health, realm, zone, scene, detail, updated_at)
             VALUES ('s1', 'c1', 'Normal', 'realm', 'zone', 'scene', '', '0')",
            [],
        ).unwrap();
        conn.execute(
            "INSERT INTO marked_memories (session, character, body, reason, turn_seq, created_at, consumed)
             VALUES ('s1', 'c1', 'body', 'reason', 1, '0', 0)",
            [],
        ).unwrap();
    }

    // Open via repo: should migrate all the way to the current version.
    let mut repo = open(&path);
    let conn = raw_conn(&path);
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    // debt-2 phase 5 → v10, phase 6 → v11, phase 8 → v12, phase 1 → v13,
    // phase 2 → v14: the migration is cumulative, so a v8 database now lands on
    // 14 (v9 through v14 all applied), not 9. Asserting the exact current
    // version rather than `>= 9` keeps this test honest about the whole chain
    // running — and means the next stage author cannot skip this file.
    assert_eq!(version, dio_store::sqlite::SCHEMA_VERSION);
    // The comment above explains the intent - "the next stage author cannot
    // skip this file" - and the literal next to it defeated it: every later
    // migration turns this red, and the only edit a bump invites is deletion,
    // which removes exactly the check the comment promises. A version that fell
    // *below* the head is the failure worth naming, so that is what it says.
    assert!(
        version >= 9,
        "a v8 database must land at v9 or later, not below: {version}"
    );

    // v8 data preserved.
    assert_eq!(
        table_count(&conn, "divergence_counters"),
        1,
        "v11's table exists on the migrated database too"
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM marked_memories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);

    // v9 tables exist.
    assert_eq!(table_count(&conn, "map_states"), 1);
    assert_eq!(table_count(&conn, "pending_map_changes"), 1);

    // Can use v9 API.
    dio_core::transcript::TranscriptStore::ensure_session(
        &mut repo,
        &SessionId::new("s1"),
        "世界 s1",
    )
    .unwrap();
    repo.insert_map_state("s1", 1, "map_test", None, "Test Realm", None, "test")
        .unwrap();
    let state = repo.load_map_state("s1", "map_test").unwrap().unwrap();
    assert_eq!(state.name, "Test Realm");
    assert_eq!(state.layer, 1);
}

/// Cumulative schema up to v8 (idempotent: safe to re-run).
const SCHEMA_V8_CUMULATIVE: &str = r#"
CREATE TABLE IF NOT EXISTS id_counters (
    kind TEXT NOT NULL PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'committed',
    head_revision INTEGER,
    scope TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_memories_scope ON memories(session, character);

CREATE TABLE IF NOT EXISTS revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    memory INTEGER NOT NULL,
    content_body TEXT NOT NULL,
    content_categories TEXT NOT NULL DEFAULT '',
    subject_ref TEXT NOT NULL DEFAULT '',
    source_kind TEXT NOT NULL DEFAULT '',
    source_scope TEXT NOT NULL DEFAULT '',
    written_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_revisions_memory ON revisions(memory);

CREATE TABLE IF NOT EXISTS turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    speaker TEXT NOT NULL,
    text TEXT NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_turns_session ON turns(session);

CREATE TABLE IF NOT EXISTS marked_memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    body TEXT NOT NULL,
    reason TEXT NOT NULL,
    turn_seq INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS idx_marked_scope ON marked_memories(session, character, consumed);

CREATE TABLE IF NOT EXISTS state_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    health TEXT NOT NULL,
    realm TEXT NOT NULL,
    zone TEXT NOT NULL,
    scene TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    changed_at TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS idx_state_history_scope ON state_history(session, character);

CREATE TABLE IF NOT EXISTS character_states (
    session TEXT NOT NULL,
    character TEXT NOT NULL,
    health TEXT NOT NULL DEFAULT 'Normal',
    realm TEXT NOT NULL DEFAULT '',
    zone TEXT NOT NULL DEFAULT '',
    scene TEXT NOT NULL DEFAULT '',
    detail TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (session, character)
) STRICT;
"#;

#[test]
fn insert_and_load_map_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    // Insert hierarchy.
    repo.insert_map_state("s1", 1, "realm_1", None, "江湖", Some("广阔天地"), "tmpl")
        .unwrap();
    repo.insert_map_state(
        "s1",
        2,
        "zone_1",
        Some("realm_1"),
        "长安",
        Some("都城"),
        "tmpl",
    )
    .unwrap();
    repo.insert_map_state("s1", 3, "scene_1", Some("zone_1"), "酒馆", None, "tmpl")
        .unwrap();

    // Load by id.
    let realm = repo.load_map_state("s1", "realm_1").unwrap().unwrap();
    assert_eq!(realm.name, "江湖");
    assert_eq!(realm.layer, 1);

    // List children.
    let zones = repo.list_map_children("s1", "realm_1").unwrap();
    assert_eq!(zones.len(), 1);
    assert_eq!(zones[0].name, "长安");

    let scenes = repo.list_map_children("s1", "zone_1").unwrap();
    assert_eq!(scenes.len(), 1);
    assert_eq!(scenes[0].name, "酒馆");

    // List by layer.
    let all_realms = repo.list_map_by_layer("s1", 1).unwrap();
    assert_eq!(all_realms.len(), 1);

    // Non-existent.
    assert!(repo.load_map_state("s1", "nonexistent").unwrap().is_none());
}

#[test]
fn seal_map_state_soft_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    repo.insert_map_state("s1", 1, "realm_x", None, "X", None, "tmpl")
        .unwrap();
    repo.seal_map_state("s1", "realm_x").unwrap();

    // Still loadable, but status changes.
    let state = repo.load_map_state("s1", "realm_x").unwrap().unwrap();
    assert_eq!(state.status, "sealed");

    // list_map_by_layer only returns active.
    let active = repo.list_map_by_layer("s1", 1).unwrap();
    assert!(active.is_empty());
}

#[test]
fn pending_map_change_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    // Propose a zone.
    let id = repo
        .add_pending_map_change(
            "s1",
            2,
            "add",
            Some("realm_1"),
            "洛阳",
            Some("第二主城"),
            "map",
            "",
        )
        .unwrap();
    assert!(id > 0);

    // List pending.
    let pending = repo.list_pending_map_changes("s1").unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].name, "洛阳");
    assert_eq!(pending[0].reason, "第二主城");

    // Latest.
    let latest = repo.latest_pending_change("s1").unwrap().unwrap();
    assert_eq!(latest.id, id);

    // Approve.
    repo.approve_pending_change("s1", id).unwrap();

    // No longer pending.
    assert!(repo.list_pending_map_changes("s1").unwrap().is_empty());

    // Map state exists.
    let state = repo.load_map_state("s1", "map_00000001").unwrap().unwrap();
    assert_eq!(state.name, "洛阳");
    assert_eq!(state.parent_id, "realm_1");
    assert_eq!(state.source, "state_llm");
}

#[test]
fn reject_pending_change_deletes_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    let id = repo
        .add_pending_map_change("s1", 2, "add", Some("realm_1"), "X", None, "map", "")
        .unwrap();

    repo.reject_pending_change("s1", id).unwrap();

    assert!(repo.list_pending_map_changes("s1").unwrap().is_empty());
    assert!(repo.latest_pending_change("s1").unwrap().is_none());
}

#[test]
fn idempotent_insert() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");

    repo.insert_map_state("s1", 1, "realm_y", None, "Y", None, "tmpl")
        .unwrap();
    repo.insert_map_state("s1", 1, "realm_y", None, "Y-renamed", None, "tmpl")
        .unwrap(); // conflict, no-op

    let state = repo.load_map_state("s1", "realm_y").unwrap().unwrap();
    assert_eq!(state.name, "Y"); // original name preserved
}

// ---------------------------------------------------------------------------
// #60: 一个世界一张地图
//
// 下面的测试不是「v9 API 仍然能用」的回归，它们断言的是 #60 的裁决本身：
// 地图属于世界。v9 的表没有 session 列，所以上面所有测试在改动前都能用一个
// 「全局地图」通过 —— 那正是 bug。这些测试在两个世界里各写一遍，看它们是否
// 还互相干扰。
// ---------------------------------------------------------------------------

/// 两个世界各有一个同名 realm，各自读各自的那一个。
///
/// 这是 #60 的核心：v9 的 `map_states.id` 是全局 `PRIMARY KEY`，所以第二个世界
/// 写 `realm_1` 会撞上第一个世界的行 —— 那时 `insert_map_state` 的
/// `ON CONFLICT DO NOTHING` 会让它**静默不写**，然后第二个世界读到第一个世界的
/// 地图。现在 `PRIMARY KEY (session, id)`，两行并存，读的时候按 session 分开。
#[test]
fn two_worlds_keep_their_own_realm_with_the_same_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    ensure_world(&mut repo, "s2");

    repo.insert_map_state("s1", 1, "realm_1", None, "江湖", None, "tmpl")
        .unwrap();
    repo.insert_map_state("s2", 1, "realm_1", None, "赛博城", None, "tmpl")
        .unwrap();

    let a = repo.load_map_state("s1", "realm_1").unwrap().unwrap();
    let b = repo.load_map_state("s2", "realm_1").unwrap().unwrap();
    assert_eq!(a.name, "江湖");
    assert_eq!(b.name, "赛博城");

    // Each world's realm has exactly one zone child.
    repo.insert_map_state("s1", 2, "zone_1", Some("realm_1"), "长安", None, "tmpl")
        .unwrap();
    repo.insert_map_state("s2", 2, "zone_1", Some("realm_1"), "霓虹街区", None, "tmpl")
        .unwrap();
    assert_eq!(repo.list_map_children("s1", "realm_1").unwrap().len(), 1);
    assert_eq!(repo.list_map_children("s2", "realm_1").unwrap().len(), 1);

    // list_by_layer is per world too, not the union.
    assert_eq!(repo.list_map_by_layer("s1", 1).unwrap().len(), 1);
    assert_eq!(repo.list_map_by_layer("s2", 1).unwrap().len(), 1);
}

/// 一个世界的待审批列表里看不到另一个世界的变更。
///
/// v9 这条是全库 `ORDER BY id DESC`，所以两个世界的待审批混在一张表里，前端
/// `/pending` 会把另一个世界的东西也列出来让用户批。
#[test]
fn pending_changes_are_scoped_to_one_world() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    ensure_world(&mut repo, "s2");

    let a = repo
        .add_pending_map_change(
            "s1",
            2,
            "add",
            Some("realm_1"),
            "洛阳",
            Some("第二主城"),
            "map",
            "",
        )
        .unwrap();
    let b = repo
        .add_pending_map_change("s2", 2, "add", Some("realm_1"), "数据尖塔", None, "map", "")
        .unwrap();

    let s1_pending = repo.list_pending_map_changes("s1").unwrap();
    assert_eq!(s1_pending.len(), 1);
    assert_eq!(s1_pending[0].name, "洛阳");

    let s2_pending = repo.list_pending_map_changes("s2").unwrap();
    assert_eq!(s2_pending.len(), 1);
    assert_eq!(s2_pending[0].name, "数据尖塔");

    // latest is per world as well.
    assert_eq!(repo.latest_pending_change("s1").unwrap().unwrap().id, a);
    assert_eq!(repo.latest_pending_change("s2").unwrap().unwrap().id, b);

    // Approving s1's change must not touch s2's.
    repo.approve_pending_change("s1", a).unwrap();
    assert!(repo.list_pending_map_changes("s1").unwrap().is_empty());
    assert_eq!(repo.list_pending_map_changes("s2").unwrap().len(), 1);

    // And the node it created belongs to s1 only.
    let created = repo.load_map_state("s1", "map_00000001").unwrap().unwrap();
    assert_eq!(created.name, "洛阳");
    assert!(repo.load_map_state("s2", "map_00000001").unwrap().is_none());
}

/// 同一个 id 在不同世界可以各自被 seal，互不影响。
#[test]
fn sealing_a_node_leaves_the_other_worlds_node_active() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    ensure_world(&mut repo, "s2");

    repo.insert_map_state("s1", 1, "realm_1", None, "江湖", None, "tmpl")
        .unwrap();
    repo.insert_map_state("s2", 1, "realm_1", None, "赛博城", None, "tmpl")
        .unwrap();

    repo.seal_map_state("s1", "realm_1").unwrap();

    assert_eq!(
        repo.load_map_state("s1", "realm_1")
            .unwrap()
            .unwrap()
            .status,
        "sealed"
    );
    assert_eq!(
        repo.load_map_state("s2", "realm_1")
            .unwrap()
            .unwrap()
            .status,
        "active"
    );
}

/// 外键：给一个不存在的世界写地图是错误，不是静默插入。
///
/// 这是 v27 把 `session` 变成 `REFERENCES sessions(session)` 的直接后果，也是
/// 它和「加一列」的区别：加一列的话，拼错 session 名只会得到一张永远读不出来的
/// 地图；现在它在写入时就报错。
#[test]
fn writing_a_map_for_an_unknown_world_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let repo = open(&path);

    let err = repo
        .insert_map_state("ghost", 1, "realm_1", None, "无人世界", None, "tmpl")
        .unwrap_err();
    assert!(
        matches!(err, dio_store::StoreError::Sqlite(_)),
        "expected a sqlite foreign-key error, got {err:?}"
    );
}

/// `pending_map_changes.id` 是全局唯一的 —— 这是「批准一个世界不会碰到另一个世界」
/// 的第一道防线，而它是 schema 保证的，不是 WHERE 保证的。
///
/// # 为什么值得单独测
///
/// 变异验证时把 `approve_pending_change` / `reject_pending_change` 的 WHERE 里的
/// session 摘掉，v9_map_states 全部 11 条测试**依然全绿**。原因是 AUTOINCREMENT
/// 的 id 跨世界不重合，漏 session 的写法在既有数据形状下碰不到别人的行。
/// 那不是设计在起作用，是碰巧。
///
/// 所以这里把兜底显式化：如果有人哪天改了主键形状（比如让 id 变成每个世界各自
/// 计数，看起来更干净），这条测试会先失败，逼他在改 schema 时重新面对 WHERE。
#[test]
fn pending_change_ids_are_unique_across_worlds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    ensure_world(&mut repo, "s2");

    let a = repo
        .add_pending_map_change("s1", 2, "add", Some("realm_1"), "洛阳", None, "map", "")
        .unwrap();
    let b = repo
        .add_pending_map_change("s2", 2, "add", Some("realm_1"), "数据尖塔", None, "map", "")
        .unwrap();
    assert_ne!(a, b, "AUTOINCREMENT keeps ids globally distinct");

    // And the database refuses to be talked out of that.
    let conn = rusqlite::Connection::open(&path).unwrap();
    let err = conn
        .execute(
            "INSERT INTO pending_map_changes
                (id, session, layer, action, parent_id, name, reason, proposed_at)
             VALUES (?1, 's2', 2, 'add', 'realm_1', '硬塞', '', datetime('now'))",
            rusqlite::params![a],
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("UNIQUE") || msg.contains("PRIMARY"),
        "the same id in another world must be refused, got: {msg}"
    );
}

/// 批准一个世界的变更，另一个世界的那条原地不动（含各自 realm 层）。
///
/// 这条测的是 WHERE 在**正常数据形状**下的行为：跨世界 id 不同，所以即使
/// WHERE 漏 session 也测不出来 —— 上面那条注释解释了为什么。这条仍然要留，
/// 它保证的是「批准动作本身不会顺手把别人的 pending 行带走」，将来 id 生成方式
/// 一变（比如改成每世界计数），它和上一条一起把漏洞兜住。
#[test]
fn approving_one_worlds_change_leaves_the_other_worlds_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    ensure_world(&mut repo, "s2");

    let a = repo
        .add_pending_map_change("s1", 2, "add", Some("realm_1"), "洛阳", None, "map", "")
        .unwrap();
    repo.add_pending_map_change("s2", 2, "add", Some("realm_1"), "数据尖塔", None, "map", "")
        .unwrap();

    repo.approve_pending_change("s1", a).unwrap();

    assert!(repo.list_pending_map_changes("s1").unwrap().is_empty());
    let still = repo.list_pending_map_changes("s2").unwrap();
    assert_eq!(still.len(), 1, "s2's change survived: {still:?}");
    assert_eq!(still[0].name, "数据尖塔");

    // The node approve created belongs to s1 only.
    let created = repo.load_map_state("s1", "map_00000001").unwrap().unwrap();
    assert_eq!(created.name, "洛阳");
    assert!(
        repo.load_map_state("s2", "map_00000001").unwrap().is_none(),
        "s2 must not gain s1's approved node"
    );
}

/// 重开一个已经到 v27 的库，迁移必须什么都不做。
///
/// `user_version` 可以被单独拨回去（`tool_calls_persistence` 的 v19→v20 测试就
/// 这么干），那时整条 v20..v27 链会重放。v27 的守卫只查「表在不在」是不够的 ——
/// 表在、且已经是新形状，再建一次 `map_states_new` 就撞名，第一次写这个迁移时
/// 就是这么失败的（`index idx_map_parent_v27 already exists`）。所以守卫必须查
/// 列：`session` 在 `map_states` 里，说明这库已经重建过了。
///
/// 这条测试断言的是「重放不动数据」：一个世界 v27 之后写的地图，不能因为重开
/// 就被重建动作抹掉。
#[test]
fn reopening_a_v27_database_keeps_its_map_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut repo = open(&path);
    ensure_world(&mut repo, "s1");
    repo.insert_map_state("s1", 1, "realm_1", None, "江湖", None, "tmpl")
        .unwrap();

    // Wind the version back past v27 without touching the table, then reopen.
    // This is what makes the whole migration chain from v20 replay.
    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 19)
        .unwrap();

    let repo = open(&path);
    let realm = repo.load_map_state("s1", "realm_1").unwrap();
    assert_eq!(
        realm.expect("the row survived the replay").name,
        "江湖",
        "replaying v27 must not rebuild a table that is already rebuilt"
    );
}
