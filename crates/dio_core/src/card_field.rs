//! Debt-2 phase 8: the vocabulary of a character-card field.
//!
//! # Why this module exists
//!
//! Phase 7's evaluator can *name* a card field and quote its current value, and
//! phase 8's version chain has to *write* one and diff two cards. Both need the
//! same three things — how a field path is spelled, how its value is rendered,
//! and which paths are locked — and both must agree exactly. A `before` that
//! quotes a value one module renders as `a; b` and the other renders as `a, b`
//! is a candidate that can never be applied, and the reason it never applies is
//! invisible.
//!
//! So the vocabulary lives here, in `dio_core`, once. [`crate::long_term`] (in
//! `dio_app`) and the revision chain both read it. Neither gets to invent a
//! spelling.
//!
//! # Rendering is one function, not two
//!
//! [`card_field_value`] is the *only* place a field becomes a string, and
//! [`set_card_field_value`] is the only place a string becomes a field. They
//! are inverses for every path in [`CARD_FIELD_PATHS`]: rendering a value and
//! writing it straight back leaves the card unchanged. That is what makes
//! `before` a meaningful claim rather than a formatting coincidence.
//!
//! Lists round-trip through `"; "`. A value containing a semicolon therefore
//! cannot be written back losslessly, which is a limitation of the string form
//! and not something this module hides: a candidate is always checked against
//! the value the card actually holds, so a lossy round trip is refused as a
//! stale `before` rather than silently corrupting a list.

use serde::{Deserialize, Serialize};

use crate::character_card::{CharacterCard, ExpiryPolicy, Gender, CARD_SCHEMA_VERSION};
use crate::session::CharacterId;

/// The extension paths that participate in the *diff* but are **not** editable
/// card fields.
///
/// 立绘是卡片的一部分（引用在 `extensions` 里），保存它 = 改角色，所以链上必须
/// 看得见这些变更——否则立绘保存会记成一条「空 diff + 变 hash」的撒谎版本。
///
/// 这些路径刻意不进 [`CARD_FIELD_PATHS`]：那张表同时是「人可编辑字段」的白名单
/// （字段 UI、claim 校验、警告位），立绘引用不该出现在字段编辑器里，也不该被
/// State LLM 当成候选写入面。它们只用于 diff 的读取渲染，没有写入侧（写入走
/// 立绘保存操作，直接操作结构体）。
pub const EXTENSION_FIELD_PATHS: &[&str] = &[
    "extensions.raw_ref",
    "extensions.profile_image_ref",
    "extensions.avatar_ref",
    "extensions.portrait_crop",
    "extensions.avatar_crop",
    "extensions.expression_refs",
];

/// Every field path a candidate may be written against, in a fixed order.
///
/// The order is the diff's order, so two diffs of the same pair of cards render
/// identically on every machine. A `BTreeSet` would have been tidier and would
/// have made a card's diff read in alphabetical order, which is not a reading
/// order anybody has.
pub const CARD_FIELD_PATHS: &[&str] = &[
    "core.name",
    "core.species",
    // Editable because it is only read when the system has to write *about*
    // the character — the silence line. Nothing in the fiction depends on it,
    // so a person setting it after the fact is not contradicting themselves.
    "core.gender",
    "core.core_identity",
    "core.public_title",
    "core.aliases",
    "core.core_personality",
    "core.core_principles",
    "core.role_anchors",
    "core.long_term_goals",
    "adaptive.default_relationship_state",
    "adaptive.default_emotional_state",
    //  cold_start 的五个可编辑面。
    //
    //  为什么现在允许：卡片上的 cold_start 只有「作者配置」——`enabled`、
    //  `expiry_policy` 和三段散文。真正的生命周期计数器（`cold_start_rounds`
    //  / `cold_start_active`）在 `character_states` 表里，不在卡上。旧规则
    //  `field.starts_with("cold_start")` 一刀切拒绝，把「状态机」和「作者
    //  配置」混为一谈，结果是**没有任何人能编辑开场设定**（只能去改磁盘
    //  JSON），而退役反倒可用。那不符合心智模型。
    "cold_start.enabled",
    "cold_start.relationship_premise",
    "cold_start.first_meeting_context",
    "cold_start.initial_user_assumption",
    "cold_start.expiry_policy",
];

/// The separator a list-valued field renders with.
///
/// A single named constant, because a round trip through two literals is a
/// round trip that will one day stop holding.
const LIST_SEPARATOR: &str = "; ";

/// 把一串手打的称呼切成列表：认 `; ` `；` `、` `,` `，` 与换行，去空去重。
#[must_use]
pub fn split_aliases(value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in value.split(|c| matches!(c, ';' | '；' | '、' | ',' | '，' | '\n')) {
        let part = part.trim();
        if !part.is_empty() && !out.iter().any(|seen| seen == part) {
            out.push(part.to_string());
        }
    }
    out
}

/// `ExpiryPolicy` 的字符串形式。
///
/// 与 [`parse_expiry_policy`] 互为逆，和列表字段的 `"; "` 往返是同一条规矩：
/// 渲染再写回必须是一个 no-op，否则 `before` 的陈旧检查会误报。
///
/// 三个形状：`manual` / `on_first_relationship_memory` / `after_turns:N`。
#[must_use]
pub fn expiry_policy_text(policy: &ExpiryPolicy) -> String {
    match policy {
        ExpiryPolicy::Manual => "manual".to_string(),
        ExpiryPolicy::OnFirstRelationshipMemory => "on_first_relationship_memory".to_string(),
        ExpiryPolicy::AfterTurns(n) => format!("after_turns:{n}"),
    }
}

/// 把 [`expiry_policy_text`] 的字符串解析回策略。
///
/// 认不得就 `None` —— 调用方把它报成 `BadValue`，而不是悄悄换成默认值：
/// 一个拼错的 `after_turn:5` 变成 `manual` 会让开场设定永远不退役，而界面
/// 上看起来保存成功了。
#[must_use]
pub fn parse_expiry_policy(value: &str) -> Option<ExpiryPolicy> {
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "manual" => Some(ExpiryPolicy::Manual),
        "on_first_relationship_memory" => Some(ExpiryPolicy::OnFirstRelationshipMemory),
        other => other
            .strip_prefix("after_turns:")
            .and_then(|n| n.trim().parse::<u32>().ok())
            .map(ExpiryPolicy::AfterTurns),
    }
}

/// Why a field path could not be written.
///
/// Distinct from *whether* a write is allowed: this is the shape of the
/// request, decided with no card in hand. Authority — is this field the
/// character's own to change — is decided by [`crate::card_revision`], which is
/// where a policy can live without this module growing one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldWriteError {
    /// No such field path in the card schema.
    UnknownField {
        /// The path that was named.
        field: String,
    },
    /// A field that holds an optional string, written as an empty value.
    ///
    /// Refused rather than treated as "absent": clearing a field and asserting
    /// the empty string are different claims, and a candidate that means the
    /// first should not be able to make the second by omitting a character.
    EmptyOptional {
        /// The path that was named.
        field: String,
    },
    /// A list field written with a value that has no elements at all — as
    /// opposed to a list of empty strings, which is a real (if odd) value.
    EmptyList {
        /// The path that was named.
        field: String,
    },
    /// A field whose value has a vocabulary, written with something outside it.
    ///
    /// Refused rather than defaulted. `core.gender` distinguishes "neutral"
    /// from "unspecified", so a typo that fell back would produce the one answer
    /// that reads as an absence — and the caller would see a save that reported
    /// success.
    BadValue {
        /// The path that was named.
        field: String,
        /// The value that was rejected, kept whole so the message can quote
        /// what the caller actually sent.
        value: String,
        /// The accepted values, for the message.
        expected: &'static str,
    },
}

impl std::fmt::Display for FieldWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownField { field } => write!(f, "{field} is not a field of a card"),
            Self::EmptyOptional { field } => {
                write!(f, "{field} cannot be written as an empty value")
            }
            Self::EmptyList { field } => write!(f, "{field} cannot be written with no elements"),
            Self::BadValue {
                field,
                value,
                expected,
            } => {
                write!(
                    f,
                    "{field} cannot be written as `{value}`; expected {expected}"
                )
            }
        }
    }
}

impl std::error::Error for FieldWriteError {}

/// The card's current value for a field, rendered the way a candidate must
/// quote it.
///
/// `None` for a field the card schema has no slot for. That is deliberately not
/// a synthesized empty string: a candidate compared against an invented
/// baseline is a candidate about nothing.
#[must_use]
pub fn card_field_value(card: &CharacterCard, field: &str) -> Option<String> {
    match field {
        "core.name" => Some(card.core.name.clone()),
        "core.species" => Some(card.core.species.clone()),
        // Serialised lowercase (`"female"`), matching `Gender`'s serde so the
        // GUI can send back exactly what `get_card` showed it.
        "core.gender" => Some(card.core.gender.as_str().to_owned()),
        "core.core_identity" => Some(card.core.core_identity.clone()),
        "core.public_title" => Some(card.core.public_title.clone()),
        "core.aliases" => Some(card.core.aliases.join(LIST_SEPARATOR)),
        "core.core_personality" => Some(card.core.core_personality.join(LIST_SEPARATOR)),
        "core.core_principles" => Some(card.core.core_principles.join(LIST_SEPARATOR)),
        "core.role_anchors" => Some(card.core.role_anchors.join(LIST_SEPARATOR)),
        "core.long_term_goals" => Some(card.core.long_term_goals.join(LIST_SEPARATOR)),
        "adaptive.default_relationship_state" => {
            card.adaptive_interface.default_relationship_state.clone()
        }
        "adaptive.default_emotional_state" => {
            card.adaptive_interface.default_emotional_state.clone()
        }
        //  cold_start：卡片上没有这一节时也报得出「它的值」——
        //  否则新卡永远加不上开场设定（写入口会说「不是卡片的字段」）。
        //  默认值就是「没有这一节」的样子：未启用、策略 manual、散文为空。
        "cold_start.enabled" => Some(
            if card.cold_start.as_ref().is_some_and(|c| c.enabled) {
                "true"
            } else {
                "false"
            }
            .to_string(),
        ),
        "cold_start.relationship_premise" => Some(cold_prose(card, |c| &c.relationship_premise)),
        "cold_start.first_meeting_context" => Some(cold_prose(card, |c| &c.first_meeting_context)),
        "cold_start.initial_user_assumption" => {
            Some(cold_prose(card, |c| &c.initial_user_assumption))
        }
        "cold_start.expiry_policy" => Some(expiry_policy_text(
            &card
                .cold_start
                .as_ref()
                .map_or(ExpiryPolicy::Manual, |c| c.expiry_policy.clone()),
        )),
        // 立绘引用/取景框，仅读渲染，没有写入侧（见 EXTENSION_FIELD_PATHS）。
        "extensions.raw_ref" => card.extensions.raw_ref.clone(),
        "extensions.profile_image_ref" => card.extensions.profile_image_ref.clone(),
        "extensions.avatar_ref" => card.extensions.avatar_ref.clone(),
        "extensions.portrait_crop" => card.extensions.portrait_crop.as_ref().map(json_compact),
        "extensions.avatar_crop" => card.extensions.avatar_crop.as_ref().map(json_compact),
        "extensions.expression_refs" => {
            serde_json::to_string(&card.extensions.expression_refs).ok()
        }
        _ => None,
    }
}

fn json_compact(v: &serde_json::Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// 一段 cold_start 散文的当前值；没有这一节或没写就是空串。
fn cold_prose(
    card: &CharacterCard,
    pick: fn(&crate::character_card::ColdStart) -> &Option<String>,
) -> String {
    card.cold_start
        .as_ref()
        .and_then(|c| pick(c).clone())
        .unwrap_or_default()
}

/// 取 `cold_start`，没有就按「未启用 / 手动退役 / 三问皆空」建一节。
///
/// 第一次写开场设定时才需要它存在，所以不在别处提前建：一张从没用过
/// cold_start 的卡，编辑一个散文框不该顺手把「启用」也打开。
fn ensure_cold_start(card: &mut CharacterCard) -> &mut crate::character_card::ColdStart {
    card.cold_start
        .get_or_insert(crate::character_card::ColdStart {
            enabled: false,
            relationship_premise: None,
            first_meeting_context: None,
            initial_user_assumption: None,
            expiry_policy: ExpiryPolicy::Manual,
        })
}

/// 散文写入：空白视为「没有这条设定」。
///
/// 与 `optional()` 的差别是**允许清空**。`optional()` 拒绝空串，因为它守的
/// 是那两个 `adaptive_interface` 默认值；开场设定不一样：「我不想写这条」
/// 本身是一个合法的作者决定，没有清空路径等于写一次就锁死。
fn prose(value: &str) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Write `value` into `card`'s field, in place.
///
/// The inverse of [`card_field_value`] for every path in [`CARD_FIELD_PATHS`]:
/// rendering a card's value and writing it back is a no-op, which is the
/// property a staleness check leans on.
///
/// # Errors
///
/// [`FieldWriteError::UnknownField`] for a path the schema has no slot for, and
/// [`FieldWriteError::EmptyOptional`] / [`FieldWriteError::EmptyList`] for the
/// two ways a value can be too empty to mean anything.
pub fn set_card_field_value(
    card: &mut CharacterCard,
    field: &str,
    value: &str,
) -> Result<(), FieldWriteError> {
    let list = |field: &str| -> Result<Vec<String>, FieldWriteError> {
        let parts: Vec<String> = value
            .split(LIST_SEPARATOR)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if parts.is_empty() {
            return Err(FieldWriteError::EmptyList {
                field: field.to_string(),
            });
        }
        Ok(parts)
    };
    let optional = |field: &str| -> Result<Option<String>, FieldWriteError> {
        if value.trim().is_empty() {
            return Err(FieldWriteError::EmptyOptional {
                field: field.to_string(),
            });
        }
        Ok(Some(value.to_string()))
    };

    match field {
        "core.name" => card.core.name = value.to_string(),
        "core.species" => card.core.species = value.to_string(),
        // An unparseable value is refused rather than silently becoming
        // `Unspecified`. A typo in a GUI dropdown would otherwise look like a
        // save that worked and leave the card saying nothing about the one
        // field the user just chose.
        "core.gender" => {
            card.core.gender = Gender::parse(value).ok_or(FieldWriteError::BadValue {
                field: field.to_string(),
                value: value.to_string(),
                expected: "one of female, male, neutral, unspecified",
            })?;
        }
        "core.core_identity" => card.core.core_identity = value.to_string(),
        "core.public_title" => card.core.public_title = value.trim().to_string(),
        //  称呼可以清空：没有别名是常态，不像性格那样空了就不成人。
        //  分隔符放宽到中文顿号、逗号、分号：作者手打称呼时最常用的就是这几个。
        "core.aliases" => {
            card.core.aliases = split_aliases(value);
        }
        "core.core_personality" => card.core.core_personality = list(field)?,
        "core.core_principles" => card.core.core_principles = list(field)?,
        "core.role_anchors" => card.core.role_anchors = list(field)?,
        "core.long_term_goals" => card.core.long_term_goals = list(field)?,
        "adaptive.default_relationship_state" => {
            card.adaptive_interface.default_relationship_state = optional(field)?;
        }
        "adaptive.default_emotional_state" => {
            card.adaptive_interface.default_emotional_state = optional(field)?;
        }
        //  cold_start：五个可编辑面。生命周期计数器在
        //  `character_states`（`cold_start_rounds` / `cold_start_active`），
        //  这里写的是作者配置，改它只影响**下一局**的开场，不碰正在跑的
        //  那一局 —— 退役是另一个动作（`retire_cold_start`）。
        //
        //  **写默认值不物化这一节**：卡片没有 cold_start 时，把 `false` /
        //  `manual` / 空串写回去必须是一个 no-op。否则「渲染再写回」会让
        //  卡片凭空多一节，`before` 的陈旧检查和 `diff_cards` 都会看到一次
        //  没人做过的改动。写非默认值（或原本就有这一节）才建。
        "cold_start.enabled" => {
            let on = match value.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "on" => true,
                "false" | "0" | "off" => false,
                _ => {
                    return Err(FieldWriteError::BadValue {
                        field: field.to_string(),
                        value: value.to_string(),
                        expected: "true or false",
                    })
                }
            };
            if on || card.cold_start.is_some() {
                ensure_cold_start(card).enabled = on;
            }
        }
        "cold_start.relationship_premise" => {
            let next = prose(value);
            if next.is_some() || card.cold_start.is_some() {
                ensure_cold_start(card).relationship_premise = next;
            }
        }
        "cold_start.first_meeting_context" => {
            let next = prose(value);
            if next.is_some() || card.cold_start.is_some() {
                ensure_cold_start(card).first_meeting_context = next;
            }
        }
        "cold_start.initial_user_assumption" => {
            let next = prose(value);
            if next.is_some() || card.cold_start.is_some() {
                ensure_cold_start(card).initial_user_assumption = next;
            }
        }
        "cold_start.expiry_policy" => {
            let policy = parse_expiry_policy(value).ok_or_else(|| FieldWriteError::BadValue {
                field: field.to_string(),
                value: value.to_string(),
                expected: "manual, on_first_relationship_memory, or after_turns:<N>",
            })?;
            if policy != ExpiryPolicy::Manual || card.cold_start.is_some() {
                ensure_cold_start(card).expiry_policy = policy;
            }
        }
        // 表情映射由「表情」编辑入口维护，不走通用字段表单；这里只让编辑
        // 能进入同一条角色卡版本链，并与 diff 的读取形成严格往返。
        "extensions.expression_refs" => {
            let refs: crate::expression::EmotionImageMap =
                serde_json::from_str(value).map_err(|_| FieldWriteError::BadValue {
                    field: field.to_string(),
                    value: value.to_string(),
                    expected: "JSON object mapping standard expression labels to image refs",
                })?;
            if refs
                .keys()
                .any(|label| crate::expression::StandardExpression::parse_label(label).is_none())
            {
                return Err(FieldWriteError::BadValue {
                    field: field.to_string(),
                    value: value.to_string(),
                    expected: "standard Character Expressions labels",
                });
            }
            card.extensions.expression_refs = refs;
        }
        other => {
            return Err(FieldWriteError::UnknownField {
                field: other.to_string(),
            })
        }
    }
    Ok(())
}

/// Fields a relationship lives in, however they are spelled.
///
/// A prefix test rather than an exact list, because the point is that a
/// misspelling or a new spelling of a relationship field is still refused. A
/// field the card did not declare would be refused anyway; this makes the
/// refusal say *why*.
#[must_use]
pub fn is_relationship_field(field: &str) -> bool {
    //  `cold_start.relationship_premise` 是**作者写的开场关系前提**，不是
    //  运行时那个「我现在对你怎么想」。后者归 Chat LLM 当场写，前者是卡片
    //  散文 —— 前缀排除，否则作者连开场关系都填不了（子串匹配会把
    //  `cold_start.relationship_premise` 判成运行时关系）。
    if field.starts_with("cold_start") {
        return false;
    }
    let lower = field.to_ascii_lowercase();
    lower.contains("relationship") || lower.contains("relation")
}

/// Identity fields: locked because a character who stops being themselves is a
/// different character, not an evolved one.
///
///  `cold_start` 与 `extensions` **不再**算身份字段。前者是开场设定（作者
///  散文），后者是作者自己的逃生舱；把它们归进「身份」会让每一次编辑都背
///  一条「你在改这个人是谁」的警告，而那句话对开场白不成立。
#[must_use]
pub fn is_identity_field(field: &str) -> bool {
    matches!(
        field,
        "core.name" | "core.species" | "core.core_identity" | "schema_version" | "character_id"
    )
}

/// The identity fields a *person* may still edit, with a warning.
///
/// 现在与 [`is_identity_field`] 同一集合：`cold_start` 已经不算身份字段
/// （它是开场设定，不是「这个人是谁」），所以这里不再需要把它减掉。
/// 保留这个别名是因为调用点（`card_revision::warnings_for`）问的是
/// 「**人**改这一条要不要提醒」，那是另一个问题，将来也可能再分叉。
#[must_use]
pub fn is_user_editable_identity_field(field: &str) -> bool {
    is_identity_field(field)
}

/// Whether an empty value is a *meaningful* value for this field.
///
/// 「清空」对可选散文是一条真实的作者决定（「这条设定我不要了」），所以它
/// 不该被当成 `NoopChange` 拒掉。必填字段相反：把 `core.name` 清空不是
/// 编辑，是把角色变成没有名字的东西。
#[must_use]
pub fn allows_empty(field: &str) -> bool {
    field.starts_with("cold_start.") || field.starts_with("adaptive.")
}

/// Whether the card itself declared `field` mutable.
#[must_use]
pub fn declares_mutable(card: &CharacterCard, field: &str) -> bool {
    card.adaptive_interface
        .dynamic_field_declarations
        .iter()
        .any(|declared| declared == field)
}

/// A stable version identity for a card: its schema plus a content hash.
///
/// # Not a revision chain
///
/// This is the *identity* of a card's content, and nothing more. It says two
/// cards with identical bytes are the same version and that any edit to any
/// field is a different version; it does not say which came first, what
/// changed, or why. That is [`crate::card_revision`]'s job, and the two are
/// kept apart on purpose: this function is a pure function of the card, so it
/// can be used to detect that a baseline moved, without any store in hand.
///
/// FNV-1a rather than a cryptographic digest because the job here is "did
/// anything change", and the workspace deliberately carries no hashing
/// dependency.
#[must_use]
pub fn card_content_hash(card: &CharacterCard) -> String {
    let serialized = serde_json::to_string(card).unwrap_or_default();
    format!(
        "{CARD_SCHEMA_VERSION}:{:016x}",
        fnv1a64(serialized.as_bytes())
    )
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---------------------------------------------------------------------------
// The field diff
// ---------------------------------------------------------------------------

/// One field's change between two cards.
///
/// Field-level, not content-level: a diff of a card that says "the personality
/// list changed" is a thing a person can read, and a diff that pastes two
/// whole JSON documents side by side is a thing they have to decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFieldDiff {
    /// The field path, spelled as [`CARD_FIELD_PATHS`] spells it.
    pub field: String,
    /// What the field read before. `None` when the field was absent.
    pub before: Option<String>,
    /// What the field reads after. `None` when the field is absent.
    pub after: Option<String>,
}

impl std::fmt::Display for CardFieldDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {:?} -> {:?}", self.field, self.before, self.after)
    }
}

/// Every field that differs between two cards, in [`CARD_FIELD_PATHS`] order.
///
/// Empty when the two cards render identically across every known field — which
/// is not the same as being byte-identical, and is the honest comparison here:
/// two cards can serialize differently (field order in a map, say) and still be
/// the same card as far as anything can read.
#[must_use]
pub fn diff_cards(before: &CharacterCard, after: &CharacterCard) -> Vec<CardFieldDiff> {
    CARD_FIELD_PATHS
        .iter()
        .chain(EXTENSION_FIELD_PATHS.iter())
        .filter_map(|field| {
            let from = card_field_value(before, field);
            let to = card_field_value(after, field);
            if from == to {
                return None;
            }
            Some(CardFieldDiff {
                field: (*field).to_string(),
                before: from,
                after: to,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// A baseline claim
// ---------------------------------------------------------------------------

/// Who is asking for the change.
///
/// The single most important fact about a write, and the one a field path
/// cannot express. A model and a person have completely different standing
/// with respect to a character card: a model is the character talking about
/// itself, and a person is the author correcting it. The rules below are
/// derived from that difference, not from the field being written.
///
/// Both go through the same version chain ([`crate::card_revision`]). A second
/// mechanism for hand edits would mean a second history, a second diff and a
/// second way to ask "what did this character used to believe" — and the whole
/// reason the chain exists is that there is exactly one answer to that.
/// `rename_all = "lowercase"` so the serialized form is the *same* identifier
/// [`Self::as_str`] reports. A source that is stored as `"User"` and logged as
/// `"user"` cannot be grepped across a revision table and a log file, and the
/// audit question this enum exists to answer is exactly "who wrote this".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaimSource {
    /// A person editing the card in the UI. Their edit is their prerogative:
    /// they wrote the character, and no association the runtime has built can
    /// outrank the author. Consequences are reported, not enforced.
    User,
    /// A model writing about the character it is attached to. Its edit is a
    /// *proposal about itself*, which is why the fields it may touch are
    /// narrow and the values it may write are bounded.
    Llm,
}

impl ClaimSource {
    /// The name this source is recorded and reported under.
    ///
    /// Bilingual-ready: a stable, lower-case, ASCII identifier. It crosses
    /// into stored revisions and into logs, so it must not be translated; the
    /// user-visible prose that explains a consequence lives in the warning
    /// message, not here.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Llm => "llm",
        }
    }
}

impl std::fmt::Display for ClaimSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The fields a *model* may write, as opposed to the fields a person may.
///
/// A deliberately short list, and the reason each entry is on it is the same
/// reason: a change to any of these is recognisably the same person later.
/// Personality, principles and long-term goals are how somebody *is*; a change
/// in them is a character who has grown.
///
/// What is deliberately absent is the point. Identity anchors —
/// `core.core_identity`, `core.role_anchors` — and the identity locks
/// themselves (`core.name`, `core.species`) are the author's. A character that
/// can rewrite its own name or its own job in the story is not a character
/// that changed its mind; it is a different character wearing the same
/// memories, and every association the runtime has built would then point at
/// the wrong person. That is a bug the model would be introducing *about
/// itself*, which is precisely the class of change no self-writing mechanism
/// should be able to make unaided.
pub const LLM_WRITABLE_FIELDS: &[&str] = &[
    "core.core_personality",
    "core.core_principles",
    "core.long_term_goals",
];

/// The longest value a model may write into one field, in characters.
///
/// A prompt-budget fact rather than a taste judgement: this text is rendered
/// into the prompt on *every* turn from here on, so an over-long value is paid
/// for by every future turn of the story. 512 characters is far more than any
/// of these fields has legitimately held in a hand-written card, so the cap
/// costs nothing real and bounds the damage of one confused generation.
///
/// Counted in `char`s, not bytes, because the limit is about what the model
/// reads and a byte cap would be three times tighter for every Chinese card —
/// which is every card this project ships by default.
pub const MACHINE_MAX_VALUE_CHARS: usize = 512;

/// The most elements a model may write into one list field.
///
/// Below the character cap on purpose: a list of fifty traits is not a
/// personality, it is a wall of text that crowds out the dialogue it was meant
/// to inform. Sixteen is well above any hand-authored card and well below the
/// point where a list stops being readable as a list.
pub const MACHINE_MAX_LIST_ELEMENTS: usize = 16;

/// Bilingual-ready: user-visible prose, one constant per message so a future
/// translation pass has a single place to work from.
///
/// Kept next to the rule rather than in the UI because the rule is what knows
/// the consequence: "this may affect the character's stored memories" is a
/// fact about the data, and a frontend that had to be told the wording would
/// also be free to get the claim wrong.
pub(crate) const WARN_IDENTITY_FIELD: &str =
    "修改身份字段会让已有的记忆与观察记录失去关联（它们记的是旧值），\
     进而影响 LLM 读取这些关联时的表现。历史版本仍然保留，随时可以回退。 \
     (Changing an identity field can orphan existing memories and observations, \
     which in turn affects how the LLM reads them. History keeps the old value; \
     you can roll back at any time.)";

/// Why a value was refused before it was ever written.
///
/// A distinct type from [`FieldWriteError`] because the two answer different
/// questions: `FieldWriteError` says "the card has no slot for this", while
/// this says "the slot exists and this is not a value worth putting in it".
/// Only the second is a judgement about size, and a judgement needs to be
/// attributable to the rule that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValueRejected {
    /// The field the value was aimed at.
    pub field: String,
    /// Bilingual-ready: what is wrong with it, in prose a reader can act on.
    pub reason: String,
}

impl std::fmt::Display for ValueRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ValueRejected {}

/// The fields whose value is a list rather than a single string.
///
/// Read by the value validator, and pinned against [`set_card_field_value`]'s
/// own match by a test: "is this a list" is a fact about the schema, and a
/// second copy of it that drifts would make a legal value look malformed.
pub const LIST_FIELD_PATHS: &[&str] = &[
    "core.aliases",
    "core.core_personality",
    "core.core_principles",
    "core.role_anchors",
    "core.long_term_goals",
];

/// Reject a value a model proposed, before it can reach a card.
///
/// Mechanical, and deliberately not about *meaning*: this function cannot tell
/// a good personality trait from a bad one, only a well-formed one from a
/// runaway one. The opinion belongs to the evaluator, and the size belongs
/// here.
///
/// # Errors
///
/// [`ValueRejected`] when the value is blank, longer than
/// [`MACHINE_MAX_VALUE_CHARS`], or — for a list field — carries no elements at
/// all (separators and whitespace are not elements) or more than
/// [`MACHINE_MAX_LIST_ELEMENTS`].
pub fn validate_machine_value(field: &str, value: &str) -> Result<(), ValueRejected> {
    let reject = |reason: String| ValueRejected {
        field: field.to_string(),
        reason,
    };
    let is_list = LIST_FIELD_PATHS.contains(&field);
    // Split with the same separator the renderer uses, so "N elements" means
    // the same thing here as it does in `set_card_field_value`.
    let elements: Vec<&str> = value
        .split(LIST_SEPARATOR)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if value.trim().is_empty() || (is_list && elements.is_empty()) {
        // The two cases are the same defect — an edit that leaves the field
        // with nothing in it while claiming to have said something about it —
        // and they are reported together on purpose: a caller that has to fix
        // two different-looking errors for one mistake will fix one of them.
        return Err(reject(
            "值为空：空值不是一个可用的写法 (the value is empty; an empty value is not a \
             usable edit)"
                .to_string(),
        ));
    }
    if value.chars().count() > MACHINE_MAX_VALUE_CHARS {
        return Err(reject(format!(
            "值超过 {MACHINE_MAX_VALUE_CHARS} 字符上限，超出部分会在每一轮对话里被重复计费 \
             (the value exceeds the {MACHINE_MAX_VALUE_CHARS}-character cap, and the excess \
             is re-paid on every turn)"
        )));
    }
    // A scalar field has no separator and therefore one element, which passes
    // the cap without needing a separate branch.
    if elements.len() > MACHINE_MAX_LIST_ELEMENTS {
        return Err(reject(format!(
            "列表有 {} 个元素，超过 {MACHINE_MAX_LIST_ELEMENTS} 个的上限；\
             这么多条不是性格，是占满上下文的文字 \
             (the list has {} elements, over the cap of {MACHINE_MAX_LIST_ELEMENTS})",
            elements.len(),
            elements.len()
        )));
    }
    Ok(())
}

/// A claim that one field of one character should read differently.
///
/// Deliberately *not* the phase-7 candidate type. That one is what a model
/// emits and what validation rules on; this one is what the application layer
/// accepts, and it names the character as a typed [`CharacterId`] and pins the
/// baseline it was computed against. Converting between them is one function
/// with one refusal, rather than a shared struct that would let an unvalidated
/// proposal arrive at the application wearing an application's clothes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChangeClaim {
    /// Whose long-term model this changes.
    pub character: CharacterId,
    /// The field path.
    pub field: String,
    /// The value the card is asserted to hold now.
    pub before: String,
    /// The value it should hold instead.
    pub after: String,
    /// Why, in the proposer's own words.
    pub reason: String,
    /// Turn ids from the interval the claim rests on.
    pub source_turn_ids: Vec<String>,
    /// The card version the claim was checked against.
    pub base_card_version: String,
    /// Who is asking. Not defaulted: a claim whose source was not stated has
    /// not said who wants the change, and guessing on its behalf is how a
    /// person ends up silently governed by the machine's rules.
    pub source: ClaimSource,
}

impl FieldChangeClaim {
    /// Whether the claim carries the evidence it is supposed to.
    ///
    /// Both halves, not the first one that fails: a claim with no reason *and*
    /// no turns is one defect to fix, and reporting only the first would make
    /// somebody fix the reason, re-run, and be refused again for the turns.
    #[must_use]
    pub fn missing_evidence(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.reason.trim().is_empty() {
            missing.push("reason");
        }
        if self.source_turn_ids.is_empty() {
            missing.push("source turn id");
        }
        missing
    }
}
