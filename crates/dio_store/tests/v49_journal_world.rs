//! v49：世界数据进流水账 —— 结算点、世界时钟、幕、地图、待审提议、章节、设定集；
//! 以及写闸：来源发言已删除的写入整次拒绝（契约 §5.12）。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_store::{
    RetractPolicy, SqliteCharacterMemoryRepository, StateActor, StateSource, SCHEMA_VERSION,
};

const S: &str = "story_00000001";
const A: &str = "char_00000001";

fn open() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
    (repo, dir)
}

fn sid() -> SessionId {
    SessionId::new(S)
}

fn say(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> String {
    repo.append_turn(
        NewTurn::new(
            sid(),
            CharacterId::new(A),
            SourceType::CharacterMessage,
            body,
        )
        .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_owned()
}

fn delete(repo: &mut SqliteCharacterMemoryRepository, ids: &[&str]) {
    for id in ids {
        repo.supersede_turn(&TurnId::new(*id), &TurnId::new("deleted"))
            .unwrap();
    }
    let turns: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    repo.retract_turns(&sid(), &turns, RetractPolicy::default(), "删除发言")
        .unwrap();
}

fn undelete(repo: &SqliteCharacterMemoryRepository, dir: &tempfile::TempDir, ids: &[&str]) {
    let conn = rusqlite::Connection::open(dir.path().join("store.db")).unwrap();
    for id in ids {
        conn.execute("UPDATE turns SET superseded_by = '' WHERE id = ?1", [id])
            .unwrap();
    }
    let turns: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    repo.unretract_turns(&sid(), &turns, RetractPolicy::default(), "恢复")
        .unwrap();
}

fn llm(turns: &[&str]) -> StateSource {
    StateSource::new(StateActor::StateLlm, turns.iter().copied())
}

#[test]
fn a_fresh_store_is_v49_with_a_retracted_column_on_lore_revisions() {
    let (_repo, dir) = open();
    let conn = rusqlite::Connection::open(dir.path().join("store.db")).unwrap();
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 49);
    let col: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('lore_revisions') WHERE name='retracted_at'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(col, 1);
}

#[test]
fn a_v48_database_gains_the_column_and_keeps_its_lore() {
    let (repo, dir) = open();
    let book = Lorebook::with_entry(LoreEntry::new("e1", "灵气", "此界有灵气。", Vec::new()));
    repo.write_lorebook(&sid(), &book, "设定", 1).unwrap();
    drop(repo);
    let path = dir.path().join("store.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE lore_revisions DROP COLUMN retracted_at; PRAGMA user_version = 48;",
        )
        .unwrap();
    }
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
    assert_eq!(repo.read_lorebook(&sid()).unwrap(), book);
}

#[test]
fn every_world_writer_is_journaled_with_its_actor_and_sources() {
    let (mut repo, _d) = open();
    let t = say(&mut repo, "天亮了。");
    repo.record_settlement_by(&sid(), 1, &t, 1, &llm(&[&t]))
        .unwrap();
    repo.set_world_clock_by(&sid(), "清晨", &t, &llm(&[&t]))
        .unwrap();
    repo.record_story_act_by(&sid(), 1, "第一幕", &t, &StateSource::user())
        .unwrap();
    repo.insert_map_state(S, 1, "seed_realm:人界", None, "人界", None, "tmpl")
        .unwrap();
    let pid = repo
        .add_pending_map_change_by(
            S,
            2,
            "add",
            Some("seed_realm:人界"),
            "人界/长街/码头",
            None,
            "move",
            A,
            &StateSource::new(StateActor::SelfWrite, [t.as_str()]),
        )
        .unwrap();
    repo.approve_pending_change(S, pid).unwrap();

    let journal = repo.state_journal(&sid()).unwrap();
    let find = |table: &str| -> Vec<(String, Vec<String>)> {
        journal
            .iter()
            .filter(|e| e.table_name == table)
            .map(|e| (e.actor.clone(), e.sources.clone()))
            .collect()
    };
    assert_eq!(
        find("world_settlements"),
        vec![("state_llm".to_string(), vec![t.clone()])]
    );
    assert_eq!(
        find("world_clock"),
        vec![("state_llm".to_string(), vec![t.clone()])]
    );
    assert_eq!(find("story_acts"), vec![("user".to_string(), vec![])]);
    assert_eq!(
        find("pending_map_changes"),
        vec![
            ("self".to_string(), vec![t.clone()]),
            ("approved".to_string(), vec![]),
        ]
    );
    assert_eq!(
        find("map_states"),
        vec![
            ("system".to_string(), vec![]),
            ("approved".to_string(), vec![]),
        ]
    );
    let clock = journal
        .iter()
        .find(|e| e.table_name == "world_clock")
        .unwrap();
    assert_eq!(clock.field, "in_story_time", "时钟是单值字段");
    assert_eq!(clock.before, None);
}

#[test]
fn the_clock_keeps_the_latest_live_value_and_falls_back_to_the_earliest_before() {
    let (mut repo, dir) = open();
    repo.set_world_clock_by(&sid(), "清晨", "", &StateSource::system())
        .unwrap();
    let five = say(&mut repo, "到了正午。");
    repo.set_world_clock_by(&sid(), "正午", &five, &llm(&[&five]))
        .unwrap();
    let eight = say(&mut repo, "天黑了。");
    repo.set_world_clock_by(&sid(), "黄昏", &eight, &llm(&[&eight]))
        .unwrap();
    let now = |r: &SqliteCharacterMemoryRepository| r.story_ruler(&sid()).in_story_time;

    delete(&mut repo, &[&five]);
    assert_eq!(now(&repo).as_deref(), Some("黄昏"), "A→B 删了，B→C 还在");
    delete(&mut repo, &[&eight]);
    assert_eq!(now(&repo).as_deref(), Some("清晨"));
    undelete(&repo, &dir, &[&five]);
    assert_eq!(now(&repo).as_deref(), Some("正午"));
    undelete(&repo, &dir, &[&eight]);
    assert_eq!(now(&repo).as_deref(), Some("黄昏"));
}

#[test]
fn restoring_one_source_of_a_two_source_write_keeps_it_retracted() {
    let (mut repo, dir) = open();
    let a = say(&mut repo, "甲。");
    let b = say(&mut repo, "乙。");
    repo.record_story_act_by(&sid(), 1, "第一幕", &a, &llm(&[&a, &b]))
        .unwrap();
    delete(&mut repo, &[&a]);
    delete(&mut repo, &[&b]);
    undelete(&repo, &dir, &[&a]);
    assert!(repo.story_ruler(&sid()).act.is_none());
    undelete(&repo, &dir, &[&b]);
    assert_eq!(repo.story_ruler(&sid()).act.unwrap().title, "第一幕");
}

#[test]
fn a_hidden_lore_version_is_skipped_and_its_number_is_not_reused() {
    let (mut repo, dir) = open();
    let v0 = Lorebook::with_entry(LoreEntry::new("e1", "灵气", "此界有灵气。", Vec::new()));
    let v1 = Lorebook::with_entry(LoreEntry::new("e1", "灵气", "此界灵气枯竭。", Vec::new()));
    repo.write_lorebook(&sid(), &v0, "设定", 1).unwrap();
    repo.write_lorebook(&sid(), &v1, "改设定", 2).unwrap();
    //  现在没有由发言写设定集的入口：手工给第二版的流水挂一条发言来源，验证链的撤回。
    let t = say(&mut repo, "灵气没了。");
    {
        let conn = rusqlite::Connection::open(dir.path().join("store.db")).unwrap();
        conn.execute(
            "INSERT INTO state_journal_sources (journal_id, turn) \
             SELECT id, ?1 FROM state_journal WHERE table_name = 'lore_revisions' \
             AND after_json = '1'",
            [&t],
        )
        .unwrap();
    }
    delete(&mut repo, &[&t]);
    assert_eq!(repo.read_lorebook(&sid()).unwrap(), v0);
    assert_eq!(repo.load_lore_revisions(&sid()).unwrap().len(), 1);
    let v2 = repo.write_lorebook(&sid(), &v1, "再改", 3).unwrap();
    assert_eq!(v2.version, 2, "藏起的 1 号不复用");
    assert_eq!(v2.parent, Some(0), "父版本是露出的头");
}

#[test]
fn the_gate_refuses_a_write_whose_source_was_deleted_and_leaves_no_trace() {
    let (mut repo, _d) = open();
    let t = say(&mut repo, "到了码头。");
    let u = say(&mut repo, "还在码头。");
    delete(&mut repo, &[&t]);
    let before = repo.state_journal(&sid()).unwrap().len();
    let err = repo
        .record_story_act_by(&sid(), 1, "码头", &t, &llm(&[&u, &t]))
        .unwrap_err();
    assert!(err.is_write_refused(), "{err}");
    assert!(dio_store::is_write_refused(&err.to_string()));
    assert!(repo.story_ruler(&sid()).act.is_none());
    assert_eq!(repo.state_journal(&sid()).unwrap().len(), before);
    assert_eq!(
        repo.dead_source_turns(&[u.clone(), t.clone()]).unwrap(),
        vec![t.clone()]
    );
    //  没有来源的写入不受影响；不是发言的 id（幂等键之类）不拦。
    repo.record_story_act_by(&sid(), 1, "码头", "", &StateSource::user())
        .unwrap();
    repo.record_story_act_by(&sid(), 2, "海上", "", &llm(&["not-a-turn"]))
        .unwrap();
}
