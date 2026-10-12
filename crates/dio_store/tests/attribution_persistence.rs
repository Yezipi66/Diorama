//! Tests for retrieval_attributions persistence in the SQLite store.
//!
//! Verifies that attribution records can be saved and read back correctly.

use dio_store::sqlite::repo::RetrievalAttributionRecord;
use dio_store::SqliteCharacterMemoryRepository;

fn test_record(turn_id: &str, position: u64) -> RetrievalAttributionRecord {
    RetrievalAttributionRecord {
        turn_id: turn_id.to_string(),
        memory_id: format!("mem_{:08}", position + 1),
        revision_id: format!("rev_{:08}", position + 1),
        session: "session_1".to_string(),
        character: "char_00000001".to_string(),
        position,
        inter: 5,
        q_total: 10,
        content_preview: format!("Content preview for position {}", position),
        source: "lexical".to_string(),
        was_filtered: false,
        filter_reason: None,
        similarity: None,
    }
}

#[test]
fn save_and_read_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let record = test_record("turn_1", 0);
    repo.save_retrieval_attribution("turn_1", &record).unwrap();

    let records = repo.get_retrieval_attributions("turn_1").unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].memory_id, record.memory_id);
    assert_eq!(records[0].position, record.position);
    assert_eq!(records[0].inter, record.inter);
    assert_eq!(records[0].content_preview, record.content_preview);
}

#[test]
fn empty_result_for_unknown_turn() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let records = repo.get_retrieval_attributions("nonexistent").unwrap();
    assert!(records.is_empty());
}

#[test]
fn multiple_turn_ids_are_isolated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let r1 = test_record("turn_1", 0);
    let r2 = test_record("turn_1", 1);
    let r3 = test_record("turn_2", 0);

    repo.save_retrieval_attribution("turn_1", &r1).unwrap();
    repo.save_retrieval_attribution("turn_1", &r2).unwrap();
    repo.save_retrieval_attribution("turn_2", &r3).unwrap();

    let records1 = repo.get_retrieval_attributions("turn_1").unwrap();
    assert_eq!(records1.len(), 2);
    assert_eq!(records1[0].position, 0);
    assert_eq!(records1[1].position, 1);

    let records2 = repo.get_retrieval_attributions("turn_2").unwrap();
    assert_eq!(records2.len(), 1);
    assert_eq!(records2[0].memory_id, r3.memory_id);
}

#[test]
fn overwrite_on_same_turn_and_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    let mut r1 = test_record("turn_1", 0);
    r1.content_preview = "original".to_string();
    repo.save_retrieval_attribution("turn_1", &r1).unwrap();

    let mut r2 = test_record("turn_1", 0);
    r2.content_preview = "updated".to_string();
    repo.save_retrieval_attribution("turn_1", &r2).unwrap();

    let records = repo.get_retrieval_attributions("turn_1").unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content_preview, "updated");
}
