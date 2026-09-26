//! Debt-2 phase 8: the card revision chain as values.
//!
//! # What is under test
//!
//! The *mechanism*, with no store and no model: a claim becomes a version only
//! if it survives a mechanical check, a version knows its parent, carries a
//! field-level diff and the evidence behind it, and a rollback appends rather
//! than deletes.
//!
//! # What is deliberately not here
//!
//! Anything about a database. That is `v12_card_revisions.rs` in `dio_store`,
//! and a test that drags SQLite in to assert that a value equals a value fails
//! for the wrong reason.
//!
//! # The boundary being pinned
//!
//! A claim is the output of a *model*, and the only thing standing between it
//! and a character's long-term self-model is a set of mechanical rules. Each
//! test below names one rule and asserts the refusal, because a chain that
//! applies unauthorized changes is not a version chain at all — it is a way for
//! one evaluation to rewrite a character.

use dio_core::card_field::{
    card_content_hash, card_field_value, declares_mutable, diff_cards, is_identity_field,
    is_relationship_field, set_card_field_value, CardFieldDiff, FieldChangeClaim, FieldWriteError,
    CARD_FIELD_PATHS,
};
use dio_core::card_revision::{
    apply_claim, compare_versions, current_card, ensure_baseline, head_of, plan_rollback,
    AppliedClaim, ApplyRefusal, CardRevision, CardRevisionStore, HistoryError,
};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, CARD_SCHEMA_VERSION,
};
use dio_core::session::CharacterId;

const PAINTER: &str = "char_00000101";
const HEALER: &str = "char_00000102";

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
            long_term_goals: vec!["把没画完的画完".to_string()],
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

fn claim(field: &str, before: &str, after: &str) -> FieldChangeClaim {
    FieldChangeClaim {
        character: painter(),
        field: field.to_string(),
        before: before.to_string(),
        after: after.to_string(),
        reason: "连续五十轮之后，他已经不是作者写下的那个人了。".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
        base_card_version: card_content_hash(&card()),
    }
}

/// A history whose head is the card as authored.
fn history() -> Vec<CardRevision> {
    vec![CardRevision::baseline(painter(), card(), 1_000)]
}

fn reason_of(e: &ApplyRefusal) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// The field vocabulary
// ---------------------------------------------------------------------------

#[test]
fn a_fields_value_round_trips_through_its_own_rendering() {
    // This is what makes a `before` claim meaningful rather than a formatting
    // coincidence: what the card holds and what a claim must quote are the same
    // string, produced by one function.
    let mut c = card();
    for field in CARD_FIELD_PATHS {
        let Some(value) = card_field_value(&c, field) else {
            continue;
        };
        let before = c.clone();
        set_card_field_value(&mut c, field, &value).expect("a card's own value is writable");
        assert_eq!(
            before, c,
            "{field} must survive render-then-write unchanged, or every `before` \
             that quotes it is a formatting accident"
        );
    }
}

#[test]
fn a_list_field_written_back_from_its_own_rendering_keeps_its_elements() {
    let mut c = card();
    c.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    let rendered = card_field_value(&c, "core.core_personality").expect("readable");
    assert_eq!(rendered, "寡言; 记仇");
    set_card_field_value(&mut c, "core.core_personality", &rendered).expect("writable");
    assert_eq!(c.core.core_personality, vec!["寡言", "记仇"]);
}

#[test]
fn an_unknown_field_is_not_writable_and_an_empty_optional_is_not_either() {
    let mut c = card();
    assert_eq!(
        set_card_field_value(&mut c, "core.nonexistent", "x"),
        Err(FieldWriteError::UnknownField {
            field: "core.nonexistent".to_string()
        })
    );
    // Clearing a field and asserting the empty string are different claims.
    assert_eq!(
        set_card_field_value(&mut c, "adaptive.default_relationship_state", "   "),
        Err(FieldWriteError::EmptyOptional {
            field: "adaptive.default_relationship_state".to_string()
        })
    );
    assert_eq!(
        set_card_field_value(&mut c, "core.core_personality", " ; "),
        Err(FieldWriteError::EmptyList {
            field: "core.core_personality".to_string()
        })
    );
}

#[test]
fn a_content_hash_names_its_schema_and_moves_when_any_field_moves() {
    let base = card();
    assert!(card_content_hash(&base).starts_with(CARD_SCHEMA_VERSION));
    assert_eq!(card_content_hash(&base), card_content_hash(&card()));

    let mut edited = base.clone();
    edited.core.core_personality.push("记仇".to_string());
    assert_ne!(card_content_hash(&base), card_content_hash(&edited));
}

#[test]
fn relationship_and_identity_fields_are_recognised_however_they_are_spelled() {
    assert!(is_relationship_field("relationship_state"));
    assert!(is_relationship_field("adaptive.default_relationship_state"));
    assert!(is_relationship_field("RelationShip_State"));
    assert!(!is_relationship_field("core.core_personality"));

    assert!(is_identity_field("core.name"));
    assert!(is_identity_field("cold_start.relationship_premise"));
    assert!(is_identity_field("extensions.custom_modules"));
    assert!(!is_identity_field("core.core_personality"));
}

#[test]
fn the_card_itself_decides_what_may_evolve() {
    let c = card();
    assert!(declares_mutable(&c, "core.core_personality"));
    // Real card content the card did not declare mutable.
    assert!(!declares_mutable(&c, "core.core_principles"));
    assert!(!declares_mutable(&c, "adaptive.default_relationship_state"));
}

#[test]
fn a_diff_names_only_the_fields_that_moved() {
    let before = card();
    let mut after = before.clone();
    after.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    let fields = diff_cards(&before, &after);
    assert_eq!(fields.len(), 1);
    assert_eq!(
        fields[0],
        CardFieldDiff {
            field: "core.core_personality".to_string(),
            before: Some("寡言".to_string()),
            after: Some("寡言; 记仇".to_string()),
        }
    );
    assert!(diff_cards(&before, &before.clone()).is_empty());
}

// ---------------------------------------------------------------------------
// Applying a claim
// ---------------------------------------------------------------------------

#[test]
fn an_accepted_claim_becomes_a_child_version_carrying_its_evidence() {
    let h = history();
    let applied: AppliedClaim = apply_claim(
        &h,
        &claim("core.core_personality", "寡言", "寡言; 记仇"),
        2_000,
    )
    .expect("a legal claim applies");

    assert_eq!(applied.field, "core.core_personality");
    let v = &applied.revision;
    assert_eq!(v.version, 1, "a new version follows the one it replaced");
    assert_eq!(
        v.parent,
        Some(0),
        "the parent pointer is what makes this a chain"
    );
    assert_eq!(v.character, painter());
    assert_ne!(v.content_hash, h[0].content_hash);
    assert_eq!(v.card.core.core_personality, vec!["寡言", "记仇"]);
    assert_eq!(v.diff.len(), 1);
    assert_eq!(v.diff[0].field, "core.core_personality");
    assert_eq!(v.reason, claim("core.core_personality", "a", "b").reason);
    assert_eq!(v.source_turn_ids, vec!["turn_00000001".to_string()]);
    assert_eq!(v.recorded_at, 2_000);
}

#[test]
fn the_baseline_is_version_zero_with_no_parent() {
    let v0 = &history()[0];
    assert_eq!(v0.version, 0);
    assert_eq!(v0.parent, None);
    assert!(v0.diff.is_empty());
    assert_eq!(v0.content_hash, card_content_hash(&card()));
}

#[test]
fn a_claim_computed_against_a_version_that_has_moved_is_refused() {
    // Between evaluation and application the card moved — another change landed.
    // Applying now would silently discard whatever the newer version decided.
    let mut h = history();
    h.push(
        apply_claim(
            &h,
            &claim("core.core_personality", "寡言", "寡言; 记仇"),
            2_000,
        )
        .expect("first claim applies")
        .revision,
    );
    let mut stale = claim("core.core_personality", "寡言; 记仇", "寡言; 记仇; 怕人");
    stale.base_card_version = card_content_hash(&card()); // pinned to v0, not v1

    let refusal = apply_claim(&h, &stale, 3_000).expect_err("a stale base is refused");
    assert!(
        matches!(refusal, ApplyRefusal::StaleBase { .. }),
        "{refusal:?}"
    );
    assert!(
        reason_of(&refusal).contains("no longer current"),
        "the reason must say the baseline moved: {}",
        reason_of(&refusal)
    );
}

#[test]
fn a_claim_whose_before_no_longer_holds_is_refused() {
    // A claim with no base version at all — the shape a hand-written caller or
    // a queue payload would have. The `before` is then the only baseline it
    // carries, so it has to be re-read from the head.
    let h = history();
    let mut lying = claim("core.core_personality", "话很多", "话很多; 更话多");
    lying.base_card_version = String::new();

    let refusal = apply_claim(&h, &lying, 3_000).expect_err("a false before is refused");
    assert!(
        matches!(refusal, ApplyRefusal::StaleBefore { .. }),
        "{refusal:?}"
    );
}

#[test]
fn an_undeclared_field_is_refused_even_though_the_card_holds_it() {
    // `core.core_principles` is real content. This card did not declare it
    // mutable, so the card's own declaration is the authority.
    let refusal = apply_claim(
        &history(),
        &claim("core.core_principles", "不欠人情", "不欠人情; 敢赌命"),
        2_000,
    )
    .expect_err("an undeclared field is refused");
    assert!(
        matches!(refusal, ApplyRefusal::NotDeclared { .. }),
        "{refusal:?}"
    );
    assert!(
        reason_of(&refusal).contains("declared"),
        "the reason must name the declaration as the authority: {}",
        reason_of(&refusal)
    );
}

#[test]
fn a_relationship_field_is_refused_because_a_feeling_is_not_a_card_field() {
    // The divergent field that fires most often is `relationship_state`, so this
    // is the refusal with the most pressure on it. It holds even if a card
    // declares the field mutable.
    let mut mutable = card();
    mutable
        .adaptive_interface
        .dynamic_field_declarations
        .push("adaptive.default_relationship_state".to_string());
    let h = vec![CardRevision::baseline(painter(), mutable.clone(), 1_000)];

    let mut relationship = claim(
        "adaptive.default_relationship_state",
        "与所有人保持距离",
        "只信任药师",
    );
    relationship.base_card_version = card_content_hash(&mutable);
    let refusal =
        apply_claim(&h, &relationship, 2_000).expect_err("a relationship is never a card field");
    assert!(
        matches!(refusal, ApplyRefusal::RelationshipOwnedElsewhere { .. }),
        "{refusal:?}"
    );
    assert!(
        reason_of(&refusal).contains("own Chat LLM"),
        "the reason must name who owns a relationship: {}",
        reason_of(&refusal)
    );
}

#[test]
fn an_identity_field_is_refused() {
    let refusal = apply_claim(&history(), &claim("core.name", "画师", "游方画师"), 2_000)
        .expect_err("identity does not evolve");
    assert!(
        matches!(refusal, ApplyRefusal::Identity { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_claim_with_no_reason_or_no_turns_is_refused_and_says_about_both() {
    let mut unsubstantiated = claim("core.core_personality", "寡言", "寡言; 记仇");
    unsubstantiated.reason = "   ".to_string();
    unsubstantiated.source_turn_ids.clear();

    let refusal =
        apply_claim(&history(), &unsubstantiated, 2_000).expect_err("no evidence, no change");
    match &refusal {
        ApplyRefusal::Unsubstantiated { missing, .. } => {
            assert_eq!(missing.len(), 2, "both defects are reported at once");
        }
        other => panic!("expected Unsubstantiated, got {other:?}"),
    }
}

#[test]
fn a_claim_that_changes_nothing_is_refused() {
    let refusal = apply_claim(
        &history(),
        &claim("core.core_personality", "寡言", "寡言"),
        2_000,
    )
    .expect_err("a no-op is not a change");
    assert!(
        matches!(refusal, ApplyRefusal::NoopChange { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_claim_naming_another_character_is_refused() {
    let mut foreign = claim("core.core_personality", "寡言", "寡言; 记仇");
    foreign.character = healer();
    foreign.base_card_version = String::new();
    let refusal = apply_claim(&history(), &foreign, 2_000).expect_err("not this character");
    assert!(
        matches!(
            refusal,
            ApplyRefusal::NoBaseline { .. } | ApplyRefusal::ForeignCharacter { .. }
        ),
        "a claim about somebody with no chain of their own must not apply: {refusal:?}"
    );
}

#[test]
fn a_character_with_no_chain_has_nothing_to_apply_against() {
    let refusal = apply_claim(
        &[],
        &claim("core.core_personality", "寡言", "寡言; 记仇"),
        2_000,
    )
    .expect_err("no baseline, no application");
    assert!(
        matches!(refusal, ApplyRefusal::NoBaseline { .. }),
        "{refusal:?}"
    );
}

// ---------------------------------------------------------------------------
// History, compare, rollback
// ---------------------------------------------------------------------------

/// A chain of three: authored, changed, changed again.
fn three_versions() -> Vec<CardRevision> {
    let mut h = history();
    for (after, at) in [("寡言; 记仇", 2_000u64), ("寡言; 记仇; 怕人", 3_000)] {
        let head = h.last().expect("a head");
        let mut c = claim("core.core_personality", "", after);
        // Quote the value the head actually holds, and pin to the head's hash:
        // this is what a real claim from a real evaluation looks like.
        c.before = card_field_value(&head.card, "core.core_personality").expect("readable");
        c.base_card_version = head.content_hash.clone();
        h.push(
            apply_claim(&h, &c, i64::try_from(at).expect("fits"))
                .expect("claim applies")
                .revision,
        );
    }
    h
}

#[test]
fn history_is_a_line_whose_each_version_names_its_parent() {
    let h = three_versions();
    assert_eq!(
        h.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(h[0].parent, None);
    assert_eq!(h[1].parent, Some(0));
    assert_eq!(h[2].parent, Some(1));
    // Every version's hash matches the card it carries, so a chain cannot
    // contain a version whose identity disagrees with its content.
    for r in &h {
        assert_eq!(r.content_hash, card_content_hash(&r.card));
    }
    assert!(!h[1].is_head(&h), "only the last version is the head");
    assert!(h[2].is_head(&h));
    // The head is a fact about the whole chain, so asking a version on its own
    // cannot produce a different answer.
    assert!(!h[2].is_head(&[]));
}

#[test]
fn comparing_two_versions_answers_with_the_fields_that_differ() {
    let h = three_versions();
    let adjacent = compare_versions(&h, &painter(), 1, 2).expect("both exist");
    assert_eq!(adjacent.fields.len(), 1);
    assert_eq!(adjacent.fields[0].field, "core.core_personality");
    assert_eq!(adjacent.fields[0].before, Some("寡言; 记仇".to_string()));
    assert_eq!(
        adjacent.fields[0].after,
        Some("寡言; 记仇; 怕人".to_string())
    );
    assert!(!adjacent.identical());

    let apart = compare_versions(&h, &painter(), 0, 2).expect("both exist");
    assert_eq!(apart.fields.len(), 1, "v0 -> v2 is still one field");
    assert_eq!(apart.fields[0].before, Some("寡言".to_string()));

    let same = compare_versions(&h, &painter(), 2, 2).expect("both exist");
    assert!(same.identical(), "a version against itself differs nowhere");
}

#[test]
fn comparing_a_version_that_does_not_exist_says_which_ones_do() {
    let h = three_versions();
    let e = compare_versions(&h, &painter(), 0, 9).expect_err("v9 was never written");
    match &e {
        HistoryError::UnknownVersion {
            version, available, ..
        } => {
            assert_eq!(*version, 9);
            assert_eq!(available, &vec![0, 1, 2]);
        }
        other => panic!("expected UnknownVersion, got {other:?}"),
    }
    assert!(e.to_string().contains('9'));
}

#[test]
fn a_version_belonging_to_another_character_is_not_a_version_of_this_one() {
    // The apothecary's v0 exists alongside the painter's v0/v1/v2. Asking for
    // the painter's v0 must return the painter's card, and a version number that
    // only exists in the other chain must be reported as missing rather than
    // silently answered with the wrong character.
    let mut h = three_versions();
    let mut healer_card = card();
    healer_card.character_id = healer();
    healer_card.core.name = "药师".to_string();
    h.push(CardRevision::baseline(healer(), healer_card.clone(), 1_000));

    let painter_v0 = compare_versions(&h, &painter(), 0, 2).expect("both are the painter's");
    assert_eq!(painter_v0.fields[0].before, Some("寡言".to_string()));
    let e = compare_versions(&h, &painter(), 0, 9).expect_err("v9 exists nowhere");
    match &e {
        HistoryError::UnknownVersion { available, .. } => {
            assert_eq!(
                available,
                &vec![0, 1, 2],
                "only this character's versions count"
            );
        }
        other => panic!("expected UnknownVersion, got {other:?}"),
    }
    assert_eq!(h[3].card, healer_card);
}

#[test]
fn a_rollback_appends_a_version_restoring_the_target_and_keeps_the_history() {
    let h = three_versions();
    let rolled = plan_rollback(&h, &painter(), 1, "改得太快，退回一步", 4_000)
        .expect("a rollback to a different version is allowed");

    assert_eq!(
        rolled.version, 3,
        "a rollback is a new version, not a deletion"
    );
    assert_eq!(rolled.parent, Some(2), "it hangs off the head it replaces");
    assert_eq!(
        rolled.card, h[1].card,
        "the restored content is the target's"
    );
    assert_eq!(rolled.content_hash, h[1].content_hash);
    assert_eq!(rolled.diff.len(), 1);
    assert_eq!(rolled.diff[0].before, Some("寡言; 记仇; 怕人".to_string()));
    assert_eq!(rolled.diff[0].after, Some("寡言; 记仇".to_string()));
    assert!(
        rolled.reason.contains('1') && rolled.reason.contains("改得太快"),
        "the reason must name the target and the asker's words: {}",
        rolled.reason
    );
    assert!(
        rolled.source_turn_ids.is_empty(),
        "a rollback rests on the version it restores, not on dialogue"
    );
    assert_eq!(rolled.recorded_at, 4_000);

    // The history it was planned from is untouched: v2 is still there, still
    // readable, and no version was removed.
    assert_eq!(h.len(), 3);
    assert_eq!(h[2].version, 2);
}

#[test]
fn a_rollback_to_the_version_already_in_force_is_refused() {
    let h = three_versions();
    let e = plan_rollback(&h, &painter(), 2, "", 4_000).expect_err("that is a no-op");
    assert!(
        matches!(e, HistoryError::Refused(ApplyRefusal::NoopChange { .. })),
        "{e:?}"
    );
}

#[test]
fn a_rollback_to_a_version_that_never_existed_is_refused() {
    let h = three_versions();
    let e = plan_rollback(&h, &painter(), 7, "", 4_000).expect_err("v7 was never written");
    assert!(matches!(e, HistoryError::UnknownVersion { .. }), "{e:?}");
}

// ---------------------------------------------------------------------------
// Reading a card through the chain
// ---------------------------------------------------------------------------

/// The smallest possible store: a `Vec` behind the trait.
///
/// A test double rather than a mock, because the chain's behaviour does not
/// depend on *how* versions are stored, and a mock would only assert that this
/// file calls the methods it wrote itself.
#[derive(Default)]
struct MemoryStore {
    revisions: std::cell::RefCell<Vec<CardRevision>>,
    fail_reads: bool,
}

impl dio_core::card_revision::CardRevisionStore for MemoryStore {
    fn load_card_revisions(&self, character: &CharacterId) -> Result<Vec<CardRevision>, String> {
        if self.fail_reads {
            return Err("the disk is on fire".to_string());
        }
        Ok(self
            .revisions
            .borrow()
            .iter()
            .filter(|r| &r.character == character)
            .cloned()
            .collect())
    }

    fn insert_card_revision(&self, revision: &CardRevision) -> Result<(), String> {
        self.revisions.borrow_mut().push(revision.clone());
        Ok(())
    }

    fn apply_card_claim(
        &self,
        claim: &FieldChangeClaim,
        recorded_at: i64,
    ) -> Result<CardRevision, String> {
        let history = self.load_card_revisions(&claim.character)?;
        let applied = apply_claim(&history, claim, recorded_at).map_err(|e| e.to_string())?;
        self.insert_card_revision(&applied.revision)?;
        Ok(applied.revision)
    }

    fn rollback_card(
        &self,
        character: &CharacterId,
        target: u64,
        reason: &str,
        recorded_at: i64,
    ) -> Result<CardRevision, String> {
        let history = self.load_card_revisions(character)?;
        let planned = plan_rollback(&history, character, target, reason, recorded_at)
            .map_err(|e| e.to_string())?;
        self.insert_card_revision(&planned)?;
        Ok(planned)
    }
}

#[test]
fn a_baseline_is_recorded_once_and_never_overwritten() {
    let store = MemoryStore::default();
    let first = ensure_baseline(&store, &painter(), &card(), 1_000).expect("store answers");
    assert!(first.is_some(), "the first call records v0");

    // Someone edited the authoring file. The baseline must not move: a baseline
    // that moves is a baseline nobody can roll back to.
    let mut edited = card();
    edited.core.core_personality = vec!["寡言".to_string(), "记仇".to_string()];
    let second = ensure_baseline(&store, &painter(), &edited, 2_000).expect("store answers");
    assert!(second.is_none(), "the second call is a no-op");
    assert_eq!(
        store.load_card_revisions(&painter()).expect("read")[0].card,
        card()
    );
}

#[test]
fn the_head_is_the_version_a_reader_should_see() {
    let store = MemoryStore::default();
    ensure_baseline(&store, &painter(), &card(), 1_000).expect("records v0");
    let mut c = claim("core.core_personality", "寡言", "寡言; 记仇");
    c.base_card_version = card_content_hash(&card());
    let v1 = store.apply_card_claim(&c, 2_000).expect("claim applies");

    let head = head_of(&store, &painter()).expect("a head exists");
    assert_eq!(head.version, 1);
    assert_eq!(head, v1);
    assert_eq!(
        current_card(&store, &painter(), &card())
            .core
            .core_personality,
        vec!["寡言", "记仇"]
    );
}

#[test]
fn a_character_with_no_chain_reads_as_the_card_authored_not_as_nothing() {
    // A reader must not have to know whether a card has ever been versioned,
    // and must not be handed an empty card because it has not.
    let store = MemoryStore::default();
    assert!(matches!(
        head_of(&store, &painter()),
        Err(HistoryError::UnknownCharacter { .. })
    ));
    assert_eq!(current_card(&store, &painter(), &card()), card());
}

#[test]
fn a_store_failure_is_reported_and_is_not_read_as_an_empty_history() {
    let store = MemoryStore {
        fail_reads: true,
        ..Default::default()
    };
    let e = head_of(&store, &painter()).expect_err("a failing store is not an empty chain");
    assert!(
        matches!(e, HistoryError::Store { .. }),
        "a store failure must not collapse into 'no versions': {e:?}"
    );
    assert!(e.to_string().contains("the disk is on fire"));
}

#[test]
fn rolling_back_through_the_store_appends_rather_than_deletes() {
    let store = MemoryStore::default();
    ensure_baseline(&store, &painter(), &card(), 1_000).expect("records v0");
    for after in ["寡言; 记仇", "寡言; 记仇; 怕人"] {
        let mut c = claim("core.core_personality", "", after);
        let head = head_of(&store, &painter()).expect("a head exists");
        c.before = card_field_value(&head.card, "core.core_personality").expect("readable");
        c.base_card_version = head.content_hash;
        store.apply_card_claim(&c, 2_000).expect("claim applies");
    }

    let rolled = store
        .rollback_card(&painter(), 1, "退一步", 4_000)
        .expect("rollback appends");
    assert_eq!(rolled.version, 3);

    let history = store.load_card_revisions(&painter()).expect("read");
    assert_eq!(
        history.iter().map(|r| r.version).collect::<Vec<_>>(),
        vec![0, 1, 2, 3],
        "every version is still there; a rollback removes nothing"
    );
    assert_eq!(
        current_card(&store, &painter(), &card())
            .core
            .core_personality,
        vec!["寡言", "记仇"]
    );
    // And the refusal reaches the caller as a refusal, not as a store failure.
    assert!(store.rollback_card(&painter(), 3, "", 5_000).is_err());
}

#[test]
fn two_characters_keep_separate_chains() {
    // A shared chain would be one character's card being read as another's
    // self-model — the same class of bug as two cards claiming one id.
    let store = MemoryStore::default();
    ensure_baseline(&store, &painter(), &card(), 1_000).expect("records v0");
    let mut healer_card = card();
    healer_card.character_id = healer();
    healer_card.core.name = "药师".to_string();
    ensure_baseline(&store, &healer(), &healer_card, 1_000).expect("records v0");

    let mut c = claim("core.core_personality", "寡言", "寡言; 记仇");
    c.base_card_version = card_content_hash(&card());
    store.apply_card_claim(&c, 2_000).expect("claim applies");

    assert_eq!(
        store.load_card_revisions(&painter()).expect("read").len(),
        2
    );
    assert_eq!(
        store.load_card_revisions(&healer()).expect("read").len(),
        1,
        "the apothecary's chain did not move"
    );
    assert_eq!(
        current_card(&store, &healer(), &healer_card)
            .core
            .core_personality,
        vec!["寡言".to_string()]
    );
}

#[test]
fn a_version_summary_names_the_character_the_version_the_parent_and_the_change() {
    let h = three_versions();
    let s = h[1].summary();
    assert!(s.contains(PAINTER), "{s}");
    assert!(s.contains("v1"), "{s}");
    assert!(s.contains("parent 0"), "{s}");
    assert!(s.contains("core.core_personality"), "{s}");
    assert!(h[0].summary().contains("无字段变更"), "{}", h[0].summary());
}
