//! v5: the transcript — what was actually said — and the link from a memory
//! back to the turn it came out of.
//!
//! Three properties are load-bearing here:
//!
//! * **It survives a restart.** "It remembers what I just said" is worth
//!   nothing if the process owns the only copy.
//! * **Order is speaking order, and it is stable.** `recent_turns` hands back
//!   the newest `limit` turns oldest-first, so a caller can splice them
//!   straight into a prompt.
//! * **The link is honest.** A memory can point at the user turn that produced
//!   it — the case an `OutputAttemptId` structurally cannot cover — and a
//!   pointer that resolves to nothing says so instead of reading back blank.

mod common;

use common::*;
use dio_core::memory::{
    CharacterMemoryRepository, ForceWrite, GameTime, RevisionProvenance, SourceType,
    WriteAuthority, WriteMode,
};
use dio_core::scope::{ConversationTurn, TurnSpeaker};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptError, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

fn user_says(session: &str, body: &str) -> NewTurn {
    NewTurn::new(
        SessionId::new(session),
        user(),
        SourceType::UserMessage,
        body,
    )
    .unwrap()
}

fn she_says(session: &str, body: &str, attempt: &str) -> NewTurn {
    NewTurn::new(
        SessionId::new(session),
        su_wan(),
        SourceType::CharacterMessage,
        body,
    )
    .unwrap()
    .with_attempt(OutputAttemptId::new(attempt))
    .unwrap()
}

fn bodies(turns: &[dio_core::transcript::TurnRecord]) -> Vec<&str> {
    turns.iter().map(|t| t.body.as_str()).collect()
}

/// 把某个角色钉在一个地点，并写一行状态历史。
///
/// 历史那一行不是可有可无的：`turns.scene_id` 的写入快照只看
/// `character_states`，但读的时候「这句话说在哪」要靠 `state_history` 重建
/// —— 没有开场那一行，角色的轨迹从第一次移动才开始，之前的话全读成它后来
/// 搬去的地方。
fn place(repo: &SqliteCharacterMemoryRepository, who: &str, realm: &str, zone: &str, scene: &str) {
    let position = CharacterPosition::new(realm, zone, scene);
    repo.save_character_state(
        &SessionId::new("s1"),
        &CharacterId::new(who),
        Some(&position),
        Some(HealthStatus::Normal),
    )
    .expect("the position is written");
    repo.append_state_history_at(
        &SessionId::new("s1"),
        &CharacterId::new(who),
        HealthStatus::Normal,
        &position,
        "开场位置",
        0,
    )
    .expect("the opening position is recorded");
}

#[test]
fn an_exchange_survives_a_reopen_in_speaking_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    {
        let mut repo = open(&path);
        repo.append_turn(user_says("s1", "你还记得那条河吗"))
            .unwrap();
        repo.append_turn(she_says("s1", "记得。我母亲从不靠近它。", "A-1"))
            .unwrap();
        repo.append_turn(user_says("s1", "为什么")).unwrap();
    }

    let repo = open(&path);
    let turns = repo.recent_turns(&SessionId::new("s1"), 10).unwrap();
    assert_eq!(
        bodies(&turns),
        vec!["你还记得那条河吗", "记得。我母亲从不靠近它。", "为什么"]
    );
    // Each side keeps its own identity, and only the generated side has an
    // attempt to keep.
    assert!(turns[0].is_from_user());
    assert_eq!(turns[0].attempt, None);
    assert_eq!(turns[1].speaker, su_wan());
    assert_eq!(turns[1].attempt, Some(OutputAttemptId::new("A-1")));
    assert_eq!(turns[1].kind, SourceType::CharacterMessage);
}

#[test]
fn a_limit_keeps_the_newest_turns_and_still_reads_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);
    for body in ["一", "二", "三", "四", "五"] {
        repo.append_turn(user_says("s1", body)).unwrap();
    }

    let turns = repo.recent_turns(&SessionId::new("s1"), 2).unwrap();
    assert_eq!(bodies(&turns), vec!["四", "五"]);

    // Zero means nothing, never everything — a caller asking for no context
    // must not be handed the whole conversation.
    assert!(repo
        .recent_turns(&SessionId::new("s1"), 0)
        .unwrap()
        .is_empty());

    // Asking for more than exists is not an error.
    assert_eq!(
        repo.recent_turns(&SessionId::new("s1"), 99).unwrap().len(),
        5
    );
}

#[test]
fn two_sessions_never_see_each_others_turns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    // Interleaved on purpose: a per-session sequence would let these collide.
    repo.append_turn(user_says("s1", "s1 的第一句")).unwrap();
    repo.append_turn(user_says("s2", "s2 的第一句")).unwrap();
    repo.append_turn(user_says("s1", "s1 的第二句")).unwrap();

    assert_eq!(
        bodies(&repo.recent_turns(&SessionId::new("s1"), 10).unwrap()),
        vec!["s1 的第一句", "s1 的第二句"]
    );
    assert_eq!(
        bodies(&repo.recent_turns(&SessionId::new("s2"), 10).unwrap()),
        vec!["s2 的第一句"]
    );
    assert!(repo
        .recent_turns(&SessionId::new("s3"), 10)
        .unwrap()
        .is_empty());
}

#[test]
fn sequence_stamps_are_store_wide_and_strictly_increasing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let a = repo.append_turn(user_says("s1", "一")).unwrap();
    let b = repo.append_turn(user_says("s2", "二")).unwrap();
    let c = repo.append_turn(user_says("s1", "三")).unwrap();

    let seqs: Vec<u64> = [&a, &b, &c]
        .iter()
        .map(|id| repo.turn(id).unwrap().seq)
        .collect();
    assert!(seqs[0] < seqs[1] && seqs[1] < seqs[2]);
    assert_ne!(a, b);
}

#[test]
fn ids_keep_being_minted_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");

    let first = {
        let mut repo = open(&path);
        repo.append_turn(user_says("s1", "一")).unwrap()
    };
    let second = {
        // A counter, not a MAX() over the table: reopening must not restart
        // numbering and hand a live id to a new turn.
        let mut repo = open(&path);
        repo.append_turn(user_says("s1", "二")).unwrap()
    };
    assert_ne!(first, second);
    assert_eq!(repo_body(&path, &first), "一");
    assert_eq!(repo_body(&path, &second), "二");
}

fn repo_body(path: &std::path::Path, id: &TurnId) -> String {
    open(path).turn(id).unwrap().body
}

#[test]
fn a_turn_resolves_back_to_what_was_said_and_a_missing_one_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let id = repo.append_turn(user_says("s1", "她怕水")).unwrap();
    assert_eq!(repo.turn(&id).unwrap().body, "她怕水");

    // A dangling pointer is a broken link, never a blank utterance.
    assert_eq!(
        repo.turn(&TurnId::new("T-9999")),
        Err(TranscriptError::UnknownTurn {
            turn: TurnId::new("T-9999")
        })
    );
}

#[test]
fn a_body_is_stored_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let raw = "  她说：「别问了。」\n\n——然后转身走了。  ";
    let id = repo.append_turn(user_says("s1", raw)).unwrap();
    assert_eq!(repo.turn(&id).unwrap().body, raw);
}

#[test]
fn an_in_world_stamp_round_trips_and_absence_stays_absence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    let stamped = repo
        .append_turn(
            user_says("s1", "那天下雨")
                .with_created_at(GameTime::new("永昌三年 谷雨").expect("absolute in-world time")),
        )
        .unwrap();
    let bare = repo.append_turn(user_says("s1", "今天呢")).unwrap();

    assert_eq!(
        repo.turn(&stamped).unwrap().created_at.unwrap().as_str(),
        "永昌三年 谷雨"
    );
    // Blank by policy today, and it must read back as unknown rather than as
    // an empty-but-present timestamp.
    assert_eq!(repo.turn(&bare).unwrap().created_at, None);
}

#[test]
fn a_stored_turn_renders_into_the_prompt_shape_that_had_no_producer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    repo.append_turn(user_says("s1", "你还好吗")).unwrap();
    repo.append_turn(she_says("s1", "还好。", "A-1")).unwrap();

    let rendered: Vec<ConversationTurn> = repo
        .recent_turns(&SessionId::new("s1"), 10)
        .unwrap()
        .iter()
        .map(|turn| turn.to_conversation_turn())
        .collect();

    assert_eq!(
        rendered,
        vec![
            ConversationTurn {
                speaker: TurnSpeaker::User {
                    id: CharacterId::new("user_00000001"),
                },
                text: "你还好吗".to_string(),
                // Nobody was placed in this test, so nobody recorded a place.
                scene: String::new(),
                scene_opened_by: String::new(),
                cluster_id: String::new(),
            },
            ConversationTurn {
                speaker: TurnSpeaker::Character { id: su_wan() },
                text: "还好。".to_string(),
                scene: String::new(),
                scene_opened_by: String::new(),
                cluster_id: String::new(),
            },
        ]
    );
}

/// 地点是**写入时**取的快照，不是读的时候按当前站位补的。
///
/// 三句话分别在三处说的，说话人中途换了两次地方。三个断言逼出两件事：
///
/// * **读时补算会露馅。** 如果 `scene` 是读历史时按「说话人现在在哪」填的，
///   三条都会读回最后一个地名，第一句就被搬到了它没在过的地方。
/// * **别人的位置不能串过来。** 第二个说话人站在桥头，第一条和第三条是
///   另一个人的句子。按观察者位置填、或者按会话共享的一个「当前场景」填，
///   都会把这三条写成同一个地名。
///
/// 这正是 `turns.scene_id` 存进列里、而不是留给读的时候算的理由：`/move`
/// 之后回读历史，读到的必须是当时那句话所在的地点。
#[test]
fn a_line_keeps_the_room_it_was_said_in_after_the_speaker_moves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = open(&path);

    place(&repo, "user_00000001", "冥界", "渡口", "石阶");
    repo.append_turn(user_says("s1", "我在石阶上说的话"))
        .unwrap();

    place(&repo, "char_00000002", "冥界", "忘川", "桥头");
    repo.append_turn(she_says("s1", "桥上风大。", "A-1"))
        .unwrap();

    place(&repo, "user_00000001", "冥界", "渡口", "岸边");
    repo.append_turn(user_says("s1", "我到了岸边说的话"))
        .unwrap();

    let rendered: Vec<ConversationTurn> = repo
        .recent_turns(&SessionId::new("s1"), 10)
        .unwrap()
        .iter()
        .map(|turn| turn.to_conversation_turn())
        .collect();

    assert_eq!(
        rendered
            .iter()
            .map(|turn| turn.scene.as_str())
            .collect::<Vec<_>>(),
        vec!["冥界/渡口/石阶", "冥界/忘川/桥头", "冥界/渡口/岸边"],
        "each line must carry the room it was said in, and only that room"
    );
}

#[test]
fn a_memory_can_point_back_at_the_user_turn_that_produced_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let (turn_id, mem_id) = {
        let mut repo = open(&path);
        // The case an attempt id cannot express: a slash command is a *user*
        // turn, so it has no generation to be identified by.
        let turn_id = repo
            .append_turn(
                NewTurn::new(
                    SessionId::new("s1"),
                    user(),
                    SourceType::SlashCommand,
                    "/remember 她母亲怕水",
                )
                .unwrap(),
            )
            .unwrap();
        let mem_id = repo
            .force_write(
                ForceWrite::with_provenance(
                    target.clone(),
                    content("她母亲怕水"),
                    WriteAuthority::SlashCommand,
                    Vec::new(),
                    RevisionProvenance {
                        source_excerpt: Some("/remember 她母亲怕水".to_string()),
                        source_type: SourceType::SlashCommand,
                        write_mode: WriteMode::Create,
                        source_turn: Some(turn_id.clone()),
                        ..RevisionProvenance::unknown()
                    },
                ),
                fw_key("k1"),
            )
            .unwrap()
            .memory;
        (turn_id, mem_id)
    };

    let repo = open(&path);
    let head = &repo.revision_history(&mem_id).unwrap()[0];
    assert_eq!(head.provenance.source_turn, Some(turn_id.clone()));
    // The link is followable, which is the whole reason it exists beside the
    // excerpt: only it can be resolved back into the conversation.
    let sourced = repo.turn(&turn_id).unwrap();
    assert_eq!(sourced.body, "/remember 她母亲怕水");
    assert!(sourced.is_from_user());
}

#[test]
fn a_write_outside_a_conversation_records_no_turn_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(force_write(target, "她母亲怕水"), fw_key("k1"))
            .unwrap()
            .memory
    };

    let repo = open(&path);
    // `''` in the column, `None` in the domain — the truth about every pre-v5
    // row and every write with no turn behind it.
    assert_eq!(
        repo.revision_history(&mem_id).unwrap()[0]
            .provenance
            .source_turn,
        None
    );
}

/// Truncation is reported at every offset, measured through the store.
///
/// Goose's review, and it is a defect I introduced rather than one that
/// survived: an override on `more_before` read `fetched.len() > fetch_limit()`,
/// and `fetch_limit()` is *already* `max_turns + 1` — the probe row. The
/// override therefore needed two spare rows before it agreed with `apply`, and
/// inverted the answer for the ordinary case of a store holding exactly one
/// turn more than the window.
///
/// The tests that cover truncation pass a slice straight to `apply`, so they
/// cannot see it: the wrong line lives in the function that *reads* from the
/// store. Every assertion here goes through `windowed_history`, because a test
/// that skips the read cannot fail on a bug in the read.
#[test]
fn a_store_one_turn_past_the_window_reports_that_it_dropped_one() {
    for stored in [4usize, 5, 6, 9] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("story.db");
        let session = SessionId::new("s1");
        {
            let mut repo = open(&path);
            for i in 0..stored {
                repo.append_turn(
                    NewTurn::new(
                        session.clone(),
                        CharacterId::new("char_00000002"),
                        SourceType::UserMessage,
                        format!("line {}", i + 1),
                    )
                    .expect("REASON"),
                )
                .expect("turn stored");
            }
        }

        let repo = open(&path);
        let applied = dio_core::window::windowed_history(
            &repo,
            &session,
            dio_core::window::ConversationWindow::new(4),
        )
        .expect("window built");

        assert_eq!(applied.turns.len(), 4.min(stored), "kept at {stored}");
        assert_eq!(
            applied.more_before,
            stored > 4,
            "{stored} stored, 4 kept, {} dropped — reporting no truncation means the \
             summariser never runs and the dropped turns are gone for good",
            stored.saturating_sub(4)
        );
    }
}

/// A `/retry` near the tail must not cost the window a turn.
///
/// The replaced row is fetched, filtered, and dropped. Without reading further
/// back the window comes up short — and the shortfall looks exactly like a
/// conversation that ended, so nothing would prompt the summariser.
#[test]
fn a_replaced_turn_does_not_leave_the_window_short() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.db");
    let session = SessionId::new("s1");
    let first;
    let retry;
    {
        let mut repo = open(&path);
        for i in 0..6 {
            repo.append_turn(
                NewTurn::new(
                    session.clone(),
                    CharacterId::new("char_00000002"),
                    SourceType::UserMessage,
                    format!("line {}", i + 1),
                )
                .expect("REASON"),
            )
            .expect("turn stored");
        }
        first = repo.recent_turns(&session, 1).expect("read")[0].id.clone();
        retry = repo
            .append_turn(
                NewTurn::new(
                    session.clone(),
                    CharacterId::new("char_00000002"),
                    SourceType::UserMessage,
                    "line 7".to_owned(),
                )
                .expect("REASON"),
            )
            .expect("turn stored");
        repo.supersede_turn(&first, &retry).expect("marked");
    }

    let repo = open(&path);
    let applied = dio_core::window::windowed_history(
        &repo,
        &session,
        dio_core::window::ConversationWindow::new(4),
    )
    .expect("window built");

    let texts: Vec<&str> = applied
        .turns
        .iter()
        .map(|turn| turn.text.as_str())
        .collect();
    assert!(
        !texts.contains(&"line 6"),
        "the replaced turn must not reach the prompt: {texts:?}"
    );
    assert_eq!(
        applied.len(),
        4,
        "and the window must still be full — a short window reads like an \
         ended conversation: {texts:?}"
    );
}
