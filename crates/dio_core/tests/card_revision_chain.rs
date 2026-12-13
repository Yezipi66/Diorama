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
    is_relationship_field, set_card_field_value, validate_machine_value, CardFieldDiff,
    ClaimSource, FieldChangeClaim, FieldWriteError, CARD_FIELD_PATHS, LIST_FIELD_PATHS,
    LLM_WRITABLE_FIELDS, MACHINE_MAX_LIST_ELEMENTS, MACHINE_MAX_VALUE_CHARS,
};
use dio_core::card_revision::{
    apply_claim, compare_versions, current_card, ensure_baseline, head_of, plan_rollback,
    warnings_for, AppliedClaim, ApplyRefusal, CardRevision, CardRevisionStore, HistoryError,
};
use dio_core::character_card::{
    AdaptiveInterface, CharacterCard, CharacterCore, Gender, CARD_SCHEMA_VERSION,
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

/// A claim from the State LLM, which is what every other test in this file
/// means by "a claim".
fn claim(field: &str, before: &str, after: &str) -> FieldChangeClaim {
    claim_from(ClaimSource::Llm, field, before, after)
}

/// A claim from a person editing the card in the UI.
///
/// The turn id is a provenance marker, not a dialogue turn — a hand edit rests
/// on the person who typed it, and the chain records that fact rather than
/// inventing a turn to stand in for it.
fn user_claim(field: &str, before: &str, after: &str) -> FieldChangeClaim {
    let mut c = claim_from(ClaimSource::User, field, before, after);
    c.reason = "用户在前端手动编辑。 (edited by hand in the UI.)".to_string();
    c.source_turn_ids = vec!["user:manual-edit".to_string()];
    c
}

fn claim_from(source: ClaimSource, field: &str, before: &str, after: &str) -> FieldChangeClaim {
    FieldChangeClaim {
        character: painter(),
        field: field.to_string(),
        before: before.to_string(),
        after: after.to_string(),
        reason: "连续五十轮之后，他已经不是作者写下的那个人了。".to_string(),
        source_turn_ids: vec!["turn_00000001".to_string()],
        base_card_version: card_content_hash(&card()),
        source,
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
    // 开场关系前提是作者散文，不是运行时那个「我现在对你怎么想」。
    assert!(!is_relationship_field("cold_start.relationship_premise"));

    assert!(is_identity_field("core.name"));
    assert!(is_identity_field("core.core_identity"));
    // `cold_start` 与 `extensions` **不再**算身份字段：前者是开场设定，
    // 后者是作者自己的逃生舱。
    assert!(!is_identity_field("cold_start.relationship_premise"));
    assert!(!is_identity_field("extensions.custom_modules"));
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
fn a_machine_claim_on_an_identity_field_is_refused_as_not_machine_writable() {
    // The State LLM must not be able to rewrite who somebody is. It is refused
    // on the *writability* rule rather than the old blanket identity rule,
    // because the reason a reader needs is "a machine may not write this" —
    // which is a statement about the writer, not about the field being sacred.
    let refusal = apply_claim(&history(), &claim("core.name", "画师", "游方画师"), 2_000)
        .expect_err("a machine does not rename a character");
    assert!(
        matches!(refusal, ApplyRefusal::NotMachineWritable { .. }),
        "{refusal:?}"
    );
    assert!(
        reason_of(&refusal).contains("machine"),
        "the reason must name the writer, because the field is writable by \
         somebody else: {}",
        reason_of(&refusal)
    );
}

#[test]
fn a_machine_claim_on_a_field_outside_the_whitelist_is_refused() {
    // `core.role_anchors` is a real field and this card even holds one, but it
    // is not on the list of fields a model may evolve. The whitelist is the
    // whole boundary: a model that could edit its own role anchors could
    // redefine the job it has in the story, which is the author speaking
    // through the model's mouth.
    let refusal = apply_claim(
        &history(),
        &claim("core.role_anchors", "画师", "画师; 杀手"),
        2_000,
    )
    .expect_err("anchors are the author's, not the model's");
    assert!(
        matches!(refusal, ApplyRefusal::NotMachineWritable { .. }),
        "{refusal:?}"
    );
}

// ---------------------------------------------------------------------------
// Who is allowed to write
// ---------------------------------------------------------------------------

#[test]
fn a_user_edit_of_an_identity_field_applies_and_carries_a_warning() {
    // The whole point of `ClaimSource`: a person editing their own character in
    // the UI is not a machine rewriting an identity, so the write is allowed.
    // What the chain owes them is the *consequence* — the rename orphans
    // existing memories — so the warning is part of the result, not a console
    // line nobody sees.
    let mut mutable = card();
    mutable
        .adaptive_interface
        .dynamic_field_declarations
        .push("core.name".to_string());
    let h = vec![CardRevision::baseline(painter(), mutable.clone(), 1_000)];
    let mut rename = user_claim("core.name", "画师", "游方画师");
    rename.base_card_version = card_content_hash(&mutable);

    let applied = apply_claim(&h, &rename, 2_000).expect("a person may rename their own character");
    assert_eq!(applied.revision.card.core.name, "游方画师");
    assert_eq!(
        applied.warnings.len(),
        1,
        "the rename is not free of consequence"
    );
    let warning = &applied.warnings[0];
    assert_eq!(warning.field, "core.name");
    for expected in ["记忆", "LLM"] {
        assert!(
            warning.message.contains(expected),
            "a warning that does not say {} cannot inform anybody: {}",
            expected,
            warning.message
        );
    }
}

#[test]
fn a_user_edit_of_an_ordinary_field_applies_without_a_warning() {
    // A warning on every edit is a warning nobody reads. The one field people
    // actually retune — the personality list — carries no consequence worth
    // interrupting them about.
    let h = history();
    let applied = apply_claim(
        &h,
        &user_claim("core.core_personality", "寡言", "寡言; 记仇"),
        2_000,
    )
    .expect("an ordinary field is edited without ceremony");
    assert!(
        applied.warnings.is_empty(),
        "no warning expected: {:?}",
        applied.warnings
    );
}

#[test]
fn a_user_edit_may_write_cold_start_prose() {
    // v2 起 `cold_start` 是作者配置（`enabled` / `expiry_policy` / 三问），
    // 生命周期计数器（`cold_start_rounds` / `cold_start_active`）在
    // `character_states` 表里，不在卡上 —— 所以手改开场散文不会让任何计数器
    // 与维护它的代码对不上。旧规则一刀切拒绝整个 `cold_start` 前缀，结果是
    // 谁都改不了开场设定（只能去改磁盘上的 JSON），而退役反倒可用。
    //
    // 这张卡的 fixture 还没有 cold_start 这一节，所以 `before` 是空串，
    // 写一个非空值会把它建起来。
    let applied = apply_claim(
        &history(),
        &user_claim(
            "cold_start.first_meeting_context",
            "",
            "雨夜，酒馆打烊前，你推门进来。",
        ),
        2_000,
    )
    .expect("开场设定是作者能改的");
    assert_eq!(
        applied
            .revision
            .card
            .cold_start
            .as_ref()
            .and_then(|c| c.first_meeting_context.as_deref()),
        Some("雨夜，酒馆打烊前，你推门进来。")
    );
    assert_eq!(applied.revision.version, 1, "一次编辑写一个版本");
}

#[test]
fn a_user_edit_may_clear_a_cold_start_line() {
    // 「这条设定我不要了」是一条真实的作者决定。空值对**必填字段**仍然是
    // NoopChange（把角色名字清空不是编辑），但对可选散文允许 —— 否则写一次
    // 就锁死，界面上清空输入框会收到一句莫名其妙的「没有变化」。
    let first = apply_claim(
        &history(),
        &user_claim("cold_start.first_meeting_context", "", "雨夜。"),
        1_000,
    )
    .expect("先写上");
    // 第二条 claim 必须钉在**新头**上：`user_claim` 助手把 base 钉在 fixture
    // 卡上，而写完第一版之后头已经换了 —— 不换 base 会得到 StaleBase，
    // 那是另一条规则在正确工作。
    let head = vec![first.revision.clone()];
    let mut clear = user_claim("cold_start.first_meeting_context", "雨夜。", "");
    clear.base_card_version = first.revision.content_hash.clone();

    let cleared = apply_claim(&head, &clear, 2_000).expect("清空是合法的编辑");
    assert_eq!(
        cleared
            .revision
            .card
            .cold_start
            .as_ref()
            .and_then(|c| c.first_meeting_context.as_deref()),
        None
    );
}

#[test]
fn clearing_a_required_field_is_still_refused_as_no_change() {
    // 反向的边界：`core.name` 不是散文，清空它不是一次编辑。
    let refusal = apply_claim(&history(), &user_claim("core.name", "画师", ""), 2_000)
        .expect_err("必填字段不能清空");
    assert!(
        matches!(refusal, ApplyRefusal::NoopChange { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_cold_start_page_property_that_does_not_exist_is_not_a_field() {
    // `threshold` 不是卡上的槽。写它不算「编辑」——算记错了一个字段，
    // 所以按「卡片没有这个字段」拒绝，而不是按生命周期拒绝。
    let refusal = apply_claim(
        &history(),
        &user_claim("cold_start.threshold", "50", "5"),
        2_000,
    )
    .expect_err("卡上没有 threshold 这个槽");
    assert!(
        matches!(refusal, ApplyRefusal::NotDeclared { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_user_edit_may_not_touch_a_relationship() {
    // A relationship is not card content at all — it is written by the Chat
    // LLM in the moment, and the card only records where that starts. A hand
    // edit would set a baseline the character never agreed to, which is the
    // divergence the whole boundary exists to prevent.
    let refusal = apply_claim(
        &history(),
        &user_claim(
            "adaptive.default_relationship_state",
            "与所有人保持距离",
            "只信任药师",
        ),
        2_000,
    )
    .expect_err("a relationship is not the user's to declare");
    assert!(
        matches!(refusal, ApplyRefusal::RelationshipOwnedElsewhere { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_user_edit_is_still_bound_by_the_staleness_checks() {
    // Being the source of a claim buys nothing about *when* it was made. The
    // staleness rules exist because two writers can race, and a person in the
    // UI races the State LLM exactly as two evaluations would.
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
    let mut stale = user_claim("core.core_personality", "寡言; 记仇", "寡言; 记仇; 怕人");
    stale.base_card_version = card_content_hash(&card());

    let refusal = apply_claim(&h, &stale, 3_000).expect_err("a stale base is refused for anyone");
    assert!(
        matches!(refusal, ApplyRefusal::StaleBase { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_user_edit_needs_no_declaration_from_the_card() {
    // `dynamic_field_declarations` is a statement the card makes about what a
    // *model* may evolve on its own. It is not a statement about what its
    // author may type, so a hand edit is not gated on it. The card in this
    // file declares only the personality field, and the rename still applies.
    let applied = apply_claim(
        &history(),
        &user_claim("core.name", "画师", "游方画师"),
        2_000,
    )
    .expect("an undeclared field is still the author's to edit");
    assert_eq!(applied.revision.card.core.name, "游方画师");
}

#[test]
fn the_warning_a_claim_would_carry_is_askable_without_applying_it() {
    // The UI asks "what should I warn about?" before it decides to save. A
    // function that only exists as a side effect of writing would force the
    // frontend to write first and warn afterwards, which is the order that
    // cannot be undone.
    let warnings = warnings_for(&user_claim("core.name", "画师", "游方画师"));
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings_for(&claim("core.name", "画师", "游方画师")).is_empty(),
        "a machine claim is refused rather than warned about, so it has no warning"
    );
    assert!(warnings_for(&user_claim("core.core_personality", "寡言", "寡言; 记仇")).is_empty());
}

// ---------------------------------------------------------------------------
// What a machine may write, and what it may write *into*
// ---------------------------------------------------------------------------

#[test]
fn the_machine_whitelist_is_the_evolving_fields_and_nothing_else() {
    // Pinned by name, because the whitelist is the boundary and a whitelist
    // that grows silently is a boundary that has been opened. Every field a
    // model may write has to be one whose change is a *change of the same
    // person*: how they are, what they hold to, what they are reaching for.
    assert_eq!(
        LLM_WRITABLE_FIELDS,
        &[
            "core.core_personality",
            "core.core_principles",
            "core.long_term_goals"
        ],
        "the machine-writable list changed; a new entry needs a reason, not a default"
    );
    for field in LLM_WRITABLE_FIELDS {
        assert!(
            !is_identity_field(field),
            "{field} is identity-locked and must not be machine-writable"
        );
        assert!(
            !is_relationship_field(field),
            "{field} is a relationship and must not be machine-writable"
        );
        assert!(
            CARD_FIELD_PATHS.contains(field),
            "{field} is not a field of a card, so it cannot be written at all"
        );
    }
}

#[test]
fn the_list_field_table_agrees_with_the_writer() {
    // `LIST_FIELD_PATHS` exists so the value validator can tell a list from a
    // scalar without asking the card. That is a *second* copy of a fact the
    // writer already encodes in its own match, and a second copy that drifts
    // would start refusing legal values — so it is pinned here, by asking the
    // writer: a field the writer treats as a list rejects a value with no
    // elements, and a field it treats as a scalar accepts one.
    for field in CARD_FIELD_PATHS {
        let mut c = card();
        // Written as separators *with* their trailing space, because that is
        // the whole separator: a bare ";" is one element containing a semicolon,
        // and testing with it would prove nothing about list-ness.
        let empty_list = matches!(
            set_card_field_value(&mut c, field, " ; "),
            Err(FieldWriteError::EmptyList { .. })
        );
        // 称呼是列表，但允许清空（没有别名是常态），所以写空不报 EmptyList。
        let refuses_empty = LIST_FIELD_PATHS.contains(field) && *field != "core.aliases";
        assert_eq!(
            empty_list,
            refuses_empty,
            "{field}: the validator's idea of this field's shape disagrees with the writer's"
        );
    }
}

#[test]
fn a_machine_value_that_is_only_whitespace_is_refused() {
    // A blank value is not a small edit; it is an edit that erases the field
    // while claiming to have said something about it.
    let rejection =
        validate_machine_value("core.core_personality", "   ").expect_err("blank is not a value");
    assert!(
        rejection.reason.contains("空") || rejection.reason.contains("empty"),
        "{rejection:?}"
    );
}

#[test]
fn a_machine_value_longer_than_the_cap_is_refused() {
    // The cap is a prompt-budget fact, not a taste judgement: a card field is
    // rendered into the prompt on every turn, so a runaway value is paid for
    // by every future turn. 512 characters is far more than any of these
    // fields has ever legitimately held.
    let huge = "长".repeat(MACHINE_MAX_VALUE_CHARS + 1);
    let rejection = validate_machine_value("core.core_personality", &huge)
        .expect_err("a value past the cap is refused");
    assert!(
        rejection
            .reason
            .contains(&MACHINE_MAX_VALUE_CHARS.to_string()),
        "{rejection:?}"
    );
    assert!(
        validate_machine_value(
            "core.core_personality",
            &"长".repeat(MACHINE_MAX_VALUE_CHARS)
        )
        .is_ok(),
        "the cap is inclusive: a value exactly at it is allowed"
    );
}

#[test]
fn a_machine_list_with_too_many_elements_is_refused() {
    // A list of fifty traits is not a personality, it is a wall of text that
    // crowds out the dialogue it was supposed to inform.
    let many: Vec<String> = (0..=MACHINE_MAX_LIST_ELEMENTS)
        .map(|i| format!("特质{i}"))
        .collect();
    let rejection = validate_machine_value("core.core_personality", &many.join("; "))
        .expect_err("too many elements is refused");
    assert!(
        rejection
            .reason
            .contains(&MACHINE_MAX_LIST_ELEMENTS.to_string()),
        "{rejection:?}"
    );
}

#[test]
fn a_machine_claim_carrying_an_over_long_value_is_refused_as_a_value_rejection() {
    // The end-to-end shape: the field is legal, the *value* is not. Reporting
    // this as `Unwritable` would be true and useless — the field takes values
    // fine, this one is the wrong shape.
    let huge = "长".repeat(MACHINE_MAX_VALUE_CHARS + 1);
    let refusal = apply_claim(
        &history(),
        &claim("core.core_personality", "寡言", &huge),
        2_000,
    )
    .expect_err("an over-long value is refused");
    match &refusal {
        ApplyRefusal::ValueRejected { field, .. } => {
            assert_eq!(field, "core.core_personality");
        }
        other => panic!("expected ValueRejected, got {other:?}"),
    }
}

#[test]
fn a_machine_claim_on_an_undersized_value_is_refused_before_the_emptiness_rule() {
    // Ordering matters for the message: a value that is blank because it is
    // only separators is a formatting mistake, and saying "already reads the
    // proposed value" would be a non-sequitur.
    let refusal = apply_claim(
        &history(),
        &claim("core.core_personality", "寡言", " ; "),
        2_000,
    )
    .expect_err("separators alone are not elements");
    assert!(
        matches!(refusal, ApplyRefusal::ValueRejected { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_claim_source_names_itself_for_the_audit_trail() {
    // The source is part of what a version says *about* the edit, and a reader
    // six months later has to be able to tell a model's evolution from a
    // person's correction without opening a diff.
    assert_eq!(ClaimSource::User.as_str(), "user");
    assert_eq!(ClaimSource::Llm.as_str(), "llm");
    assert_eq!(ClaimSource::User.to_string(), "user");
    assert_eq!(
        serde_json::to_string(&ClaimSource::User).expect("serializes"),
        "\"user\""
    );
    let round: ClaimSource = serde_json::from_str("\"llm\"").expect("deserializes");
    assert_eq!(round, ClaimSource::Llm);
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

// ── core.gender ─────────────────────────────────────────────────────────────

/// The field the GUI edits, end to end through the card store's addressing.
///
/// A character card is edited by *field path*, and a field the store cannot
/// address is a field the GUI cannot save — `edit_card_field` would refuse it
/// while looking like it worked. So the round trip is the assertion: read what
/// `get_card` would show, write it back unchanged, get the same character.
#[test]
fn a_gender_reads_and_writes_as_its_wire_form() {
    for (written, read) in [
        (Gender::Female, "female"),
        (Gender::Male, "male"),
        (Gender::Neutral, "neutral"),
        (Gender::Unspecified, "unspecified"),
    ] {
        let mut shown = card();
        shown.core.gender = written;
        assert_eq!(
            card_field_value(&shown, "core.gender").as_deref(),
            Some(read),
            "the value the GUI is shown must be the value it can send back"
        );
        let mut back = card();
        set_card_field_value(&mut back, "core.gender", read).expect("a wire form writes");
        assert_eq!(back.core.gender, written);
    }
}

/// A card written before the field existed still loads, and still edits.
///
/// `Gender` is `#[serde(default)]`, so an old card is `Unspecified` rather than
/// a load error. Without that, adding a pronoun to a system with saved
/// characters would have been a data-loss event.
#[test]
fn a_card_without_a_gender_loads_and_can_still_be_edited() {
    let raw = serde_json::json!({
        "schema_version": CARD_SCHEMA_VERSION,
        "character_id": "char_00000001",
        "adaptive_interface": {
            "default_relationship_state": "初识",
            "default_emotional_state": "平静"
        },
        "core": {
            "name": "Ling",
            "species": "human",
            "core_identity": "a lighthouse keeper",
            "core_personality": ["patient"],
            "core_principles": ["answer what was asked"],
            "role_anchors": [],
            "long_term_goals": []
        }
    });
    let card: CharacterCard = serde_json::from_value(raw).expect("an old card still loads");
    assert_eq!(card.core.gender, Gender::Unspecified);

    let mut card = card;
    set_card_field_value(&mut card, "core.gender", "female").expect("editable after load");
    assert_eq!(card.core.gender, Gender::Female);
}

/// A typo is refused, and says what it wanted.
///
/// The failure this prevents is a dropdown that sends `femlae`, the card going
/// back to `unspecified`, and the save reporting success — the user has chosen
/// a pronoun and the character has none, with nothing to notice.
#[test]
fn a_misspelled_gender_is_refused_rather_than_becoming_unspecified() {
    let mut card = card();
    card.core.gender = Gender::Female;

    let err = set_card_field_value(&mut card, "core.gender", "femlae")
        .expect_err("a misspelling is not a gender");
    assert!(matches!(err, FieldWriteError::BadValue { .. }), "{err:?}");
    assert!(
        err.to_string().contains("femlae"),
        "the message has to quote what was sent, not just what was wanted: {err}"
    );
    assert_eq!(
        card.core.gender,
        Gender::Female,
        "a refused write must leave the card alone"
    );
}
