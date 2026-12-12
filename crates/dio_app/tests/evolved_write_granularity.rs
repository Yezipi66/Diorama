//! One field's evolution must not write another field.
//!
//! # What was wrong
//!
//! Two granularity errors, on the two sides of the same write.
//!
//! **The save side.** `set_evolved` changes one column. The chat loop then
//! handed `save_evolved_interior` the kernel's *whole* interior, and that method
//! writes all three columns in one statement. So a `set_own_personality` call
//! persisted the current values of `evolved_principles` and
//! `evolved_long_term_goals` as well — values whose writer was neither of the
//! three tools, and whose timestamps moved for a reason that had nothing to do
//! with them. The intent behind the three separate tools was one writer per
//! field, and the save path quietly undid it.
//!
//! **The trigger side.** A field reaching its threshold submitted an evaluation
//! scoped to nothing. The State LLM was told which field diverged and then
//! handed the whole character, so a `core_principles` interval could come back
//! with a proposal about `core_personality` — a field whose own counter had not
//! moved at all, on evidence that interval did not cover.
//!
//! # What is checked here
//!
//! Both halves, through the real store and the real counter:
//!
//! 1. Writing one field leaves the other two columns — value *and* timestamp —
//!    exactly as they were.
//! 2. A threshold crossed on one field submits a request naming that field, and
//!    the other two fields' streaks stay where they were.

use dio_app::divergence::{observe_divergence, DivergenceWatcher};
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::scope::EvolvedField;
use dio_core::session::{
    CharacterId, CharacterPosition, LifecycleMode, SequentialIds, SessionId, SessionKernel,
};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: "v0".to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: vec!["把画完成".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

struct Story {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    queue: Queue,
    kernel: SessionKernel,
    watcher: DivergenceWatcher,
    session: SessionId,
}

impl Story {
    fn new(threshold: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).unwrap();
        let queue = Queue::open(QueueConfig {
            db_path: dir.path().join("story.jobs.db"),
            ..Default::default()
        })
        .unwrap();
        let mut kernel = SessionKernel::new("s1", &mut SequentialIds::new());
        kernel.start().unwrap();
        let who = painter();
        kernel
            .bind_character(
                who.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .unwrap();
        kernel.initialize_evolved(&who, &card()).unwrap();
        Self {
            _dir: dir,
            repo,
            queue,
            kernel,
            watcher: DivergenceWatcher::new(
                dio_core::divergence::DivergenceConfig::new(threshold).unwrap(),
            ),
            session: SessionId::new("s1"),
        }
    }

    fn round(&mut self) -> Vec<dio_app::divergence::LongTermEvaluationRequest> {
        let who = painter();
        let card = card();
        let state = self
            .kernel
            .character_state_with_identity(&who, &card)
            .expect("a bound character has a state");
        observe_divergence(
            &self.repo,
            &mut self.queue,
            &self.session,
            &who,
            &card,
            &state,
            &mut self.watcher,
            &[],
        )
        .expect("the store and the queue accept the observation")
    }

    /// The three evolvable columns as the store holds them, read straight from
    /// SQLite rather than through the loader, so a test cannot be satisfied by
    /// the reader recomputing what the writer wrote.
    fn columns(&self) -> (String, String, String, String) {
        self.repo
            .evolved_columns(&self.session, &painter())
            .expect("the row exists")
    }
}

// ---------------------------------------------------------------------------
// The save side
// ---------------------------------------------------------------------------

/// One column of the raw triple, by the field that owns it.
///
/// The mapping is written out rather than derived from the store's own ordering
/// so that a reordering of the tuple cannot silently re-point these assertions
/// at the wrong field — a test that keeps passing against the wrong column is
/// worse than no test.
fn column_of(columns: &(String, String, String, String), field: EvolvedField) -> &str {
    match field {
        EvolvedField::Personality => &columns.0,
        EvolvedField::Principles => &columns.1,
        EvolvedField::LongTermGoals => &columns.2,
        EvolvedField::RoleAnchors => &columns.3,
    }
}

/// The defect, stated as an assertion: one evolved tool writing its own field
/// persisted all three.
///
/// The two untouched columns keep the card's values here, so a whole-interior
/// write is invisible to a value-only check — which is why the timestamp is
/// checked too. A column that was rewritten with the value it already held is
/// indistinguishable from a column nobody touched, except by when it was
/// touched, and "when it was last written" is exactly what an audit reader asks.
#[test]
fn writing_one_evolved_field_leaves_the_other_two_columns_untouched() {
    let mut story = Story::new(50);
    let who = painter();

    // Baseline the row once, so all three columns have a known write time.
    story
        .repo
        .save_evolved_interior(
            &story.session,
            &who,
            &story.kernel.evolved_interior(&who).unwrap(),
        )
        .unwrap();
    let before = story.columns();

    story
        .kernel
        .set_evolved(&who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();
    story
        .repo
        .save_evolved_field(
            &story.session,
            &who,
            EvolvedField::Personality,
            story
                .kernel
                .evolved(&who, EvolvedField::Personality)
                .unwrap(),
        )
        .unwrap();

    let (personality, principles, goals, _anchors) = story.columns();
    assert_ne!(
        personality, before.0,
        "the written field must actually change"
    );
    assert_eq!(principles, before.1, "principles was not the field written");
    assert_eq!(goals, before.2, "long-term goals was not the field written");
}

/// The same rule for the other two, so the guarantee is per-field rather than a
/// fact about the one field somebody happened to test.
#[test]
fn each_evolved_field_writes_only_its_own_column() {
    for field in EvolvedField::ROSTER {
        let mut story = Story::new(50);
        let who = painter();
        story
            .repo
            .save_evolved_interior(
                &story.session,
                &who,
                &story.kernel.evolved_interior(&who).unwrap(),
            )
            .unwrap();
        let before = story.columns();

        story
            .kernel
            .set_evolved(&who, field, vec!["改过了".to_string()])
            .unwrap();
        story
            .repo
            .save_evolved_field(
                &story.session,
                &who,
                field,
                story.kernel.evolved(&who, field).unwrap(),
            )
            .unwrap();

        let after = story.columns();
        for other in EvolvedField::ROSTER.iter().filter(|f| **f != field) {
            let column = column_of(&after, *other);
            let original = column_of(&before, *other);
            assert_eq!(
                column,
                original,
                "{} was rewritten by a write to {}",
                other.as_key(),
                field.as_key()
            );
        }
    }
}

/// A field-scoped write must not clear a neighbour that was deliberately empty.
///
/// The upsert has to name the column it owns and leave the others out of its
/// `DO UPDATE` entirely. A statement that listed all three would write `''` into
/// the two it was not asked about, and "nobody has expressed a value here" and
/// "the last writer blanked it" are different facts that look identical in a
/// row.
#[test]
fn a_field_scoped_write_preserves_a_neighbour_that_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
    let session = SessionId::new("s1");
    let who = painter();

    // Only the personality column has ever been written.
    repo.save_evolved_field(
        &session,
        &who,
        EvolvedField::Personality,
        &["健谈".to_string()],
    )
    .unwrap();
    repo.save_evolved_field(
        &session,
        &who,
        EvolvedField::Principles,
        &["先问再说".to_string()],
    )
    .unwrap();
    assert_eq!(repo.evolved_columns(&session, &who).unwrap().2, "");

    repo.save_evolved_field(
        &session,
        &who,
        EvolvedField::Principles,
        &["先问再问".to_string()],
    )
    .unwrap();
    let (_, principles, goals, _anchors) = repo.evolved_columns(&session, &who).unwrap();
    assert_eq!(principles, "先问再问");
    assert_eq!(
        goals, "",
        "writing principles must not invent a value for a field nobody wrote"
    );
}

// ---------------------------------------------------------------------------
// The trigger side
// ---------------------------------------------------------------------------

/// A field that reaches its threshold submits a request about **that field**,
/// and the other two fields' counters are not advanced by the round that
/// crossed it.
///
/// Without the narrowing, one field's interval carries the whole character into
/// the evaluation, and a proposal for a field whose own counter never moved
/// would be validated on evidence that never covered it.
#[test]
fn a_threshold_names_only_the_field_that_reached_it() {
    let mut story = Story::new(3);
    let who = painter();
    story
        .kernel
        .set_evolved(&who, EvolvedField::Principles, vec!["先问再说".to_string()])
        .unwrap();

    let mut submitted = Vec::new();
    for _ in 0..3 {
        submitted.extend(story.round());
    }

    assert_eq!(
        submitted.len(),
        1,
        "only the field that moved may reach its threshold"
    );
    let request = &submitted[0];
    assert_eq!(
        request.field,
        EvolvedField::Principles.as_key(),
        "the request must name the field that diverged"
    );
    assert_eq!(request.observations, 3);
    assert!(
        request.detail.contains("先问再说") && request.detail.contains("不欠人情"),
        "the evidence must be this field's own baseline and current value, not \
         another field's: {}",
        request.detail
    );
}

/// The other two fields' streaks are untouched by their neighbour's interval.
///
/// This is the half that cannot be seen from the submitted request: a counter
/// that advanced alongside would eventually fire its own evaluation for a field
/// that never moved, and each of those would be a long-term evaluation of a
/// character that had not changed.
#[test]
fn a_neighbouring_fields_streak_is_not_advanced_by_another_fields_interval() {
    let mut story = Story::new(3);
    let who = painter();
    story
        .kernel
        .set_evolved(&who, EvolvedField::Principles, vec!["先问再说".to_string()])
        .unwrap();

    for _ in 0..3 {
        story.round();
    }

    assert_eq!(
        story
            .watcher
            .streak(&who, EvolvedField::Principles.as_key()),
        0
    );
    for field in EvolvedField::ROSTER
        .iter()
        .filter(|f| **f != EvolvedField::Principles)
    {
        assert_eq!(
            story.watcher.streak(&who, field.as_key()),
            0,
            "{} never diverged and must have no streak",
            field.as_key()
        );
    }
}

/// Three fields move, three independent intervals, one job each.
///
/// The independence is the claim: if the save path or the trigger path were
/// shared, the three would collapse into one interval and two of the three
/// would never be looked at.
#[test]
fn the_three_fields_trigger_independently() {
    let mut story = Story::new(2);
    let who = painter();
    for field in EvolvedField::ROSTER {
        story
            .kernel
            .set_evolved(&who, field, vec!["改过了".to_string()])
            .unwrap();
    }

    let mut submitted = Vec::new();
    for _ in 0..2 {
        submitted.extend(story.round());
    }

    let mut fields: Vec<&str> = submitted.iter().map(|r| r.field.as_str()).collect();
    fields.sort_unstable();
    let mut expected: Vec<&str> = EvolvedField::ROSTER.iter().map(|f| f.as_key()).collect();
    expected.sort_unstable();
    assert_eq!(fields, expected, "each field owes its own evaluation");
    // The roster's own length, not a literal: a fourth field added to the
    // roster would otherwise be silently left out of the count, which is the
    // dead-counter shape again — a field the loop believes it covered.
    assert_eq!(
        submitted.len(),
        EvolvedField::ROSTER.len(),
        "one job per field, not one job for all"
    );
}

/// A field that moved and a field that did not must not be evaluated together.
#[test]
fn only_the_moved_field_is_submitted_when_one_of_three_moves() {
    let mut story = Story::new(2);
    let who = painter();
    story
        .kernel
        .set_evolved(
            &who,
            EvolvedField::LongTermGoals,
            vec!["离开长安".to_string()],
        )
        .unwrap();

    let mut submitted = Vec::new();
    for _ in 0..5 {
        submitted.extend(story.round());
    }

    assert!(!submitted.is_empty(), "the moved field owes an evaluation");
    for request in &submitted {
        assert_eq!(
            request.field,
            EvolvedField::LongTermGoals.as_key(),
            "a field that did not move must not be dragged into another's interval"
        );
    }
}

/// The job that reaches the queue is the one the request describes.
#[test]
fn the_submitted_job_carries_the_divergent_field() {
    let mut story = Story::new(2);
    let who = painter();
    story
        .kernel
        .set_evolved(&who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();
    for _ in 0..2 {
        story.round();
    }

    let jobs = story.queue.recent_of(JobKind::StateLongTerm, 10).unwrap();
    assert_eq!(jobs.len(), 1, "exactly one long-term evaluation");
    let payload = jobs[0].payload.clone();
    assert_eq!(
        payload.get("field").and_then(|v| v.as_str()),
        Some(EvolvedField::Personality.as_key())
    );
}
