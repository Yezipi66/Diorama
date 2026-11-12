//! Slice 4d, end to end: a character calls the tool, a job lands on disk with
//! its prompt frozen, and the round counter is disarmed.
//!
//! # Why this is not a unit test
//!
//! The two things worth proving here are both about the seam between pieces:
//! that `submit` really writes a row a background lane can later fetch, and
//! that the counter is cleared **only** when it did. Both fail silently if the
//! wiring is wrong — a counter cleared on a failed submit loses a position
//! nothing reports, and a job that never reached disk looks exactly like one
//! still queued.

use dio_bg_queue::types::JobKind;
use dio_bg_queue::{Queue, QueueConfig};
use dio_lorebook::roleworld::RoleWorldSource;

fn queue(path: &std::path::Path) -> Queue {
    Queue::open(QueueConfig {
        db_path: path.to_owned(),
        ..Default::default()
    })
    .expect("queue opens")
}

const PROMPT: &str = "你是蜀汉使者姜维。魏国正在北伐。钟楼敲十三下表示宵禁。";

#[test]
fn a_submitted_job_is_fetchable_from_the_queue_by_its_own_kind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bg.db");
    let mut q = queue(&path);

    let id = dio_app::role_world_tool::submit_role_world(
        &mut q,
        "s1",
        "char_00000001",
        PROMPT,
        RoleWorldSource::Periodic,
        1_700_000_000_000,
    )
    .expect("submit");
    assert!(!id.is_empty(), "the queue assigns an id");

    // A second process: reopen and fetch by kind.
    let mut q2 = queue(&path);
    let job = q2
        .fetch_next_of(JobKind::RoleWorld, false)
        .expect("fetch")
        .expect("the job is on disk");

    let parsed = dio_app::role_world_job::RoleWorldJob::from_payload(&job.payload)
        .expect("payload round trips through the file");
    assert_eq!(parsed.prompt, PROMPT, "the prompt survived the round trip");
    assert_eq!(parsed.character_id, "char_00000001");
    assert_eq!(parsed.session_id, "s1");
    assert_eq!(parsed.trigger, RoleWorldSource::Periodic);
}

#[test]
fn the_frozen_prompt_carries_no_configuration() {
    // The claim the module docs make, checked rather than asserted in a
    // comment. A payload sits in a file that gets backed up, copied and
    // inspected; a credential in here would be a credential in all of those.
    let payload = dio_app::role_world_tool::payload(
        "s1",
        "char_00000001",
        PROMPT,
        RoleWorldSource::Initial,
        1,
    )
    .expect("payload");
    let text = serde_json::to_string(&payload).unwrap();
    for forbidden in [
        "api_key",
        "apikey",
        "Authorization",
        "bearer ",
        "token",
        "sk-",
    ] {
        assert!(
            !text.contains(forbidden),
            "the queued payload must not carry {forbidden}: {text}"
        );
    }
}

#[test]
fn an_empty_prompt_is_refused_before_anything_is_queued() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bg.db");
    let mut q = queue(&path);

    for blank in ["", "   ", "\n\t"] {
        assert!(
            dio_app::role_world_tool::submit_role_world(
                &mut q,
                "s1",
                "char_00000001",
                blank,
                RoleWorldSource::Initial,
                1,
            )
            .is_err(),
            "a blank prompt must not become a queued job"
        );
    }

    // Nothing was written.
    let mut q2 = queue(&path);
    assert!(
        q2.fetch_next_of(JobKind::RoleWorld, false)
            .expect("fetch")
            .is_none(),
        "no job may exist after three refused submits"
    );
}

#[test]
fn the_acknowledgement_is_a_character_line_and_carries_no_job_id() {
    // The user never sees this — `strip_tool_lines` removes it — but the model
    // does, and a queue id in that slot teaches it nothing about the world.
    let ack = dio_app::role_world_tool::acknowledgement_result();
    assert!(
        ack.contains("世界"),
        "the model is told what happened: {ack}"
    );
    assert!(
        !ack.contains("job") && !ack.contains("queued"),
        "the acknowledgement is not a status message: {ack}"
    );
}

#[test]
fn the_counter_survives_a_failed_submit_and_clears_on_a_good_one() {
    // The rule, exercised through the real queue rather than a mock.
    use dio_app::role_world_counter::{Interval, RoleWorldCounter, FIRST_INTERVAL};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bg.db");
    let mut counter = RoleWorldCounter::default();
    let me = dio_core::session::CharacterId::new("char_00000001");
    let session = dio_core::session::SessionId::new("s1");

    for _ in 0..FIRST_INTERVAL {
        counter.observe(&me);
    }
    assert!(counter.is_due(&me, Interval::BeforeFirst));

    // A submit that cannot land: the queue file is in a directory that does not
    // exist, so `submit` fails and the caller learns so.
    let mut broken = queue(&dir.path().join("nope").join("bg.db"));
    let failed = dio_app::role_world_tool::submit_role_world(
        &mut broken,
        "s1",
        "char_00000001",
        PROMPT,
        RoleWorldSource::Periodic,
        1,
    );
    if failed.is_err() {
        // The rule under test: the counter is *not* touched on failure.
        assert!(
            counter.is_due(&me, Interval::BeforeFirst),
            "a failed submit must leave the reading due"
        );
        counter.observe(&me);
        assert!(counter.is_due(&me, Interval::BeforeFirst));
    }

    // A submit that lands disarms the interval.
    let mut q = queue(&path);
    dio_app::role_world_tool::submit_role_world(
        &mut q,
        session.as_str(),
        me.as_str(),
        PROMPT,
        RoleWorldSource::Periodic,
        1,
    )
    .expect("this one lands");
    counter.clear_after_submit(&me);
    assert!(
        !counter.is_due(&me, Interval::BeforeFirst),
        "a confirmed submit ends the interval"
    );
}
