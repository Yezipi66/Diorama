//! Chinese-context Character Card fixtures: parse, roundtrip, golden the
//! normalized snapshot, and golden the `core_summary` projection that actually
//! reaches the model.
//!
//! Why a separate file from `character_card.rs`: those three fixtures are the
//! frozen schema-shape fixtures (English, minimal, deliberately boring). These
//! are *authoring* samples in the language the product actually ships in, plus
//! one English card to prove the schema itself is language-neutral.
//!
//! What each fixture is here to prove:
//!
//! | fixture | the thing it exercises |
//! |---|---|
//! | `zh_su_wan` | full card, cold start on, `ExternalMemory` ownership |
//! | `zh_lu_chi` | cold start **off** yet still carrying a required expiry |
//! | `zh_user_persona` | the user as a card — no cold start at all |
//! | `zh_narrator` | `ExpiryPolicy::Custom` escape hatch on real data |
//! | `en_marlow` | same schema, English content, no code path differs |

use dio_core::character_card::{ExpiryPolicy, StateOwnership};
use dio_core::projection::core_summary;
use dio_core::{CharacterCard, CharacterId};

const SU_WAN: &str = include_str!("fixtures/character_card_zh_su_wan.json");
const LU_CHI: &str = include_str!("fixtures/character_card_zh_lu_chi.json");
const USER_PERSONA: &str = include_str!("fixtures/character_card_zh_user_persona.json");
const NARRATOR: &str = include_str!("fixtures/character_card_zh_narrator.json");
const MARLOW: &str = include_str!("fixtures/character_card_en_marlow.json");

const GOLDEN_SU_WAN: &str = include_str!("golden/character_card_zh_su_wan.normalized.txt");
const GOLDEN_LU_CHI: &str = include_str!("golden/character_card_zh_lu_chi.normalized.txt");
const GOLDEN_USER_PERSONA: &str =
    include_str!("golden/character_card_zh_user_persona.normalized.txt");
const GOLDEN_NARRATOR: &str = include_str!("golden/character_card_zh_narrator.normalized.txt");
const GOLDEN_MARLOW: &str = include_str!("golden/character_card_en_marlow.normalized.txt");

const ALL: [(&str, &str); 5] = [
    ("zh_su_wan", SU_WAN),
    ("zh_lu_chi", LU_CHI),
    ("zh_user_persona", USER_PERSONA),
    ("zh_narrator", NARRATOR),
    ("en_marlow", MARLOW),
];

fn parse(src: &str) -> CharacterCard {
    serde_json::from_str(src).expect("fixture must parse")
}

fn golden(src: &str, expected: &str) {
    let card = parse(src);
    let report = card.normalized_lines().join("\n");
    assert_eq!(report.trim(), expected.trim());
}

#[test]
fn every_card_roundtrips() {
    for (name, src) in ALL {
        let card = parse(src);
        let serialized = serde_json::to_string(&card).expect("serialize");
        let reparsed: CharacterCard = serde_json::from_str(&serialized).expect("reparse");
        assert_eq!(card, reparsed, "{name} must survive a JSON roundtrip");
    }
}

#[test]
fn card_ids_are_opaque_and_unique() {
    // The id is a card key, never the display name: two cards may one day share
    // a name, and a name is not stable enough to own memory scope.
    let mut ids: Vec<String> = Vec::new();
    for (_, src) in ALL {
        let card = parse(src);
        assert_ne!(card.character_id.as_str(), card.core.name);
        assert!(!card.character_id.as_str().is_empty());
        // Derivation must keep agreeing with the card key.
        assert_eq!(CharacterId::from_card(&card), card.character_id);
        ids.push(card.character_id.as_str().to_owned());
    }
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "card ids must not collide");
}

#[test]
fn su_wan_matches_golden() {
    golden(SU_WAN, GOLDEN_SU_WAN);
}

#[test]
fn lu_chi_matches_golden() {
    golden(LU_CHI, GOLDEN_LU_CHI);
}

#[test]
fn user_persona_matches_golden() {
    golden(USER_PERSONA, GOLDEN_USER_PERSONA);
}

#[test]
fn narrator_matches_golden() {
    golden(NARRATOR, GOLDEN_NARRATOR);
}

#[test]
fn marlow_matches_golden() {
    golden(MARLOW, GOLDEN_MARLOW);
}

#[test]
fn disabled_cold_start_still_carries_an_expiry_policy() {
    let card = parse(LU_CHI);
    let cs = card.cold_start.expect("section present");
    assert!(!cs.enabled);
    assert_eq!(cs.expiry_policy, ExpiryPolicy::Manual);
    // enabled=false does not license fabricating opening prose.
    assert!(cs.relationship_premise.is_none());
    assert!(cs.first_meeting_context.is_none());
}

#[test]
fn the_user_card_has_no_cold_start_and_no_adaptive_state() {
    // The user is a card too, but a deliberately thin one: the opening is
    // authored by the character, never by the user, so there is nothing to
    // expire. Reserved-not-faked applies here exactly as everywhere else.
    let card = parse(USER_PERSONA);
    assert!(card.cold_start.is_none());
    assert!(card.core.core_principles.is_empty());
    let ai = &card.adaptive_interface;
    assert!(ai.dynamic_field_declarations.is_empty());
    assert!(ai.default_relationship_state.is_none());
    assert_eq!(ai.state_ownership, StateOwnership::External);
}

#[test]
fn narrator_uses_the_custom_expiry_escape_hatch_without_interpreting_it() {
    let card = parse(NARRATOR);
    let cs = card.cold_start.expect("section present");
    match &cs.expiry_policy {
        ExpiryPolicy::Custom { kind, params } => {
            assert_eq!(kind.as_str(), "on_scene_change");
            // Parsed, never interpreted: absent params stay absent.
            assert!(params.is_none());
        }
        other => panic!("expected Custom, got {other:?}"),
    }
    assert_eq!(
        card.adaptive_interface.state_ownership,
        StateOwnership::ExternalSystem
    );
}

#[test]
fn su_wan_core_summary_is_labelled_and_ordered() {
    // This is the text that actually reaches the model. Goldened because the
    // field order is a contract, not an implementation detail.
    let card = parse(SU_WAN);
    let s = core_summary(&card.core, 2);
    assert_eq!(
        s,
        "Name: 苏晚\n\
         Species: 人类\n\
         Identity: 在老城区开夜班便利店的店长,记性极好,认得每一个熟客的口味。\n\
         Personality: 温和, 话少, 观察力强\n\
         Principles: 不打听客人不愿说的事, 答应过的事一定做到\n\
         Role anchors: 便利店店长, 夜班守夜人"
    );
}

#[test]
fn user_card_core_summary_skips_the_empty_section() {
    let card = parse(USER_PERSONA);
    let s = core_summary(&card.core, 2);
    assert!(s.starts_with("Name: 旅人\n"));
    assert!(s.contains("Personality: 随和, 怕生"));
    // core_principles is empty on this card and must not be faked into a label.
    assert!(!s.contains("Principles:"));
    assert!(s.contains("Role anchors: 玩家, 住客"));
}

#[test]
fn english_card_summarises_through_the_identical_code_path() {
    let card = parse(MARLOW);
    let s = core_summary(&card.core, 2);
    assert_eq!(
        s,
        "Name: Marlow\n\
         Species: human\n\
         Identity: A night-shift radio host who keeps a notebook of every \
         caller's story.\n\
         Personality: dry-humoured, patient\n\
         Principles: never names a caller on air\n\
         Role anchors: radio host, night owl"
    );
}

#[test]
fn the_summary_labels_are_english_on_every_card() {
    // ⚠ Recorded as an observation, not an endorsement: the field labels are
    // English even when every value is Chinese, so a zh deployment ships a
    // mixed-language block to the model. Changing the labels would move the
    // rendered prompt for every existing card, so it is a product decision.
    for (name, src) in ALL {
        let card = parse(src);
        let s = core_summary(&card.core, 2);
        assert!(s.starts_with("Name: "), "{name} summary starts with Name:");
        assert!(s.contains("\nSpecies: "), "{name} carries Species:");
    }
}
