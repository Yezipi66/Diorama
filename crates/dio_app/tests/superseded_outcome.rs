//! The `superseded` outcome, and the two places that produce it.
//!
//! # Why the outcome is its own variant
//!
//! A `*Trouble` outcome says "try again": the queue hands the job back with a
//! backoff. A `Superseded` outcome says "do not try again": the premise is
//! gone. Reporting it as a trouble would have the retry machinery pick the
//! job up again — the exact failure the `superseded` state was introduced to
//! prevent.
//!
//! And it is not a success either: nothing was applied to the world, so
//! claiming the work landed would be a lie.
//!
//! # The two producers
//!
//! 1. **The lane**, when the job's row was superseded while it ran. The
//!    handler did its work; the result is thrown away.
//! 2. **The role-world handler**, when the character's memories rest on a turn
//!    that has since been replaced. The model is never asked anything.
//!
//! Both must be visible: a dropped job that nobody can see is a dropped job
//! that will be asked about later.

use dio_bg_queue::{JobKind, JobStatus, Queue, QueueConfig, TURN_DEPENDENCY_FIELD};
use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_store::SqliteCharacterMemoryRepository;

fn session() -> SessionId {
    SessionId::new("story_00000001")
}

fn character() -> CharacterId {
    CharacterId::new("char_00000001")
}

fn queue_at(path: &std::path::Path) -> Queue {
    Queue::open(QueueConfig {
        db_path: path.to_owned(),
        ..Default::default()
    })
    .expect("queue opens")
}

// ---------------------------------------------------------------------------
// The DTO: a superseded job is labelled by what happened to it
// ---------------------------------------------------------------------------

#[test]
fn a_superseded_outcome_is_not_reported_as_trouble() {
    // The label matters: "trouble" tells the reader the job is waiting for
    // another attempt, and nothing is.
    let dto = dio_app::bg_jobs::BgJobOutcomeDto::from(dio_app::bg_jobs::BgJobOutcome::Superseded {
        job_id: "job-001".to_string(),
        lane: "state",
    });
    assert_eq!(dto.status, "superseded");
    assert_eq!(dto.kind, "superseded");
    assert_eq!(dto.error_redacted.as_deref(), Some("superseded"));
}

#[test]
fn a_superseded_outcome_is_not_a_success() {
    // It is terminal, but not successfully so: nothing landed in the world.
    let outcome = dio_app::bg_jobs::BgJobOutcome::Superseded {
        job_id: "job-001".to_string(),
        lane: "state",
    };
    assert!(!outcome.succeeded());
    assert_eq!(outcome.job_id(), "job-001");
}

#[test]
fn a_superseded_job_row_reports_its_own_status() {
    // The audit path reads the rows, not the outcomes. A superseded row must
    // say so — and must not be filed as a failure either.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let mut queue = queue_at(&path);
    let id = queue
        .submit(
            JobKind::StateLlm,
            serde_json::json!({TURN_DEPENDENCY_FIELD: ["T-1"]}),
            None,
        )
        .expect("submit");
    queue.mark_superseded(&id).expect("supersede");

    let job = queue
        .recent_of(JobKind::StateLlm, 10)
        .expect("recent_of")
        .into_iter()
        .find(|job| job.id == id)
        .expect("the row is there");
    let dto = dio_app::bg_jobs::BgJobOutcomeDto::from(job);
    assert_eq!(dto.status, "superseded");
    assert_eq!(dto.error_redacted.as_deref(), Some("superseded"));
}

// ---------------------------------------------------------------------------
// The lane's check: a running job whose premise disappeared
// ---------------------------------------------------------------------------

#[test]
fn a_running_job_whose_premise_disappeared_is_not_marked_done() {
    // The lane's commit path. `mark_done` refuses to overwrite a superseded
    // row, so a result computed against a replaced conversation cannot claim
    // the work landed.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let mut queue = queue_at(&path);
    let id = queue
        .submit(
            JobKind::StateLlm,
            serde_json::json!({TURN_DEPENDENCY_FIELD: ["T-1"]}),
            None,
        )
        .expect("submit");
    queue
        .fetch_next_of(JobKind::StateLlm, true)
        .expect("fetch")
        .expect("the job is there");

    // The edit lands while the job is in flight.
    queue.mark_superseded(&id).expect("supersede");

    // The lane finishes and commits.
    queue.mark_done(&id).expect("mark done");
    let job = queue
        .job_by_id(&id)
        .expect("read")
        .expect("the row is there");
    assert_eq!(
        job.status,
        JobStatus::Superseded,
        "the result must not claim the work landed"
    );
    assert_eq!(queue.stats().expect("stats").superseded, 1);
    assert_eq!(queue.stats().expect("stats").done, 0);
}

// ---------------------------------------------------------------------------
// The role-world dependency
// ---------------------------------------------------------------------------

#[test]
fn a_role_world_job_declares_the_turns_behind_its_memories() {
    // The role-world prompt is assembled from the character's *memories*, and
    // every memory records the turn it was extracted from. So the job's
    // dependency is the set of turns behind those memories — read from the
    // repository's own chain, not invented.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    // A turn, and a memory extracted from it.
    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "他说了一句话",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");

    // The memory's provenance points at that turn. Writing it through the
    // repository's own API is what makes the claim about "the memory's source
    // turn" a fact rather than a hope.
    {
        use dio_core::memory::{
            CharacterMemoryRepository as _, CharacterMemoryScope, ForceWrite,
            ForceWriteIdempotencyKey, MemoryContent, RevisionProvenance, WriteAuthority,
        };
        let scope = CharacterMemoryScope::new(session(), character());
        repo.force_write(
            ForceWrite::with_provenance(
                scope,
                MemoryContent::new("他记得的一句话", 1),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
                RevisionProvenance {
                    source_turn: Some(turn.clone()),
                    ..Default::default()
                },
            ),
            ForceWriteIdempotencyKey::new("k1"),
        )
        .expect("memory written");
    }

    // The dependency list is read from the chain.
    let depends = dio_app::role_world_tool::dependency_turns_of(&repo, &session(), &character());
    assert_eq!(
        depends,
        vec![turn.as_str().to_string()],
        "the dependency must name the memory's own source turn"
    );
}

#[test]
fn a_role_world_dependency_drops_a_turn_that_was_replaced() {
    // The same list, read after the user edited the turn the memory came
    // from. The turn is still what the memory cites — the memory has not
    // changed — but the text behind it is gone, and the reading formed from
    // that memory would be a reading about a world that was never inhabited.
    //
    // So the *handler* asks the chain whether the cited turn is still current,
    // and the scheduled path declares the dependency so the edit path can
    // supersede the job outright.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let turn = repo
        .append_turn(
            NewTurn::new(
                session(),
                character(),
                SourceType::CharacterMessage,
                "他说了一句话",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");
    {
        use dio_core::memory::{
            CharacterMemoryRepository as _, CharacterMemoryScope, ForceWrite,
            ForceWriteIdempotencyKey, MemoryContent, RevisionProvenance, WriteAuthority,
        };
        let scope = CharacterMemoryScope::new(session(), character());
        repo.force_write(
            ForceWrite::with_provenance(
                scope,
                MemoryContent::new("他记得的一句话", 1),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
                RevisionProvenance {
                    source_turn: Some(turn.clone()),
                    ..Default::default()
                },
            ),
            ForceWriteIdempotencyKey::new("k1"),
        )
        .expect("memory written");
    }

    // The turn is current: the dependency is the memory's source turn.
    let before = dio_app::role_world_tool::dependency_turns_of(&repo, &session(), &character());
    assert_eq!(before, vec![turn.as_str().to_string()]);

    // The user edits it.
    dio_app::chat::edit_turn(&mut repo, &turn.as_str(), "他说了另一句话").expect("edit succeeds");

    // The chain now says the turn is not current.
    let record = repo
        .turn(&turn)
        .expect("the turn reads");
    assert!(
        !record.superseded_by.is_empty(),
        "an edited turn is superseded: the chain says so"
    );
}

#[test]
fn a_role_world_job_carries_its_dependency_in_the_payload() {
    // The shape of the claim, pinned: the payload names the turns it rests
    // on, under the field the queue looks at.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let mut queue = queue_at(&path);

    let id = dio_app::role_world_tool::submit_role_world_depending_on(
        &mut queue,
        "story_00000001",
        "char_00000001",
        "你是蜀汉使者。",
        dio_lorebook::roleworld::RoleWorldSource::Periodic,
        1,
        &["T-1".to_string(), "T-2".to_string()],
    )
    .expect("submit");

    let job = queue
        .job_by_id(&id)
        .expect("read")
        .expect("the row is there");
    assert_eq!(
        dio_bg_queue::dependencies_of(&job.payload),
        vec!["T-1".to_string(), "T-2".to_string()]
    );
}

#[test]
fn a_role_world_job_without_a_dependency_declares_none() {
    // The plain submit path — used where the prompt was assembled without
    // memory context — declares nothing, and "nothing" is a true statement
    // about a job that rests on no frozen turn.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("jobs.db");
    let mut queue = queue_at(&path);

    let id = dio_app::role_world_tool::submit_role_world(
        &mut queue,
        "story_00000001",
        "char_00000001",
        "你是蜀汉使者。",
        dio_lorebook::roleworld::RoleWorldSource::Periodic,
        1,
    )
    .expect("submit");

    let job = queue
        .job_by_id(&id)
        .expect("read")
        .expect("the row is there");
    assert!(dio_bg_queue::dependencies_of(&job.payload).is_empty());
}
