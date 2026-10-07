//! Debt-2 phase 9: the character-card schema migration.
//!
//! # What is under test
//!
//! A card is a file somebody wrote by hand, and the code that reads it will keep
//! changing underneath them. `schema_version` exists so that the file can say
//! which shape it is in, and this is the module that makes that promise worth
//! anything:
//!
//! - a card written in an **older** version loads, and every field the newer
//!   version added arrives at its **default** rather than as a hole;
//! - a card written in a **newer** version than this build understands fails,
//!   says so, and leaves the file and the caller's card alone;
//! - a card already at the current version passes through **unchanged** —
//!   migration that always rewrites something is not a migration.
//!
//! # What is deliberately not here
//!
//! Any judgement about the card's content, and any writing. This module
//! migrates a shape; it does not decide what a character is, and it does not
//! persist anything.
//!
//! # The invariant the rest of the system leans on
//!
//! The last section is the one that matters to the version chain. A stored
//! revision carries a `content_hash` and a `diff`, both computed from the card
//! as it was written. Once a card written at v0 is migrated, that stored hash
//! describes content that no longer exists — so a reader that returned the
//! migrated card next to the old hash would be handing out a version whose
//! identity disagrees with its content. [`migrate_history`] recomputes both,
//! from the migrated cards, so every version a reader sees hashes to itself and
//! diffs against its own parent.

use dio_core::card_field::{card_content_hash, diff_cards};
use dio_core::card_field::{ClaimSource, FieldChangeClaim};
use dio_core::card_revision::{apply_claim, CardRevision};
use dio_core::card_schema::{
    migrate_card, migrate_card_json, migrate_history, CardMigrationStep, CardSchemaError,
    CURRENT_SCHEMA_NUMBER, OLDEST_SUPPORTED_SCHEMA_NUMBER,
};
use dio_core::character_card::CARD_SCHEMA_VERSION;
use dio_core::character_card::{AdaptiveInterface, CharacterCard, CharacterCore};
use dio_core::session::CharacterId;

const PAINTER: &str = "char_00000103";

fn painter() -> CharacterId {
    CharacterId::new(PAINTER)
}

/// A card at the current version, built the way a writer would.
fn current_card() -> CharacterCard {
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
            long_term_goals: vec!["把没画完的画完".to_string()],
            gender: dio_core::character_card::Gender::Unspecified,
        },
        cold_start: None,
        adaptive_interface: AdaptiveInterface {
            dynamic_field_declarations: vec![
                "core.core_personality".to_string(),
                "core.long_term_goals".to_string(),
            ],
            default_relationship_state: Some("与所有人保持距离".to_string()),
            default_emotional_state: None,
            state_ownership: Default::default(),
        },
        extensions: Default::default(),
    }
}

/// The same card as it was written before v1 existed: no `long_term_goals`,
/// and a version string that says so.
const V0_JSON: &str = r#"{
  "schema_version": "v0",
  "character_id": "char_00000103",
  "core": {
    "name": "画师",
    "species": "human",
    "core_identity": "沉默的画师",
    "core_personality": ["寡言"],
    "core_principles": ["不欠人情"],
    "role_anchors": ["画师"]
  },
  "cold_start": {
    "enabled": true,
    "expiry_policy": { "AfterTurns": 5 }
  }
}"#;

// ---------------------------------------------------------------------------
// Version spelling
// ---------------------------------------------------------------------------

#[test]
fn the_current_version_is_the_one_the_schema_itself_declares() {
    // One constant, named in two places that must not drift: the version a
    // writer stamps, and the version a reader migrates to.
    assert_eq!(
        CURRENT_SCHEMA_NUMBER,
        CARD_SCHEMA_VERSION
            .strip_prefix('v')
            .and_then(|n| n.parse::<u32>().ok())
            .expect("CARD_SCHEMA_VERSION is a vN string")
    );
    // A compile-time assertion, not a runtime one: "there is something to
    // migrate" is a property of the constants, and it should stop the build
    // rather than fail one test in one configuration.
    const _: () = assert!(
        CURRENT_SCHEMA_NUMBER > OLDEST_SUPPORTED_SCHEMA_NUMBER,
        "a schema with no older version has nothing to migrate"
    );
}

// ---------------------------------------------------------------------------
// An older card loads
// ---------------------------------------------------------------------------

#[test]
fn a_card_from_an_older_version_loads_with_the_new_field_at_its_default() {
    let migration = migrate_card_json(V0_JSON).expect("v0 is a supported version");

    assert_eq!(migration.from, "v0");
    assert_eq!(migration.to, CARD_SCHEMA_VERSION);
    assert_eq!(migration.steps, vec![CardMigrationStep::V0ToV1]);
    // The added field arrives empty, not absent and not invented.
    assert!(
        migration.card.core.long_term_goals.is_empty(),
        "a field the author never wrote must default, not be guessed at: {:?}",
        migration.card.core.long_term_goals
    );
    assert_eq!(migration.card.schema_version, CARD_SCHEMA_VERSION);
}

#[test]
fn migrating_preserves_every_field_the_author_actually_wrote() {
    let migrated = migrate_card_json(V0_JSON).expect("v0 is supported").card;

    assert_eq!(migrated.character_id, painter());
    assert_eq!(migrated.core.name, "画师");
    assert_eq!(migrated.core.species, "human");
    assert_eq!(migrated.core.core_identity, "沉默的画师");
    assert_eq!(migrated.core.core_personality, vec!["寡言"]);
    assert_eq!(migrated.core.core_principles, vec!["不欠人情"]);
    assert_eq!(migrated.core.role_anchors, vec!["画师"]);
    let cold = migrated.cold_start.expect("cold start survives");
    assert!(cold.enabled);
}

#[test]
fn a_card_with_no_version_at_all_is_treated_as_the_oldest_supported_one() {
    // The field is not `#[serde(default)]` on the struct, so a document without
    // it must be classified before it is parsed — not reported as malformed.
    let json = V0_JSON.replace("\"schema_version\": \"v0\",", "");
    let migration = migrate_card_json(&json).expect("an unversioned card is a v0 card");
    assert_eq!(migration.from, "unversioned");
    assert_eq!(migration.steps, vec![CardMigrationStep::UnversionedToV0]);
    assert_eq!(migration.card.schema_version, CARD_SCHEMA_VERSION);
}

#[test]
fn a_card_at_the_current_version_passes_through_untouched() {
    let card = current_card();
    let migration = migrate_card(&card).expect("the current version needs no migration");

    assert_eq!(migration.from, CARD_SCHEMA_VERSION);
    assert_eq!(migration.to, CARD_SCHEMA_VERSION);
    assert!(
        migration.steps.is_empty(),
        "a card already at the current version must not be rewritten: {:?}",
        migration.steps
    );
    assert_eq!(migration.card, card);
}

#[test]
fn migrating_twice_changes_nothing_the_second_time() {
    let once = migrate_card_json(V0_JSON).expect("v0 is supported");
    let twice = migrate_card(&once.card).expect("the result is current");

    assert!(twice.steps.is_empty());
    assert_eq!(twice.card, once.card);
    assert_eq!(
        card_content_hash(&twice.card),
        card_content_hash(&once.card),
        "migration must be idempotent, or a card's identity depends on how \\
         many times it passed through"
    );
}

// ---------------------------------------------------------------------------
// An unsupported version fails, clearly, and changes nothing
// ---------------------------------------------------------------------------

#[test]
fn a_card_from_a_newer_version_is_refused_and_says_which_versions_are_supported() {
    let json = V0_JSON.replace("\"v0\"", "\"v9\"");
    let e = migrate_card_json(&json).expect_err("a future card is not readable by this build");

    match &e {
        CardSchemaError::Unsupported {
            found,
            oldest,
            current,
        } => {
            assert_eq!(found, "v9");
            assert_eq!(*oldest, OLDEST_SUPPORTED_SCHEMA_NUMBER);
            assert_eq!(*current, CURRENT_SCHEMA_NUMBER);
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
    let message = e.to_string();
    assert!(
        message.contains('9'),
        "the message names what it found: {message}"
    );
    assert!(
        message.contains(CARD_SCHEMA_VERSION),
        "the message names what it can read: {message}"
    );
}

#[test]
fn a_version_string_that_is_not_a_version_is_refused_rather_than_guessed() {
    for found in ["banana", "1", "v", "V0", "v0.1", " v0"] {
        let json = V0_JSON.replace("\"v0\"", &format!("\"{found}\""));
        let e = migrate_card_json(&json).expect_err("an unreadable version is not a version");
        assert!(
            matches!(e, CardSchemaError::UnreadableVersion { .. }),
            "{found} should be refused as unreadable, got {e:?}"
        );
        assert!(e.to_string().contains(found), "{found}: {e}");
    }
}

#[test]
fn a_card_from_before_the_oldest_supported_version_is_refused() {
    // "Older than we support" and "newer than we support" are different
    // problems with different fixes, so they are different errors.
    let json = V0_JSON.replace("\"v0\"", "\"v-1\"");
    // `v-1` is not a `vN` spelling, so it is refused as unreadable — which is
    // the point: nothing is guessed.
    assert!(matches!(
        migrate_card_json(&json),
        Err(CardSchemaError::UnreadableVersion { .. })
    ));
}

#[test]
fn a_malformed_card_is_a_shape_problem_not_a_version_problem() {
    let e = migrate_card_json("{ \"schema_version\": ").expect_err("truncated json is not a card");
    assert!(
        matches!(e, CardSchemaError::Malformed { .. }),
        "a parse failure must not be reported as a version failure: {e:?}"
    );
    assert!(e.to_string().contains("line"), "the position survives: {e}");
}

#[test]
fn a_refused_migration_does_not_touch_the_card_the_caller_handed_in() {
    let card = current_card();
    // A card whose own version string disagrees with the schema it was built
    // in: the shape is current, the label is not. Refusing must leave the
    // caller's value exactly as it was.
    let mut lying = card.clone();
    lying.schema_version = "v9".to_string();

    let e = migrate_card(&lying).expect_err("a future version is refused");
    assert!(matches!(e, CardSchemaError::Unsupported { .. }), "{e:?}");
    assert_eq!(lying, {
        let mut expected = card.clone();
        expected.schema_version = "v9".to_string();
        expected
    });
}

// ---------------------------------------------------------------------------
// The added field is evolvable, like the rest of the card's content
// ---------------------------------------------------------------------------

#[test]
fn the_field_a_migration_adds_is_a_field_the_card_may_evolve() {
    // A field the schema added and no card declares mutable is a field the
    // whole version chain cannot reach, which would make the addition inert.
    // Pinned to the same card the chain starts from, declaration included: a
    // declaration is part of the card, so a baseline hash taken from a card
    // without it is a hash of a card nobody is in force.
    let card = current_card();
    let history = vec![CardRevision::baseline(painter(), card.clone(), 1_000)];

    let claim = FieldChangeClaim {
        character: painter(),
        field: "core.long_term_goals".to_string(),
        before: "把没画完的画完".to_string(),
        after: "把没画完的画完; 找到药师".to_string(),
        reason: "连续五十轮之后，作品清单上多了一个名字。".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
        base_card_version: card_content_hash(&card),
        source: ClaimSource::Llm,
    };
    let applied = apply_claim(&history, &claim, 2_000).expect("a declared field evolves");
    assert_eq!(
        applied.revision.card.core.long_term_goals,
        vec!["把没画完的画完", "找到药师"]
    );
}

// ---------------------------------------------------------------------------
// A stored history and its migrations
// ---------------------------------------------------------------------------

/// A v0 card, as a value, for a store that predates this build.
fn legacy_card() -> CharacterCard {
    let mut card = current_card();
    card.schema_version = "v0".to_string();
    card.core.long_term_goals = Vec::new();
    card
}

#[test]
fn a_stored_version_written_at_v0_reads_back_hashing_to_its_own_content() {
    // The invariant: a version's identity describes the card a reader is
    // handed. A migrated card with its pre-migration hash would say "v0:abc"
    // about content that is now v1 — a version whose identity disagrees with
    // its content, which is the one thing a version chain cannot contain.
    let history = vec![CardRevision::baseline(painter(), legacy_card(), 1_000)];
    let migrated = migrate_history(history).expect("v0 is supported");

    assert_eq!(migrated.len(), 1);
    assert_eq!(migrated[0].card.schema_version, CARD_SCHEMA_VERSION);
    assert_eq!(
        migrated[0].content_hash,
        card_content_hash(&migrated[0].card),
        "the stored hash described the pre-migration card"
    );
    assert!(
        migrated[0].diff.is_empty(),
        "version 0 has no parent to differ from"
    );
}

#[test]
fn migrating_a_history_keeps_its_shape_and_recomputes_each_diff_against_its_own_parent() {
    // A two-version chain where v1 was written by editing a field. The v1 diff
    // was computed against the v0 card; after migration both cards are v1, so
    // the diff a reader sees must be the difference between the two migrated
    // cards, not the one stored beside the old shapes.
    let v0 = legacy_card();
    let mut edited = legacy_card();
    edited.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    let history = vec![
        CardRevision::baseline(painter(), v0, 1_000),
        CardRevision {
            character: painter(),
            version: 1,
            parent: Some(0),
            content_hash: card_content_hash(&edited),
            card: edited,
            diff: diff_cards(&legacy_card(), &{
                let mut e = legacy_card();
                e.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
                e
            }),
            reason: "他开始记仇了。".to_string(),
            source_turn_ids: vec!["turn_00000001".to_string()],
            recorded_at: 2_000,
        },
    ];

    let migrated = migrate_history(history).expect("v0 is supported");

    assert_eq!(
        migrated.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1],
        "migration must not renumber or re-parent anything"
    );
    assert_eq!(migrated[1].parent, Some(0));
    for r in &migrated {
        assert_eq!(r.content_hash, card_content_hash(&r.card), "v{}", r.version);
    }
    assert_eq!(
        migrated[1].diff,
        diff_cards(&migrated[0].card, &migrated[1].card),
        "a diff is a statement about two cards, and both cards moved"
    );
    assert_eq!(migrated[1].diff.len(), 1);
    assert_eq!(migrated[1].diff[0].field, "core.core_personality");
    // A migration is not a change anybody decided on, so it must not invent
    // evidence for one.
    assert_eq!(migrated[1].source_turn_ids, vec!["turn_00000001"]);
    assert_eq!(migrated[1].reason, "他开始记仇了。");
    assert_eq!(migrated[1].recorded_at, 2_000);
}

#[test]
fn a_history_holding_an_unreadable_version_is_an_error_rather_than_a_shorter_history() {
    // Silently dropping the row would present a broken chain as a shorter one,
    // and a rollback into the gap would restore the wrong content.
    let mut future = current_card();
    future.schema_version = "v9".to_string();
    let history = vec![CardRevision::baseline(painter(), future, 1_000)];

    let e = migrate_history(history).expect_err("v9 is not readable by this build");
    assert!(matches!(e, CardSchemaError::Unsupported { .. }), "{e:?}");
}

#[test]
fn a_history_of_current_cards_is_returned_unchanged() {
    let card = current_card();
    let history = vec![CardRevision::baseline(painter(), card.clone(), 1_000)];
    assert_eq!(migrate_history(history.clone()).expect("current"), history);
}
