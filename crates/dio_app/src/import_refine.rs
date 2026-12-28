//! #82 模型辅助的导入提案精修。
//!
//! 机械阶段（`char_interop`）从不发明文本：长 `description` 原样落进
//! `core_identity`，性格等结构化字段留空。这一模块是可选的第二步：把源卡
//! **自己的话**重新整理进本地字段，不发明内容，分段请求、逐段重试。
//!
//! 失败安全：精修失败时提案保持机械结果原样 —— `.pending/` 里的
//! `card.json` 只在全部段都成功后才被覆盖，调用方拿到的提案要么是精修后的，
//! 要么和精修前完全一致。

use dio_core::card_gen::{manifest, Importance};
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_llm::{ChatModel, ChatRequest};
use serde_json::{json, Value};
use std::path::Path;

use crate::card_pending::PendingStore;
use crate::char_interop::CharacterImportDto;

/// 单段输入的字符预算：超出按行边界切开，分多次请求。
const SEGMENT_CHAR_BUDGET: usize = 6_000;
/// 每段的总尝试次数（首试 + 重试）。
///
/// 实测（SenseNova 免费端点）：attempts 在 [1,1,1,1,1] 到 [3,3,1,1,1] 之间
/// 波动 —— 3 次上限偶发不够。5 次 + 指数退避（2/4/6/8s）在不稳定端点上
/// 明显更稳，最坏情况一条链多等约 20 秒，比整链失败让用户从头再来便宜。
const MAX_TRIES_PER_SEGMENT: usize = 5;
/// 分段上限：超过说明卡文本过长，直接报错而不是无限烧钱。
const MAX_SEGMENTS: usize = 12;
/// 与 Minor 档位无关的列表统一上限（源卡长短不一，截断保护校验器）。
const MAX_OTHER_LIST_ITEMS: usize = 8;

/// 每段系统提示：只整理主角自身、不发明；输出一个 JSON 对象。
///
/// 边界裁决（owner）：**角色卡只影响角色卡，不影响设定集**。所以这里没有
/// 「设定集」这个去处 —— 世界规则、场景机制、他人的行为模式一律**不提取**
/// （留在 `import_source_card` 原文里，数据不丢）。实测教训：不写这条边界，
/// 模型会把台词里的世界法则（「圣光会灼伤人类」）塞进主角的 core_principles，
/// 世界设定从此以主角信条的权重进入提示词。
const SYSTEM_PROMPT: &str = "你在把一张外部角色卡的原材料整理成本软件的角色卡字段。规则：\n\
1. 只整理**主角自己**：身份概述、主角的性格、主角奉行的准则、主角的定位与长期目标。\n\
只使用原材料里出现的信息，不编造、不扩写、不补写背景故事；保留原材料的语言。\n\
2. 这些内容**不要提取**（留在源卡里即可）：世界与场景的规则或机制（某地如何运作、\
某种力量对谁有害、某种存在有什么属性）、其他角色的性格与行为模式、只在开场那一幕\
成立的情境、状态栏模板与格式指令。
3. scenario 常用「你 / 你是幸存者之一」称呼**玩家**：那些句子描写的是玩家的处境，\
不是主角的身份 —— 不提取。主角的处境以原材料里对主角本人的陈述为准（如「他受伤了」\
「他的六翼折断了两翼」）。\n\
3. 列表每项是一个短语（不超过 24 字）；core_identity 是一段连贯的身份概述。\n\
4. 输出且只输出一个 JSON 对象，键为：core_identity（字符串）、core_personality（3-5 项）、\n\
core_principles（0-5 项）、role_anchors（1-2 项）、long_term_goals（0-8 项）。\n\
5. 某个键没有材料可填时给空字符串或空数组。不要输出解释，不要包代码围栏。";

/// 一段待精修的源文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSegment {
    /// 源卡字段名（提示与测试用）。
    pub section: &'static str,
    /// 0 = 这个字段的第一段。
    pub index: usize,
    /// 这一段的原文。
    pub text: String,
}

/// 精修产出的结构化字段（已合并、去重、截断）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RefinedFields {
    /// 一句话的核心身份。
    pub core_identity: String,
    /// 核心性格，一条一项。
    pub core_personality: Vec<String>,
    /// 行事原则。
    pub core_principles: Vec<String>,
    /// 角色定位锚点（1-2 项）。
    pub role_anchors: Vec<String>,
    /// 长期目标。
    pub long_term_goals: Vec<String>,
}

/// 按源卡字段切段：description → personality → scenario → mes_example。
/// 空字段跳过；单字段超预算按行边界切，一行本身超预算才硬切。
pub fn split_segments(dto: &CharacterImportDto) -> Vec<ImportSegment> {
    fn push_field(segments: &mut Vec<ImportSegment>, section: &'static str, text: &str) {
        let mut rest = text.trim();
        if rest.is_empty() {
            return;
        }
        let mut index = 0usize;
        while !rest.is_empty() {
            let chunk = take_chunk(rest, SEGMENT_CHAR_BUDGET);
            let consumed = chunk.len();
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                segments.push(ImportSegment {
                    section,
                    index,
                    text: trimmed.to_string(),
                });
                index += 1;
            }
            rest = &rest[consumed..];
        }
    }
    let mut segments = Vec::new();
    push_field(&mut segments, "设定描述", &dto.description);
    push_field(&mut segments, "性格", &dto.personality);
    push_field(&mut segments, "场景", &dto.scenario);
    push_field(&mut segments, "对话示例", &dto.mes_example);
    segments
}

/// 取前缀：最多 `budget` 个字符，尽量停在换行后（块以整行结尾）。
/// 返回（块文本，消耗的字节数）；保证消耗非零，循环必然前进。
fn take_chunk(text: &str, budget: usize) -> &str {
    let cut = match text.char_indices().nth(budget) {
        Some((byte, _)) => byte,
        None => text.len(),
    };
    let prefix = &text[..cut];
    let end = match prefix.rfind('\n') {
        Some(pos) if pos > 0 => pos + 1,
        _ => cut,
    };
    &text[..end]
}

/// 一次精修请求的输入。
fn build_input(segment: &ImportSegment, section_total: usize) -> RenderedInput {
    let position = format!(
        "字段：{}（第 {}/{} 段）",
        segment.section,
        segment.index + 1,
        section_total
    );
    RenderedInput {
        segments: vec![
            RenderedSegment {
                label: "import-refine.system".into(),
                text: SYSTEM_PROMPT.to_string(),
                speaker: None,
            },
            RenderedSegment {
                label: "import-refine.position".into(),
                text: position,
                speaker: None,
            },
            RenderedSegment {
                label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                text: segment.text.clone(),
                speaker: None,
            },
        ],
    }
}

/// 从模型输出里解析精修结果。容忍围栏与前后缀废话；数组里的非字符串项丢弃。
pub fn parse_refinement(raw: &str) -> Result<RefinedFields, String> {
    let text = raw.trim();
    let start = text.find('{').ok_or("输出里没有 JSON 对象")?;
    let end = text.rfind('}').ok_or("输出里没有 JSON 对象")?;
    if end < start {
        return Err("JSON 对象不完整".to_string());
    }
    let value: Value =
        serde_json::from_str(&text[start..=end]).map_err(|e| format!("JSON 解析失败：{e}"))?;
    let object = value.as_object().ok_or("顶层必须是 JSON 对象")?;
    let string_of = |key: &str| -> String {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let list_of = |key: &str| -> Vec<String> {
        object
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok(RefinedFields {
        core_identity: string_of("core_identity"),
        core_personality: dedup(list_of("core_personality")),
        core_principles: dedup(list_of("core_principles")),
        role_anchors: dedup(list_of("role_anchors")),
        long_term_goals: dedup(list_of("long_term_goals")),
    })
}

fn dedup(items: Vec<String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for item in items {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen
}

/// 截断到校验器接受的档位上限（导入提案按 Minor 处理）。
fn capped(fields: RefinedFields) -> RefinedFields {
    let m = manifest(Importance::Minor);
    let take = |items: Vec<String>, max: usize| items.into_iter().take(max).collect();
    RefinedFields {
        core_identity: fields.core_identity,
        core_personality: take(fields.core_personality, m.max_personality),
        core_principles: take(fields.core_principles, MAX_OTHER_LIST_ITEMS),
        role_anchors: take(fields.role_anchors, m.max_role_anchors),
        long_term_goals: take(fields.long_term_goals, MAX_OTHER_LIST_ITEMS),
    }
}

/// 合并各段产出：身份概述按段拼接，列表拼接后去重。
fn merge(parts: Vec<RefinedFields>) -> RefinedFields {
    let mut identity_parts: Vec<String> = Vec::new();
    let mut merged = RefinedFields::default();
    for part in parts {
        let identity = part.core_identity.trim().to_string();
        if !identity.is_empty() {
            identity_parts.push(identity);
        }
        merged.core_personality.extend(part.core_personality);
        merged.core_principles.extend(part.core_principles);
        merged.role_anchors.extend(part.role_anchors);
        merged.long_term_goals.extend(part.long_term_goals);
    }
    merged.core_identity = identity_parts.join("\n\n");
    merged.core_personality = dedup(merged.core_personality);
    merged.core_principles = dedup(merged.core_principles);
    merged.role_anchors = dedup(merged.role_anchors);
    merged.long_term_goals = dedup(merged.long_term_goals);
    merged
}

/// 逐段精修。每段最多尝试 [`MAX_TRIES_PER_SEGMENT`] 次；任何一段失败整体失败。
/// 返回（合并后的字段，每段实际尝试次数）。
pub fn refine(
    model: &dyn ChatModel,
    dto: &CharacterImportDto,
) -> Result<(RefinedFields, Vec<usize>), String> {
    let segments = split_segments(dto);
    if segments.is_empty() {
        return Err("源卡没有可精修的文本字段".to_string());
    }
    if segments.len() > MAX_SEGMENTS {
        return Err(format!(
            "卡文本过长（{} 段，上限 {} 段）：请直接使用机械结果",
            segments.len(),
            MAX_SEGMENTS
        ));
    }
    let mut attempts = Vec::with_capacity(segments.len());
    let mut parts: Vec<RefinedFields> = Vec::new();
    for segment in &segments {
        let section_total = segments
            .iter()
            .filter(|s| s.section == segment.section)
            .count();
        let mut last_error = String::new();
        let mut parsed = None;
        let mut tries = 0usize;
        while tries < MAX_TRIES_PER_SEGMENT {
            tries += 1;
            //  实测（SenseNova）连续段请求会触发限流：一次 5 段的导入里
            //  出现三组传输层重试，隔 75 秒重跑即全绿。重试前按次数退避，
            //  段间小停顿在循环外统一做。
            if tries > 1 {
                std::thread::sleep(std::time::Duration::from_secs(2 * (tries as u64 - 1)));
            }
            let input = build_input(segment, section_total);
            // 传输失败与解析失败同样重试：网络抖动不该直接判死精修。
            match model.reply(&ChatRequest::new(&input)) {
                Ok(reply) => match parse_refinement(&reply.text) {
                    Ok(fields) => {
                        parsed = Some(fields);
                        break;
                    }
                    Err(e) => last_error = format!("解析失败：{e}"),
                },
                Err(e) => last_error = format!("模型调用失败：{e}"),
            }
        }
        let Some(fields) = parsed else {
            return Err(format!(
                "第 {} 段（{}）连续 {} 次未得到合法 JSON：{}",
                segment.index + 1,
                segment.section,
                tries,
                last_error
            ));
        };
        attempts.push(tries);
        parts.push(fields);
        //  段间停顿：导入一张长卡就是一串连续请求，限流窗口打满后
        //  后面每一段都在重试里烧时间 —— 段间 1.5 秒换整链一次通过。
        if !parts.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(1_500));
        }
    }
    Ok((capped(merge(parts)), attempts))
}

/// 把精修结果写进提案卡：只覆盖有内容的字段，空字段保留机械结果。
pub fn apply_to_card(card: &mut Value, fields: &RefinedFields) {
    let Some(core) = card.get_mut("core").and_then(Value::as_object_mut) else {
        return;
    };
    let identity = fields.core_identity.trim();
    if !identity.is_empty() {
        core.insert("core_identity".to_string(), json!(identity));
    }
    for (key, items) in [
        ("core_personality", &fields.core_personality),
        ("core_principles", &fields.core_principles),
        ("role_anchors", &fields.role_anchors),
        ("long_term_goals", &fields.long_term_goals),
    ] {
        if !items.is_empty() {
            core.insert(key.to_string(), json!(items));
        }
    }
}

/// 纯逻辑精修入口（测试与 with_settings 包装共用）。
pub fn refine_import(
    model: &dyn ChatModel,
    cards_dir: impl AsRef<Path>,
    proposal_id: &str,
    user_name: &str,
) -> Result<(crate::card_gen::CardProposal, Vec<usize>), String> {
    let pending = PendingStore::new(cards_dir.as_ref());
    let mut proposal = pending.read(proposal_id).map_err(|e| e.to_string())?;
    if proposal.status == crate::card_gen::ProposalStatus::Draft {
        return Err("草稿没有卡体，无法精修".to_string());
    }
    let source = proposal
        .card
        .get("extensions")
        .and_then(|e| e.get("import_source_card"))
        .cloned()
        .ok_or_else(|| "该提案不是外部导入（没有 import_source_card）".to_string())?;
    let dto = crate::char_interop::dto_from_raw_json(&source, user_name)
        .map_err(|e| format!("无法从提案卡还原源卡字段：{e}"))?;
    let (fields, attempts) = refine(model, &dto)?;
    apply_to_card(&mut proposal.card, &fields);
    pending
        .rewrite_staged_card(&proposal)
        .map_err(|e| e.to_string())?;
    Ok((proposal, attempts))
}

/// 用盘上的卡模型精修一张已暂存的导入提案。
#[cfg(feature = "llm-http")]
pub fn refine_import_with_settings(
    settings: &crate::config::Settings,
    cards_dir: impl AsRef<Path>,
    proposal_id: &str,
    user_name: &str,
) -> Result<(crate::card_gen::CardProposal, Vec<usize>), String> {
    let hub = settings
        .build_hub()
        .map_err(|e| format!("无法构建模型 hub：{e}"))?;
    let model = hub
        .http_chat_model_with(
            &dio_llm::Role::card(),
            settings.card_thinking_policy(),
            Some(settings.card_sampling.request_options()),
        )
        .map_err(|e| match e {
            dio_llm::HubError::UnknownRole(_) => "卡模型未配置：请先在设置里配置卡通道".to_string(),
            other => format!("无法构建卡模型：{other}"),
        })?;
    // Metered 包着具体模型但没有 Deref：`&model` 直接凭 ChatModel 实现
    // 强转成 `&dyn ChatModel`，在 metered 与非 metered 两种 feature 组合下都成立。
    refine_import(&model, cards_dir, proposal_id, user_name)
}

/// 无 HTTP 通道的构建没有卡模型可精修：明确报错，机械结果照旧可用。
#[cfg(not(feature = "llm-http"))]
pub fn refine_import_with_settings(
    _settings: &crate::config::Settings,
    _cards_dir: impl AsRef<Path>,
    _proposal_id: &str,
    _user_name: &str,
) -> Result<(crate::card_gen::CardProposal, Vec<usize>), String> {
    Err("当前构建不含 HTTP 模型通道，无法精修".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::char_interop::CharacterImportDto;
    use dio_llm::{ChatModelError, ChatModelMetadata, ChatReply};
    use std::sync::Mutex;

    /// 脚本化的假模型：按次序吐回复；脚本耗尽后重复最后一条。
    struct ScriptedModel {
        metadata: ChatModelMetadata,
        replies: Mutex<Vec<String>>,
    }

    impl ScriptedModel {
        fn new(replies: Vec<String>) -> Self {
            Self {
                metadata: ChatModelMetadata {
                    provider: "scripted".into(),
                    model: "scripted".into(),
                },
                replies: Mutex::new(replies),
            }
        }
    }

    impl ChatModel for ScriptedModel {
        fn metadata(&self) -> &ChatModelMetadata {
            &self.metadata
        }
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            let mut queue = self.replies.lock().unwrap();
            let text = if queue.is_empty() {
                String::new()
            } else {
                queue.remove(0)
            };
            Ok(ChatReply::new(text))
        }
    }

    fn dto(description: &str, personality: &str) -> CharacterImportDto {
        CharacterImportDto {
            name: "苏晚".to_string(),
            aliases: vec![],
            description: description.to_string(),
            personality: personality.to_string(),
            scenario: String::new(),
            mes_example: String::new(),
            first_mes: String::new(),
            alternate_greetings: vec![],
            creator_notes: String::new(),
            raw_json: serde_json::json!({"name": "苏晚"}),
            main_image: None,
            emotion_assets: vec![],
            world_book_entries: vec![],
            companions: vec![],
        }
    }

    fn valid_json(identity: &str, personality: usize) -> String {
        serde_json::json!({
            "core_identity": identity,
            "core_personality": (0..personality).map(|i| format!("特质{i}")).collect::<Vec<_>>(),
            "core_principles": [],
            "role_anchors": ["倾听者"],
            "long_term_goals": [],
        })
        .to_string()
    }

    #[test]
    fn empty_fields_are_skipped_and_short_fields_stay_whole() {
        let segments = split_segments(&dto("一段设定。", ""));
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].section, "设定描述");
        assert_eq!(segments[0].index, 0);
    }

    #[test]
    fn long_fields_split_at_line_boundaries_within_budget() {
        // 每行 10 字符 × 1000 行 = 10000 字符，超过 6000 的段预算。
        let line = "零一二三四五六七八九\n";
        let text = line.repeat(1000);
        let segments = split_segments(&dto(&text, ""));
        assert!(segments.len() >= 2, "长字段必须分段");
        for segment in &segments {
            assert!(
                segment.text.chars().count() <= SEGMENT_CHAR_BUDGET,
                "每段不得超过预算"
            );
            assert!(segment.text.ends_with('九'), "切块应停在整行边界");
        }
    }

    #[test]
    fn parse_tolerates_fences_and_prose_but_rejects_garbage() {
        let fenced = format!("好的：\n```json\n{}\n```", valid_json("身份", 3));
        let fields = parse_refinement(&fenced).unwrap();
        assert_eq!(fields.core_identity, "身份");
        assert_eq!(fields.core_personality.len(), 3);
        assert!(parse_refinement("完全没有对象").is_err());
        assert!(parse_refinement("[]").is_err());
    }

    #[test]
    fn lists_are_deduped_and_capped_to_minor_limits() {
        let mut items: Vec<String> = (0..8).map(|i| format!("特质{i}")).collect();
        items.push("特质0".to_string()); // 重复项
        let raw = serde_json::json!({
            "core_identity": "身份",
            "core_personality": items,
            "role_anchors": ["a", "b", "c"],
        })
        .to_string();
        let fields = parse_refinement(&raw).unwrap();
        let (merged, attempts) = refine(&ScriptedModel::new(vec![raw]), &dto("设定", "")).unwrap();
        assert_eq!(attempts, vec![1]);
        assert_eq!(merged.core_personality.len(), 5, "Minor 档位性格上限 5");
        assert_eq!(merged.role_anchors.len(), 2, "Minor 档位锚点上限 2");
        assert_eq!(fields.core_identity, "身份");
    }

    #[test]
    fn a_segment_retries_then_succeeds_and_reports_attempts() {
        let garbage = "这不是 JSON";
        // 两段：设定描述前两次是垃圾、第三次成功；性格一次成功。
        let model = ScriptedModel::new(vec![
            garbage.into(),
            garbage.into(),
            valid_json("身份", 3),
            valid_json("身份补充", 2),
        ]);
        let (fields, attempts) = refine(&model, &dto("设定", "沉静")).unwrap();
        assert_eq!(attempts, vec![3, 1]);
        assert!(fields.core_identity.contains("身份"));
        assert_eq!(
            fields.core_personality.len(),
            3,
            "两段合并去重后取上限内条目"
        );
    }

    #[test]
    fn a_segment_that_never_parses_fails_the_whole_refinement() {
        let model = ScriptedModel::new(vec!["仍是垃圾".to_string(); 3]);
        let error = refine(&model, &dto("设定", "")).unwrap_err();
        assert!(error.contains("连续 5 次"), "报错要说明重试已用尽：{error}");
    }

    #[test]
    fn no_text_fields_at_all_is_a_clear_error() {
        let empty = dto("", "");
        assert!(refine(&ScriptedModel::new(vec![]), &empty).is_err());
    }

    #[test]
    fn merged_identities_join_with_blank_lines() {
        // 700 行 × 11 字符 = 7700 字符，去掉尾部换行后切成 3 段
        //（5994 + 1693 + 末行 10 字符）；每段各返回一份身份概述。
        let line = "零一二三四五六七八九\n".repeat(700);
        let model = ScriptedModel::new(vec![
            valid_json("第一段身份", 3),
            valid_json("第二段身份", 0),
            valid_json("末段身份", 0),
        ]);
        let (fields, attempts) = refine(&model, &dto(&line, "")).unwrap();
        assert_eq!(attempts.len(), 3);
        assert!(fields.core_identity.contains("第一段身份"));
        assert!(fields.core_identity.contains("第二段身份"));
        assert!(fields.core_identity.contains("末段身份"));
        assert!(fields.core_identity.contains("\n\n"));
    }
}
