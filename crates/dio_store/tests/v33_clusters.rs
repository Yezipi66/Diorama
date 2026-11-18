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
    repo.append_turn(NewTurn::new(SessionId::new(SESSION), CharacterId::new(who), kind, body).expect("valid turn"))
        .expect("it appends");
}

fn place(repo: &SqliteCharacterMemoryRepository, who: &str, realm: &str, zone: &str, scene: &str, at_seq: u64) {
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
            "DROP TABLE clusters; ALTER TABLE turns DROP COLUMN cluster_id;",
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
        conn.execute_batch("DROP TABLE clusters; ALTER TABLE turns DROP COLUMN cluster_id;")
            .expect("the v33 objects are gone");
        conn.pragma_update(None, "user_version", 32)
            .expect("the stamp is rewound");
    }

    let _repo = open(&path);
    assert_eq!(
        cluster_of(&path),
        vec![(1, "c1".to_string()), (2, "c1".to_string()), (3, "c1".to_string())],
        "没有事件就没有新段"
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
        "新消息必须带簇，且换人之后落在新的一段"
    );
}
