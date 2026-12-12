//! Debt-2 phase 8: persistence of the character-card revision chain.
//!
//! # Scope
//!
//! Survival, not semantics. Whether a claim may be applied, what a version
//! means, and why a rollback appends rather than deletes are decided in
//! `dio_core::card_revision` and tested there with no database in the picture.
//!
//! What is left is the question only storage can answer:
//!
//! - Does a version chain survive a restart? A card whose history a launch can
//!   void is a card whose changes cannot be audited or undone.
//! - Is the chain *append-only* in practice? The rollback design depends on
//!   every version still being there afterwards; a store that quietly
//!   overwrote a row would satisfy "rollback works" while destroying the
//!   history that made it worth doing.
//! - Does a second apply of the same claim produce a second version, or a
//!   conflict? Version numbers must be the store's to hand out, not a caller's.
//! - Are two characters' chains separate, and does one story's chain not leak
//!   into another's?
//! - Does a v11 database migrate forward into v12 without losing what it held,
//!   and without gaining a card version nobody authored?
//!
//! That last one is the one that would bite a user: an existing story must gain
//! an *empty* version table. Seeding a v0 row per character on migration would
//! be inventing a baseline from a card file at a moment nobody asked about, and
//! recording a timestamp for it.

use dio_core::card_field::{
    card_content_hash, card_field_value, CardFieldDiff, ClaimSource, FieldChangeClaim,
};
use dio_core::card_revision::{
    apply_claim, plan_rollback, CardRevision, CardRevisionStore, HistoryError,
};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, WriteAuthority,
};
use dio_core::session::CharacterId;
use dio_core::session::SessionId;
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).expect("store opens")
}

fn raw_conn(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("raw connection")
}

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

fn healer() -> CharacterId {
    CharacterId::new(HEALER)
}

fn card() -> CharacterCard {
    CharacterCard {
        schema_version: CARD_SCHEMA_VERSION.to_string(),
        character_id: painter(),
        core: CharacterCore {
            name: "画师".to_string(),
            species: "human".to_string(),
            core_identity: "沉默的画师".to_string(),
            core_personality: vec!["寡言".to_string()],
            core_principles: vec!["不欠人情".to_string()],
            role_anchors: vec!["画师".to_string()],
            long_term_goals: Vec::new(),
            gender: dio_core::character_card::Gender::Unspecified,
            public_title: String::new(),
            aliases: Vec::new(),
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: vec!["core.core_personality".to_string()],
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: None,
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

fn claim(field: &str, before: &str, after: &str, base: &str) -> FieldChangeClaim {
    FieldChangeClaim {
        character: painter(),
        field: field.to_string(),
        before: before.to_string(),
        after: after.to_string(),
        reason: "连续五十轮之后他已经不是作者写下的那个人了。".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
        base_card_version: base.to_string(),
        source: ClaimSource::Llm,
    }
}

/// Rewind the on-disk database to a pre-v13 `character_states`.
///
/// v13 added two **columns**, not a table, so a fixture that drops later tables
/// and re-stamps `user_version` is no longer enough: the columns are still there
/// and the stage fails with "duplicate column name". The fixtures below simulate
/// an old database, so the old shape has to be simulated completely — a fixture
/// that only pretends would make the very thing it claims to test untestable.
fn rewind_character_states_to_pre_v13(conn: &rusqlite::Connection) {
    conn.execute_batch(
        "CREATE TABLE v12_states (\
            session TEXT NOT NULL, character TEXT NOT NULL,\
            health TEXT NOT NULL DEFAULT 'Normal',\
            realm TEXT NOT NULL DEFAULT '', zone TEXT NOT NULL DEFAULT '',\
            scene TEXT NOT NULL DEFAULT '', detail TEXT NOT NULL DEFAULT '',\
            updated_at TEXT NOT NULL DEFAULT '',\
            PRIMARY KEY (session, character)) STRICT;\
         INSERT INTO v12_states SELECT session, character, health, realm, zone, scene, \
            detail, updated_at FROM character_states;\
         DROP TABLE character_states;\
         ALTER TABLE v12_states RENAME TO character_states;",
    )
    .expect("the pre-v13 character_states is restored");
}

fn table_exists(path: &std::path::Path, table: &str) -> bool {
    let conn = raw_conn(path);
    conn.query_row(
        &format!("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='{table}'"),
        [],
        |r| r.get::<_, i64>(0),
    )
    .expect("sqlite_master answers")
        > 0
}

fn row_count(path: &std::path::Path, table: &str) -> i64 {
    raw_conn(path)
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .expect("count answers")
}

// ---------------------------------------------------------------------------
// Migration
// ---------------------------------------------------------------------------

#[test]
fn the_schema_carries_a_card_version_table() {
    // A lower bound, not a version number. The literal that stood here was
    // 18, and its intent was "v12 is no longer the head" - which is a claim
    // about ordering. Stating it as an equality means every later migration
    // turns this into a failing assertion that has to be deleted, and deleting
    // it is what happened. The ordering is the thing worth guarding.
    const _: () = assert!(
        SCHEMA_VERSION > 12,
        "v12 is no longer the head; anything above it also satisfies this"
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    open(&db);
    assert!(table_exists(&db, "card_revisions"));
}

#[test]
fn a_v11_database_migrates_forward_and_gains_an_empty_version_table() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        // A v11 database: the current schema minus the v12 stage, holding
        // something an upgrade must not lose.
        let mut repo = open(&db);
        let scope = CharacterMemoryScope::new(SessionId::new("s1"), painter());
        repo.force_write(
            ForceWrite::new(
                scope,
                MemoryContent::new("药师替画师挡了一刀", 1),
                WriteAuthority::ExplicitIntentConfirmed,
                Vec::new(),
            ),
            ForceWriteIdempotencyKey::new("v12-keepme"),
        )
        .expect("a pre-existing memory");
        let conn = raw_conn(&db);
        conn.execute_batch(
            "DROP TABLE card_revisions; DROP TABLE lore_revisions; DROP TABLE role_worlds; \
             DROP TABLE lore_replay_flags;",
        )
        .expect("a v11 database is prepared");
        rewind_character_states_to_pre_v13(&conn);
        conn.pragma_update(None, "user_version", 11).unwrap();
    }

    let repo = open(&db); // opens, migrating 11 -> 13
    let conn = raw_conn(&db);
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(
        row_count(&db, "card_revisions"),
        0,
        "an upgrade must not seed a card version nobody authored: a v0 row would \
         invent a baseline and stamp it with a time nobody chose"
    );
    // And the v11 data is still there.
    let scope = CharacterMemoryScope::new(SessionId::new("s1"), painter());
    let memories = repo.memories_for(&scope).expect("reads");
    assert_eq!(memories.len(), 1, "a migration must not drop what v11 held");
    let revisions = repo
        .revision_history(&memories[0].id)
        .expect("the head revision reads back");
    assert!(
        revisions
            .iter()
            .any(|r| r.content.body.contains("挡了一刀")),
        "a migration that rebuilt the file would lose the character's memory"
    );
}

// ---------------------------------------------------------------------------
// Survival
// ---------------------------------------------------------------------------

#[test]
fn a_version_chain_survives_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let version;
    {
        let repo = open(&db);
        repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
            .expect("v0 stored");
        version = repo
            .apply_card_claim(
                &claim(
                    "core.core_personality",
                    "寡言",
                    "寡言; 记仇",
                    &card_content_hash(&card()),
                ),
                2_000,
            )
            .expect("claim applies")
            .content_hash;
    }

    let reopened = open(&db);
    let history = reopened
        .load_card_revisions(&painter())
        .expect("history reads back");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].version, 0);
    assert_eq!(history[1].version, 1);
    assert_eq!(history[1].parent, Some(0));
    assert_eq!(history[1].content_hash, version);
    assert_eq!(history[1].card.core.core_personality, vec!["寡言", "记仇"]);
    assert_eq!(history[1].reason, claim("a", "b", "c", "d").reason);
    assert_eq!(history[1].source_turn_ids, vec!["turn_00000001"]);
    assert_eq!(history[1].recorded_at, 2_000);
}

#[test]
fn a_stored_version_round_trips_its_diff_and_its_whole_card() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            "寡言",
            "寡言; 记仇",
            &card_content_hash(&card()),
        ),
        2_000,
    )
    .expect("applies");

    let history = repo.load_card_revisions(&painter()).expect("reads");
    let v1 = &history[1];
    assert_eq!(v1.diff.len(), 1);
    assert_eq!(
        v1.diff[0],
        CardFieldDiff {
            field: "core.core_personality".to_string(),
            before: Some("寡言".to_string()),
            after: Some("寡言; 记仇".to_string()),
        }
    );
    // The whole card survives, not just the field: a rollback restores content,
    // and content is the card.
    assert_eq!(v1.card, {
        let mut expected = card();
        expected.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
        expected
    });
    assert_eq!(v1.content_hash, card_content_hash(&v1.card));
}

/// The `diff_json` column as it sits on disk, for one version.
///
/// Read with a raw connection on purpose. Everything else in this file goes
/// through `load_card_revisions`, and that reader *recomputes* every diff from
/// the cards — which is why the persisted column could sit empty for a whole
/// test suite and every assertion here still passed. An audit tool, a history
/// comparison in the UI, or any external reader of this table sees the column,
/// not the recomputation, so the column is what has to be tested.
fn stored_diff(path: &std::path::Path, version: u64) -> Vec<CardFieldDiff> {
    let conn = raw_conn(path);
    let raw: String = conn
        .query_row(
            "SELECT diff_json FROM card_revisions WHERE character = ?1 AND version = ?2",
            rusqlite::params![PAINTER, version as i64],
            |r| r.get(0),
        )
        .expect("the row is there");
    serde_json::from_str(&raw).expect("the column holds a diff")
}

/// A recorded change is persisted **with** its diff, not with an empty one.
///
/// The claim is about one field, so the diff is about one field, and the
/// `before`/`after` in the column are the ones the claim carried. If the column
/// were empty, the table would record that a version exists and what the card
/// became, but not how it got there — and the only way to recover that would be
/// to load the chain and recompute, which is exactly what an external reader of
/// this table cannot do.
#[test]
fn a_recorded_change_persists_its_diff_in_the_column() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            "寡言",
            "寡言; 记仇",
            &card_content_hash(&card()),
        ),
        2_000,
    )
    .expect("applies");

    assert_eq!(
        stored_diff(&db, 1),
        vec![CardFieldDiff {
            field: "core.core_personality".to_string(),
            before: Some("寡言".to_string()),
            after: Some("寡言; 记仇".to_string()),
        }],
        "the persisted column must carry the change, not an empty array"
    );
}

/// v0 has no parent to differ from, so an empty diff is the honest answer and
/// must stay empty. A fix that filled the column unconditionally would turn
/// "this version is the beginning" into a claim that something changed.
#[test]
fn a_baseline_version_persists_an_empty_diff() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");

    assert!(
        stored_diff(&db, 0).is_empty(),
        "a version with no parent has nothing to differ from"
    );
}

/// A rollback persists its diff too. It is the case that makes the column
/// worth having: a rollback's whole purpose is to be auditable, and "the card
/// went back to what it was" is a claim about two cards that only the diff says.
#[test]
fn a_rollback_persists_the_diff_it_performed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            "寡言",
            "寡言; 记仇",
            &card_content_hash(&card()),
        ),
        2_000,
    )
    .expect("applies");
    repo.rollback_card(&painter(), 0, "写错了", 3_000)
        .expect("rollback");

    assert_eq!(
        stored_diff(&db, 2),
        vec![CardFieldDiff {
            field: "core.core_personality".to_string(),
            before: Some("寡言; 记仇".to_string()),
            after: Some("寡言".to_string()),
        }],
        "a rollback's diff is the one an audit most needs"
    );
}

/// A version written by a caller with a stale or absent diff is corrected
/// against the parent on the way in, not stored as it arrived.
///
/// The store is the only layer that can do this: it holds the parent row, and
/// the cards are what a diff is *about*, so recomputing here cannot disagree
/// with what the column will be read as.
#[test]
fn a_version_written_with_an_empty_diff_is_corrected_against_its_parent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");

    let mut changed = card();
    changed.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    let head = card_content_hash(&card());
    repo.insert_card_revision(&CardRevision {
        version: 1,
        parent: Some(0),
        content_hash: card_content_hash(&changed),
        card: changed,
        // A caller that computed nothing.
        diff: Vec::new(),
        reason: "调用方没有算 diff".to_string(),
        source_turn_ids: Vec::new(),
        recorded_at: 2_000,
        character: painter(),
    })
    .expect("v1");

    assert_eq!(
        stored_diff(&db, 1),
        vec![CardFieldDiff {
            field: "core.core_personality".to_string(),
            before: Some("寡言".to_string()),
            after: Some("寡言; 记仇".to_string()),
        }],
        "the column must be derived from the two cards, not trusted from the caller"
    );
    assert_eq!(
        head,
        card_content_hash(&card()),
        "sanity: the baseline's identity is unchanged by the child's diff"
    );
}

#[test]
fn a_version_with_no_diff_and_no_turns_still_round_trips() {
    // v0 and a rollback are both versions with nothing to diff against or cite.
    // A schema that made those columns mandatory would push both towards
    // writing a placeholder that reads as a real change.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            "寡言",
            "寡言; 记仇",
            &card_content_hash(&card()),
        ),
        2_000,
    )
    .expect("applies");
    repo.rollback_card(&painter(), 0, "", 3_000)
        .expect("rollback");

    let history = repo.load_card_revisions(&painter()).expect("reads");
    assert_eq!(history.len(), 3);
    assert!(history[0].diff.is_empty());
    assert!(history[0].source_turn_ids.is_empty());
    assert!(history[2].source_turn_ids.is_empty());
    assert_eq!(history[2].version, 2);
    assert_eq!(history[2].parent, Some(1));
    assert_eq!(history[2].card, card(), "back to the authored content");
}

// ---------------------------------------------------------------------------
// The store hands out version numbers, not the caller
// ---------------------------------------------------------------------------

#[test]
fn a_version_number_is_the_stores_to_hand_out() {
    // A caller that chose its own version could write two versions claiming the
    // same number, and the chain's ordering — which is the only thing that says
    // which version replaced which — would become a claim rather than a fact.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");

    // A hand-built revision claiming a version that is taken is refused.
    let mut clash = CardRevision::baseline(painter(), card(), 1_500);
    clash.version = 0;
    let e = repo
        .insert_card_revision(&clash)
        .expect_err("two versions cannot claim one number");
    assert!(
        e.contains("card_revisions"),
        "the store says what failed: {e}"
    );

    // And the chain is untouched: the refused write left no trace.
    let history = repo.load_card_revisions(&painter()).expect("reads");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].recorded_at, 1_000);
}

#[test]
fn a_parent_that_is_not_the_previous_version_is_refused() {
    // A chain is a line. A version whose parent is some earlier version would
    // be a second line, and "which version is current" would stop being
    // answerable from the data.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            "寡言",
            "寡言; 记仇",
            &card_content_hash(&card()),
        ),
        2_000,
    )
    .expect("applies");

    // Version 2 whose parent is 0 — a fork.
    let mut forked = CardRevision::baseline(painter(), card(), 3_000);
    forked.version = 2;
    forked.parent = Some(0);
    forked.content_hash = format!("{}:forked", CARD_SCHEMA_VERSION);
    let e = repo
        .insert_card_revision(&forked)
        .expect_err("a chain is a line, not a tree");
    assert!(!e.is_empty());
    assert_eq!(
        repo.load_card_revisions(&painter()).expect("reads").len(),
        2
    );
}

// ---------------------------------------------------------------------------
// Isolation
// ---------------------------------------------------------------------------

#[test]
fn two_characters_keep_separate_chains_across_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    {
        let repo = open(&db);
        repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
            .expect("v0");
        let mut healer_card = card();
        healer_card.character_id = healer();
        healer_card.core.name = "药师".to_string();
        repo.insert_card_revision(&CardRevision::baseline(healer(), healer_card, 1_000))
            .expect("v0");
        repo.apply_card_claim(
            &claim(
                "core.core_personality",
                "寡言",
                "寡言; 记仇",
                &card_content_hash(&card()),
            ),
            2_000,
        )
        .expect("applies");
    }

    let reopened = open(&db);
    assert_eq!(
        reopened
            .load_card_revisions(&painter())
            .expect("reads")
            .len(),
        2
    );
    let healer_history = reopened.load_card_revisions(&healer()).expect("reads");
    assert_eq!(
        healer_history.len(),
        1,
        "the apothecary's chain did not gain the painter's version"
    );
    assert_eq!(healer_history[0].card.core.name, "药师");
}

#[test]
fn a_character_with_no_chain_reads_as_none_rather_than_as_an_empty_card() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    assert!(repo
        .load_card_revisions(&painter())
        .expect("reads")
        .is_empty());
}

// ---------------------------------------------------------------------------
// Rollback through the store
// ---------------------------------------------------------------------------

#[test]
fn a_rollback_through_the_store_appends_and_keeps_every_version() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    for (after, at) in [("寡言; 记仇", 2_000i64), ("寡言; 记仇; 怕人", 3_000)] {
        let head = repo.load_card_revisions(&painter()).expect("reads").pop();
        let head = head.expect("a head");
        repo.apply_card_claim(
            &claim(
                "core.core_personality",
                &card_field_value(&head.card, "core.core_personality").expect("readable"),
                after,
                &head.content_hash,
            ),
            at,
        )
        .expect("applies");
    }

    let rolled = repo
        .rollback_card(&painter(), 1, "改得太快", 4_000)
        .expect("rollback appends");
    assert_eq!(rolled.version, 3);

    let history = repo.load_card_revisions(&painter()).expect("reads");
    assert_eq!(
        history.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1, 2, 3],
        "a rollback removes nothing: the history is the point"
    );
    assert_eq!(history[3].card, history[1].card);
    assert_eq!(history[3].diff.len(), 1);
}

#[test]
fn a_rollback_reaches_the_caller_as_a_refusal_not_as_a_store_failure() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");

    let e = repo
        .rollback_card(&painter(), 0, "", 2_000)
        .expect_err("rolling back to the version in force changes nothing");
    // The message is the refusal's, so a reader can tell "you asked for a
    // no-op" from "the database is broken".
    assert!(e.contains("already reads the proposed value"), "{e}");
    assert_eq!(
        repo.load_card_revisions(&painter()).expect("reads").len(),
        1
    );
}

#[test]
fn a_refused_claim_reaches_the_caller_as_a_refusal_and_writes_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");

    let e = repo
        .apply_card_claim(
            &claim(
                "core.core_principles",
                "不欠人情",
                "不欠人情; 敢赌命",
                &card_content_hash(&card()),
            ),
            2_000,
        )
        .expect_err("the card never declared this field mutable");
    assert!(e.contains("declared"), "{e}");
    assert_eq!(
        repo.load_card_revisions(&painter()).expect("reads").len(),
        1,
        "a refused claim leaves no version behind"
    );
}

#[test]
fn a_history_error_survives_the_round_trip_as_a_refusal() {
    // The store's message is the refusal's message, so a caller that renders it
    // can name the rule. This asserts the seam: `HistoryError::Store` is what a
    // store failure looks like from the outside, and it is not `Refused`.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let e = dio_core::card_revision::head_of(&repo, &painter()).expect_err("no chain yet");
    assert!(matches!(e, HistoryError::UnknownCharacter { .. }), "{e:?}");
    assert!(e.to_string().contains(PAINTER));
}

// ---------------------------------------------------------------------------
// The same claim twice
// ---------------------------------------------------------------------------

#[test]
fn re_applying_an_identical_claim_is_refused_rather_than_duplicated() {
    // The second claim's `before` no longer holds, because the first one moved
    // the field. Applying it again would append a version that says nothing
    // changed twice over.
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    repo.insert_card_revision(&CardRevision::baseline(painter(), card(), 1_000))
        .expect("v0");
    let base = card_content_hash(&card());
    let c = claim("core.core_personality", "寡言", "寡言; 记仇", &base);
    repo.apply_card_claim(&c, 2_000).expect("first applies");

    let e = repo
        .apply_card_claim(&c, 3_000)
        .expect_err("the field no longer reads what it claims");
    // The base version is checked before the field value, and both refuse: the
    // claim was computed against a head that is no longer current, and the
    // field no longer reads what it says.
    assert!(
        e.contains("no longer current") || e.contains("no longer reads"),
        "{e}"
    );
    assert_eq!(
        repo.load_card_revisions(&painter()).expect("reads").len(),
        2
    );
}

#[test]
fn a_claim_whose_field_is_a_relationship_never_reaches_the_table() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let mut mutable = card();
    mutable
        .adaptive_interface
        .dynamic_field_declarations
        .push("adaptive.default_relationship_state".to_string());
    repo.insert_card_revision(&CardRevision::baseline(painter(), mutable.clone(), 1_000))
        .expect("v0");

    let mut c = claim(
        "adaptive.default_relationship_state",
        "与所有人保持距离",
        "只信任药师",
        &card_content_hash(&mutable),
    );
    c.base_card_version = card_content_hash(&mutable);
    let e = repo
        .apply_card_claim(&c, 2_000)
        .expect_err("a feeling belongs to the character, not to the card");
    assert!(e.contains("own Chat LLM"), "{e}");
    assert_eq!(
        repo.load_card_revisions(&painter()).expect("reads").len(),
        1
    );
}

// ---------------------------------------------------------------------------
// A store that re-applies what the mechanism already decided
// ---------------------------------------------------------------------------

/// The apply path must not trust that the version it produced is the one the
/// caller gets back, and must not record a version the mechanism did not decide
/// on. Asserted by driving the pure function and the store against each other.
#[test]
fn the_store_applies_exactly_what_the_mechanism_decided() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("story.db");
    let repo = open(&db);
    let v0 = CardRevision::baseline(painter(), card(), 1_000);
    repo.insert_card_revision(&v0).expect("v0");

    let c = claim(
        "core.core_personality",
        "寡言",
        "寡言; 记仇",
        &v0.content_hash,
    );
    let from_store = repo.apply_card_claim(&c, 2_000).expect("applies");
    let from_pure = apply_claim(
        &repo.load_card_revisions(&painter()).expect("reads"),
        &c,
        2_000,
    );
    // The pure function asked *after* the write sees the new head and refuses,
    // which is itself the proof that the store really wrote what it returned.
    assert!(
        from_pure.is_err(),
        "the head moved, so a re-apply must fail"
    );
    assert_eq!(from_store.content_hash, {
        let mut expected = card();
        expected.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
        card_content_hash(&expected)
    });

    // And a rollback planned by hand matches what the store appends.
    let planned = plan_rollback(
        &repo.load_card_revisions(&painter()).expect("reads"),
        &painter(),
        0,
        "回到最初",
        3_000,
    )
    .expect("a rollback is plannable");
    let appended = repo
        .rollback_card(&painter(), 0, "回到最初", 3_000)
        .expect("appends");
    assert_eq!(appended.content_hash, planned.content_hash);
    assert_eq!(appended.version, planned.version);
    assert_eq!(appended.reason, planned.reason);
    assert_eq!(appended.diff, planned.diff);
}

// ---------------------------------------------------------------------------
// Reading a chain written by an older build
// ---------------------------------------------------------------------------

/// Write one version straight into the table, as a build that predates the
/// current schema would have.
///
/// Raw SQL rather than the store's own writer on purpose: the store migrates on
/// the way in, so there is no longer any way to *produce* a v0 row through the
/// public API — which is exactly the situation a real upgrade is in. The row
/// exists because an earlier build wrote it, and the only honest way to have one
/// in a test is to write it.
fn insert_raw_version(
    path: &std::path::Path,
    character: &CharacterId,
    version: i64,
    parent: Option<i64>,
    content_hash: &str,
    card_json: &str,
) {
    let conn = raw_conn(path);
    conn.execute(
        "INSERT INTO card_revisions (character, version, parent, content_hash, card_json, \
         diff_json, reason, source_turns_json, recorded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, '[]', 'v0 baseline', '[]', 1000)",
        rusqlite::params![character.as_str(), version, parent, content_hash, card_json,],
    )
    .expect("raw insert succeeds");
}

/// A card as serialized by a build that only knew v0: no `long_term_goals`, and
/// a `schema_version` that says so. Serialized from a value rather than written
/// out by hand so the two halves cannot drift.
fn legacy_card_json() -> String {
    let mut legacy = card();
    legacy.schema_version = "v0".to_string();
    serde_json::to_string(&legacy).expect("serializes")
}

#[test]
fn a_version_written_by_an_older_build_reads_back_at_the_current_version() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    let legacy_json = legacy_card_json();
    insert_raw_version(
        &path,
        &painter(),
        0,
        None,
        "v0:deadbeefdeadbeef",
        &legacy_json,
    );

    let history = repo.load_card_revisions(&painter()).expect("reads");

    assert_eq!(history.len(), 1, "a v0 row is a version, not a gap");
    assert_eq!(history[0].card.schema_version, CARD_SCHEMA_VERSION);
    assert!(
        history[0].card.core.long_term_goals.is_empty(),
        "the field the newer version added arrives at its default"
    );
    assert_eq!(history[0].version, 0);
    assert_eq!(history[0].parent, None);
    // The row's stored hash described the v0 content. A reader handed the
    // migrated card next to it would be holding a version whose identity
    // disagrees with its content, and every staleness check in the chain leans
    // on that agreement.
    assert_eq!(
        history[0].content_hash,
        card_content_hash(&history[0].card),
        "a migrated version must hash to the card it carries"
    );
    assert_ne!(history[0].content_hash, "v0:deadbeefdeadbeef");
}

#[test]
fn a_claim_against_a_migrated_head_applies_against_the_head_a_reader_sees() {
    // The point of recomputing the hash. An evaluation reads the head, quotes
    // its hash, and comes back with a claim pinned to it. If the store handed
    // out the migrated card but the pre-migration hash, that claim would be
    // refused as stale against a baseline the character never left.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    insert_raw_version(
        &path,
        &painter(),
        0,
        None,
        "v0:deadbeefdeadbeef",
        &legacy_card_json(),
    );

    let head = dio_core::card_revision::head_of(&repo, &painter()).expect("a head exists");
    let value = card_field_value(&head.card, "core.core_personality").expect("readable");
    let applied = repo
        .apply_card_claim(
            &claim(
                "core.core_personality",
                &value,
                "寡言; 记仇",
                &head.content_hash,
            ),
            2_000,
        )
        .expect("a claim pinned to the migrated head applies");

    assert_eq!(applied.version, 1);
    assert_eq!(applied.card.schema_version, CARD_SCHEMA_VERSION);
    assert_eq!(applied.card.core.core_personality, vec!["寡言", "记仇"]);
    assert_eq!(applied.content_hash, card_content_hash(&applied.card));
}

#[test]
fn the_current_version_read_through_the_chain_is_the_migrated_card() {
    // `current_card` is what a runtime actually reads, and its `fallback` is
    // the authored file. For a character whose chain was written by an older
    // build, the two must not disagree: the chain is in force, not the file.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    insert_raw_version(
        &path,
        &painter(),
        0,
        None,
        "v0:deadbeefdeadbeef",
        &legacy_card_json(),
    );

    let in_force = dio_core::card_revision::current_card(&repo, &painter(), &card());
    assert_eq!(in_force.schema_version, CARD_SCHEMA_VERSION);
    assert_eq!(in_force.core.long_term_goals, card().core.long_term_goals);
}

#[test]
fn a_version_this_build_cannot_read_is_an_error_and_not_a_shorter_chain() {
    // Skipping the row would present a broken chain as a shorter one, and a
    // rollback into the gap would restore the wrong content.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    let mut future = card();
    future.schema_version = "v9".to_string();
    let future_json = serde_json::to_string(&future).expect("serializes");
    insert_raw_version(
        &path,
        &painter(),
        0,
        None,
        "v9:deadbeefdeadbeef",
        &future_json,
    );

    let e = repo
        .load_card_revisions(&painter())
        .expect_err("a future version is not readable by this build");
    assert!(
        e.contains('9') && e.contains(CARD_SCHEMA_VERSION),
        "the message must name what it found and what it reads: {e}"
    );
}

#[test]
fn a_rollback_into_a_migrated_chain_restores_migrated_content() {
    // A rollback restores a version's card. If the versions restore their
    // pre-migration content, the character ends up holding a v0 card while every
    // reader assumes v1 — which is a card whose own field set disagrees with
    // what the code expects of it.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    insert_raw_version(
        &path,
        &painter(),
        0,
        None,
        "v0:deadbeefdeadbeef",
        &legacy_card_json(),
    );
    let head = dio_core::card_revision::head_of(&repo, &painter()).expect("a head exists");
    let value = card_field_value(&head.card, "core.core_personality").expect("readable");
    repo.apply_card_claim(
        &claim(
            "core.core_personality",
            &value,
            "寡言; 记仇",
            &head.content_hash,
        ),
        2_000,
    )
    .expect("a claim applies");

    let rolled = repo
        .rollback_card(&painter(), 0, "回到迁移前", 3_000)
        .expect("rollback appends");

    assert_eq!(rolled.version, 2, "a rollback appends; it does not delete");
    assert_eq!(
        rolled.card.schema_version, CARD_SCHEMA_VERSION,
        "a restored version is a version of this build, not of the old one"
    );
    assert_eq!(rolled.content_hash, card_content_hash(&rolled.card));
    assert_eq!(rolled.card.core.core_personality, vec!["寡言"]);
}

#[test]
fn a_version_being_written_is_migrated_rather_than_stored_as_it_arrived() {
    // The other direction. A caller that hands the store a card built by an
    // older code path — a test, a queue payload written before the upgrade —
    // must not leave a v0 row behind for the next read to trip over.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("memory.db");
    let repo = open(&path);
    let mut legacy = card();
    legacy.schema_version = "v0".to_string();
    legacy.core.long_term_goals = Vec::new();
    let revision = CardRevision {
        content_hash: card_content_hash(&legacy),
        ..CardRevision::baseline(painter(), legacy, 1_000)
    };

    repo.insert_card_revision(&revision).expect("writes");

    let stored = repo.load_card_revisions(&painter()).expect("reads");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].card.schema_version, CARD_SCHEMA_VERSION);
    assert_eq!(stored[0].content_hash, card_content_hash(&stored[0].card));
    // The row on disk is current too, not just the row this build hands back.
    let (json,): (String,) = raw_conn(&path)
        .query_row(
            "SELECT card_json FROM card_revisions WHERE character = ?1 AND version = 0",
            [painter().as_str()],
            |r| Ok((r.get(0)?,)),
        )
        .expect("reads the row");
    let on_disk: CharacterCard = serde_json::from_str(&json).expect("parses");
    assert_eq!(on_disk.schema_version, CARD_SCHEMA_VERSION);
}
