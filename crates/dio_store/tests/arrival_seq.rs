//! 视角的起点：一个人走进场景之前发生的事，它不知道。
//!
//! 这条规矩的原料是 `state_history.at_seq` —— 一次位置变更记住它发生在哪
//! 一轮之后。本角色现在站的地方是它最后一次到达的地方，那次到达的 seq 就是
//! 它的视角起点。
//!
//! 测试用真实形状：三个角色、一段真实对话、一次真实的位置变更，然后看窗口
//! 剩下什么。

use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
use dio_core::memory::provenance::SourceType;
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;
use std::path::PathBuf;

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("memory.db");
    Fixture { _dir: dir, db }
}

fn repo(f: &Fixture) -> SqliteCharacterMemoryRepository {
    let mut repo = SqliteCharacterMemoryRepository::open(&f.db).expect("the store opens");
    TranscriptStore::ensure_session(&mut repo, &SessionId::new("s1"), "世界 s1")
        .expect("the world is written");
    repo
}

fn turn(session: &str, speaker: &str, body: &str) -> NewTurn {
    NewTurn {
        session: SessionId::new(session),
        speaker: CharacterId::new(speaker),
        kind: SourceType::CharacterMessage,
        body: body.to_owned(),
        attempt: None,
        created_at: None,
        tool_calls: Vec::new(),
    }
}

fn pos(realm: &str, zone: &str, scene: &str) -> CharacterPosition {
    CharacterPosition::new(realm, zone, scene)
}

// ─── the store answers the question ─────────────────────────────────────────

#[test]
fn a_move_is_stamped_with_the_seq_it_happened_at() {
    let f = fixture();
    let mut repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    //  Three turns already spoken, then the ghost walks in.
    repo.append_turn(turn("s1", "char_00000004", "first"))
        .expect("it appends");
    repo.append_turn(turn("s1", "char_00000004", "second"))
        .expect("it appends");
    let newest = repo
        .append_turn(turn("s1", "char_00000004", "third"))
        .expect("it appends");
    let at_seq = repo
        .recent_turns(&session, 1)
        .expect("it reads")
        .first()
        .map(|r| r.seq)
        .expect("there is a turn");
    let _ = newest;

    let arrived = pos("冥界", "渡口", "石阶");
    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &arrived,
        "角色自述移动：过去看看",
        at_seq,
    )
    .expect("the history is recorded");

    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &arrived)
            .expect("it reads"),
        Some(at_seq),
        "the arrival is stamped with the newest turn at the time"
    );
}

#[test]
fn a_character_that_never_moved_has_no_arrival() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &pos("冥界", "渡口", "石阶"))
            .expect("it reads"),
        None,
        "never moved → the whole window is its, not nothing"
    );
}

#[test]
fn an_arrival_in_one_place_does_not_cover_another() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    let old_place = pos("冥界", "渡口", "石阶");
    let new_place = pos("冥界", "渡口", "岸边");

    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &old_place,
        "先到了石阶",
        2,
    )
    .expect("it records");
    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &new_place,
        "后来走到岸边",
        7,
    )
    .expect("it records");

    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &old_place)
            .expect("it reads"),
        Some(2)
    );
    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &new_place)
            .expect("it reads"),
        Some(7)
    );
}

#[test]
fn arriving_twice_in_the_same_place_reports_the_latest_arrival() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");
    let place = pos("冥界", "渡口", "石阶");

    for (seq, reason) in [(2, "第一次"), (9, "又回来了一次")] {
        repo.append_state_history_at(
            &session,
            &ghost,
            HealthStatus::Normal,
            &place,
            reason,
            seq,
        )
        .expect("it records");
    }

    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &place)
            .expect("it reads"),
        Some(9),
        "the newest arrival is the one that counts: what happened before it, \
         the character saw, because it was here"
    );
}

#[test]
fn a_row_written_before_the_seq_existed_degrades_to_the_beginning() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");
    let place = pos("冥界", "渡口", "石阶");

    //  The old writer: no seq, so the column takes its default of 0.
    repo.append_state_history(&session, &ghost, HealthStatus::Normal, &place, "旧的写法")
        .expect("it records");

    assert_eq!(
        repo.arrived_at_seq(&session, &ghost, &place)
            .expect("it reads"),
        Some(0),
        "0 means 'nobody recorded which turn', which shows more rather than less"
    );
}

#[test]
fn the_arrival_of_one_world_is_not_the_arrival_of_another() {
    let f = fixture();
    let mut repo = repo(&f);
    TranscriptStore::ensure_session(&mut repo, &SessionId::new("s2"), "世界 s2")
        .expect("the second world");
    let ghost = CharacterId::new("char_00000003");
    let place = pos("冥界", "渡口", "石阶");

    repo.append_state_history_at(
        &SessionId::new("s1"),
        &ghost,
        HealthStatus::Normal,
        &place,
        "在 s1 里到的",
        5,
    )
    .expect("it records");

    assert_eq!(
        repo.arrived_at_seq(&SessionId::new("s2"), &ghost, &place)
            .expect("it reads"),
        None,
        "another world's history is not this world's"
    );
}
