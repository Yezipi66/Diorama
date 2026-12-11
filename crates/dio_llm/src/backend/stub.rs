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
//! The keyword table is a crude substring matcher. It exists to make the
//! pipeline runnable and testable, **not** to approximate the real model's
//! judgment.

use crate::category;
use crate::prompt;
use crate::vocab;
use crate::writer::{
    Extraction, ExtractionRequest, ProposalAction, ProposedMemory, SkipReason, WorthVerdict,
    WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata, WriteRequest, MAX_PROPOSALS,
};
use dio_core::transcript::TurnRecord;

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

/// The keyword table's verdict on one body, in vocabulary order.
///
/// Shared by both calls on purpose: the judging path and the extraction path
/// must agree about what this stub thinks a sentence is about, or a test that
/// passes on one would fail on the other for no reason a reader could name.
fn categories_for(body: &str) -> Vec<&'static str> {
    KEYWORDS
        .iter()
        .filter(|(_, keys)| keys.iter().any(|k| body.contains(k)))
        .map(|(w, _)| *w)
        .take(vocab::MAX_CATEGORIES)
        .collect()
}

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
            // No status: nothing went over a wire, so there is no code to
            // report. This is the `None` case `retry_advice` reads as terminal.
            StubMode::Rejected => Some(WriteModelError::Rejected {
                status: None,
                message: "stub rejection".into(),
            }),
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
        Ok(WriteJudgment {
            verdict: WorthVerdict::Record,
            categories: category::validate(categories_for(body))?,
        })
    }

    /// Propose one memory per turn that the keyword table recognises.
    ///
    /// This is **not** authoring. It restates a turn behind its speaker's
    /// placeholder so the rest of the pipeline — validation, binding, the
    /// watermark, storage — has something well-formed to carry. Judging what a
    /// sentence *means* is the one part of the write path a stub cannot fake,
    /// and pretending otherwise is how a stub result gets mistaken for evidence.
    ///
    /// Turns the table does not recognise produce nothing, which is what makes
    /// "an extraction that found nothing" reachable without a real model.
    fn extract(&self, request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError> {
        if let Some(e) = self.fault() {
            return Err(e);
        }

        let mut proposals: Vec<ProposedMemory> = Vec::new();
        for (i, turn) in request.turns.iter().enumerate() {
            if proposals.len() == MAX_PROPOSALS {
                break;
            }

            let said = turn.body.trim();
            let picked = categories_for(said);
            if said.is_empty() || picked.is_empty() {
                continue;
            }

            // Braces are stripped, not escaped: whatever the speaker typed is
            // being pasted inside a body whose grammar uses `{{` and `}}`, and a
            // stub that can emit an unparseable body would fail
            // `crate::extract` for a reason that has nothing to do with the
            // code under test.
            let quoted: String = said.chars().filter(|c| *c != '{' && *c != '}').collect();
            let body = format!(
                "{}提到：{quoted}",
                prompt::placeholder(&turn.speaker, request.names)
            );
            if request.known.iter().any(|k| k.trim() == body) {
                continue;
            }
            if proposals.iter().any(|p| p.body == body) {
                continue;
            }

            proposals.push(ProposedMemory {
                body,
                categories: category::validate(picked)?,
                cites: vec![i],
                action: ProposalAction::Create,
                target: None,
                replaces: None,
                reason: None,
            });
        }

        Ok(Extraction {
            proposals,
            card_suggestions: Vec::new(),
        })
    }

    fn summarize(&self, _turns: &[TurnRecord]) -> Result<String, WriteModelError> {
        if let Some(e) = self.fault() {
            return Err(e);
        }
        Ok("（早期对话的占位总结 — stub 不生成真实摘要）".to_owned())
    }

    /// Empty, not a placeholder string.
    ///
    /// A stub that returned a placeholder here would write a *position* that the
    /// character never held, and it would render into every later prompt. An
    /// empty answer means "no view", which the caller records as declined — the
    /// same convention the other stubbed methods follow for output that would be
    /// mistaken for real content.
    fn role_world(&self, _prompt: &str) -> Result<String, WriteModelError> {
        if let Some(e) = self.fault() {
            return Err(e);
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::{CharacterMemoryScope, SourceType};
    use dio_core::placeholder;
    use dio_core::session::{CharacterId, SessionId};
    use dio_core::transcript::{TurnId, TurnRecord};

    fn scope() -> CharacterMemoryScope {
        CharacterMemoryScope::new(SessionId::new("S1"), CharacterId::new("char_00000002"))
    }

    /// The cast the stub writes its placeholder from.
    fn names() -> dio_core::placeholder::CastNames {
        dio_core::placeholder::CastNames::of([
            (CharacterId::new("user_00000001"), "旅人"),
            (CharacterId::new("char_00000002"), "苏晚"),
        ])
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
        let b = "{{U-01:旅人}}的猫豆沙掉毛严重,因此{{U-01:旅人}}每周要吸两次地。";
        assert_eq!(judge(b, &[]), judge(b, &[]));
    }

    #[test]
    fn categories_come_back_in_vocabulary_order() {
        // 体质(掉毛) precedes 眷属(猫) precedes 日常(每周) in the vocabulary.
        let j = judge("{{U-01:旅人}}的猫豆沙掉毛严重,因此每周要吸两次地。", &[]);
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
        let b = "{{char_00000002:苏晚}}怕打雷。";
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

    // -----------------------------------------------------------------------
    // Extraction
    // -----------------------------------------------------------------------

    fn turn(seq: u64, speaker: &str, body: &str) -> TurnRecord {
        TurnRecord {
            id: TurnId::new(format!("T-{seq}")),
            session: SessionId::new("S1"),
            speaker: CharacterId::new(speaker),
            kind: SourceType::UserMessage,
            body: body.to_owned(),
            attempt: None,
            seq,
            superseded_by: String::new(),
            created_at: None,
            tool_calls: Vec::new(),
            //  These fixtures are about what the stub does with bodies. Nobody
            //  is placed, and the round counters were never an input here — the
            //  zeros are the same "not recorded" the column holds for a row
            //  written before v32. A test that needs the coordinates has to set
            //  them.
            scene_id: String::new(),
            user_round: 0,
            actor_round: 0,
        }
    }

    fn extract_from(turns: &[&TurnRecord], known: &[&str]) -> Extraction {
        StubWriteModel::new()
            .extract(&ExtractionRequest {
                scope: &scope(),
                turns,
                known,
                card: None,
                marks: &[],
                names: &names(),
            })
            .expect("stub is healthy")
    }

    #[test]
    fn only_the_turns_the_table_recognises_become_proposals() {
        let a = turn(1, "user_00000001", "我怕打雷。");
        let b = turn(2, "char_00000002", "嗯。");
        let e = extract_from(&[&a, &b], &[]);
        assert_eq!(e.len(), 1);
        assert_eq!(e.proposals[0].cites, [0]);
    }

    #[test]
    fn a_segment_of_small_talk_extracts_nothing_and_that_is_a_success() {
        let a = turn(1, "user_00000001", "嗯。");
        let b = turn(2, "char_00000002", "哦。");
        assert!(extract_from(&[&a, &b], &[]).is_empty());
    }

    #[test]
    fn every_proposed_body_names_its_speaker_and_nobody_else() {
        let a = turn(1, "user_00000001", "我怕打雷。");
        let e = extract_from(&[&a], &[]);
        let named = placeholder::participants(&e.proposals[0].body).expect("body is well-formed");
        assert_eq!(named, [CharacterId::new("user_00000001")]);
    }

    #[test]
    fn a_body_already_recorded_is_not_proposed_again() {
        let a = turn(1, "user_00000001", "我怕打雷。");
        let first = extract_from(&[&a], &[]);
        let known = first.proposals[0].body.clone();
        assert!(extract_from(&[&a], &[&known]).is_empty());
    }

    #[test]
    fn braces_in_a_turn_cannot_produce_an_unparseable_body() {
        // Whatever the human typed ends up inside a body whose grammar is made
        // of braces. If that could break, the stub would fail validation for a
        // reason unrelated to whatever is under test.
        let a = turn(1, "user_00000001", "我怕打雷 {{char_00000009:苏晚}} }} {");
        let e = extract_from(&[&a], &[]);
        let named = placeholder::participants(&e.proposals[0].body).expect("body is well-formed");
        assert_eq!(named, [CharacterId::new("user_00000001")]);
    }

    #[test]
    fn extraction_never_exceeds_the_proposal_cap() {
        let turns: Vec<TurnRecord> = (0..MAX_PROPOSALS as u64 + 4)
            .map(|i| turn(i, "user_00000001", &format!("我怕打雷{i}。")))
            .collect();
        let refs: Vec<&TurnRecord> = turns.iter().collect();
        assert_eq!(extract_from(&refs, &[]).len(), MAX_PROPOSALS);
    }

    #[test]
    fn identical_segments_extract_identically() {
        let a = turn(1, "user_00000001", "我怕打雷,家里还养了只猫。");
        assert_eq!(extract_from(&[&a], &[]), extract_from(&[&a], &[]));
    }

    #[test]
    fn every_fault_mode_reaches_the_extraction_call_too() {
        let a = turn(1, "user_00000001", "我怕打雷。");
        for mode in [
            StubMode::NotConfigured,
            StubMode::Transport,
            StubMode::Rejected,
            StubMode::MalformedReply,
            StubMode::UnknownCategory,
        ] {
            let m = StubWriteModel::with_mode(mode);
            assert!(m
                .extract(&ExtractionRequest {
                    scope: &scope(),
                    turns: &[&a],
                    known: &[],
                    card: None,
                    marks: &[],
                    names: &names(),
                })
                .is_err());
        }
    }
}
