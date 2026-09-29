//! Slice 4c: the handler that turns a queued role-world job into a stored
//! reading, and the write-model method it needs.
//!
//! # What the handler does and does not do
//!
//! It **does not** assemble a prompt. The prompt was frozen into the payload at
//! submit time (see `role_world_job.rs`), so this code cannot generate a
//! different reading than the one the job was created for — including on a
//! retry, which is the whole reason the prompt travels at all.
//!
//! It **does** refuse to write what it did not get. A blank or failed
//! generation is not a position, and storing one would be the system asserting
//! a view the character never expressed.

use dio_app::role_world_job::RoleWorldJob;
use dio_lorebook::roleworld::RoleWorldStore;
use dio_store::SqliteCharacterMemoryRepository;

fn repo() -> (tempfile::TempDir, SqliteCharacterMemoryRepository) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("s.db")).unwrap();
    (dir, repo)
}

fn job(prompt: &str) -> RoleWorldJob {
    RoleWorldJob {
        session_id: "s1".to_string(),
        character_id: "char_00000001".to_string(),
        prompt: prompt.to_string(),
        trigger: dio_lorebook::roleworld::RoleWorldSource::Periodic,
        generated_at: 1_700_000_000_000,
    }
}

#[test]
fn a_generated_reading_is_stored_against_its_character_and_session() {
    use dio_app::role_world_prompt::apply_role_world;
    let (_dir, repo) = repo();
    let session = dio_core::session::SessionId::new("s1");
    let character = dio_core::session::CharacterId::new("char_00000001");

    let outcome = apply_role_world(
        &repo,
        &job("魏国撑不了多久，蜀汉会赢。"),
        "魏国撑不了多久，蜀汉会赢。",
    );
    assert!(
        outcome.is_ok(),
        "a non-blank generation is stored: {outcome:?}"
    );

    let stored = repo
        .read_role_world(&session, &character)
        .unwrap()
        .expect("stored");
    assert_eq!(stored.content, "魏国撑不了多久，蜀汉会赢。");
    assert_eq!(
        stored.source,
        dio_lorebook::roleworld::RoleWorldSource::Periodic
    );
}

#[test]
fn a_blank_generation_is_refused_rather_than_stored() {
    // ⭐ The failure this prevents: the model returns an empty string, the
    // handler dutifully writes it, and the character is left holding a
    // position that says nothing — rendered into every later prompt, and
    // indistinguishable from a real (if very short) conclusion.
    use dio_app::role_world_prompt::{apply_role_world, RoleWorldOutcome};
    for blank in ["", "   ", "\n\t "] {
        let (_dir, repo) = repo();
        let outcome = apply_role_world(&repo, &job("the prompt is irrelevant here"), blank);
        // ⭐ Declined, not Err. A model that answers nothing has *not* failed —
        // it declined, and the queue must not retry a question it already
        // answered. The invariant is that nothing lands in the store, not that
        // the call looks like a failure.
        assert_eq!(
            outcome.expect("a decline is a success"),
            RoleWorldOutcome::Declined,
            "a blank reading must be declined, not stored: {blank:?}"
        );
        let session = dio_core::session::SessionId::new("s1");
        let character = dio_core::session::CharacterId::new("char_00000001");
        assert!(
            repo.read_role_world(&session, &character)
                .unwrap()
                .is_none(),
            "nothing may be stored for a blank reading"
        );
    }
}

#[test]
fn a_job_naming_a_character_this_store_never_minted_is_refused() {
    use dio_app::role_world_prompt::apply_role_world;
    let (_dir, repo) = repo();
    let mut bad = job("a reading");
    bad.character_id = "not an id".to_string();
    assert!(apply_role_world(&repo, &bad, "a reading").is_err());
}

#[test]
fn the_second_generation_replaces_the_first_and_keeps_the_version() {
    use dio_app::role_world_prompt::apply_role_world;
    let (_dir, repo) = repo();
    let session = dio_core::session::SessionId::new("s1");
    let character = dio_core::session::CharacterId::new("char_00000001");

    apply_role_world(&repo, &job("p1"), "我以为会赢。").unwrap();
    apply_role_world(&repo, &job("p2"), "我错了。").unwrap();

    let stored = repo.read_role_world(&session, &character).unwrap().unwrap();
    assert_eq!(stored.content, "我错了。");
    assert_eq!(
        stored.version, 1,
        "the store advances the version, not the handler"
    );
}
