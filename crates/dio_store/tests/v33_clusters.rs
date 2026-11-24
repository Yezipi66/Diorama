//! v33：簇。
//!
//! 簇 = 一个地方 + 一批人 + 一段时间；起点终点都是**事件**（用户换地方、有人
//! 进入用户所在处、有人离开），不是长度、不是轮。这些用例只验数据层：一张表、
//! 每行消息挂一个簇 id、以及把历史回填出来的边界对不对。
//!
//! 回填是有意「猜」的：历史写在簇存在之前，边界只能从 `state_history`（谁何时
//! 在哪）与 `turns.scene_id`（每句说在哪）重新推。推法就是运行时用的那个函数
//! （`dio_core::cluster::derive_spans`），所以回填出来的边界就是运行时会画的
//! 边界；没有移动的库只有一条簇，那也是关于它的实话。

use dio_core::memory::provenance::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

const SESSION: &str = "s1";
const USER: &str = "user_00000001";
const A: &str = "char_00000002";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("the store opens")
}

fn say(repo: &mut SqliteCharacterMemoryRepository, who: &str, body: &str) {
    let kind = if who.starts_with("user_") {
        SourceType::UserMessage
    } else {
        SourceType::CharacterMessage
    };
    repo.append_turn(
        NewTurn::new(SessionId::new(SESSION), CharacterId::new(who), kind, body)
            .expect("valid turn"),
    )
    .expect("it appends");
}

fn place(
    repo: &SqliteCharacterMemoryRepository,
    who: &str,
    realm: &str,
    zone: &str,
    scene: &str,
    at_seq: u64,
) {
    let position = CharacterPosition::new(realm, zone, scene);
    repo.save_character_state(
        &SessionId::new(SESSION),
        &CharacterId::new(who),
        Some(&position),
        Some(HealthStatus::Normal),
    )
    .expect("the position is written");
    repo.append_state_history_at(
        &SessionId::new(SESSION),
        &CharacterId::new(who),
        HealthStatus::Normal,
        &position,
        "位置变化",
        at_seq,
    )
    .expect("the move is recorded");
}

fn latest_seq(repo: &SqliteCharacterMemoryRepository) -> u64 {
    repo.recent_turns(&SessionId::new(SESSION), 1)
        .expect("it reads")
        .first()
        .map(|turn| turn.seq)
        .expect("there is a turn")
}

/// 每条消息挂在哪个簇上，按 seq 排。
///
/// 归一到 `c1` / `c2` 这种与 id 无关的形状：回填出来的 id 长什么样不重要，
/// 重要的是哪几条落在同一段。
fn cluster_of(path: &std::path::Path) -> Vec<(u64, String)> {
    let conn = rusqlite::Connection::open(path).expect("raw open");
    let mut stmt = conn
        .prepare("SELECT seq, cluster_id FROM turns ORDER BY seq ASC")
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .expect("query")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("rows");
    let mut order: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (seq, id) in rows {
        assert!(!id.is_empty(), "第 {seq} 条没有簇 —— 回填漏了");
        if !order.contains(&id) {
            order.push(id.clone());
        }
        let label = format!(
            "c{}",
            order.iter().position(|seen| *seen == id).expect("seen") + 1
        );
        out.push((seq as u64, label));
    }
    out
}

fn user_version(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .expect("raw open")
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("version")
}

/// 每条簇的「因何开出来」，按起点排。
fn opened_by(path: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).expect("raw open");
    let mut stmt = conn
        .prepare("SELECT opened_by FROM clusters ORDER BY since_seq ASC")
        .expect("prepare");
    stmt.query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("rows")
}

fn build(path: &std::path::Path) {
    let mut repo = open(path);
    place(&repo, USER, "冥界", "渡口", "石阶", 0);
    place(&repo, A, "冥界", "渡口", "石阶", 0);
    say(&mut repo, USER, "船什么时候来");
    say(&mut repo, A, "今夜不来");
    //  A 走开，用户留在石阶：从下一条起换簇。
    place(&repo, A, "冥界", "渡口", "岸边", latest_seq(&repo));
    say(&mut repo, USER, "那我去岸边等");
    //  A 回来：再换一次。
    place(&repo, A, "冥界", "渡口", "石阶", latest_seq(&repo));
    say(&mut repo, A, "我回来了");
}

#[test]
fn turns_are_grouped_by_the_events_that_changed_the_room() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    build(&path);

    //  把库倒回 v32 的形状：删掉簇表与那一列，版本拨回去。重开时会跑 v33。
    {
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(
            //  先把引用这一列的索引丢掉，否则 SQLite 拒绝删列。
            "DROP INDEX IF EXISTS idx_turns_cluster; DROP INDEX IF EXISTS idx_clusters_open; DROP TABLE clusters; ALTER TABLE turns DROP COLUMN cluster_id;",
        )
        .expect("the v33 objects are gone");
        conn.pragma_update(None, "user_version", 32)
            .expect("the stamp is rewound");
    }

    let _repo = open(&path);
    assert_eq!(
        user_version(&path),
        SCHEMA_VERSION,
        "opening it runs every stage up to the head"
    );

    //  三条线：A 在、A 不在、A 又在。第二段里用户那一条自己一段。
    assert_eq!(
        cluster_of(&path),
        vec![
            (1, "c1".to_string()),
            (2, "c1".to_string()),
            (3, "c2".to_string()),
            (4, "c3".to_string()),
        ],
        "簇的边界落在事件之后的第一条消息上"
    );
    //  A 走开一次、又回来一次：两次都是「人变了、地方没变」。
    assert_eq!(
        opened_by(&path),
        vec!["start".to_string(), "cast".to_string(), "cast".to_string()],
        "两簇都是「成员变化」开出来的"
    );
}

#[test]
fn a_session_with_no_moves_is_one_cluster() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, USER, "二");
        say(&mut repo, USER, "三");
    }
    {
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_turns_cluster; DROP INDEX IF EXISTS idx_clusters_open; DROP TABLE clusters; ALTER TABLE turns DROP COLUMN cluster_id;",
        )
            .expect("the v33 objects are gone");
        conn.pragma_update(None, "user_version", 32)
            .expect("the stamp is rewound");
    }

    let _repo = open(&path);
    assert_eq!(
        cluster_of(&path),
        vec![
            (1, "c1".to_string()),
            (2, "c1".to_string()),
            (3, "c1".to_string())
        ],
        "没有事件就没有新段"
    );
}

/// 一个从旧版本升上来的库：`clusters` 表在，但没有 v37 的 `opened_by` 列，
/// 而版本号已经被盖到当前。
///
/// 这是「迁移只做了一半」的形状，来源有三种：v33/v34 时代建的库被后来的构建
/// 改过版本号；导出再导入时版本号跟着回来、表却没跟回来；还有测试夹具直接
/// 把 `user_version` 拨到头。三种都不该让 `open` 失败 —— 而这条用例之所以在，
/// 是因为它真的失败过：`table clusters has no column named opened_by`，报在
/// 第一次读簇的时候，而不是在打开的时候。
#[test]
fn a_half_migrated_clusters_table_is_repaired_on_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        place(&repo, A, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, A, "二");
    }
    {
        //  把 clusters 退回 v33 的形状：有表、有行、没有 opened_by；turns 上的
        //  索引和 cluster_id 都留着，只把版本号盖到当前。
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_clusters_open; \
             CREATE TABLE clusters_old ( \
                 id TEXT NOT NULL PRIMARY KEY, \
                 session TEXT NOT NULL, \
                 path TEXT NOT NULL, \
                 since_seq INTEGER NOT NULL, \
                 until_seq INTEGER \
             ) STRICT; \
             INSERT INTO clusters_old SELECT id, session, path, since_seq, until_seq FROM clusters; \
             DROP TABLE clusters; \
             ALTER TABLE clusters_old RENAME TO clusters; \
             CREATE INDEX IF NOT EXISTS idx_clusters_session ON clusters(session, since_seq);",
        )
        .expect("the table is back to its v33 shape");
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .expect("the stamp is left at the head");
    }

    let _repo = open(&path);

    //  打开之后必须真的能用：读到「因何开出来」这一列。
    assert_eq!(
        opened_by(&path),
        vec!["start".to_string()],
        "打开时补回 opened_by，并重推出边界"
    );
    assert_eq!(
        cluster_of(&path),
        vec![(1, "c1".to_string()), (2, "c1".to_string())],
        "两个人一直在同一处：还是一段"
    );
}

/// 运行时写入：每条新消息都有自己的簇，换人时换段。
///
/// 这条不走回填——它是新库，簇由 `insert_turn` 在同一事务里解析出来。
#[test]
fn a_new_turn_lands_in_the_cluster_that_is_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        place(&repo, A, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, A, "二");
        //  A 走开：从下一条起是新的一段。
        place(&repo, A, "冥界", "渡口", "岸边", latest_seq(&repo));
        say(&mut repo, USER, "三");
    }

    assert_eq!(
        cluster_of(&path),
        vec![
            (1, "c1".to_string()),
            (2, "c1".to_string()),
            (3, "c2".to_string()),
        ],
        "新消息必须带簇，且换人之后落在新一段"
    );

    //  id 由 seq 派生：`C-1` = 从第 1 条开始，`C-3` = 从第 3 条开始。
    //  全库唯一的 seq 让前缀（会话）变得多余，排序也天然对。
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    let mut stmt = conn
        .prepare("SELECT id FROM clusters ORDER BY since_seq ASC")
        .expect("prepare");
    let ids: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("rows");
    assert_eq!(ids, vec!["C-1".to_string(), "C-3".to_string()]);
}

/// 闸门：两条不变量成立，「同簇」与「旧判定」就必然一致。
///
/// 旧判定问的是「这条消息的场景 == 观察者当时的位置」。新判定问的是「这条消息
/// 与观察者在同一簇」。两者等价，当且仅当：
///
/// 1. **每条消息的场景 == 它所属簇的路径**（消息没有说在别处）；
/// 2. **簇的路径 == 用户当时所在处**（簇跟着用户）。
///
/// 1 由候选池保证——听不见用户的人不会被选中说话；2 由 `derive_spans` 保证。
/// 这条用例把两件事都钉住，任何一边漂了都会红。
#[test]
fn the_cluster_carries_where_the_user_stood_and_the_line_was_said_there() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        place(&repo, A, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        say(&mut repo, A, "二");
        place(&repo, A, "冥界", "渡口", "岸边", latest_seq(&repo));
        say(&mut repo, USER, "三");
        place(&repo, A, "冥界", "渡口", "石阶", latest_seq(&repo));
        say(&mut repo, A, "四");
    }

    let repo = open(&path);
    let session = SessionId::new(SESSION);
    let turns = repo.recent_turns(&session, 100).expect("it reads");
    let user_trail = dio_core::memory::SceneTrail::new(
        repo.scene_trail(&session, &CharacterId::new(USER))
            .expect("it reads"),
        "",
    );

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    for turn in &turns {
        let (cluster_path, since_seq, until_seq): (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT c.path, c.since_seq, c.until_seq FROM turns t \
                 JOIN clusters c ON c.id = t.cluster_id WHERE t.id = ?1",
                [turn.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("every turn joins a cluster");
        assert!(
            since_seq as u64 <= turn.seq
                && until_seq.map_or(true, |until| turn.seq <= until as u64),
            "第 {} 条落在簇的区间之外：{}..{:?}",
            turn.seq,
            since_seq,
            until_seq
        );
        assert_eq!(
            cluster_path,
            user_trail.scene_at(turn.seq),
            "簇的路径必须是用户在第 {} 条时所在处",
            turn.seq
        );
        assert_eq!(
            turn.scene_id, cluster_path,
            "第 {} 条说在 {:?}，却落在路径为 {:?} 的簇里 —— 消息说在了别处",
            turn.seq, turn.scene_id, cluster_path
        );
    }
}

/// 一起走：地方变了、人没变 → `scene`。
#[test]
fn moving_together_opens_a_scene_change() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        place(&repo, A, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        //  两个人一起挪到岸边：同一条簇的人没变，只是地方变了。
        let at = latest_seq(&repo);
        place(&repo, USER, "冥界", "渡口", "岸边", at);
        place(&repo, A, "冥界", "渡口", "岸边", at);
        say(&mut repo, A, "二");
    }

    assert_eq!(
        opened_by(&path),
        vec!["start".to_string(), "scene".to_string()],
        "第二簇是「场景变化」开出来的"
    );
    assert_eq!(
        cluster_of(&path),
        vec![(1, "c1".to_string()), (2, "c2".to_string())],
        "而且它确实是新的一段"
    );
}

/// 一个人走：地方变了、跟着的人也变了 → `both`。
#[test]
fn leaving_the_others_behind_opens_a_both_change() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "冥界", "渡口", "石阶", 0);
        place(&repo, A, "冥界", "渡口", "石阶", 0);
        say(&mut repo, USER, "一");
        //  用户自己走到岸边，A 留在石阶：地方变了，同行的人也变了。
        place(&repo, USER, "冥界", "渡口", "岸边", latest_seq(&repo));
        say(&mut repo, USER, "二");
    }

    assert_eq!(
        opened_by(&path),
        vec!["start".to_string(), "both".to_string()],
        "第二簇是「两者都变」开出来的"
    );
}

/// `@` 强拉出的远程消息：`scene_id` 是说话人自己的站位，`cluster_id` 却是
/// 玩家所在段（归属按玩家占用解析）——两者分叉是**已知**的（story11 实测）。
///
/// 这个用例钉两件事：分叉本身（别再有人以为「消息说在簇路径上」永远成立），
/// 以及经历判定以 `scene_id` 为准 —— 玩家处的人听不见远程的这条，尽管它
/// 落在玩家的簇里。谁要拿「簇成员」当筛子，这里就是反例。
#[test]
fn a_remote_message_lands_in_the_players_span_but_the_scene_rule_still_drops_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("story.db");
    {
        let mut repo = open(&path);
        place(&repo, USER, "城", "钟楼", "夜", 0);
        place(&repo, A, "城", "酒馆", "夜", 0);
        say(&mut repo, USER, "第一句");
        say(&mut repo, A, "远在酒馆的一声");
    }

    //  占用（玩家在哪、那处有谁）没变，远程消息不换段 —— 它落进玩家所在段。
    assert_eq!(
        cluster_of(&path),
        vec![(1, "c1".to_owned()), (2, "c1".to_owned())],
        "远程消息挂在玩家所在段上"
    );

    let repo = open(&path);
    let turns = repo
        .recent_turns(&SessionId::new(SESSION), 10)
        .expect("it reads");
    assert_eq!(
        turns[1].scene_id, "城/酒馆/夜",
        "scene_id 是说话人自己的站位，与簇路径（城/钟楼/夜）不一致"
    );

    //  经历判定看 scene_id：玩家在钟楼，听不见酒馆的这一条。
    let stops = repo
        .scene_trail(&SessionId::new(SESSION), &CharacterId::new(USER))
        .expect("trail");
    let trail = dio_core::memory::SceneTrail::new(stops, "城/钟楼/夜");
    let verdicts = dio_core::memory::judge_turns(&CharacterId::new(USER), &turns, &trail);
    assert!(verdicts[0].1.is_visible(), "自己说的那条在场");
    assert!(
        !verdicts[1].1.is_visible(),
        "远程的这条被场景判定挡掉 —— 簇成员不是筛子"
    );
}
