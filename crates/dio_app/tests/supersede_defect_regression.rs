//! The two defects the acceptance review turned back, pinned as tests.
//!
//! # What this file is for
//!
//! The queue's `superseded` terminal state landed in `d280f7f` and the
//! acceptance review sent it back with two blocking items. Both were
//! behaviour regressions against the parent commit `d977c6c`, where the same
//! scenarios settled fine (`applied = 1`).
//!
//! 1. **The settlement's transcript and its dependency list did not filter
//!    superseded turns.** So after one edit, *every later* settlement in the
//!    session depended on a row that no longer existed — and
//!    [`dio_app::state_llm::result_is_still_current`] answers "not current"
//!    for a row it cannot read. One edit froze the world for the rest of the
//!    session: the settlements were computed and thrown away, one after the
//!    other, forever.
//!
//! 2. **`successor_of` did not know the `"regenerated"` marker.** A
//!    regenerated turn's replacement was re-queued with the *literal string*
//!    `"regenerated"` in its dependency list — a row the store never minted.
//!    The currency check cannot read a row that does not exist, so the
//!    replacement's result was discarded **100% of the time**.
//!
//! # The three red lines
//!
//! Each is a separate test, and each fails without its fix:
//!
//! - editing a turn leaves the **later** settlements able to land;
//! - a regenerated turn's replacement is able to land;
//! - a dependency list never names a superseded turn.
//!
//! # The store and the queue are real files
//!
//! The edit path opens the queue by name, beside the memory store, so the
//! tests build the layout the runtime has: a store at `<dir>/story.db` and a
//! queue at `<dir>/story.jobs.db`. Everything is under a
//! `tempfile::tempdir()`, so no test here can touch the machine's real
//! `~/.diorama/memory.db` or `~/.diorama/background_jobs.db`.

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

/// A store and the queue beside it — the layout the runtime uses.
struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    queue_path: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("story.db");
        // Since #53 the queue is one file per world: `<stem>.jobs/<session>.db`.
        // Before that it was one shared `<stem>.jobs.db`, and this fixture kept
        // building that name — so the edit path (which now resolves the
        // per-session path) opened an empty file that did not exist and
        // superseded nothing.
        let queue_path = dir.path().join("story.jobs").join("story_00000001.db");
        let repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");
        Self {
            _dir: dir,
            repo,
            queue_path,
        }
    }

    /// The queue, opened the way the runtime opens it.
    fn queue(&self) -> Queue {
        Queue::open(QueueConfig {
            db_path: self.queue_path.clone(),
            ..Default::default()
        })
        .expect("queue opens")
    }

    /// The queue, opened the way the *edit path* opens it: without the
    /// crash-recovery replay, because the edit path is a bystander and must
    /// not reset the running lane.
    fn queue_as_bystander(&self) -> Queue {
        Queue::open_without_recovery(QueueConfig {
            db_path: self.queue_path.clone(),
            ..Default::default()
        })
        .expect("queue opens")
    }

    fn append(&mut self, kind: SourceType, body: &str) -> String {
        self.repo
            .append_turn(NewTurn::new(session(), character(), kind, body).expect("valid turn"))
            .expect("append succeeds")
            .as_str()
            .to_string()
    }
}

/// The turns the chat loop reads for a settlement — the **current** ones.
///
/// Read through the production helper rather than by repeating the filter
/// here: a test that copies the rule proves the copy, not the code.
fn current_transcript_ids(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    dio_app::chat::current_turns(repo, &session())
        .expect("the transcript reads")
        .iter()
        .map(|turn| turn.id.as_str().to_string())
        .collect()
}

/// A settlement payload that depends on `turns`.
///
/// The shape the chat loop writes: the transcript carries the turn ids, and
/// the dependency list names them for the queue.
fn settlement_payload(turns: &[&str]) -> serde_json::Value {
    let transcript: Vec<serde_json::Value> = turns
        .iter()
        .map(|turn| {
            serde_json::json!({
                "turn_id": turn,
                "speaker": "char_00000001",
                "body": "a line",
            })
        })
        .collect();
    serde_json::json!({
        "session_id": "story_00000001",
        "characters": [],
        "transcript": transcript,
        TURN_DEPENDENCY_FIELD: turns,
    })
}

/// The status of one job, read back from its row.
fn status_of(queue: &Queue, id: &str) -> JobStatus {
    queue
        .job_by_id(id)
        .expect("the row reads")
        .expect("the row is there")
        .status
}

/// The pending replacement job of a kind, read back from the queue.
fn pending_replacement(queue: &Queue, kind: JobKind) -> dio_bg_queue::Job {
    queue
        .recent_of(kind, 10)
        .expect("recent_of")
        .into_iter()
        .find(|job| job.status == JobStatus::Pending)
        .expect("the replacement is on the queue")
}

/// A kernel with one character bound, so a settlement has somewhere to land.
fn kernel_with(painter: &CharacterId) -> dio_core::session::SessionKernel {
    let mut ids = dio_core::session::SequentialIds::new();
    let mut kernel = dio_core::session::SessionKernel::new("kernel-side", &mut ids);
    kernel.start().expect("the kernel starts");
    kernel
        .bind_character(
            painter.clone(),
            dio_core::session::LifecycleMode::Manual,
            dio_core::session::position::CharacterPosition::new("长安", "酒馆", "大厅"),
        )
        .expect("the character is bound");
    kernel
}

// ---------------------------------------------------------------------------
// Red line 3: a dependency list never names a superseded turn
// ---------------------------------------------------------------------------

#[test]
fn the_dependency_list_of_a_later_settlement_names_no_superseded_turn() {
    // The mechanism behind red line 1, pinned on its own.
    //
    // The settlement payload is built from the transcript the chat loop read
    // for that round, and the dependency list is built from the *same* slice.
    // So the question "does a later settlement's dependency list name a
    // superseded turn?" has exactly one answer: it must not — and it must not
    // for the same reason the transcript does not: a superseded turn is
    // history, not the current version of the conversation.
    let mut f = Fixture::new();
    let kept = f.append(SourceType::CharacterMessage, "the line that stays");
    let edited = f.append(SourceType::CharacterMessage, "the line that will be edited");

    // A settlement is queued against the old text, so the edit invalidates
    // it and the edit path queues a replacement.
    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[kept.as_str(), edited.as_str()]),
            None,
        )
        .expect("submit");

    // The edit.
    dio_app::chat::edit_turn(&mut f.repo, &edited, "the edited line").expect("edit succeeds");

    // What the chat loop reads for the *next* settlement: the current turns.
    // Read through the production helper, so this test fails when the
    // production filter is missing rather than when a copy of it is missing.
    let depends = current_transcript_ids(&f.repo);

    assert!(
        !depends.contains(&edited),
        "the replaced turn must not be in the dependency list: {depends:?}"
    );
    assert!(
        depends.contains(&kept),
        "the surviving turn is still depended on: {depends:?}"
    );
    // And the replacement the edit path queued agrees: it depends on the
    // successor, not on the row that was replaced.
    let queue = f.queue_as_bystander();
    assert_eq!(
        status_of(&queue, &job),
        JobStatus::Superseded,
        "the job that read the replaced turn must not run"
    );
    let replacement = pending_replacement(&queue, JobKind::StateLlm);
    let replacement_depends = dio_bg_queue::dependencies_of(&replacement.payload);
    assert!(
        !replacement_depends.contains(&edited),
        "the replacement must not depend on the replaced turn: {replacement_depends:?}"
    );
}

#[test]
fn the_replacement_transcript_carries_only_the_current_text() {
    // The other half of the same defect: the re-read transcript.
    //
    // The owner ruled that the frozen task keeps the text it read when it
    // froze, but the *new* task reads the current version. A replacement
    // whose transcript still carried the old line would show the model two
    // versions of the same sentence — and the old line is the sentence the
    // user just changed.
    let mut f = Fixture::new();
    let edited = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[edited.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::edit_turn(&mut f.repo, &edited, "the edited line").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    let replacement = pending_replacement(&queue, JobKind::StateLlm);
    let transcript = replacement.payload["transcript"]
        .as_array()
        .expect("the replacement carries a transcript");
    let bodies: Vec<&str> = transcript
        .iter()
        .filter_map(|turn| turn.get("body").and_then(|b| b.as_str()))
        .collect();

    assert!(
        !bodies.contains(&"the original line"),
        "the replacement must not read the text the user replaced: {bodies:?}"
    );
    assert!(
        bodies.contains(&"the edited line"),
        "the replacement must read the current text: {bodies:?}"
    );
}

// ---------------------------------------------------------------------------
// Red line 1: after an edit, the later settlements still land
// ---------------------------------------------------------------------------

#[test]
fn a_settlement_queued_after_an_edit_is_still_current() {
    // Red line 1, in the form that catches the defect exactly.
    //
    // Before the fix, the settlement queued *after* the edit named the
    // replaced turn in its dependency list (because the transcript was read
    // unfiltered), so `result_is_still_current` answered `false` and the
    // result was thrown away. With the fix, the settlement names only the
    // current turns and may be applied.
    let mut f = Fixture::new();
    let kept = f.append(SourceType::CharacterMessage, "the line that stays");
    let edited = f.append(SourceType::CharacterMessage, "the line that will be edited");

    // The edit, and the replacement the edit path queues.
    dio_app::chat::edit_turn(&mut f.repo, &edited, "the edited line").expect("edit succeeds");

    // Now the *next* round's settlement: the current transcript, with the
    // current dependency list. This is what the chat loop builds.
    let depends = current_transcript_ids(&f.repo);
    let depends: Vec<&str> = depends.iter().map(String::as_str).collect();

    let mut queue = f.queue();
    let job = queue
        .submit(JobKind::StateLlm, settlement_payload(&depends), None)
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    assert!(
        dio_app::state_llm::result_is_still_current(
            &f.repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a settlement that read only current turns is still current — the \
         world must keep updating after an edit"
    );
    assert!(
        depends.contains(&kept.as_str()),
        "the surviving turn is still depended on: {depends:?}"
    );
}

#[test]
fn the_world_still_changes_after_a_turn_is_edited() {
    // The same red line, but through the apply path: the world really
    // changes, and the change is real.
    //
    // "the settlement is not discarded" is not the claim; "the world is
    // different afterwards" is. A test that only checked the fate would
    // pass even if the change were applied to nothing.
    let mut f = Fixture::new();
    let painter = CharacterId::new("char_00000101");
    let mut kernel = kernel_with(&painter);

    let edited = f.append(SourceType::CharacterMessage, "the line that will be edited");
    let later = f.append(SourceType::CharacterMessage, "the line that comes after");

    // The user edits the first line.
    dio_app::chat::edit_turn(&mut f.repo, &edited, "the edited line").expect("edit succeeds");

    // The next round's settlement: only the current turns.
    let depends = current_transcript_ids(&f.repo);
    let depends: Vec<&str> = depends.iter().map(String::as_str).collect();

    let mut queue = f.queue();
    let job = queue
        .submit(JobKind::StateLlm, settlement_payload(&depends), None)
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    let (applied, fate) = dio_app::state_llm::apply_settlement(
        &mut f.repo,
        &mut kernel,
        &session(),
        Some(&mut queue),
        &job,
        vec![dio_app::state_llm::StateChange::SetHealth {
            character: painter.clone(),
            health: dio_core::session::position::HealthStatus::Injured,
        }],
    );

    assert_eq!(
        fate,
        dio_app::state_llm::SettlementFate::Current,
        "a settlement that read only current turns must not be discarded"
    );
    assert_eq!(applied, 1, "the change landed");
    assert_eq!(
        kernel.health(&painter).unwrap(),
        dio_core::session::position::HealthStatus::Injured,
        "the world really changed"
    );
    let _ = later;
}

// ---------------------------------------------------------------------------
// Red line 2: a regenerated turn's replacement lands
// ---------------------------------------------------------------------------

#[test]
fn a_regenerated_turn_leaves_no_marker_in_the_replacement_dependency_list() {
    // Red line 2, on the list itself.
    //
    // The `"regenerated"` marker is not a turn: the row that will hold the
    // re-spoken text does not exist yet. So it must not go into the
    // dependency list as if it were one.
    let mut f = Fixture::new();
    let turn = f.append(
        SourceType::CharacterMessage,
        "the line that will be re-spoken",
    );

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::regenerate_turn(&mut f.repo, &turn).expect("regenerate succeeds");

    let queue = f.queue_as_bystander();
    let replacement = pending_replacement(&queue, JobKind::StateLlm);
    let depends = dio_bg_queue::dependencies_of(&replacement.payload);

    assert!(
        !depends.contains(&"regenerated".to_string()),
        "the marker is not a turn id and must not be depended on: {depends:?}"
    );
    assert!(
        !depends.contains(&turn),
        "the regenerated turn itself is gone: {depends:?}"
    );
    assert!(
        depends.is_empty(),
        "nothing replaced it yet, so the replacement rests on nothing: {depends:?}"
    );
}

#[test]
fn the_result_of_a_regenerated_turns_replacement_is_still_current() {
    // Red line 2, through the currency check — the place where the defect
    // actually destroyed the result.
    //
    // Before the fix, the replacement depended on the literal `"regenerated"`,
    // which is not a row; `result_is_still_current` cannot read a row that
    // does not exist, so it answered `false` and the result was discarded.
    // Every time. So this test is the one that would have caught it.
    let mut f = Fixture::new();
    let turn = f.append(
        SourceType::CharacterMessage,
        "the line that will be re-spoken",
    );

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::regenerate_turn(&mut f.repo, &turn).expect("regenerate succeeds");

    let queue = f.queue_as_bystander();
    let replacement = pending_replacement(&queue, JobKind::StateLlm);

    assert!(
        dio_app::state_llm::result_is_still_current(&f.repo, &replacement),
        "the replacement of a regenerated turn must be able to land — before \
         the fix its dependency was the literal \"regenerated\", which is not \
         a row, so the result was discarded every time"
    );
}

#[test]
fn the_world_still_changes_after_a_turn_is_regenerated() {
    // Red line 2, end to end: the replacement's result lands and the world
    // is different afterwards.
    let mut f = Fixture::new();
    let painter = CharacterId::new("char_00000101");
    let mut kernel = kernel_with(&painter);

    let turn = f.append(
        SourceType::CharacterMessage,
        "the line that will be re-spoken",
    );

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::regenerate_turn(&mut f.repo, &turn).expect("regenerate succeeds");

    let mut queue = f.queue_as_bystander();
    let replacement = pending_replacement(&queue, JobKind::StateLlm);

    let (applied, fate) = dio_app::state_llm::apply_settlement(
        &mut f.repo,
        &mut kernel,
        &session(),
        Some(&mut queue),
        &replacement.id,
        vec![dio_app::state_llm::StateChange::SetHealth {
            character: painter.clone(),
            health: dio_core::session::position::HealthStatus::Injured,
        }],
    );

    assert_eq!(
        fate,
        dio_app::state_llm::SettlementFate::Current,
        "the replacement of a regenerated turn must not be discarded"
    );
    assert_eq!(applied, 1, "the change landed");
    assert_eq!(
        kernel.health(&painter).unwrap(),
        dio_core::session::position::HealthStatus::Injured,
        "the world really changed"
    );
}

// ---------------------------------------------------------------------------
// The delete path: checked independently, not taken on trust
// ---------------------------------------------------------------------------

#[test]
fn a_deleted_turn_leaves_no_marker_in_the_replacement_dependency_list() {
    // The delete path, on its own terms.
    //
    // The reviewer's probe hinted that delete might carry the same defect as
    // regenerate. Checked rather than assumed: the delete marker *was*
    // already recognised by `successor_of`, so the deleted turn drops out of
    // the dependency list — but the **transcript** did not, and that is the
    // half that froze the world. Both halves are pinned here.
    let mut f = Fixture::new();
    let kept = f.append(SourceType::CharacterMessage, "the line that stays");
    let removed = f.append(SourceType::CharacterMessage, "the line that goes");

    let mut queue = f.queue();
    queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[kept.as_str(), removed.as_str()]),
            None,
        )
        .expect("submit");

    dio_app::chat::delete_turn(&mut f.repo, &removed).expect("delete succeeds");

    let queue = f.queue_as_bystander();
    let replacement = pending_replacement(&queue, JobKind::StateLlm);
    let depends = dio_bg_queue::dependencies_of(&replacement.payload);

    assert!(
        !depends.contains(&removed),
        "the deleted turn is not depended on any more: {depends:?}"
    );
    assert!(
        depends.contains(&kept),
        "the surviving turn is still depended on: {depends:?}"
    );
    assert!(
        !depends.contains(&"deleted".to_string()),
        "the marker is not a turn id: {depends:?}"
    );

    // The transcript half: the replacement must not read the deleted text.
    let transcript = replacement.payload["transcript"]
        .as_array()
        .expect("the replacement carries a transcript");
    let bodies: Vec<&str> = transcript
        .iter()
        .filter_map(|turn| turn.get("body").and_then(|b| b.as_str()))
        .collect();
    assert!(
        !bodies.contains(&"the line that goes"),
        "the replacement must not read the deleted line: {bodies:?}"
    );
}

#[test]
fn a_settlement_queued_after_a_delete_is_still_current() {
    // The delete path's own red line: the world keeps updating after a
    // delete, exactly as it must after an edit.
    let mut f = Fixture::new();
    let kept = f.append(SourceType::CharacterMessage, "the line that stays");
    let removed = f.append(SourceType::CharacterMessage, "the line that goes");

    dio_app::chat::delete_turn(&mut f.repo, &removed).expect("delete succeeds");

    let depends = current_transcript_ids(&f.repo);
    let depends: Vec<&str> = depends.iter().map(String::as_str).collect();

    let mut queue = f.queue();
    let job = queue
        .submit(JobKind::StateLlm, settlement_payload(&depends), None)
        .expect("submit");
    queue.mark_done(&job).expect("mark done");

    assert!(
        dio_app::state_llm::result_is_still_current(
            &f.repo,
            &queue.job_by_id(&job).unwrap().unwrap()
        ),
        "a settlement that read only current turns is still current"
    );
    assert!(
        depends.contains(&kept.as_str()),
        "the surviving turn is still depended on: {depends:?}"
    );
}

// ---------------------------------------------------------------------------
// The legacy fallback read
// ---------------------------------------------------------------------------

#[test]
fn a_settlement_with_no_transcript_in_its_payload_reads_only_the_current_turns() {
    // The third read site.
    //
    // The state lane can fall back to reading the transcript from the store
    // when a payload carries no `transcript` at all — the shape a job written
    // before the transcript lived in the payload had. That read used to take
    // every row, so the model was shown both versions of an edited line.
    //
    // The lane is private, so this is exercised through the runner: a job
    // with no transcript in its payload, against a store where one line has
    // been edited.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let queue_path = dir.path().join("story.jobs.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&db).expect("store opens");

    let character = CharacterId::new("char_00000001");
    let edited = repo
        .append_turn(
            NewTurn::new(
                session(),
                character.clone(),
                SourceType::CharacterMessage,
                "the original line",
            )
            .expect("valid turn"),
        )
        .expect("append succeeds");
    repo.append_turn(
        NewTurn::new(
            session(),
            character.clone(),
            SourceType::CharacterMessage,
            "the other line",
        )
        .expect("valid turn"),
    )
    .expect("append succeeds");

    // The user edits the first line.
    dio_app::chat::edit_turn(&mut repo, edited.as_str(), "the edited line").expect("edit succeeds");

    // The payload has no transcript — the legacy shape.
    let mut queue = Queue::open(QueueConfig {
        db_path: queue_path.clone(),
        ..Default::default()
    })
    .expect("queue opens");
    let job = queue
        .submit(
            JobKind::StateLlm,
            serde_json::json!({
                "session_id": "story_00000001",
                "characters": [],
            }),
            None,
        )
        .expect("submit");

    // A state LLM that reports exactly what it was shown.
    struct Reporter {
        seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl dio_app::state_llm::StateLlm for Reporter {
        fn evaluate_state(
            &self,
            _observer: &CharacterId,
            _characters: &[(
                CharacterId,
                dio_core::CharacterCard,
                dio_core::session::position::HealthStatus,
                String,
            )],
            visible_turns: &[String],
        ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
            self.seen
                .lock()
                .expect("the lock is not poisoned")
                .extend(visible_turns.iter().cloned());
            Ok(Vec::new())
        }

        fn confirm_state_change(
            &self,
            _change: &dio_app::state_llm::StateChange,
        ) -> Result<bool, dio_app::state_llm::StateError> {
            Ok(false)
        }
    }

    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let runner = dio_app::bg_jobs::BgJobRunner::spawn(
        queue_path,
        repo.clone(),
        None::<dio_llm::StubWriteModel>,
        Some(Box::new(Reporter {
            seen: std::sync::Arc::clone(&seen),
        })),
        None,
        std::time::Duration::from_millis(20),
        dio_app::bg_jobs::QueueBackoff::default(),
        // No delegation: these fixtures drive one world explicitly and
        // the runner's own store is a temp file with no sibling queues.
        "s1".to_owned(),
        // No card generation in this fixture.
        None,
    );

    // Wait for the job to be answered.
    let outcome = runner
        .wait_for_job(&job, std::time::Duration::from_secs(10))
        .expect("the lane answers");
    assert!(
        matches!(
            outcome,
            dio_app::bg_jobs::BgJobOutcome::StateEvaluated { .. }
        ),
        "the settlement ran: {outcome:?}"
    );
    drop(runner);

    let seen = seen.lock().expect("the lock is not poisoned").clone();
    assert!(
        !seen.iter().any(|line| line.contains("the original line")),
        "the lane showed the model the text the user replaced: {seen:?}"
    );
    assert!(
        seen.iter().any(|line| line.contains("the edited line")),
        "the lane must show the current text: {seen:?}"
    );
}

// ---------------------------------------------------------------------------
// The frozen task keeps what it read
// ---------------------------------------------------------------------------

#[test]
fn the_frozen_task_keeps_the_text_it_read_when_it_froze() {
    // The owner's ruling, in the direction that is easy to break.
    //
    // "Re-read the transcript" applies to the **new** task. The frozen one
    // keeps the text it read when it froze — that is what freezing *means*.
    // If the fix had rewritten the frozen payload, the frozen task would be
    // judging a conversation it never saw.
    let mut f = Fixture::new();
    let turn = f.append(SourceType::CharacterMessage, "the original line");

    let mut queue = f.queue();
    let job = queue
        .submit(
            JobKind::StateLlm,
            settlement_payload(&[turn.as_str()]),
            None,
        )
        .expect("submit");
    let frozen_body = queue.job_by_id(&job).expect("read").expect("row").payload["transcript"][0]
        ["body"]
        .as_str()
        .expect("body")
        .to_string();
    assert_eq!(frozen_body, "a line", "the payload froze what it read");

    dio_app::chat::edit_turn(&mut f.repo, &turn, "the edited line").expect("edit succeeds");

    let queue = f.queue_as_bystander();
    let frozen = queue.job_by_id(&job).expect("read").expect("row").payload["transcript"][0]
        ["body"]
        .as_str()
        .expect("body")
        .to_string();
    assert_eq!(
        frozen, "a line",
        "the frozen task keeps the text it read when it froze"
    );
}

// ---------------------------------------------------------------------------
// End to end: the real chat loop, and the world really keeps moving
// ---------------------------------------------------------------------------

/// A chat model that answers plainly — the state LLM is what is under test.
struct PlainChat;

impl dio_llm::ChatModel for PlainChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new("（点头）".to_owned()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "plain".into(),
            model: "e2e".into(),
        })
    }
}

/// A state LLM that proposes one real change per call, and a *different* one
/// each time.
///
/// The state change is deduped against the world's own history: a second
/// `SetHealth(Injured)` after the first one landed is not a change, so it
/// applies nothing. That is correct behaviour, but it would make the second
/// round's settlement look like a failure when it is really a no-op — so the
/// second round proposes a *different* health, and the test can tell "the
/// settlement landed" from "there was nothing to land".
struct HurtingStateLlm {
    a: String,
    /// How many times this state LLM has been asked. Shared across the runs
    /// of one story, because the story is what spans them.
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl dio_app::state_llm::StateLlm for HurtingStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(
            CharacterId,
            dio_core::CharacterCard,
            dio_core::session::position::HealthStatus,
            String,
        )],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
        use std::sync::atomic::Ordering;
        let nth = self.calls.fetch_add(1, Ordering::Relaxed);
        let health = if nth == 0 {
            dio_core::session::position::HealthStatus::Injured
        } else {
            dio_core::session::position::HealthStatus::Unconscious
        };
        Ok(vec![dio_app::state_llm::StateChange::SetHealth {
            character: CharacterId::try_new(&self.a).expect("a valid character id"),
            health,
        }])
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, dio_app::state_llm::StateError> {
        Ok(true)
    }
}

/// The cast on disk and the store beside it.
struct Story {
    _dir: tempfile::TempDir,
    cards: std::path::PathBuf,
    db: std::path::PathBuf,
    a: String,
    me: String,
    /// Shared across the runs of one story — see [`HurtingStateLlm`].
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn story() -> Story {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "human",
        "a painter who keeps to the main hall",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();
    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    Story {
        _dir: dir,
        cards,
        db,
        a,
        me,
        calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    }
}

/// Play `script` in one session, with a state LLM that hurts character A.
fn play(s: &Story, script: &str, session: &str) -> String {
    use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

    let library = dio_app::cards::CardLibrary::load_dir(&s.cards).expect("library loads");
    let a = CharacterId::new(s.a.as_str());
    let members = vec![(
        a.clone(),
        library.get(&a).expect("card on disk").card.clone(),
        dio_core::session::position::CharacterPosition::new("长安", "酒馆", "大厅"),
        dio_core::session::position::HealthStatus::Normal,
    )];

    let mut out: Vec<u8> = Vec::new();
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(500),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let args = ChatArgs::parse(&[
        "--cards".to_owned(),
        s.cards.display().to_string(),
        "--user".to_owned(),
        s.me.clone(),
        "--store".to_owned(),
        s.db.display().to_string(),
        "--session".to_owned(),
        session.to_owned(),
        "--characters".to_owned(),
        format!("{}@长安:酒馆:大厅", s.a),
        //  结算每轮都要跑：这里验证的是「结算跑了之后记下了什么」，
        //  不是「静默几轮才触发」。显式钉住 0，生产阈值
        //  （STATE_LLM_QUIET_ROUNDS）以后怎么调都不会让这里变红。
        "--state-quiet-rounds".to_owned(),
        "0".to_owned(),
    ])
    .expect("args parse");
    let _turns = run_chat_multi_char(
        &args,
        &settings,
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &PlainChat,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        Some(Box::new(HurtingStateLlm {
            a: s.a.clone(),
            calls: std::sync::Arc::clone(&s.calls),
        })),
        members,
    );
    String::from_utf8(out).expect("utf-8")
}

/// The health the store recorded for character A, newest row first.
fn recorded_health(s: &Story, session: &str, character: &CharacterId) -> Option<String> {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&s.db).expect("the store reopens");
    store
        .state_history_for(&SessionId::new(session), character, 10)
        .expect("history reads")
        .into_iter()
        .next()
        .map(|row| row.health)
}

#[test]
fn the_world_still_updates_after_a_turn_is_edited() {
    // The whole red line, through the real chat loop.
    //
    // Every other test in this file drives the pieces. This one drives the
    // thing: a conversation where the user edits a line and then keeps
    // talking, with a state LLM in the loop. The claim it makes is the one
    // the owner cares about — **the world keeps changing after an edit**.
    //
    // Before the fix, the settlement submitted after the edit depended on the
    // replaced turn, so its result was discarded — every round, for the rest
    // of the session. The output would say "本次结算结果已丢弃" and the
    // character's health would never move.
    let s = story();

    // Round one: a line that will later be edited, and a reply.
    let first = play(&s, "（他后退一步）\n/quit\n", "e2e_edit_then_settle");

    // The user edits the line they said. The store is reopened between the
    // two runs, which is exactly what the desktop app does.
    {
        use dio_core::transcript::TranscriptStore;
        let mut repo =
            dio_store::SqliteCharacterMemoryRepository::open(&s.db).expect("the store reopens");
        let turns = repo
            .recent_turns(&SessionId::new("e2e_edit_then_settle"), 100)
            .expect("turns read");
        let user_line = turns
            .iter()
            .find(|t| t.kind == SourceType::UserMessage)
            .expect("the user's line is there");
        dio_app::chat::edit_turn(&mut repo, user_line.id.as_str(), "（他往前一步）")
            .expect("edit succeeds");
    }

    // Round two: the conversation continues. This round's settlement is the
    // one that used to be discarded.
    let second = play(&s, "（他又说了一句）\n/quit\n", "e2e_edit_then_settle");

    assert!(
        first.contains("世界正在变化"),
        "the first round's settlement must have run: {first}"
    );
    assert!(
        !second.contains("本次结算结果已丢弃"),
        "the settlement after the edit was discarded — the world stopped \
         updating: {second}"
    );
    assert!(
        second.contains("世界变化了"),
        "the settlement after the edit applied nothing — the world stopped \
         updating: {second}"
    );

    let painter = CharacterId::new(s.a.as_str());
    let health = recorded_health(&s, "e2e_edit_then_settle", &painter);
    assert_eq!(
        health.as_deref(),
        Some("Unconscious"),
        "the second round's settlement landed — the world really moved after \
         the edit: {health:?}"
    );
}
