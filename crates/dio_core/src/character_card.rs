//! Character Card authoring asset schema — B2.
//!
//! # Highest boundary (do not violate)
//!
//! [`CharacterCard`] is an **authoring-time asset**. It is NOT a runtime input.
//! [`crate::scope::CharacterScope`] is the **runtime input projection view**.
//! A `CharacterCard` is only *one source* of a `CharacterScope`, never the whole
//! of it, and never a replacement for `RuntimeInput`.
//!
//! Consequently, this module deliberately does **not**:
//! - carry [`crate::axes::Annotated`] on any asset type (priority /
//!   compressibility are runtime rendering metadata, attached only *after*
//!   `CharacterCard -> CharacterScope` projection — which is B3, not B2);
//! - implement `CharacterCard -> CharacterScope` projection;
//! - implement cold-start `is_cold_start` / include / omit decisions;
//! - evaluate `adaptive_interface` runtime state (real values live off-card);
//! - carry any long-term Memory / runtime state (a card is not a memory
//!   container).
//!
//! Suggested default projection axes (documentation only, NOT executed here):
//! - `card.core -> CharacterScope.character_core -> HeadP2 / Low`
//! - `cold_start if included -> Middle / Compressible or Summarizable`
//!
//! B2 is **types + serde only**: schema normalization is tested, runtime
//! behavior is not.

use serde::{Deserialize, Serialize};

use crate::expression::EmotionImageMap;
use crate::session::ids::CharacterId;

/// The `schema_version` a newly written card declares.
///
/// Named here, next to the schema it describes, rather than spelled at each
/// writer: a card whose version string disagrees with the shape it was actually
/// written in is worse than a card with no version at all, because the
/// disagreement is invisible until something tries to migrate it.
///
/// The number behind it lives in [`crate::card_schema`], which is what reads and
/// migrates it. Raising this constant to `v2` means adding one step there and
/// nothing here — this is the label a writer stamps, not the ladder.
pub const CARD_SCHEMA_VERSION: &str = "v2";

/// A Character Card authoring asset.
///
/// Top-level shape is fixed at four sections plus self-describing metadata
/// (`schema_version`, `character_id`). `schema_version` lets the asset format
/// describe its own version so future schema evolution is less painful; B2 does
/// NOT implement schema migration.
///
/// A card is not a memory container: there are deliberately no
/// `long_term_memory` / `relationship_memory` / `scene_memory` / `history` /
/// `conversation_log` / `runtime_memory` / runtime `character_state` fields.
///
/// NOTE: only `PartialEq` (not `Eq`) is derived, because [`ExpiryPolicy`]'s
/// structured `Custom.params` may hold a `serde_json::Value`, which is not `Eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterCard {
    /// Self-describing schema version. MVP is `"v0"`. NOT a migration engine.
    pub schema_version: String,
    /// Stable unique character identity key. Top-level metadata — never hidden
    /// inside [`Extensions`]. Aligns with MEMORY_SCOPE_SPEC_v3 per-character
    /// isolation: card, scope, and (future) character memory share this key.
    ///
    /// Typed rather than `String` so that **parsing a card is the gate**: a
    /// card carrying a malformed or foreign-spelled id fails to deserialize
    /// instead of being admitted and discovered later. A card is the main road
    /// by which an id reaches this system from outside, and the previous
    /// `String` let every one of them in unchecked.
    #[serde(default)]
    pub character_id: CharacterId,
    /// Immutable core identity (§3.1).
    pub core: CharacterCore,
    /// Authoring-time initialization material (§3.2). Optional: a card may have
    /// no cold start at all. But if the section is present, it MUST declare an
    /// [`ExpiryPolicy`] (that field is required, not optional) so cold start can
    /// never silently degrade into a permanent pseudo-memory.
    #[serde(default)]
    pub cold_start: Option<ColdStart>,
    /// Declarations + defaults for mutable fields (§3.3). Declares only; the real
    /// runtime values live off-card.
    #[serde(default)]
    pub adaptive_interface: AdaptiveInterface,
    /// References / declarations for future systems (§3.4). References only —
    /// never inlined heavy assets.
    #[serde(default)]
    pub extensions: Extensions,
}

/// Immutable core identity.
///
/// NOTE: these are **MVP schema v0** fields, not a permanent frozen field set.
/// Field names and sub-structure may still evolve in later schema versions
/// (`schema_version` exists precisely to track that). Core must never carry
/// runtime-mutable data or cold-start material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterCore {
    pub name: String,
    pub species: String,
    pub core_identity: String,
    #[serde(default)]
    pub core_personality: Vec<String>,
    #[serde(default)]
    pub core_principles: Vec<String>,
    #[serde(default)]
    pub role_anchors: Vec<String>,
    /// Long-term goal tendencies — v1 and later. Empty on a card written
    /// earlier, which is the default and not a loss: see
    /// [`CardMigrationStep::V0ToV1`](crate::card_schema::CardMigrationStep::V0ToV1).
    ///
    /// `#[serde(default)]` is what makes an old card loadable at all. A field
    /// added without it turns every card written before it into a parse error,
    /// and the error names a line and column in a file that is perfectly valid.
    #[serde(default)]
    pub long_term_goals: Vec<String>,
    /// Grammatical gender, for the rare places the system itself has to
    /// write about a character outside of dialogue.
    ///
    /// Declared rather than inferred. Inferring gender from a name or from
    /// prose gets it wrong for exactly the characters an author cared enough to
    /// write, and a wrong guess in a system-authored line is not recoverable by
    /// the model the way an in-fiction one is.
    ///
    /// Default is `Unspecified`, which renders neutral wording rather than
    /// picking one. An author who never fills this in gets `TA`, not a guess.
    #[serde(default)]
    pub gender: Gender,
    /// 公开身份：在场的人一眼就知道的头衔或职业（「店小二」「大理寺卿」）。
    ///
    /// 与 `core_identity` 分开，因为后者是角色的内里，可能藏着秘密；这一格
    /// 只放旁人都知道的事实，导演等只看公开事实的环节可以直接读。空 = 没填。
    #[serde(default)]
    pub public_title: String,
    /// 称呼：别人叫这个角色时会用的其他叫法（「魏卿」「钱老板」「二弟」）。
    /// 名字预筛按这些叫法认人，所以只放确实指向本角色的叫法。
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// Grammatical gender of a character.
///
/// Not identity, and not a claim about the author. It exists because
/// Chinese third-person pronouns are grammatically required and the system
/// writes at least one line about a character itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gender {
    /// No gender given. Renders neutral third-person wording.
    #[default]
    Unspecified,
    Female,
    Male,
    /// Rendered as `TA` rather than guessed. A card that states this is
    /// stating that no pronoun fits, which is different from not answering.
    Neutral,
}

impl Gender {
    /// The third-person subject pronoun to use when the system writes *about*
    /// this character rather than as them.
    ///
    /// Only for system-authored lines. Dialogue the character speaks may use
    /// whatever the character uses — that is their line, not ours.
    /// The wire form, matching the `lowercase` serde rename.
    ///
    /// Round-trips with [`Gender::parse`]. The card store addresses fields by
    /// string, so a value that came out of `card_field_value` has to go back
    /// into `set_card_field_value` unchanged — anything else makes the second
    /// edit of a field fail for a reason that has nothing to do with the edit.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Female => "female",
            Self::Male => "male",
            Self::Neutral => "neutral",
        }
    }

    /// Read a gender from its wire form, case-insensitively.
    ///
    /// `None` for anything unrecognised, and the caller is expected to refuse
    /// rather than default. The difference between "this character is neutral"
    /// and "nobody answered this question" is the whole reason the enum has
    /// four arms, so collapsing a typo into `Unspecified` would quietly pick
    /// the one answer that looks like an absence.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "unspecified" | "" => Some(Self::Unspecified),
            "female" => Some(Self::Female),
            "male" => Some(Self::Male),
            "neutral" => Some(Self::Neutral),
            _ => None,
        }
    }

    pub fn subject(self) -> &'static str {
        match self {
            Gender::Female => "她",
            Gender::Male => "他",
            Gender::Neutral | Gender::Unspecified => "TA",
        }
    }
}

/// Cold Start — authoring-time relationship/scene initialization material.
///
/// It is NOT memory, NOT recent context, NOT runtime state. Whether it is ever
/// rendered is a Runtime/Composer decision (B3); B2 only stores it.
///
/// Only `PartialEq` is derived (see [`CharacterCard`] / [`ExpiryPolicy`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColdStart {
    /// Whether cold start is enabled by default. `false` does NOT waive the
    /// requirement for an [`ExpiryPolicy`]; it only means "not enabled by
    /// default".
    pub enabled: bool,
    /// 你们开场时已经是什么关系。
    #[serde(default)]
    pub relationship_premise: Option<String>,
    /// 何时何地、怎么碰上的（v2 起吸收原 `initial_scene_hint`：
    /// 场景只是相遇情境的一部分，两个槽会让作者把同一句话写两遍）。
    #[serde(default)]
    pub first_meeting_context: Option<String>,
    /// 你以为我是谁、来做什么 —— 唯一能给定「错误信念」的槽。
    #[serde(default)]
    pub initial_user_assumption: Option<String>,
    /// Required whenever a cold-start section exists. Parsed but NOT evaluated in
    /// B2; the expiry mechanism prevents cold start from degrading into a
    /// permanent pseudo-memory.
    pub expiry_policy: ExpiryPolicy,
}

/// How/when cold start retires. Parsed but never evaluated in B2 (evaluation is
/// B3 / Runtime / Composer).
///
/// `#[non_exhaustive]` keeps future strategies open without weakening the type
/// into a bare string.
///
/// Only `PartialEq` is derived: downstream variants may hold values that are
/// `PartialEq` but not `Eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ExpiryPolicy {
    /// Retire after N conversation turns.
    AfterTurns(u32),
    /// Retire once the first relationship memory is formed.
    OnFirstRelationshipMemory,
    /// Retire only by explicit runtime/authoring action.
    Manual,
}

impl ExpiryPolicy {
    fn label(&self) -> String {
        match self {
            ExpiryPolicy::AfterTurns(n) => format!("AfterTurns({n})"),
            ExpiryPolicy::OnFirstRelationshipMemory => "OnFirstRelationshipMemory".to_string(),
            ExpiryPolicy::Manual => "Manual".to_string(),
        }
    }
}

/// Adaptive Interface — declares which fields are mutable, their default values,
/// and who owns the runtime state. It stores NO runtime truth.
///
/// Field names are chosen to read as `default`/`declaration`, never as current
/// runtime state: **defaults are authoring-time initial declarations, not
/// runtime state.**
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveInterface {
    /// Names of the fields declared mutable at runtime (declaration only).
    #[serde(default)]
    pub dynamic_field_declarations: Vec<String>,
    /// Authoring-time initial default for the relationship state (NOT the live
    /// value).
    #[serde(default)]
    pub default_relationship_state: Option<String>,
    /// Authoring-time initial default for the emotional state (NOT the live
    /// value).
    #[serde(default)]
    pub default_emotional_state: Option<String>,
    /// Declares where the runtime truth lives — always off-card.
    #[serde(default)]
    pub state_ownership: StateOwnership,
}

/// Where the runtime truth for adaptive fields is owned. There is deliberately
/// no `InCard` option: runtime truth must live off-card.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum StateOwnership {
    /// Generic off-card ownership. MVP default.
    #[default]
    External,
    /// Owned by the runtime state subsystem.
    ExternalRuntimeState,
    /// Owned by the memory subsystem.
    ExternalMemory,
    /// Owned by some external system.
    ExternalSystem,
    /// Named off-card owner (escape hatch).
    CustomExternal(String),
}

impl StateOwnership {
    fn label(&self) -> String {
        match self {
            StateOwnership::External => "External".to_string(),
            StateOwnership::ExternalRuntimeState => "ExternalRuntimeState".to_string(),
            StateOwnership::ExternalMemory => "ExternalMemory".to_string(),
            StateOwnership::ExternalSystem => "ExternalSystem".to_string(),
            StateOwnership::CustomExternal(s) => format!("CustomExternal({s})"),
        }
    }
}

/// Extensions — references/declarations for future systems only. Never inline
/// heavy asset bodies (images, audio, plugin implementations, large runtime
/// configuration).
///
/// 只 PartialEq：`portrait_crop` / `avatar_crop` 存 `serde_json::Value`（前端自由
/// 矩形/方形框的原样 JSON），`f64` 不是 Eq。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Extensions {
    /// Declarations / hook references for a future rule system.
    #[serde(default)]
    pub rule_hooks: Vec<String>,
    /// The untouched original upload, kept separate from the framed 立绘 so the
    /// crop can be re-done from source and the export carries the pristine bytes.
    ///
    /// `#[serde(default)]`: cards written before this field exist deserialize
    /// with `None` — they simply have no separate raw copy yet.
    #[serde(default)]
    pub raw_ref: Option<String>,
    /// Reference to a character profile image (a ref string, not the image).
    #[serde(default)]
    pub profile_image_ref: Option<String>,
    /// Reference to a cropped 1:1 avatar, when the author has framed one out of
    /// the portrait.
    ///
    /// Separate from [`Self::profile_image_ref`] because the two are authored
    /// separately: a card can carry a full-body portrait and no avatar, or a
    /// cropped avatar whose portrait was later deleted. Deriving one from the
    /// other would make that impossible to express, and would hand out a
    /// full-body picture wearing an avatar's name.
    #[serde(default)]
    pub avatar_ref: Option<String>,
    /// Reference to a TTS voice profile (a ref string, not the audio).
    #[serde(default)]
    pub tts_profile_ref: Option<String>,
    /// References to custom modules (declarations only, no runtime objects).
    #[serde(default)]
    pub custom_modules: Vec<String>,
    /// The crop box the author picked for the 立绘, normalized 0..1
    /// (`{x, y, w, h}`), stored verbatim from the crop editor.
    ///
    /// Optional: cards written before the crop was persisted simply have no
    /// box, and re-entering the crop editor falls back to the full image.
    /// Kept in the card (not a sidecar) so every revision in the chain
    /// snapshots it — 回滚即恢复取景。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_crop: Option<serde_json::Value>,
    /// The 1:1 crop box the author picked for the avatar, normalized 0..1
    /// (`{x, y, size}`), stored verbatim from the crop editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_crop: Option<serde_json::Value>,
    /// The untouched source card supplied by a generic importer.
    ///
    /// This is intentionally format-neutral JSON: imported card dialects are
    /// not part of the core schema, and retaining the original avoids losing
    /// fields that the normalized card does not model. Older cards have `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_source_card: Option<serde_json::Value>,
    /// Standard expression label → image reference. Empty on older cards.
    ///
    /// Only references are stored here; image bytes and rendering policy live
    /// outside the card. Lookup and neutral fallback are provided by
    /// [`crate::expression`].
    #[serde(default)]
    pub expression_refs: EmotionImageMap,
    /// #82 世界书随卡：导入提案批准时把源卡 `character_book.entries` 原样
    /// 存到卡目录旁的 `{id}_worldbook.json`，这里存文件名。转换成本地
    /// 设定集延迟到「导入本世界」那一刻 —— 批准只保存事实，不发明结构。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_book_ref: Option<String>,
}

fn presence(o: &Option<String>) -> &'static str {
    if o.is_some() {
        "present"
    } else {
        "absent"
    }
}

fn presence_v(o: &Option<serde_json::Value>) -> &'static str {
    if o.is_some() {
        "present"
    } else {
        "absent"
    }
}

impl CharacterCard {
    /// A deterministic, structural normalization of the card for golden tests.
    ///
    /// This is **schema normalization only** — it reports structure/presence in a
    /// fixed order. It is NOT a Composer rendering, NOT U-shape ordering, and NOT
    /// a projection into `CharacterScope`. No runtime behavior is exercised.
    #[must_use]
    #[allow(clippy::vec_init_then_push)] // structural line list; readability over vec! macro
    pub fn normalized_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.push(format!("schema_version: {}", self.schema_version));
        out.push(format!("character_id: {}", self.character_id));

        out.push(format!("core.name: {}", self.core.name));
        out.push(format!("core.species: {}", self.core.species));
        out.push(format!("core.core_identity: {}", self.core.core_identity));
        out.push(format!(
            "core.core_personality: {}",
            self.core.core_personality.len()
        ));
        out.push(format!(
            "core.core_principles: {}",
            self.core.core_principles.len()
        ));
        out.push(format!(
            "core.role_anchors: {}",
            self.core.role_anchors.len()
        ));
        out.push(format!(
            "core.long_term_goals: {}",
            self.core.long_term_goals.len()
        ));

        match &self.cold_start {
            Some(cs) => {
                out.push("cold_start.present: true".to_string());
                out.push(format!("cold_start.enabled: {}", cs.enabled));
                out.push(format!(
                    "cold_start.expiry_policy: {}",
                    cs.expiry_policy.label()
                ));
            }
            None => out.push("cold_start.present: false".to_string()),
        }

        let ai = &self.adaptive_interface;
        out.push(format!(
            "adaptive.dynamic_field_declarations: {}",
            ai.dynamic_field_declarations.len()
        ));
        out.push(format!(
            "adaptive.default_relationship_state: {}",
            presence(&ai.default_relationship_state)
        ));
        out.push(format!(
            "adaptive.default_emotional_state: {}",
            presence(&ai.default_emotional_state)
        ));
        out.push(format!(
            "adaptive.state_ownership: {}",
            ai.state_ownership.label()
        ));

        let ext = &self.extensions;
        out.push(format!("extensions.rule_hooks: {}", ext.rule_hooks.len()));
        out.push(format!("extensions.raw_ref: {}", presence(&ext.raw_ref)));
        out.push(format!(
            "extensions.profile_image_ref: {}",
            presence(&ext.profile_image_ref)
        ));
        out.push(format!(
            "extensions.avatar_ref: {}",
            presence(&ext.avatar_ref)
        ));
        out.push(format!(
            "extensions.portrait_crop: {}",
            presence_v(&ext.portrait_crop)
        ));
        out.push(format!(
            "extensions.avatar_crop: {}",
            presence_v(&ext.avatar_crop)
        ));
        out.push(format!(
            "extensions.tts_profile_ref: {}",
            presence(&ext.tts_profile_ref)
        ));
        out.push(format!(
            "extensions.custom_modules: {}",
            ext.custom_modules.len()
        ));

        out
    }
}
