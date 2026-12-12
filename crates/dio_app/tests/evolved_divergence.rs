//! End to end: a character that becomes somebody else reaches a threshold, and
//! one that does not, does not.
//!
//! # What the other test files do not cover
//!
//! `divergence_trigger.rs` drives [`observe_divergence`] with a hand-built
//! `CharacterState`, which proves the counter and the queue work. It cannot
//! prove the thing this whole change is about, because a hand-built state can
//! differ from the card by construction.
//!
//! So this file goes through the real path: bind a character, let its own Chat
//! LLM write its interior, read the state back the way the chat loop does, and
//! observe. If the projection were still copying the card in per round, every
//! assertion here would pass vacuously *or* fail, depending on which read path
//! was used — and the vacuous pass is the failure this file exists to make
//! impossible to ship.

use dio_app::divergence::{observe_divergence, DivergenceWatcher};
use dio_bg_queue::{JobKind, Queue, QueueConfig};
use dio_core::character_card::{CharacterCard, CharacterCore};
use dio_core::divergence::{divergence_of, DivergenceConfig, FieldDivergence};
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
        character_id: CharacterId::new(PAINTER),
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
}

impl Story {
    /// A story whose character is bound and baselined from its card, which is
    /// the state a real session reaches before the first round.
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
        let who = &painter();
        kernel
            .bind_character(
                who.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .unwrap();
        kernel.initialize_evolved(who, &card()).unwrap();
        Self {
            _dir: dir,
            repo,
            queue,
            kernel,
            watcher: DivergenceWatcher::new(DivergenceConfig::new(threshold).unwrap()),
        }
    }

    /// One round, through exactly the read path the chat loop uses.
    fn round(&mut self) -> Vec<dio_app::divergence::LongTermEvaluationRequest> {
        let who = &painter();
        let card = card();
        let state = self
            .kernel
            .character_state_with_identity(who, &card)
            .expect("a bound character has a state");
        observe_divergence(
            &self.repo,
            &mut self.queue,
            &SessionId::new("s1"),
            who,
            &card,
            &state,
            &mut self.watcher,
            &[],
        )
        .expect("the store and the queue accept the observation")
    }
}

// ---------------------------------------------------------------------------
// The comparison can be false
// ---------------------------------------------------------------------------

/// The single assertion the rest of this file rests on: with the character
/// moved, the state's own field and the card's baseline genuinely disagree, and
/// `divergence_of` says so.
///
/// If this ever reads `Matches` for a state that holds different values, the
/// counter is comparing a copy against its source again and every test below it
/// is measuring an arithmetic identity rather than a character.
#[test]
fn a_character_that_moved_really_does_diverge() {
    let mut story = Story::new(50);
    let who = &painter();
    for (field, evolved) in [
        (EvolvedField::Personality, "健谈"),
        (EvolvedField::Principles, "先问再说"),
        (EvolvedField::LongTermGoals, "离开长安"),
    ] {
        story
            .kernel
            .set_evolved(who, field, vec![evolved.to_string()])
            .unwrap();
        let state = story
            .kernel
            .character_state_with_identity(who, &card())
            .unwrap();
        assert!(
            matches!(
                divergence_of(field_key(field), &card(), &state),
                FieldDivergence::Diverges { .. }
            ),
            "{} must be able to read as divergent",
            field.as_key()
        );
    }
}

/// A character that has not moved reads as a match — the other half of the
/// claim, and the one that says the comparison is not simply always-true.
#[test]
fn a_character_that_did_not_move_matches_its_baseline() {
    let story = Story::new(50);
    let who = &painter();
    let state = story
        .kernel
        .character_state_with_identity(who, &card())
        .unwrap();
    for field in EvolvedField::ROSTER {
        assert!(
            matches!(
                divergence_of(field_key(field), &card(), &state),
                FieldDivergence::Matches { .. }
            ),
            "{} must read as a match right after the baseline is taken",
            field.as_key()
        );
    }
}

fn field_key(field: EvolvedField) -> dio_core::divergence::DivergenceField {
    dio_core::divergence::DivergenceField::from_key(field.as_key())
        .expect("every evolvable field is an observed divergence field")
}

// ---------------------------------------------------------------------------
// The counter moves, and it stops
// ---------------------------------------------------------------------------

/// A character that has become somebody else, observed every round, reaches
/// the threshold and submits exactly one long-term evaluation — for the field
/// that actually moved, carrying how long it took.
#[test]
fn a_moved_character_reaches_the_threshold_and_submits_one_evaluation() {
    let mut story = Story::new(3);
    let who = &painter();
    story
        .kernel
        .set_evolved(who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();

    let mut fired = Vec::new();
    for _ in 0..3 {
        fired.extend(story.round());
    }

    assert_eq!(fired.len(), 1, "one threshold crossing, one evaluation");
    let request = &fired[0];
    assert_eq!(
        request.field,
        EvolvedField::Personality.as_key(),
        "and it names the field that actually moved"
    );
    assert_eq!(request.observations, 3, "and how long it took");
    assert_eq!(request.character, PAINTER);

    let job = story
        .queue
        .fetch_next_of(JobKind::StateLongTerm, true)
        .unwrap()
        .expect("a long-term job is on disk");
    assert_eq!(job.kind, JobKind::StateLongTerm);
}

/// The streak is cleared at the threshold, so one long drift cannot produce one
/// evaluation per *round*. Without the clear, a character that has moved for a
/// hundred rounds would have scheduled a hundred evaluations of the same drift.
///
/// # The tail of this test changed, and the reason is the same as elsewhere
///
/// It used to assert that the next completed interval fires again. That rule is
/// what made a single never-resolving drift cost one evaluation per interval
/// rather than one, and it is now a hold: a field that has not been *observed*
/// back on its baseline fires once. The re-arming case is covered in
/// `emotional_state_granularity.rs`; the first half here, which is the part this
/// test is named for, is untouched and is the real assertion — the counter is at
/// zero afterwards, and a cleared counter does not re-fire on the next round.
#[test]
fn the_streak_is_cleared_at_the_threshold_and_starts_over() {
    let mut story = Story::new(3);
    let who = &painter();
    story
        .kernel
        .set_evolved(who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();

    for _ in 0..3 {
        story.round();
    }
    assert_eq!(
        story
            .watcher
            .streak(who, EvolvedField::Personality.as_key()),
        0,
        "the interval is over and the counter has been cleared"
    );

    // Two more rounds are short of a second interval; the third completes it,
    // and the hold keeps it from being a second job while the drift is
    // unchanged. The counter is still counting, so the interval really did
    // complete — it is the firing that is held, not the measurement.
    for _ in 0..2 {
        assert!(
            story.round().is_empty(),
            "a cleared counter must not re-fire on the next round"
        );
    }
    let fired = story.round();
    assert!(
        fired.is_empty(),
        "a drift that has never been seen back on its baseline is one thing to \
         look at, and the streak behind it is still counting"
    );
    assert_eq!(
        story
            .watcher
            .streak(who, EvolvedField::Personality.as_key()),
        0,
        "and the counter did reach its threshold again — the hold is on the \
         firing, not on the count"
    );
}

/// The other half: a character sitting on its baseline produces no job at all,
/// however many rounds go by. A counter that counted matches would be measuring
/// something other than drift.
#[test]
fn a_character_on_its_baseline_never_fires() {
    let mut story = Story::new(3);
    for _ in 0..10 {
        assert!(
            story.round().is_empty(),
            "a character that has not moved schedules nothing"
        );
    }
    assert_eq!(story.queue.stats().unwrap().pending, 0);
    assert_eq!(
        story
            .watcher
            .streak(&painter(), EvolvedField::Personality.as_key()),
        0
    );
}

/// Moving and then coming back resets the streak entirely, because the
/// question the counter answers is "how long *continuously*". A drift, a return,
/// and a second drift is two short drifts — not one long one.
#[test]
fn returning_to_the_baseline_resets_the_streak_entirely() {
    let mut story = Story::new(3);
    let who = &painter();
    story
        .kernel
        .set_evolved(who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();
    for _ in 0..2 {
        assert!(
            story.round().is_empty(),
            "two rounds are below the threshold"
        );
    }
    assert_eq!(
        story
            .watcher
            .streak(who, EvolvedField::Personality.as_key()),
        2
    );

    // The character says it has settled again.
    story
        .kernel
        .set_evolved(who, EvolvedField::Personality, vec!["寡言".to_string()])
        .unwrap();
    assert!(story.round().is_empty(), "matching must not fire anything");
    assert_eq!(
        story
            .watcher
            .streak(who, EvolvedField::Personality.as_key()),
        0,
        "and it resets the streak entirely rather than decrementing"
    );
}

/// A field the character has not touched is not collateral damage. Only the
/// field that moved counts, so a personality change must not drag the
/// principles counter along with it just because they are baselined together.
#[test]
fn only_the_field_that_moved_accumulates() {
    let mut story = Story::new(3);
    let who = &painter();
    story
        .kernel
        .set_evolved(
            who,
            EvolvedField::LongTermGoals,
            vec!["离开长安".to_string()],
        )
        .unwrap();
    for _ in 0..2 {
        story.round();
    }
    let streak = |w: &DivergenceWatcher, f: EvolvedField| w.streak(who, f.as_key());
    assert_eq!(streak(&story.watcher, EvolvedField::LongTermGoals), 2);
    assert_eq!(streak(&story.watcher, EvolvedField::Personality), 0);
    assert_eq!(streak(&story.watcher, EvolvedField::Principles), 0);
}

/// The three fields reach a threshold **independently**, and a batch of them
/// fires one job each. This is what the whole change was for: before it, these
/// three counters were structurally incapable of moving, so a character could
/// drift in all three and be asked about none.
#[test]
fn each_evolvable_field_fires_on_its_own_interval() {
    let mut story = Story::new(2);
    let who = &painter();
    for field in EvolvedField::ROSTER {
        story
            .kernel
            .set_evolved(who, field, vec!["已经不是原来的说法".to_string()])
            .unwrap();
    }

    let mut fields: Vec<String> = Vec::new();
    for _ in 0..2 {
        for request in story.round() {
            fields.push(request.field.clone());
        }
    }
    fields.sort();
    let mut expected: Vec<String> = EvolvedField::ROSTER
        .iter()
        .map(|f| f.as_key().to_string())
        .collect();
    expected.sort();
    assert_eq!(
        fields, expected,
        "every field that moved gets its own evaluation"
    );
    // The roster's length rather than a literal. A fourth evolvable field
    // has to come with a fourth job; a count written out here would have gone
    // on asserting three while four were queued, which reads as a passing test
    // about a field nobody was evaluating.
    assert_eq!(
        story.queue.stats().unwrap().pending,
        EvolvedField::ROSTER.len(),
        "one job per evolvable field, no more and no fewer"
    );
}

/// And the value survives: a streak that a restart silently zeroed is not
/// counting anything, so the divergence observation reads the *store*, not the
/// kernel's copy of it.
#[test]
fn a_streak_survives_a_restart_and_keeps_counting() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("story.db");
    let session = SessionId::new("s1");
    let baseline_card = card();

    {
        let who = &painter();
        let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
        let mut kernel = SessionKernel::new("s1", &mut SequentialIds::new());
        kernel
            .bind_character(
                who.clone(),
                LifecycleMode::Manual,
                CharacterPosition::new("长安", "酒馆", "大厅"),
            )
            .unwrap();
        kernel.initialize_evolved(who, &baseline_card).unwrap();
        kernel
            .set_evolved(who, EvolvedField::Principles, vec!["先问再说".to_string()])
            .unwrap();
        repo.save_evolved_interior(&session, who, &kernel.evolved_interior(who).unwrap())
            .unwrap();
        let mut watcher = DivergenceWatcher::new(DivergenceConfig::new(50).unwrap());
        let mut queue = Queue::open(QueueConfig {
            db_path: dir.path().join("story.jobs.db"),
            ..Default::default()
        })
        .unwrap();
        for _ in 0..7 {
            let state = kernel
                .character_state_with_identity(who, &baseline_card)
                .unwrap();
            observe_divergence(
                &repo,
                &mut queue,
                &session,
                who,
                &baseline_card,
                &state,
                &mut watcher,
                &[],
            )
            .unwrap();
        }
    }

    // A second run: everything is rebuilt from the database, including the
    // character's interior and the streak it had accumulated.
    let who = &painter();
    let repo = SqliteCharacterMemoryRepository::open(&db).unwrap();
    let mut kernel = SessionKernel::new("s1", &mut SequentialIds::new());
    kernel
        .bind_character(
            who.clone(),
            LifecycleMode::Manual,
            CharacterPosition::new("长安", "酒馆", "大厅"),
        )
        .unwrap();
    let stored = repo.load_evolved_interior(&session, who).unwrap();
    kernel.restore_evolved(who, stored.as_ref()).unwrap();
    assert_eq!(
        kernel.evolved(who, EvolvedField::Principles).unwrap(),
        ["先问再说"],
        "the character must come back as it was, not as its card says"
    );

    let mut watcher =
        DivergenceWatcher::restore(&repo, &session, DivergenceConfig::new(50).unwrap());
    assert_eq!(
        watcher.streak(who, EvolvedField::Principles.as_key()),
        7,
        "and the streak it had accumulated comes back with it"
    );
    let mut queue = Queue::open(QueueConfig {
        db_path: dir.path().join("story.jobs.db"),
        ..Default::default()
    })
    .unwrap();
    let state = kernel
        .character_state_with_identity(who, &baseline_card)
        .unwrap();
    let fired = observe_divergence(
        &repo,
        &mut queue,
        &session,
        who,
        &baseline_card,
        &state,
        &mut watcher,
        &[],
    )
    .unwrap();
    assert!(
        fired.is_empty(),
        "eight rounds is still below the threshold"
    );
    assert_eq!(
        watcher.streak(who, EvolvedField::Principles.as_key()),
        8,
        "and it keeps counting from where it was"
    );
}

/// The store is what carries a streak between runs, and a fresh read must show
/// the same number the watcher holds — otherwise the count a UI would display
/// and the count that decides a trigger are two different numbers.
#[test]
fn the_stored_streak_and_the_live_streak_agree() {
    let dir = tempfile::tempdir().unwrap();
    let repo: SqliteCharacterMemoryRepository =
        SqliteCharacterMemoryRepository::open(dir.path().join("story.db")).unwrap();
    let mut story = Story::new(50);
    let who = &painter();
    story
        .kernel
        .set_evolved(who, EvolvedField::Personality, vec!["健谈".to_string()])
        .unwrap();
    for _ in 0..4 {
        story.round();
    }
    let live = story
        .watcher
        .streak(who, EvolvedField::Personality.as_key());
    let stored = dio_core::divergence::DivergenceCounter::restore(
        &story.repo,
        &SessionId::new("s1"),
        Default::default(),
    );
    assert_eq!(live, 4);
    assert_eq!(stored.get(who, EvolvedField::Personality.as_key()), live);
    drop(repo);
}
