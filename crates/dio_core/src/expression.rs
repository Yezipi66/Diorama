//! Standard Character Expressions labels and card-owned image references.
//!
//! Runtime `emotional_state` remains free text. This module only parses its
//! optional `label: supplement` / `label：supplement` prefix when selecting an
//! image; it never rewrites the stored state. Unknown, blank, and unparseable
//! text selects [`StandardExpression::Neutral`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The 28 labels used by Character Expressions, in their canonical order.
pub const STANDARD_EXPRESSION_LABELS: [&str; 28] = [
    "admiration",
    "amusement",
    "anger",
    "annoyance",
    "approval",
    "caring",
    "confusion",
    "curiosity",
    "desire",
    "disappointment",
    "disapproval",
    "disgust",
    "embarrassment",
    "excitement",
    "fear",
    "gratitude",
    "grief",
    "joy",
    "love",
    "nervousness",
    "neutral",
    "optimism",
    "pride",
    "realization",
    "relief",
    "remorse",
    "sadness",
    "surprise",
];

/// A standard expression label, used for presentation and image lookup only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StandardExpression {
    Admiration,
    Amusement,
    Anger,
    Annoyance,
    Approval,
    Caring,
    Confusion,
    Curiosity,
    Desire,
    Disappointment,
    Disapproval,
    Disgust,
    Embarrassment,
    Excitement,
    Fear,
    Gratitude,
    Grief,
    Joy,
    Love,
    Nervousness,
    Neutral,
    Optimism,
    Pride,
    Realization,
    Relief,
    Remorse,
    Sadness,
    Surprise,
}

impl StandardExpression {
    /// Every standard expression, in the same order as
    /// [`STANDARD_EXPRESSION_LABELS`].
    pub const ALL: [Self; 28] = [
        Self::Admiration,
        Self::Amusement,
        Self::Anger,
        Self::Annoyance,
        Self::Approval,
        Self::Caring,
        Self::Confusion,
        Self::Curiosity,
        Self::Desire,
        Self::Disappointment,
        Self::Disapproval,
        Self::Disgust,
        Self::Embarrassment,
        Self::Excitement,
        Self::Fear,
        Self::Gratitude,
        Self::Grief,
        Self::Joy,
        Self::Love,
        Self::Nervousness,
        Self::Neutral,
        Self::Optimism,
        Self::Pride,
        Self::Realization,
        Self::Relief,
        Self::Remorse,
        Self::Sadness,
        Self::Surprise,
    ];

    /// The canonical English label and image-map key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admiration => "admiration",
            Self::Amusement => "amusement",
            Self::Anger => "anger",
            Self::Annoyance => "annoyance",
            Self::Approval => "approval",
            Self::Caring => "caring",
            Self::Confusion => "confusion",
            Self::Curiosity => "curiosity",
            Self::Desire => "desire",
            Self::Disappointment => "disappointment",
            Self::Disapproval => "disapproval",
            Self::Disgust => "disgust",
            Self::Embarrassment => "embarrassment",
            Self::Excitement => "excitement",
            Self::Fear => "fear",
            Self::Gratitude => "gratitude",
            Self::Grief => "grief",
            Self::Joy => "joy",
            Self::Love => "love",
            Self::Nervousness => "nervousness",
            Self::Neutral => "neutral",
            Self::Optimism => "optimism",
            Self::Pride => "pride",
            Self::Realization => "realization",
            Self::Relief => "relief",
            Self::Remorse => "remorse",
            Self::Sadness => "sadness",
            Self::Surprise => "surprise",
        }
    }

    /// The Chinese name shown by user interfaces.
    #[must_use]
    pub const fn chinese_name(self) -> &'static str {
        match self {
            Self::Admiration => "钦佩",
            Self::Amusement => "逗乐",
            Self::Anger => "愤怒",
            Self::Annoyance => "不悦",
            Self::Approval => "赞同",
            Self::Caring => "关怀",
            Self::Confusion => "困惑",
            Self::Curiosity => "好奇",
            Self::Desire => "渴望",
            Self::Disappointment => "失望",
            Self::Disapproval => "不赞同",
            Self::Disgust => "厌恶",
            Self::Embarrassment => "尴尬",
            Self::Excitement => "兴奋",
            Self::Fear => "恐惧",
            Self::Gratitude => "感激",
            Self::Grief => "悲痛",
            Self::Joy => "喜悦",
            Self::Love => "爱意",
            Self::Nervousness => "紧张",
            Self::Neutral => "平静",
            Self::Optimism => "乐观",
            Self::Pride => "自豪",
            Self::Realization => "顿悟",
            Self::Relief => "释然",
            Self::Remorse => "懊悔",
            Self::Sadness => "悲伤",
            Self::Surprise => "惊讶",
        }
    }

    /// Parse one complete standard label, without a supplement.
    ///
    /// This strict per-label parser returns `None` for unknown text. Use
    /// [`parse_emotional_state`] for the total, neutral-fallback runtime rule.
    #[must_use]
    pub fn parse_label(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(expression) = Self::ALL
            .into_iter()
            .find(|expression| expression.as_str().eq_ignore_ascii_case(trimmed))
        {
            return Some(expression);
        }
        // #83：RisuAI / 社区卡的常见英文别名 —— 词形变体（-ed/-ing/名词化）
        // 加少量同义词。显式表而不是前缀匹配：`surprised` 收，`surprising`
        // 这类语义漂移的词不收；映射规则在测试里逐条可查。
        Self::from_alias(trimmed)
    }

    /// Community alias → canonical label. Kept closed: a name not in this
    /// table stays unparsed and the caller decides (import drops it, the
    /// manager modal lets the user assign it by hand).
    #[must_use]
    pub fn from_alias(raw: &str) -> Option<Self> {
        let alias = raw.trim().to_ascii_lowercase();
        if alias.is_empty() {
            return None;
        }
        let canonical = match alias.as_str() {
            "happy" | "laughing" | "laugh" => Self::Joy,
            "angry" | "mad" => Self::Anger,
            "annoyed" => Self::Annoyance,
            "sad" | "crying" | "cry" | "tears" => Self::Sadness,
            "surprised" | "shocked" | "shock" => Self::Surprise,
            "scared" | "frightened" | "afraid" => Self::Fear,
            "disgusted" => Self::Disgust,
            "embarrassed" => Self::Embarrassment,
            "excited" => Self::Excitement,
            "confused" => Self::Confusion,
            "curious" => Self::Curiosity,
            "loving" | "loved" | "in_love" => Self::Love,
            "worried" | "anxious" | "anxiety" => Self::Nervousness,
            "calm" => Self::Neutral,
            "proud" => Self::Pride,
            "grateful" | "thankful" => Self::Gratitude,
            "hopeful" => Self::Optimism,
            "relieved" => Self::Relief,
            "remorseful" | "guilty" => Self::Remorse,
            "nurturing" => Self::Caring,
            "approving" => Self::Approval,
            "disapproving" => Self::Disapproval,
            "disappointed" => Self::Disappointment,
            "desiring" => Self::Desire,
            "admiring" => Self::Admiration,
            "realizing" | "realising" => Self::Realization,
            "grieving" | "mourning" => Self::Grief,
            _ => return None,
        };
        Some(canonical)
    }

    /// Resolve the expression used for image selection from free-form state.
    #[must_use]
    pub fn from_emotional_state(emotional_state: &str) -> Self {
        parse_emotional_state(emotional_state)
    }
}

/// Parse `label`, `label: supplement`, or `label：supplement` for image use.
///
/// Only the text before the first ASCII or Chinese colon is considered. Any
/// unknown, blank, or otherwise unparseable value becomes `neutral`; the input
/// itself is not modified or normalized for storage.
#[must_use]
pub fn parse_emotional_state(emotional_state: &str) -> StandardExpression {
    let label = emotional_state
        .split([':', '：'])
        .next()
        .unwrap_or_default()
        .trim();
    StandardExpression::parse_label(label).unwrap_or(StandardExpression::Neutral)
}

/// Standard expression label → image reference stored on a character card.
///
/// A `BTreeMap` keeps card serialization deterministic. Keys not in
/// [`STANDARD_EXPRESSION_LABELS`] are preserved by serde but never selected.
pub type EmotionImageMap = BTreeMap<String, String>;

/// Resolve a parsed expression: its own image, then `neutral`, then `None`.
///
/// `None` deliberately leaves the final default-avatar fallback to the caller.
/// Blank references are treated as unconfigured.
#[must_use]
pub fn expression_image_ref<'a>(
    expression: StandardExpression,
    expression_refs: &'a EmotionImageMap,
) -> Option<&'a str> {
    fn configured<'a>(refs: &'a EmotionImageMap, label: &str) -> Option<&'a str> {
        refs.get(label)
            .map(String::as_str)
            .filter(|image_ref| !image_ref.trim().is_empty())
    }

    configured(expression_refs, expression.as_str())
        .or_else(|| configured(expression_refs, StandardExpression::Neutral.as_str()))
}

/// Parse free-form runtime state and resolve its card-owned image reference.
#[must_use]
pub fn emotional_state_image_ref<'a>(
    emotional_state: &str,
    expression_refs: &'a EmotionImageMap,
) -> Option<&'a str> {
    expression_image_ref(parse_emotional_state(emotional_state), expression_refs)
}
