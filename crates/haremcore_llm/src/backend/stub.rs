//! Deterministic **stub** write model.
//!
//! A test double for structural verification of the whole write path — gate
//! producer, category validation, storage round-trip, anchor assembly, vector
//! invalidation — **without** a network, an API key, or an async runtime. It is
//! **never** a quality claim: its provider is `"stub"`, and no evaluation may
//! treat a stub judgment as real-model evidence.
//!
//! This mirrors `StubEmbeddingBackend` exactly, and for the same reason: the
//! default build must stay offline and `cargo test` must pass with no egress.
//!
//! ## Determinism
//!
//! Categories come from a fixed keyword table scanned in **vocabulary order**,
//! with no hashing and no map iteration. Identical input always yields identical
//! output, independent of call order.
//!
//! ⚠ The keyword table is a crude substring matcher. It exists to make the
//! pipeline runnable and testable, **not** to approximate the real model's
//! judgment.

use crate::category;
use crate::vocab;
use crate::writer::{
    SkipReason, WorthVerdict, WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata,
    WriteRequest,
};

/// Deterministic fault injection, mirroring `StubMode` on the embedding side so
/// the caller's degradation handling can be exercised without a real provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StubMode {
    /// Normal deterministic judgments.
    Healthy,
    /// Simulate a missing endpoint/credential.
    NotConfigured,
    /// Simulate a transport failure.
    Transport,
    /// Simulate a provider-side rejection.
    Rejected,
    /// Simulate an unparseable reply.
    MalformedReply,
    /// Simulate a reply naming a word outside the closed vocabulary — the exact
    /// drift the closed vocabulary exists to catch.
    UnknownCategory,
}

/// `(vocabulary word, substrings that imply it)`, scanned in vocabulary order.
const KEYWORDS: &[(&str, &[&str])] = &[
    (
        "身份",
        &["职业", "上班", "工作", "店", "老师", "学生", "骑士", "佣兵"],
    ),
    (
        "亲缘",
        &["父", "母", "爸", "妈", "哥", "姐", "弟", "妹", "家人"],
    ),
    (
        "关系",
        &["认识", "相识", "朋友", "同事", "第一次聊天", "结识"],
    ),
    ("相处", &["安慰", "劝", "想开点", "别催", "沟通", "对待"]),
    (
        "体质",
        &["过敏", "生病", "受伤", "失眠", "怕冷", "晕", "体质", "掉毛"],
    ),
    ("情绪", &["难过", "开心", "焦虑", "心情", "生气"]),
    ("恐惧", &["怕", "害怕", "恐惧", "打雷"]),
    ("技艺", &["会做", "拿手", "擅长", "手艺", "做饭", "厨"]),
    ("学识", &["考", "学", "研究", "读书", "修习"]),
    ("喜好", &["喜欢", "爱吃", "最爱", "偏爱", "口味"]),
    ("禁忌", &["忌口", "不能吃", "过敏源", "绝对不", "禁止"]),
    ("雷区", &["讨厌", "反感", "不喜欢别人", "受不了"]),
    ("财物", &["钱", "时薪", "收入", "工资", "装备", "买"]),
    ("居所", &["住", "家里", "房", "通勤", "附近"]),
    ("眷属", &["猫", "狗", "宠物", "坐骑", "随从"]),
    ("经历", &["曾经", "以前", "小时候", "去过", "经历"]),
    ("目标", &["打算", "计划", "想要", "志向", "决定"]),
    ("纪念", &["生日", "纪念日", "周年"]),
    (
        "日常",
        &["每天", "每周", "习惯", "作息", "例行", "吸两次地"],
    ),
];

/// A deterministic stub [`WriteModel`].
#[derive(Debug, Clone)]
pub struct StubWriteModel {
    metadata: WriteModelMetadata,
    mode: StubMode,
}

impl StubWriteModel {
    /// A healthy stub.
    pub fn new() -> Self {
        Self::with_mode(StubMode::Healthy)
    }

    /// A stub in the given fault mode.
    pub fn with_mode(mode: StubMode) -> Self {
        Self {
            metadata: WriteModelMetadata {
                provider: "stub".to_owned(),
                model: "deterministic-keyword".to_owned(),
                prompt_version: crate::prompt::PROMPT_VERSION,
                vocab_version: vocab::VOCAB_VERSION,
            },
            mode,
        }
    }

    fn fault(&self) -> Option<WriteModelError> {
        match self.mode {
            StubMode::Healthy => None,
            StubMode::NotConfigured => Some(WriteModelError::NotConfigured),
            StubMode::Transport => Some(WriteModelError::Transport("stub transport".into())),
            StubMode::Rejected => Some(WriteModelError::Rejected("stub rejection".into())),
            StubMode::MalformedReply => {
                Some(WriteModelError::MalformedReply("stub malformed".into()))
            }
            StubMode::UnknownCategory => Some(WriteModelError::UnknownCategory("宠物".into())),
        }
    }
}

impl Default for StubWriteModel {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteModel for StubWriteModel {
    fn metadata(&self) -> &WriteModelMetadata {
        &self.metadata
    }

    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        if let Some(e) = self.fault() {
            return Err(e);
        }

        let body = request.body.trim();
        if body.is_empty() {
            return Ok(WriteJudgment::skip(SkipReason::NoDurableFact));
        }
        if request.known.iter().any(|k| k.trim() == body) {
            return Ok(WriteJudgment::skip(SkipReason::AlreadyKnown));
        }

        // Vocabulary order + `take(MAX)` means the result is a deterministic
        // function of the body alone.
        let picked: Vec<&str> = KEYWORDS
            .iter()
            .filter(|(_, keys)| keys.iter().any(|k| body.contains(k)))
            .map(|(w, _)| *w)
            .take(vocab::MAX_CATEGORIES)
            .collect();

        Ok(WriteJudgment {
            verdict: WorthVerdict::Record,
            categories: category::validate(picked)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haremcore_core::memory::CharacterMemoryScope;
    use haremcore_core::session::{CharacterId, SessionId};

    fn scope() -> CharacterMemoryScope {
        CharacterMemoryScope::new(SessionId::new("S1"), CharacterId::new("CH-SUWAN"))
    }

    fn judge(body: &str, known: &[&str]) -> WriteJudgment {
        StubWriteModel::new()
            .judge(&WriteRequest {
                scope: &scope(),
                body,
                known,
            })
            .expect("stub is healthy")
    }

    #[test]
    fn every_keyword_maps_to_a_real_vocabulary_word() {
        for (w, _) in KEYWORDS {
            assert!(vocab::is_known(w), "stub keyword table drifted: {w}");
        }
    }

    #[test]
    fn identical_input_yields_identical_output() {
        let b = "{{user:U-01}}的猫豆沙掉毛严重,因此{{user:U-01}}每周要吸两次地。";
        assert_eq!(judge(b, &[]), judge(b, &[]));
    }

    #[test]
    fn categories_come_back_in_vocabulary_order() {
        // 体质(掉毛) precedes 眷属(猫) precedes 日常(每周) in the vocabulary.
        let j = judge("{{user:U-01}}的猫豆沙掉毛严重,因此每周要吸两次地。", &[]);
        assert_eq!(j.categories.as_slice(), ["体质", "眷属", "日常"]);
    }

    #[test]
    fn never_exceeds_the_cap() {
        let j = judge("怕打雷 喜欢 每天 猫 钱 住 生日 考 做饭 父母 认识 安慰", &[]);
        assert!(j.categories.len() <= vocab::MAX_CATEGORIES);
    }

    #[test]
    fn unmatched_body_records_with_zero_categories() {
        // The important negative case: no keyword hit must NOT invent a
        // category, because a wrong category is worse than none.
        let j = judge("嗯。", &[]);
        assert!(j.is_record());
        assert!(j.categories.is_empty());
    }

    #[test]
    fn duplicate_body_is_skipped_as_already_known() {
        let b = "{{char:CH-SUWAN}}怕打雷。";
        assert_eq!(
            judge(b, &[b]).verdict,
            WorthVerdict::Skip(SkipReason::AlreadyKnown)
        );
    }

    #[test]
    fn every_fault_mode_is_an_error_not_a_panic() {
        for mode in [
            StubMode::NotConfigured,
            StubMode::Transport,
            StubMode::Rejected,
            StubMode::MalformedReply,
            StubMode::UnknownCategory,
        ] {
            let m = StubWriteModel::with_mode(mode);
            assert!(m
                .judge(&WriteRequest {
                    scope: &scope(),
                    body: "x",
                    known: &[]
                })
                .is_err());
        }
    }
}
