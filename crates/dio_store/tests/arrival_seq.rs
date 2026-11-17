//! 视角的位置原料：一个人什么时候站在哪里。
//!
//! 一条规则的原料是 `state_history.at_seq` —— 一次位置变更记住它发生在哪一
//! 轮之后。可见性判定（`dio_core::memory::visibility`）把它读成一条**路线**：
//! 每一站是「到这个 seq 时，它在这里」。测试用真实形状：一段真实对话、几次
//! 真实的位置变更，然后看路线怎么读。
//!
//! 这里曾经测的是 `arrived_at_seq`（「最后一次到达现在这个地方是哪一轮」）。
//! 那条查询被删了：把「到达」当成视角起点会把「离开又回来」之前听见的话一并
//! 抹掉 —— 那是失忆，不是隔离。

use dio_core::memory::provenance::SourceType;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId};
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
    repo.append_turn(turn("s1", "char_00000004", "third"))
        .expect("it appends");
    let at_seq = repo.latest_turn_seq(&session).expect("the transcript has a now");
    assert_eq!(at_seq, 3, "three turns have been said");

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
        repo.scene_trail(&session, &ghost).expect("it reads"),
        vec![(3, "冥界/渡口/石阶".to_string())],
        "the stop carries the newest turn at the time it happened"
    );
}

#[test]
fn a_character_that_never_moved_has_an_empty_trail() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    assert!(
        repo.scene_trail(&session, &ghost)
            .expect("it reads")
            .is_empty(),
        "never moved → no stops; the caller's fallback is its present position"
    );
}

#[test]
fn each_place_gets_its_own_stop() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &pos("冥界", "渡口", "石阶"),
        "先到了石阶",
        2,
    )
    .expect("it records");
    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &pos("冥界", "渡口", "岸边"),
        "后来走到岸边",
        7,
    )
    .expect("it records");

    assert_eq!(
        repo.scene_trail(&session, &ghost).expect("it reads"),
        vec![
            (2, "冥界/渡口/石阶".to_string()),
            (7, "冥界/渡口/岸边".to_string()),
        ],
        "oldest first, because a reader walks it forwards"
    );
}

#[test]
fn a_second_change_in_the_same_place_does_not_interrupt_the_stay() {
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

    let trail = dio_core::memory::SceneTrail::new(
        repo.scene_trail(&session, &ghost).expect("it reads"),
        "",
    );
    //  Two stops, one place: the character was there the whole time, and both
    //  before and after the second row the answer is the same. This is exactly
    //  the case the deleted "latest arrival" rule got wrong.
    assert_eq!(trail.scene_at(3), "冥界/渡口/石阶");
    assert_eq!(trail.scene_at(10), "冥界/渡口/石阶");
}

#[test]
fn a_row_written_before_the_seq_existed_reads_as_the_beginning() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");
    let place = pos("冥界", "渡口", "石阶");

    //  The old writer: no seq, so the column takes its default of 0.
    repo.append_state_history(&session, &ghost, HealthStatus::Normal, &place, "旧的写法")
        .expect("it records");

    assert_eq!(
        repo.scene_trail(&session, &ghost).expect("it reads"),
        vec![(0, "冥界/渡口/石阶".to_string())],
        "0 means 'nobody recorded which turn', which reads as from the beginning"
    );
}

#[test]
fn the_trail_of_one_world_is_not_the_trail_of_another() {
    let f = fixture();
    let mut repo = repo(&f);
    TranscriptStore::ensure_session(&mut repo, &SessionId::new("s2"), "世界 s2")
        .expect("the second world");
    let ghost = CharacterId::new("char_00000003");

    repo.append_state_history_at(
        &SessionId::new("s1"),
        &ghost,
        HealthStatus::Normal,
        &pos("冥界", "渡口", "石阶"),
        "在 s1 里到的",
        5,
    )
    .expect("it records");

    assert!(
        repo.scene_trail(&SessionId::new("s2"), &ghost)
            .expect("it reads")
            .is_empty(),
        "another world's history is not this world's"
    );
}

#[test]
fn an_unplaced_row_renders_as_no_place() {
    let f = fixture();
    let repo = repo(&f);
    let session = SessionId::new("s1");
    let ghost = CharacterId::new("char_00000003");

    repo.append_state_history_at(
        &session,
        &ghost,
        HealthStatus::Normal,
        &pos("", "", ""),
        "位置被清空",
        4,
    )
    .expect("it records");

    assert_eq!(
        repo.scene_trail(&session, &ghost).expect("it reads"),
        vec![(4, String::new())],
        "a place made of nothing is not a place — `//` would read as agreement"
    );
}
