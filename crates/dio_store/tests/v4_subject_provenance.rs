//! v4: the subject a memory is **about**, and the seven audit provenance fields.
//!
//! Two layers with two different jobs, and these tests hold the line between
//! them:
//!
//! * **Memory layer** — `MemoryContent::subject_ref`. Rides with recall, so it
//!   must come back from `active_memory_heads_for`.
//! * **Version layer** — `Revision::provenance`. Audit only, so it must survive
//!   a restart on the `Revision`, and must never appear on a retrieval head.
//!
//! And the one property that makes v4 free: a subject changes **no** embedded
//! text, so no stored vector is invalidated.

mod common;

use common::*;
use dio_core::memory::{
    ActiveMemoryHeadSource, Categories, CharacterMemoryRepository, ForceWrite, GameTime,
    MemoryContent, NewProposal, NewRevision, RevisionProvenance, SourceType, SubjectRef,
    WriteAuthority, WriteMode,
};
use dio_store::SqliteCharacterMemoryRepository;

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

fn subject(name: &str) -> Option<SubjectRef> {
    Some(SubjectRef::new(name).expect("valid subject"))
}

/// Content about someone who is **not** the scope owner — the case the subject
/// column exists for.
fn about(body: &str, name: &str) -> MemoryContent {
    MemoryContent::with_subject_ref(body, 1, Categories::empty(), subject(name))
}

fn full_provenance() -> RevisionProvenance {
    RevisionProvenance {
        source_excerpt: Some("她说她母亲怕水，从不靠近河边。".to_string()),
        source_type: SourceType::UserMessage,
        write_mode: WriteMode::Create,
        write_reason: Some("玩家主动交代的背景".to_string()),
        created_at: Some(GameTime::new("永昌三年 谷雨").expect("absolute in-world time")),
        vocab_version: Some(2),
        prompt_version: Some(7),
        // The v5 link is left absent on purpose: these tests must keep proving
        // that the seven v4 fields round-trip on their own, exactly as they do
        // for every write that happens outside a recorded conversation.
        // `v5_turns.rs` owns the populated case.
        source_turn: None,
    }
}

#[test]
fn subject_and_provenance_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(
            ForceWrite::with_provenance(
                target.clone(),
                about("怕水，从不靠近河边", "苏晚的母亲"),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
                full_provenance(),
            ),
            fw_key("k1"),
        )
        .unwrap()
        .memory
    };

    let repo = open(&path);
    let history = repo.revision_history(&mem_id).unwrap();
    assert_eq!(history.len(), 1);
    let genesis = &history[0];

    assert_eq!(
        genesis.content.subject().map(SubjectRef::as_str),
        Some("苏晚的母亲")
    );
    assert_eq!(genesis.provenance, full_provenance());
    assert_eq!(
        genesis.provenance.created_at.as_ref().map(GameTime::as_str),
        Some("永昌三年 谷雨")
    );
}

#[test]
fn absent_subject_and_provenance_round_trip_as_absent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(
            force_write(target.clone(), "畏光，白天出门必须戴帷帽"),
            fw_key("k1"),
        )
        .unwrap()
        .memory
    };

    let repo = open(&path);
    let genesis = repo.revision_history(&mem_id).unwrap().remove(0);
    // ⛔ Not "empty string", not a default timestamp: absent. Nothing may be
    // invented on a writer's behalf, least of all an in-world time.
    assert!(genesis.content.subject().is_none());
    assert!(genesis.provenance.is_unknown());
    assert!(genesis.provenance.created_at.is_none());
}

#[test]
fn each_revision_keeps_its_own_subject_and_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        let m = repo
            .force_write(
                ForceWrite::with_provenance(
                    target.clone(),
                    about("怕水", "苏晚的母亲"),
                    WriteAuthority::ExplicitIntentConfirmed,
                    Vec::new(),
                    full_provenance(),
                ),
                fw_key("k1"),
            )
            .unwrap()
            .memory;
        repo.add_revision(
            &m,
            NewRevision::with_provenance(
                about("怕水，也怕雨声", "苏晚的母亲"),
                WriteAuthority::SlashCommand,
                RevisionProvenance {
                    write_mode: WriteMode::Update,
                    write_reason: Some("玩家补充".to_string()),
                    ..RevisionProvenance::unknown()
                },
            ),
        )
        .unwrap();
        m
    };

    let repo = open(&path);
    let history = repo.revision_history(&mem_id).unwrap();
    assert_eq!(history.len(), 2);

    // The audit trail is per revision: the second write must not inherit the
    // first one's story about where the content came from.
    assert_eq!(history[0].provenance.write_mode, WriteMode::Create);
    assert_eq!(history[1].provenance.write_mode, WriteMode::Update);
    assert_eq!(history[1].provenance.source_type, SourceType::Unspecified);
    assert!(history[1].provenance.created_at.is_none());
    // The subject, being content, is whatever that revision's content said.
    for rev in &history {
        assert_eq!(
            rev.content.subject().map(SubjectRef::as_str),
            Some("苏晚的母亲")
        );
    }
}

#[test]
fn provenance_recorded_at_intake_survives_the_gate_hop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        let src = source("s1", "a1", "char_00000002");
        let bid = repo
            .record_batch(batch_input("b1", src.clone(), &["char_00000002"]))
            .unwrap();
        let pid = repo
            .insert_proposal(NewProposal::with_provenance(
                bid,
                target.clone(),
                about("怕水，从不靠近河边", "苏晚的母亲"),
                vec![src],
                full_provenance(),
            ))
            .unwrap();

        // Still readable as a Proposal, before any promotion.
        let pending = repo.proposals_for(&target).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].provenance, full_provenance());
        assert_eq!(
            pending[0].content.subject().map(SubjectRef::as_str),
            Some("苏晚的母亲")
        );

        repo.promote_proposal(&pid).unwrap().memory
    };

    // ⭐ The whole reason `proposals` carries these columns: promotion must
    // *carry* the intake provenance, never reconstruct it after the fact.
    let repo = open(&path);
    let genesis = repo.revision_history(&mem_id).unwrap().remove(0);
    assert_eq!(genesis.provenance, full_provenance());
    assert_eq!(
        genesis.content.subject().map(SubjectRef::as_str),
        Some("苏晚的母亲")
    );
}

#[test]
fn retrieval_heads_carry_the_subject() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    {
        let mut repo = open(&path);
        repo.force_write(
            ForceWrite::with_provenance(
                target.clone(),
                about("怕水，从不靠近河边", "苏晚的母亲"),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
                full_provenance(),
            ),
            fw_key("k1"),
        )
        .unwrap();
    }

    let repo = open(&path);
    let heads = repo.active_memory_heads_for(&target).unwrap();
    assert_eq!(heads.len(), 1);
    // Memory layer: the subject rides along with recall, which is what makes a
    // future "what is known about X" query one hop away.
    assert_eq!(
        heads[0].content.subject().map(SubjectRef::as_str),
        Some("苏晚的母亲")
    );
    // ⭐⭐ And the layering pays off: an `ActiveMemoryHead` has no provenance to
    // expose, because retrieval never loads a `Revision`. Audit data cannot leak
    // into recall by construction, not by discipline.
}

#[test]
fn a_subject_does_not_change_the_embedded_text() {
    let plain = MemoryContent::new("怕水，从不靠近河边", 1);
    let with_subject = about("怕水，从不靠近河边", "苏晚的母亲");
    // ⭐ The mechanical statement of "v4 invalidates no vector". If this ever
    // fails, `PREPROCESSING_SCHEMA_VERSION_V2` must move in the same commit.
    assert_eq!(plain.embedding_text(), with_subject.embedding_text());
}

#[test]
fn force_write_replay_with_different_provenance_is_a_conflict() {
    use dio_core::memory::MemoryError;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");
    let mut repo = open(&path);

    let first = ForceWrite::with_provenance(
        target.clone(),
        about("怕水", "苏晚的母亲"),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
        full_provenance(),
    );
    repo.force_write(first.clone(), fw_key("k1")).unwrap();

    // Byte-identical replay is still a replay.
    assert!(repo.force_write(first, fw_key("k1")).is_ok());

    // ⚠ Behavior change owned deliberately: provenance is part of structural
    // equality, so the same key with a different story about where the content
    // came from is a conflict, not a silent replay.
    let divergent = ForceWrite::with_provenance(
        target,
        about("怕水", "苏晚的母亲"),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
        RevisionProvenance {
            write_reason: Some("别的理由".to_string()),
            ..full_provenance()
        },
    );
    assert!(matches!(
        repo.force_write(divergent, fw_key("k1")),
        Err(MemoryError::IdempotencyConflict)
    ));
}

#[test]
fn a_corrupt_subject_column_is_reported_not_silently_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(force_write(target.clone(), "怕水"), fw_key("k1"))
            .unwrap()
            .memory
    };

    {
        // Only reachable by writing behind the store's back — which is exactly
        // what a hand-edited or half-migrated database looks like.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE revisions SET subject_ref = '  '", [])
            .unwrap();
    }

    let repo = open(&path);
    // A blank-but-present subject is not "no subject": it is a value the domain
    // type rejects, so it must surface rather than decode to `None`.
    assert!(repo.revision_history(&mem_id).is_err());
}

#[test]
fn an_unknown_source_type_token_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let target = scope("s1", "char_00000002");

    let mem_id = {
        let mut repo = open(&path);
        repo.force_write(force_write(target.clone(), "怕水"), fw_key("k1"))
            .unwrap()
            .memory
    };

    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE revisions SET source_type = 'Telepathy'", [])
            .unwrap();
    }

    let repo = open(&path);
    assert!(repo.revision_history(&mem_id).is_err());
}
