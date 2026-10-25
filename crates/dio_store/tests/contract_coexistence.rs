//! B6c2-beta Persistence Slice 2C: model pluggability at the storage layer.
//!
//! Required verifications covered here:
//!
//! * old and new model-derived data coexist without a schema change;
//! * changing models modifies no Memory and no Revision;
//! * the workflow "register, gradually build, verify, switch, fall back, later
//!   clean up" is representable with the schema that already exists;
//! * the storage production code stays backend-neutral.

use dio_core::memory::RevisionId;
use dio_retrieval::embedding::metadata::ContractId;
use dio_retrieval::mapping::{
    content_sha256, SemanticMapping, SemanticMappingStore, VectorPayloadStore,
};
use dio_store::{DeletionOutcome, SqliteCharacterMemoryRepository, SCHEMA_VERSION};
use rusqlite::{params, Connection};

/// Two contract identities standing in for "old model" and "new model". The
/// storage layer only ever sees canonical hex; it never learns which is which.
const CONTRACT_OLD: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const CONTRACT_NEW: &str = "2222222222222222222222222222222222222222222222222222222222222222";

const BODY_R1: &str = "Alice promised to return the borrowed book next week.";

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    raw: Connection,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let repo = SqliteCharacterMemoryRepository::open(&path).unwrap();
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        raw.execute(
            "INSERT INTO memories VALUES (
                'M-1', 's1', 'alice', 'Active', 'R-1', 'SlashCommand',
                'ExplicitUserForceWrite', 'ForceWrite', 'k1', '[]'
            )",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO revisions
                (id, memory, effective_label, archive_label, parent,
                 content_body, content_schema, seq, authority)
             VALUES ('R-1', 'M-1', 1, NULL, NULL, ?1, 1, 1, 'SlashCommand')",
            params![BODY_R1],
        )
        .unwrap();
        Self {
            _dir: dir,
            repo,
            raw,
        }
    }

    fn schema_version(&self) -> i64 {
        self.raw
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    /// `revisions` is the Slice 1 authoritative table: its primary key column
    /// is `id`. Only the additive `semantic_mappings` table names its foreign
    /// key `revision_id`; using that name here would query a column that does
    /// not exist.
    fn revision_snapshot(&self) -> Vec<(String, String)> {
        let mut stmt = self
            .raw
            .prepare("SELECT id, content_body FROM revisions ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows
    }

    fn memory_snapshot(&self) -> Vec<(String, String)> {
        let mut stmt = self
            .raw
            .prepare("SELECT id, head FROM memories ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn contracts_for(&self, revision: &str) -> Vec<String> {
        let mut stmt = self
            .raw
            .prepare(
                "SELECT contract_id FROM semantic_mappings
                 WHERE revision_id = ?1 ORDER BY contract_id",
            )
            .unwrap();
        stmt.query_map(params![revision], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
    /// The per-world payload store for this fixture's world (#61).
    fn store(&self) -> dio_store::FilesystemVectorPayloadStore {
        self.repo.payload_store_for("s1").unwrap()
    }

    /// The per-world payload root, for staging/conflict counts (#61).
    fn root(&self) -> std::path::PathBuf {
        self.repo.session_payload_root("s1").unwrap()
    }
}

fn mapping(contract_id: &str, dimension: u32) -> SemanticMapping {
    SemanticMapping::new(
        RevisionId::new("R-1"),
        ContractId(contract_id.to_string()),
        content_sha256(BODY_R1),
        dimension,
    )
}

#[test]
fn old_and_new_model_data_coexist_with_no_schema_change_and_no_content_change() {
    let f = Fixture::new();
    let schema_before = f.schema_version();
    let revisions_before = f.revision_snapshot();
    let memories_before = f.memory_snapshot();
    assert_eq!(schema_before, SCHEMA_VERSION);

    // Register + gradually build the old contract's derived cache.
    let old = mapping(CONTRACT_OLD, 384);
    f.repo
        .publish_vector_and_mapping(&old, &vec![0.5; 384], Some(&RevisionId::new("R-1")))
        .unwrap();

    // Switch models: a different ContractId, a different dimension, a different
    // storage path. Nothing about the first contract is disturbed.
    let new = mapping(CONTRACT_NEW, 1024);
    f.repo
        .publish_vector_and_mapping(&new, &vec![0.25; 1024], Some(&RevisionId::new("R-1")))
        .unwrap();

    assert_eq!(
        f.contracts_for("R-1"),
        vec![CONTRACT_OLD.to_string(), CONTRACT_NEW.to_string()],
        "the two contracts did not coexist"
    );

    let old_path = f.store().payload_path(old.key());
    let new_path = f.store().payload_path(new.key());
    assert_ne!(old_path, new_path, "a model switch reused a storage path");
    assert!(old_path.is_file());
    assert!(new_path.is_file());

    // Both remain independently readable: fallback to the previous contract is
    // simply reading the rows that are still there.
    assert_eq!(
        f.store().load_payload(&old).unwrap().dimension,
        384
    );
    assert_eq!(
        f.store().load_payload(&new).unwrap().dimension,
        1024
    );
    assert_eq!(
        f.repo
            .get_mapping(&RevisionId::new("R-1"), old.contract_id())
            .unwrap(),
        Some(old.clone())
    );

    // No schema change, no authoritative content change.
    assert_eq!(f.schema_version(), schema_before);
    assert_eq!(f.revision_snapshot(), revisions_before);
    assert_eq!(f.memory_snapshot(), memories_before);
}

#[test]
fn cleaning_up_a_verified_old_contract_retires_only_that_contract() {
    let f = Fixture::new();
    let revisions_before = f.revision_snapshot();
    let memories_before = f.memory_snapshot();

    let old = mapping(CONTRACT_OLD, 384);
    let new = mapping(CONTRACT_NEW, 1024);
    f.repo
        .publish_vector_and_mapping(&old, &vec![0.5; 384], Some(&RevisionId::new("R-1")))
        .unwrap();
    f.repo
        .publish_vector_and_mapping(&new, &vec![0.25; 1024], Some(&RevisionId::new("R-1")))
        .unwrap();

    // Later verified cleanup of rebuildable helper data.
    let outcome = f
        .repo
        .delete_mapping_and_payload(&RevisionId::new("R-1"), old.contract_id())
        .unwrap();
    assert_eq!(outcome, DeletionOutcome::Deleted);

    assert_eq!(f.contracts_for("R-1"), vec![CONTRACT_NEW.to_string()]);
    assert!(!f.store().payload_path(old.key()).exists());
    assert!(f.store().payload_path(new.key()).is_file());

    // The memories themselves were never involved.
    assert_eq!(f.revision_snapshot(), revisions_before);
    assert_eq!(f.memory_snapshot(), memories_before);
}
