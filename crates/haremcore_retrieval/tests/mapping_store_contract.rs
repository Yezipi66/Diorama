//! Contract-level verification of the frozen `SemanticMappingStore` against its
//! real SQLite implementation (B6c2-beta Persistence Slice 2B).
//!
//! This file lives on the *retrieval* side on purpose. The trait is defined
//! here, so this is where a consumer's view of the contract is checked: generic
//! use, trait-object use, and the programmatic distinctions the contract
//! promises. It reaches `haremcore_store` through a **dev**-dependency only, so
//! the production edge stays `haremcore_store -> haremcore_retrieval`.
//!
//! Fixtures are built exclusively through the public `CharacterMemoryRepository`
//! API -- no SQL, no schema knowledge -- because a contract test must not depend
//! on the backend's storage details.

use haremcore_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, NewRevision, RevisionId, WriteAuthority,
};
use haremcore_core::session::{CharacterId, SessionId};
use haremcore_retrieval::embedding::metadata::ContractId;
use haremcore_retrieval::mapping::{
    content_sha256, MappingStoreError, MappingWriteOutcome, SemanticMapping, SemanticMappingStore,
};
use haremcore_store::SqliteCharacterMemoryRepository;

const CONTRACT: &str = "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417";
const BODY_1: &str = "Alice promised to return the borrowed book next week.";
const BODY_2: &str = "Alice returned the book on Tuesday.";

fn contract() -> ContractId {
    ContractId(CONTRACT.to_string())
}

struct Fixture {
    _dir: tempfile::TempDir,
    repo: SqliteCharacterMemoryRepository,
    scope: CharacterMemoryScope,
    /// Genesis revision, which is the head until `advance_head` is called.
    first: RevisionId,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let scope = CharacterMemoryScope::new(SessionId::new("s1"), CharacterId::new("alice"));
        let mut repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
        repo.force_write(
            ForceWrite::new(
                scope.clone(),
                MemoryContent::new(BODY_1, 1),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
            ),
            ForceWriteIdempotencyKey::new("k1"),
        )
        .unwrap();
        let first = Self::head_of(&repo, &scope);
        Self {
            _dir: dir,
            repo,
            scope,
            first,
        }
    }

    fn head_of(repo: &SqliteCharacterMemoryRepository, scope: &CharacterMemoryScope) -> RevisionId {
        repo.memories_for(scope).unwrap()[0].head.clone()
    }

    fn head(&self) -> RevisionId {
        Self::head_of(&self.repo, &self.scope)
    }

    /// Append a revision so the authoritative head moves off `self.first`.
    fn advance_head(&mut self) {
        let memory = self.repo.memories_for(&self.scope).unwrap()[0].id.clone();
        self.repo
            .add_revision(
                &memory,
                NewRevision::new(
                    MemoryContent::new(BODY_2, 1),
                    WriteAuthority::ExplicitIntentConfirmed,
                ),
            )
            .unwrap();
    }

    fn mapping(&self, revision: &RevisionId, body: &str, dimension: u32) -> SemanticMapping {
        SemanticMapping::new(
            revision.clone(),
            contract(),
            content_sha256(body),
            dimension,
        )
    }
}

/// The contract must be usable generically, without naming the backend.
fn roundtrip<S: SemanticMappingStore>(
    store: &S,
    mapping: &SemanticMapping,
    head: &RevisionId,
) -> Result<Option<SemanticMapping>, MappingStoreError> {
    assert_eq!(
        store.upsert_mapping_if_current(mapping, Some(head))?,
        MappingWriteOutcome::Applied
    );
    store.get_mapping(mapping.revision(), mapping.contract_id())
}

#[test]
fn sqlite_backend_satisfies_the_contract_generically() {
    let f = Fixture::new();
    let m = f.mapping(&f.first, BODY_1, 384);
    let read = roundtrip(&f.repo, &m, &f.head()).unwrap();
    assert_eq!(read, Some(m));
}

#[test]
fn contract_is_usable_as_a_trait_object() {
    let f = Fixture::new();
    let store: &dyn SemanticMappingStore = &f.repo;
    let m = f.mapping(&f.first, BODY_1, 384);

    assert_eq!(
        store
            .upsert_mapping_if_current(&m, Some(&f.head()))
            .unwrap(),
        MappingWriteOutcome::Applied
    );
    assert_eq!(store.get_mapping(&f.first, &contract()).unwrap(), Some(m));
    store.delete_mapping(&f.first, &contract()).unwrap();
    assert_eq!(store.get_mapping(&f.first, &contract()).unwrap(), None);
}

#[test]
fn consumers_can_distinguish_stale_from_a_missing_revision() {
    let mut f = Fixture::new();
    f.advance_head();

    // The Revision still exists but is no longer the head: an ordinary
    // concurrent-write outcome on the success side of the result type.
    let stale = f
        .repo
        .upsert_mapping_if_current(&f.mapping(&f.first, BODY_1, 384), Some(&f.first))
        .unwrap();
    assert_eq!(stale, MappingWriteOutcome::Stale);
    assert_eq!(f.repo.get_mapping(&f.first, &contract()).unwrap(), None);

    // A Revision that does not exist is a typed error, never `Stale` and never
    // an opaque `Backend` string.
    let ghost = RevisionId::new("rev-does-not-exist");
    let err = f
        .repo
        .upsert_mapping_if_current(&f.mapping(&ghost, BODY_1, 384), Some(&ghost))
        .unwrap_err();
    assert_eq!(
        err,
        MappingStoreError::RevisionNotFound {
            revision: ghost.clone()
        }
    );
    assert!(!matches!(err, MappingStoreError::Backend(_)));

    // The historical rebuild path still writes the now-non-head revision.
    assert_eq!(
        f.repo
            .upsert_mapping_if_current(&f.mapping(&f.first, BODY_1, 384), None)
            .unwrap(),
        MappingWriteOutcome::Applied
    );
}

#[test]
fn applied_state_is_idempotent_and_immutable() {
    let f = Fixture::new();
    let head = f.head();
    let m = f.mapping(&f.first, BODY_1, 384);

    assert_eq!(
        f.repo.upsert_mapping_if_current(&m, Some(&head)).unwrap(),
        MappingWriteOutcome::Applied
    );
    // Re-establishing the same state is Applied, per the state-not-write meaning.
    assert_eq!(
        f.repo.upsert_mapping_if_current(&m, Some(&head)).unwrap(),
        MappingWriteOutcome::Applied
    );

    // A different immutable value under the same identity is refused, and the
    // original row is preserved.
    let widened = f.mapping(&f.first, BODY_1, 768);
    assert_eq!(
        f.repo
            .upsert_mapping_if_current(&widened, Some(&head))
            .unwrap_err(),
        MappingStoreError::Conflict {
            revision: f.first.clone(),
            contract_id: contract(),
        }
    );
    assert_eq!(
        f.repo
            .get_mapping(&f.first, &contract())
            .unwrap()
            .unwrap()
            .dimension(),
        384
    );
}
