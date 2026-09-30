//! v6: the extraction watermark — one number per scope saying how far
//! "turn this conversation into memory" has got.
//!
//! Four properties are load-bearing here:
//!
//! * **It survives a restart.** A watermark the process owns the only copy of
//!   is not a watermark; the whole point is to be right about the backlog after
//!   a crash, and a crash ends the process.
//! * **It moves with the proposals, or not at all.** A pass that fails halfway
//!   must leave the store exactly where it was. If the watermark could advance
//!   without its proposals, the memories in those turns are gone and nothing on
//!   disk says so.
//! * **A replay is declined, not filed twice.** A process that committed and
//!   died before it could say so will offer the same pass again on the next
//!   run. Filing it a second time is how a character ends up remembering the
//!   same thing three times.
//! * **Scopes do not speak for each other.** Two characters in one session keep
//!   two watermarks, because they keep two sets of memories.

mod common;

use common::*;
use dio_core::memory::extraction::{ExtractionPass, TurnSeq};
use dio_core::memory::{
    CharacterMemoryRepository, InMemoryCharacterMemoryRepository, MemoryError, RawProposal,
    SourceRef,
};
use dio_core::session::CharacterId;
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

fn lin_yue() -> CharacterId {
    CharacterId::new("char_00000003")
}

/// A proposal owned by `owner`, citing `src`.
fn raw(owner: CharacterId, body: &str, src: SourceRef) -> RawProposal {
    RawProposal::new(owner, content(body), vec![src])
}

/// A pass for `character` in `s1`, through `seq`, carrying `proposals`.
fn pass(
    character: CharacterId,
    seq: u64,
    key: &str,
    src: SourceRef,
    proposals: Vec<RawProposal>,
) -> ExtractionPass {
    let visible = ["char_00000002", "char_00000003"];
    ExtractionPass::new(
        scope("s1", character.as_str()),
        TurnSeq::new(seq),
        batch_input(key, src, &visible),
        proposals,
    )
}

#[test]
fn a_scope_that_has_never_been_extracted_has_no_watermark() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        None,
        "absent must be absent, not zero: they are different facts"
    );
}

#[test]
fn a_pass_files_its_proposals_and_moves_the_watermark_and_both_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");
    let src = source("s1", "A-1", "char_00000002");

    {
        let mut repo = open(&path);
        let receipt = repo
            .record_extraction(pass(
                su_wan(),
                6,
                "extract/1:s1:char_00000002:0:6",
                src.clone(),
                vec![raw(su_wan(), "她母亲从不靠近那条河", src.clone())],
            ))
            .unwrap();
        assert!(!receipt.stale);
        assert!(receipt.batch.is_some());
        assert_eq!(receipt.proposals.len(), 1);
        assert_eq!(receipt.watermark, TurnSeq::new(6));
    }

    let repo = open(&path);
    assert_eq!(
        repo.extraction_watermark(&target).unwrap(),
        Some(TurnSeq::new(6))
    );
    let filed = repo.proposals_for(&target).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].content.body, "她母亲从不靠近那条河");
}

#[test]
fn a_pass_carrying_no_proposals_still_moves_the_watermark() {
    // "Nothing in these turns was worth recording" is an answer. If it did not
    // advance the watermark, the same turns would be read again on every pass
    // for the rest of the session's life.
    let dir = tempfile::tempdir().unwrap();
    let mut repo = open(&dir.path().join("store.db"));
    let src = source("s1", "A-1", "char_00000002");
    let receipt = repo
        .record_extraction(pass(su_wan(), 4, "k-empty", src, Vec::new()))
        .unwrap();
    assert!(receipt.proposals.is_empty());
    assert_eq!(receipt.watermark, TurnSeq::new(4));
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        Some(TurnSeq::new(4))
    );
}

#[test]
fn the_same_pass_offered_twice_is_declined_rather_than_filed_twice() {
    // The shape of recovery: a run that committed and then died before it could
    // report will offer this again.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");
    let src = source("s1", "A-1", "char_00000002");
    let mut repo = open(&path);

    let again = || {
        pass(
            su_wan(),
            6,
            "extract/1:s1:char_00000002:0:6",
            src.clone(),
            vec![raw(su_wan(), "她母亲从不靠近那条河", src.clone())],
        )
    };

    let first = repo.record_extraction(again()).unwrap();
    assert!(!first.stale);
    let second = repo.record_extraction(again()).unwrap();
    assert!(second.stale, "a replay is not an error, it is a no-op");
    assert!(second.batch.is_none());
    assert!(second.proposals.is_empty());
    assert_eq!(second.watermark, TurnSeq::new(6));

    assert_eq!(
        repo.proposals_for(&target).unwrap().len(),
        1,
        "the memory must exist once, not twice"
    );
}

#[test]
fn a_pass_the_watermark_has_already_passed_never_drags_it_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = open(&dir.path().join("store.db"));
    let src = source("s1", "A-1", "char_00000002");
    repo.record_extraction(pass(su_wan(), 20, "k-far", src.clone(), Vec::new()))
        .unwrap();

    let late = repo
        .record_extraction(pass(su_wan(), 6, "k-late", src, Vec::new()))
        .unwrap();
    assert!(late.stale);
    assert_eq!(
        late.watermark,
        TurnSeq::new(20),
        "the receipt reports where the watermark actually stands"
    );
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        Some(TurnSeq::new(20))
    );
}

#[test]
fn a_pass_that_fails_halfway_writes_nothing_at_all() {
    // ⭐ The property the whole method exists for. The second proposal cites a
    // source the batch does not authorize, so it is rejected — and the first
    // proposal, the batch, and the watermark must all go with it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");
    let src = source("s1", "A-1", "char_00000002");
    let uncited = source("s1", "A-9", "char_00000002");
    let mut repo = open(&path);

    let err = repo
        .record_extraction(pass(
            su_wan(),
            6,
            "k-halfway",
            src.clone(),
            vec![
                raw(su_wan(), "第一条，本来会被写进去", src.clone()),
                raw(su_wan(), "第二条，引用了批次外的来源", uncited),
            ],
        ))
        .unwrap_err();
    assert_eq!(err, MemoryError::UnknownSource);

    assert_eq!(
        repo.extraction_watermark(&target).unwrap(),
        None,
        "a failed pass must not advance the watermark"
    );
    assert!(
        repo.proposals_for(&target).unwrap().is_empty(),
        "the proposal that did validate must be rolled back with the one that did not"
    );

    // And the rollback is on disk, not merely in this handle.
    let reopened = open(&path);
    assert_eq!(reopened.extraction_watermark(&target).unwrap(), None);
    assert!(reopened.proposals_for(&target).unwrap().is_empty());
}

#[test]
fn an_extractor_cannot_file_a_memory_into_another_characters_head() {
    // The extractor proposes content; it never chooses a recipient. A pass
    // scoped to Su Wan carrying a proposal owned by Lin Yue is refused outright
    // rather than quietly re-homed.
    let dir = tempfile::tempdir().unwrap();
    let mut repo = open(&dir.path().join("store.db"));
    let src = source("s1", "A-1", "char_00000002");

    let err = repo
        .record_extraction(pass(
            su_wan(),
            6,
            "k-owner",
            src.clone(),
            vec![raw(lin_yue(), "别人的记忆", src)],
        ))
        .unwrap_err();
    assert_eq!(
        err,
        MemoryError::UnauthorizedOwner { owner: lin_yue() },
        "the refusal must name the owner that was attempted"
    );
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        None
    );
    assert!(repo
        .proposals_for(&scope("s1", "char_00000003"))
        .unwrap()
        .is_empty());
}

#[test]
fn two_characters_in_one_session_keep_two_watermarks() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = open(&dir.path().join("store.db"));
    let src = source("s1", "A-1", "char_00000002");

    repo.record_extraction(pass(su_wan(), 12, "k-su", src.clone(), Vec::new()))
        .unwrap();
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        Some(TurnSeq::new(12))
    );
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000003"))
            .unwrap(),
        None,
        "a character added later must inherit the backlog, not a claim it is done"
    );

    repo.record_extraction(pass(lin_yue(), 4, "k-lin", src, Vec::new()))
        .unwrap();
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        Some(TurnSeq::new(12))
    );
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000003"))
            .unwrap(),
        Some(TurnSeq::new(4))
    );
}

#[test]
fn the_same_character_in_another_session_is_another_watermark() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = open(&dir.path().join("store.db"));
    let src = source("s1", "A-1", "char_00000002");
    repo.record_extraction(pass(su_wan(), 12, "k-s1", src, Vec::new()))
        .unwrap();
    assert_eq!(
        repo.extraction_watermark(&scope("s2", "char_00000002"))
            .unwrap(),
        None
    );
}

#[test]
fn a_v5_database_gains_the_watermark_table_on_open() {
    // A real upgrade path, not a fresh v6 file: create the store, then put the
    // database back the way v5 left it and reopen.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    {
        let _ = open(&path);
    }
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        // Everything after v5 must go: a real v5 database has none of these.
        // ⚠ `character_relationships` (v10, debt-2 phase 5) is in this list
        // for the same reason: leaving a post-v5 table behind while stamping
        // user_version = 5 makes the cumulative migration try to CREATE it a
        // second time, and the whole upgrade aborts. Any future stage added to
        // this list must be dropped here too.
        //
        // ⚠ `lore_revisions` (v16, feat/worldview slice 1) is in this list for
        // that same reason: it is the one table in this schema with no
        // character column, and leaving it behind while stamping
        // user_version = 5 makes the cumulative migration CREATE it twice.
        //
        // ⚠ `divergence_counters` (v11, debt-2 phase 6) is in this list for
        // that exact reason. This list is the price of a cumulative migration
        // with unguarded `CREATE TABLE`, and it grows by one per stage: a v5
        // database is reconstructed by subtraction, so a new stage's table must
        // be subtracted too or the reconstruction is not a v5 database.
        conn.execute_batch(
            "DROP TABLE IF EXISTS state_history; \
             DROP TABLE IF EXISTS marked_memories; \
             DROP TABLE IF EXISTS character_states; \
             DROP TABLE IF EXISTS map_states; \
             DROP TABLE IF EXISTS pending_map_changes; \
             DROP TABLE IF EXISTS character_relationships; \
             DROP TABLE IF EXISTS divergence_counters; \
             DROP TABLE IF EXISTS card_revisions; \
             DROP TABLE IF EXISTS extraction_watermarks; \
             DROP TABLE IF EXISTS lore_revisions; \
             DROP TABLE IF EXISTS role_worlds; \
             DROP TABLE IF EXISTS lore_replay_flags; \
             PRAGMA user_version = 5;",
        )
        .unwrap();
    }

    let mut repo = open(&path);
    let src = source("s1", "A-1", "char_00000002");
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        None,
        "a v5 database has extracted nothing, and must say so rather than fail"
    );
    repo.record_extraction(pass(su_wan(), 3, "k-upgraded", src, Vec::new()))
        .unwrap();
    assert_eq!(
        repo.extraction_watermark(&scope("s1", "char_00000002"))
            .unwrap(),
        Some(TurnSeq::new(3))
    );
}

#[test]
fn the_persistent_and_in_memory_repositories_agree() {
    // Contract parity: the same four passes against both implementations must
    // produce the same receipts and the same final watermark. The in-memory one
    // gets its all-or-nothing from staging a copy rather than from a
    // transaction, so this is the test that keeps the two guarantees honest.
    let dir = tempfile::tempdir().unwrap();
    let mut sqlite = open(&dir.path().join("store.db"));
    let mut mem = InMemoryCharacterMemoryRepository::new();
    let target = scope("s1", "char_00000002");
    let src = source("s1", "A-1", "char_00000002");
    let uncited = source("s1", "A-9", "char_00000002");

    let good = || {
        pass(
            su_wan(),
            6,
            "k1",
            src.clone(),
            vec![raw(su_wan(), "她母亲从不靠近那条河", src.clone())],
        )
    };
    let doomed = || {
        pass(
            su_wan(),
            9,
            "k2",
            src.clone(),
            vec![raw(su_wan(), "会被回滚", uncited.clone())],
        )
    };

    let first_sqlite = sqlite.record_extraction(good()).unwrap();
    let first_mem = mem.record_extraction(good()).unwrap();
    assert_eq!(first_sqlite.stale, first_mem.stale);
    assert_eq!(first_sqlite.watermark, first_mem.watermark);
    assert_eq!(first_sqlite.proposals.len(), first_mem.proposals.len());

    let replay_sqlite = sqlite.record_extraction(good()).unwrap();
    let replay_mem = mem.record_extraction(good()).unwrap();
    assert!(replay_sqlite.stale && replay_mem.stale);
    assert_eq!(replay_sqlite.watermark, replay_mem.watermark);
    assert!(replay_sqlite.proposals.is_empty() && replay_mem.proposals.is_empty());

    assert_eq!(
        sqlite.record_extraction(doomed()).unwrap_err(),
        mem.record_extraction(doomed()).unwrap_err(),
        "both must reject the same pass with the same error"
    );
    assert_eq!(
        sqlite.extraction_watermark(&target).unwrap(),
        mem.extraction_watermark(&target).unwrap(),
        "and neither may have moved its watermark"
    );
    assert_eq!(
        sqlite.proposals_for(&target).unwrap().len(),
        mem.proposals_for(&target).unwrap().len()
    );
}
