//! Debt-2 phase 1: the round-end lifecycle write, end to end.
//!
//! # The seam this covers
//!
//! `dio_core` owns the rules (whose round counts, when the threshold flips) and
//! `dio_store` owns the survival (does the value come back). Neither owns the
//! question in between: does a real round of a real session actually land the
//! value on disk, for the characters that spoke and only for them?
//!
//! That is the wiring, and wiring is exactly the thing a unit test on either
//! side cannot reach. The chat loop's own round is not drivable from a test
//! without a model, so what is driven here is the same sequence the loop
//! performs — bind, restore-or-declare, count the speakers, write, close, reopen
//! — against the real repository and the real kernel. If the loop stops doing one
//! of these steps, this stops describing what the loop does.
//!
//! The one thing asserted from a *reader* rather than from the writer's own
//! return value: a retired cold start read back after a restart says `Retired`,
//! so the projection is handed no turn count that could re-include it.

use dio_core::character_card::{CharacterCard, CharacterCore, ColdStart, ExpiryPolicy};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{
    CharacterId, ColdStartFacts, LifecycleMode, SequentialIds, SessionId, SessionKernel,
};
use dio_store::SqliteCharacterMemoryRepository;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn healer() -> CharacterId {
    CharacterId::new(HEALER)
}

fn session() -> SessionId {
    SessionId::new("s1")
}

fn place() -> CharacterPosition {
    CharacterPosition::new("界", "区", "景")
}

fn card_for(character: &CharacterId, policy: ExpiryPolicy, enabled: bool) -> CharacterCard {
    CharacterCard {
        schema_version: "v1".to_string(),
        character_id: character.clone(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
        },
        cold_start: Some(ColdStart {
            enabled,
            relationship_premise: Some("他欠你一条命。".to_string()),
            first_meeting_context: Some("雨夜。".to_string()),
            initial_scene_hint: None,
            initial_user_assumption: None,
            opening_behavior_guidance: None,
            expiry_policy: policy,
        }),
        adaptive_interface: Default::default(),
        extensions: Default::default(),
    }
}

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

/// One bind, exactly as the chat loop's roster loop does it: bind with the
/// card's frozen mode, then restore the recorded lifecycle or declare one.
fn bind(kernel: &mut SessionKernel, repo: &SqliteCharacterMemoryRepository, card: &CharacterCard) {
    let id = card.character_id.clone();
    kernel
        .bind_character(
            id.clone(),
            LifecycleMode::from_expiry_policy(
                &card
                    .cold_start
                    .as_ref()
                    .expect("a cold-start card")
                    .expiry_policy,
            ),
            place(),
        )
        .expect("binds");
    kernel
        .set_health(&id, HealthStatus::Normal)
        .expect("health");
    let enabled = card.cold_start.as_ref().is_some_and(|cs| cs.enabled);
    match repo
        .load_cold_start_runtime(&session(), &id)
        .expect("reads")
    {
        Some((turns, active)) => kernel
            .restore_cold_start_runtime(&id, turns, active)
            .expect("restores"),
        None => kernel.initialize_cold_start(id, enabled).expect("declares"),
    }
}

/// One round's lifecycle work, exactly as the loop's end-of-round block does it:
/// count each speaker, then write what the kernel now holds.
fn settle_round(
    kernel: &mut SessionKernel,
    repo: &SqliteCharacterMemoryRepository,
    speakers: &[&CharacterId],
) {
    for id in speakers {
        kernel.record_cold_start_round(id).expect("counts");
        let (turns, active) = kernel.cold_start_runtime(id).expect("reads");
        repo.save_cold_start_runtime(&session(), id, turns, active)
            .expect("writes");
    }
}

#[test]
fn a_round_of_play_survives_a_restart_for_the_character_that_spoke() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(3), true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);

    for _ in 0..2 {
        settle_round(&mut kernel, &repo, &[&painter()]);
    }
    drop(kernel); // the process ends here

    // A fresh kernel against the same file. This is the only place the value
    // can have been lost, and it is the failure this phase exists to close.
    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted.start().expect("starts");
    bind(&mut restarted, &repo, &card);

    assert_eq!(restarted.cold_start_rounds(&painter()).expect("reads"), 2);
    assert!(restarted.cold_start_is_active(&painter()).expect("reads"));
    assert!(
        matches!(
            restarted.cold_start_facts(&painter()).expect("reads"),
            ColdStartFacts::AfterTurns { .. }
        ),
        "a live cold start still reports its mode's facts"
    );
}

#[test]
fn a_retirement_written_by_a_round_is_read_back_as_a_retirement() {
    // The restart that mattered. `AfterTurns(2)`, two rounds of play, relaunch:
    // the reader is handed `Retired` and no turn count, so nothing downstream can
    // reconstruct a live cold start out of the number.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(2), true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);
    settle_round(&mut kernel, &repo, &[&painter()]);
    settle_round(&mut kernel, &repo, &[&painter()]);
    assert!(
        !kernel.cold_start_is_active(&painter()).expect("reads"),
        "the second round reached the threshold"
    );
    drop(kernel);

    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted.start().expect("starts");
    bind(&mut restarted, &repo, &card);

    assert_eq!(restarted.cold_start_rounds(&painter()).expect("reads"), 2);
    assert_eq!(
        restarted.cold_start_facts(&painter()).expect("reads"),
        ColdStartFacts::Retired,
        "the reader gets the decision, not the inputs to re-derive it"
    );
    // And a third round does not resurrect it.
    settle_round(&mut restarted, &repo, &[&painter()]);
    assert_eq!(
        restarted.cold_start_facts(&painter()).expect("reads"),
        ColdStartFacts::Retired
    );
    assert!(!restarted.cold_start_is_active(&painter()).expect("reads"));
}

#[test]
fn a_round_counts_only_the_characters_that_spoke_in_it() {
    // The painter talks every round; the healer talks in the second. The healer's
    // counter must be one afterwards, not three — it has lived through one round,
    // and retiring its cold start on the painter's schedule would end
    // initialization material it never got the chance to use.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let painter_card = card_for(&painter(), ExpiryPolicy::AfterTurns(3), true);
    let healer_card = card_for(&healer(), ExpiryPolicy::AfterTurns(3), true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &painter_card);
    bind(&mut kernel, &repo, &healer_card);

    settle_round(&mut kernel, &repo, &[&painter()]);
    settle_round(&mut kernel, &repo, &[&painter(), &healer()]);
    settle_round(&mut kernel, &repo, &[&painter()]);

    assert_eq!(kernel.cold_start_rounds(&painter()).expect("reads"), 3);
    assert_eq!(kernel.cold_start_rounds(&healer()).expect("reads"), 1);
    assert!(!kernel.cold_start_is_active(&painter()).expect("reads"));
    assert!(
        kernel.cold_start_is_active(&healer()).expect("reads"),
        "one counted round of three does not retire the healer"
    );

    // And on disk, which is the part a restart depends on.
    assert_eq!(
        repo.load_cold_start_runtime(&session(), &painter())
            .expect("reads"),
        Some((3, false))
    );
    assert_eq!(
        repo.load_cold_start_runtime(&session(), &healer())
            .expect("reads"),
        Some((1, true))
    );
}

#[test]
fn a_character_who_spoke_twice_in_one_round_is_counted_once() {
    // A round is a round. Counting replies would make a chatty character burn
    // through an `AfterTurns(3)` cold start three times faster than a quiet one
    // for no reason a reader could name.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(5), true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);

    // The loop's own bookkeeping is a set, so the second reply is one entry.
    let speakers: std::collections::HashSet<CharacterId> =
        [painter(), painter()].into_iter().collect();
    for id in &speakers {
        kernel.record_cold_start_round(id).expect("counts");
        let (turns, active) = kernel.cold_start_runtime(id).expect("reads");
        repo.save_cold_start_runtime(&session(), id, turns, active)
            .expect("writes");
    }

    assert_eq!(kernel.cold_start_rounds(&painter()).expect("reads"), 1);
    assert_eq!(
        repo.load_cold_start_runtime(&session(), &painter())
            .expect("reads"),
        Some((1, true))
    );
}

#[test]
fn a_card_with_cold_start_disabled_starts_inactive_and_stays_there() {
    // `enabled = false` with a threshold is a legal card: the author wrote the
    // policy and then switched the feature off. Restoring must not switch it
    // back on, and neither must the passage of rounds.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(2), false);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);

    assert!(!kernel.cold_start_is_active(&painter()).expect("reads"));
    for _ in 0..5 {
        settle_round(&mut kernel, &repo, &[&painter()]);
    }
    assert!(
        !kernel.cold_start_is_active(&painter()).expect("reads"),
        "counting must not switch on something the author switched off"
    );
    drop(kernel);

    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted.start().expect("starts");
    bind(&mut restarted, &repo, &card);
    assert!(!restarted.cold_start_is_active(&painter()).expect("reads"));
    assert_eq!(
        restarted.cold_start_facts(&painter()).expect("reads"),
        ColdStartFacts::Retired
    );
}

#[test]
fn a_manual_retirement_survives_a_restart() {
    // `Manual` has no threshold; it ends when the user says so. The retire is an
    // in-memory state, so without the stored flag a relaunch would find it active
    // again and resume handing out cold-start material the user had turned off.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::Manual, true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);
    kernel.retire_manual(&painter()).expect("retires");
    let (turns, active) = kernel.cold_start_runtime(&painter()).expect("reads");
    repo.save_cold_start_runtime(&session(), &painter(), turns, active)
        .expect("writes");
    assert!(!active, "a retire has to reach the stored flag");
    drop(kernel);

    let mut restarted = SessionKernel::new("s2", &mut ids);
    restarted.start().expect("starts");
    bind(&mut restarted, &repo, &card);
    assert!(
        !restarted.cold_start_is_active(&painter()).expect("reads"),
        "the user's retirement is still in force after a relaunch"
    );
    assert!(
        matches!(
            restarted.cold_start_facts(&painter()).expect("reads"),
            ColdStartFacts::Manual { .. }
        ),
        "and the mode's own fact is still the one that reports it"
    );
}

#[test]
fn a_fresh_session_starts_from_the_card_and_does_not_inherit_a_retirement() {
    // A new story in the same database is a new character. The lifecycle is keyed
    // by session precisely so that one story's expiry cannot follow the user into
    // the next one.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(1), true);

    {
        let mut ids = SequentialIds::new();
        let mut kernel = SessionKernel::new("s", &mut ids);
        kernel.start().expect("starts");
        bind(&mut kernel, &repo, &card);
        settle_round(&mut kernel, &repo, &[&painter()]);
        assert!(!kernel.cold_start_is_active(&painter()).expect("reads"));
    }

    // A different session, same character, same card.
    let mut ids = SequentialIds::new();
    let mut second = SessionKernel::new("s2", &mut ids);
    second.start().expect("starts");
    second
        .bind_character(
            painter(),
            LifecycleMode::from_expiry_policy(&ExpiryPolicy::AfterTurns(1)),
            place(),
        )
        .expect("binds");
    assert_eq!(
        repo.load_cold_start_runtime(&SessionId::new("s2"), &painter())
            .expect("reads"),
        None,
        "the first story's rows are not this story's rows"
    );
}

#[test]
fn a_heal_mid_story_does_not_re_arm_a_retired_cold_start() {
    // Two writers, one table. The `/heal` path writes health and position; if its
    // upsert did not name the two lifecycle columns, it would reset them to their
    // defaults and hand the character its introduction back in the middle of a
    // fight.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let card = card_for(&painter(), ExpiryPolicy::AfterTurns(1), true);

    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel.start().expect("starts");
    bind(&mut kernel, &repo, &card);
    settle_round(&mut kernel, &repo, &[&painter()]);
    assert_eq!(
        repo.load_cold_start_runtime(&session(), &painter())
            .expect("reads"),
        Some((1, false))
    );

    kernel
        .set_health(&painter(), HealthStatus::Injured)
        .expect("health");
    repo.save_character_state(
        &session(),
        &painter(),
        Some(&place()),
        Some(HealthStatus::Injured),
    )
    .expect("heal writes");

    assert_eq!(
        repo.load_cold_start_runtime(&session(), &painter())
            .expect("reads"),
        Some((1, false)),
        "a heal must leave the lifecycle alone"
    );
    let (health, _) = repo
        .load_character_state(&session(), &painter())
        .expect("reads")
        .expect("a row");
    assert_eq!(health, HealthStatus::Injured, "and the heal was recorded");
}
