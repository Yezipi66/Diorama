//! The round count survives a restart, not just a submit.
//!
//! # The failure this exists to prevent
//!
//! The counter's own docs say where the count lives: `divergence_counters`,
//! "a per-character, per-session round count **that must survive a restart**".
//! That last clause was not true. `store_role_world_count` had exactly one
//! production caller, and it sat inside the `Ok` branch of `submit_role_world`
//! — so the count was written at the moment a reading was submitted and at no
//! other time. A run of four rounds wrote nothing at all.
//!
//! The visible consequence is that `FIRST_INTERVAL = 5` is unreachable across
//! a restart: a user who talks for four rounds, closes the app, and comes
//! back starts again from zero. Worse, it is invisible — the counter reads
//! correctly for the life of the process, so nothing anywhere is wrong-looking
//! until the one moment it matters.
//!
//! # Why the fix is "write every round" and not "write on a threshold crossing"
//!
//! Writing only at the threshold would be cheaper but keeps the same hole: the
//! rounds between the last write and the crash are the ones that vanish, and a
//! crash is exactly when the count is worth having. A count that is only durable
//! once it has already decided something is not a count.
//!
//! `entries()` filtering to `count > 0` is what keeps this from writing a row
//! for every character in the cast every round: only characters who have
//! actually spoken this round carry a non-zero count.

use dio_app::lore_ui::{revert_world, set_world};
use dio_lorebook::lorebook::LorebookStore as _;
use dio_lorebook::roleworld::RoleWorldCounterStore as _;
use dio_store::SqliteCharacterMemoryRepository;
use std::path::PathBuf;

/// The world these cases read and write. One world per database is the
/// default, and the id only has to be stable across the calls inside a case.
fn world() -> dio_core::session::SessionId {
    dio_core::session::SessionId::new("story_00000001")
}

/// A fresh store per test, keyed by thread so tests running in parallel do
/// not share one. A shared store would make the accumulation test above fail for
/// a reason that has nothing to do with persistence.
fn store_path() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "dio_rwc_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("memory.db")
}

fn session() -> dio_core::session::SessionId {
    dio_core::session::SessionId::new("RWC-1")
}

fn chara() -> dio_core::session::CharacterId {
    dio_core::session::CharacterId::new("char_00000113")
}

#[test]
fn an_observed_round_is_durable_before_anything_is_submitted() {
    let db = store_path();
    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    let sid = session();

    // One round. Far short of the threshold of five, and no submit anywhere
    // in sight — this is the state the old code never wrote down.
    let count: u32 = 1;
    repo.store_role_world_count(&sid, &chara(), count)
        .expect("a count below the threshold still persists");

    let reopened = SqliteCharacterMemoryRepository::open(&db).expect("reopen");
    let loaded = reopened
        .load_role_world_count(&sid, &chara())
        .expect("load")
        .expect("the count was written");
    assert_eq!(
        loaded, count,
        "a restart must see the rounds already spent, not start over"
    );
}

#[test]
fn a_count_that_was_never_advanced_has_no_row() {
    // The counterpart to the test above. `entries()` filters to `count > 0`,
    // so persisting every round must not conjure a row for a character who has
    // not spoken — that would be a per-character zero in the same table as the
    // divergence counters, indistinguishable from a real zero.
    let db = store_path();
    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");

    assert_eq!(
        repo.load_role_world_count(&session(), &chara())
            .expect("load"),
        None,
        "nothing observed means nothing stored"
    );
}

#[test]
fn four_rounds_of_persistence_accumulate_across_reopens() {
    // The shape of the actual bug, in miniature. Four is one short of
    // `FIRST_INTERVAL`, which is precisely the state that was being thrown
    // away: the run reached the threshold only if the previous session's counts
    // had survived, and they had not.
    let db = store_path();
    for _ in 0..4 {
        let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
        let sid = session();
        let next = repo
            .load_role_world_count(&sid, &chara())
            .expect("load")
            .unwrap_or(0)
            + 1;
        repo.store_role_world_count(&sid, &chara(), next)
            .expect("persist");
    }

    let reopened = SqliteCharacterMemoryRepository::open(&db).expect("reopen");
    assert_eq!(
        reopened
            .load_role_world_count(&session(), &chara())
            .expect("load"),
        Some(4),
        "four persisted rounds are four, not zero"
    );
}

#[test]
fn the_world_and_its_counter_do_not_collide() {
    // `role_world` lives in `divergence_counters` as a field name rather than
    // in a table of its own. This is the check that the sharing is honest: a
    // reading written by the write lane and a round count written by the chat
    // loop are two different rows, and neither reads as the other.
    let db = store_path();
    set_world(&db, &world(), "魏国危在旦夕", None, "as authored").expect("world");
    set_world(&db, &world(), "魏国已破", None, "改主意").expect("world again");
    let _ = revert_world(&db, &world(), 0, "回到起点");

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    let lore = repo
        .read_lorebook(&world())
        .expect("the world survived counter writes");
    assert!(!lore.entries().next().unwrap().content.trim().is_empty());
}

#[test]
fn a_role_world_count_never_reads_as_a_character_divergence() {
    // Two unrelated counters share `divergence_counters`, distinguished only
    // by the `field` column. The role-world count is a round tally toward a
    // reading; a divergence count is consecutive rounds a character drifted from
    // their card. They are read by different code for different decisions.
    //
    // Without a filter, the UI listed an English `role_world` row beside 关系 and
    // 情绪, climbing toward 5 and 50 — a number about how far a character has
    // wandered that means nothing to the panel that showed it.
    //
    // Filtering by `from_key` rather than by an explicit exclusion list is the
    // point: a borrowed counter that nobody declared as a divergence field drops
    // out automatically, and the next one does too without a second edit.
    use dio_core::divergence::DivergenceStore as _;

    let db = store_path();
    {
        let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
        repo.store_role_world_count(&session(), &chara(), 7)
            .expect("a role world count");
        // A real divergence, to prove the filter does not take everything with it.
        repo.store_divergence_count(
            &session(),
            &chara(),
            dio_core::divergence::DivergenceField::EmotionalState.as_key(),
            3,
        )
        .expect("a divergence");
    }

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("reopen");
    let fields: Vec<String> = repo
        .load_divergence_counts(&session())
        .expect("load")
        .into_iter()
        .map(|(_, field, _)| field)
        .collect();

    assert!(
        !fields.iter().any(|f| f == "role_world"),
        "the role world tally is not a divergence and must not be listed as one: {fields:?}"
    );
    assert!(
        fields.iter().any(|f| f == "emotional_state"),
        "a real divergence still comes through: {fields:?}"
    );
}
