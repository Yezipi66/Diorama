//! 选角层：导演判定「需要新角色」之后、车卡之前的一步。
//!
//! 决策模型只答「要不要」，答不出「来的是谁」。原来直接把最近几句原话丢给车卡，
//! 车卡模型既不知道这个人在情节里担什么职责，也不知道名册里已经有谁，于是生成的
//! 人和情境对不上，或者把一位旧识又造了一遍。
//!
//! 这一层用角色卡那一路的模型（与车卡同一路），看名册（在场的与本世界不在场的）、
//! 最近对话和玩家这句，交一份选角说明：
//!
//! - `new`：来者是谁、身份职责、为何此刻出现、名字与种族提示、分量 —— 草稿的意图就是它；
//! - `existing`：来者其实是名册里已有的人（旧识、被叫来的人）—— 不建卡；
//! - `none`：细看不需要新人登场 —— 不建卡。
//!
//! 提示词是可改写的模板（`card_cast_brief`），在设置「高级」页角色卡一栏。

use dio_core::card_gen::Importance;
use dio_core::character_card::CharacterCard;
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_core::session::CharacterId;
use dio_llm::{ChatModel, ChatRequest};
use serde_json::Value;

use crate::prompt_templates::{template, CARD_CAST_BRIEF};

/// 选角说明里「新建」那一种。
#[derive(Debug, Clone, PartialEq)]
pub struct CastBrief {
    /// 交给车卡的意图：来者是谁、身份职责、为何此刻出现。
    pub intent: String,
    /// 名字提示；空 = 由车卡起名。
    pub name_hint: Option<String>,
    /// 种族 / 身份类别提示。
    pub species_hint: Option<String>,
    /// 分量。
    pub importance: Importance,
}

/// 选角层的结论。
#[derive(Debug, Clone, PartialEq)]
pub enum CastVerdict {
    /// 建一张新卡。
    New(CastBrief),
    /// 来者是名册里已有的人（名字）。
    Existing(String),
    /// 不需要新人登场。
    NotNeeded,
}

/// 写选角说明的那一方。
pub trait CastWriter: Send + Sync {
    /// `context` 是设定集与所在场景（可空）+ 名册 + 最近对话 + 玩家这句 + 不在场的旧识。
    fn brief(&self, context: &str) -> Result<CastVerdict, String>;
}

/// 不在场、但本世界已有的角色：只给名字、公开身份与称呼。
pub fn render_offstage(offstage: &[(CharacterId, CharacterCard)]) -> String {
    if offstage.is_empty() {
        return String::new();
    }
    let mut out = String::from("## 本世界已有、此刻不在场的角色\n");
    for (_, card) in offstage {
        let mut line = format!("- {}", card.core.name.trim());
        let title = card.core.public_title.trim();
        let aliases: Vec<&str> = card
            .core
            .aliases
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .collect();
        if !title.is_empty() || !aliases.is_empty() {
            line.push('（');
            line.push_str(title);
            if !title.is_empty() && !aliases.is_empty() {
                line.push('；');
            }
            if !aliases.is_empty() {
                line.push_str("称呼：");
                line.push_str(&aliases.join("、"));
            }
            line.push('）');
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// 选角层与车卡看的设定集最多这么多字。设定集上限 6 章 × 8 条，通常放得下；
/// 超出时后面的条目从略，并写明从略，免得模型以为设定到此为止。
pub const WORLD_BRIEF_MAX_CHARS: usize = 4000;

/// 设定集全文 + 玩家所在场景，拼成选角层情境的开头。
///
/// 设定集按章输出：有标题的章写成「### 章名」，下面每条一行「【条目名】内容」；
/// 关掉的条目与空条目跳过，空章不写标题。不依赖任何固定章名，手建、导入、
/// 向导生成的世界一视同仁。`scene` 是「界 › 区 › 场景：描述」一行，
/// 一屋世界或玩家没有站位时为 `None`。两样都没有时返回空串。
#[must_use]
pub fn render_world(
    lore: Option<&dio_lorebook::lorebook::Lorebook>,
    scene: Option<&str>,
) -> String {
    let mut out = String::new();
    if let Some(lore) = lore {
        let mut body = String::new();
        let mut used = 0usize;
        let mut cut = false;
        'chapters: for chapter in &lore.chapters {
            let mut heading_done = false;
            for entry in &chapter.entries {
                let content = entry.content.trim();
                if !entry.enabled || content.is_empty() {
                    continue;
                }
                let line = if entry.name.trim().is_empty() {
                    content.to_owned()
                } else {
                    format!("【{}】{}", entry.name.trim(), content)
                };
                let len = line.chars().count();
                if used > 0 && used + len > WORLD_BRIEF_MAX_CHARS {
                    cut = true;
                    break 'chapters;
                }
                if !heading_done {
                    heading_done = true;
                    let title = chapter.title.trim();
                    if !title.is_empty() {
                        body.push_str("### ");
                        body.push_str(title);
                        body.push('\n');
                    }
                }
                let line: String = line.chars().take(WORLD_BRIEF_MAX_CHARS).collect();
                used += line.chars().count();
                body.push_str(&line);
                body.push('\n');
            }
        }
        if !body.is_empty() {
            out.push_str("## 世界设定\n");
            out.push_str(&body);
            if cut {
                out.push_str("（设定集较长，以下从略）\n");
            }
        }
    }
    if let Some(scene) = scene.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str("## 玩家所在场景\n");
        out.push_str(scene);
        out.push('\n');
    }
    out
}

/// 拼请求：系统段是模板，用户段是情境。
#[must_use]
pub fn build_input(context: &str) -> RenderedInput {
    RenderedInput {
        segments: vec![
            RenderedSegment {
                label: "cast.system".into(),
                text: template::render(&CARD_CAST_BRIEF, &[]),
                speaker: None,
            },
            RenderedSegment {
                label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                text: context.trim().to_owned(),
                speaker: None,
            },
        ],
    }
}

/// 读模型的回答。容忍代码块包裹和前后多余的话，只认第一个 `{…}`。
pub fn parse_verdict(text: &str) -> Result<CastVerdict, String> {
    let start = text.find('{').ok_or("选角回答里没有 JSON")?;
    let end = text.rfind('}').ok_or("选角回答里没有 JSON")?;
    if end < start {
        return Err("选角回答里没有 JSON".into());
    }
    let value: Value = serde_json::from_str(&text[start..=end])
        .map_err(|e| format!("选角回答不是合法 JSON：{e}"))?;
    let field = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match field("verdict").as_deref() {
        Some("existing") => Ok(CastVerdict::Existing(field("who").unwrap_or_default())),
        Some("none") => Ok(CastVerdict::NotNeeded),
        Some("new") => {
            let identity = field("identity").ok_or("选角回答缺 identity")?;
            let mut intent = identity;
            if let Some(why) = field("why_now") {
                intent.push_str("\n此刻登场的缘由：");
                intent.push_str(&why);
            }
            if let Some(scene) = field("scene_note") {
                intent.push_str("\n情境：");
                intent.push_str(&scene);
            }
            let importance = field("importance")
                .and_then(|raw| serde_json::from_value::<Importance>(Value::String(raw)).ok())
                .unwrap_or(Importance::Minor);
            Ok(CastVerdict::New(CastBrief {
                intent,
                name_hint: field("name_hint"),
                species_hint: field("species_hint"),
                importance,
            }))
        }
        other => Err(format!("选角回答的 verdict 不认识：{other:?}")),
    }
}

/// 用一个对话模型写选角说明。
pub struct ModelCastWriter<M: ChatModel + Send + Sync> {
    model: M,
}

impl<M: ChatModel + Send + Sync> ModelCastWriter<M> {
    /// 包一个模型（运行时是角色卡那一路）。
    pub fn new(model: M) -> Self {
        ModelCastWriter { model }
    }
}

impl<M: ChatModel + Send + Sync> CastWriter for ModelCastWriter<M> {
    fn brief(&self, context: &str) -> Result<CastVerdict, String> {
        let input = build_input(context);
        let reply = self
            .model
            .reply(&ChatRequest::new(&input))
            .map_err(|e| format!("选角调用失败：{e}"))?;
        parse_verdict(&reply.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_verdict_becomes_an_intent_with_hints() {
        let v = parse_verdict(
            "```json\n{\"verdict\":\"new\",\"identity\":\"酒楼跑堂的店小二，机灵嘴快\",\"why_now\":\"玩家喊人上菜\",\
             \"name_hint\":\"阿福\",\"species_hint\":\"人类\",\"importance\":\"one_shot\"}\n```",
        )
        .unwrap();
        let CastVerdict::New(brief) = v else {
            panic!("应为新建")
        };
        assert!(brief.intent.contains("店小二"));
        assert!(brief.intent.contains("玩家喊人上菜"));
        assert_eq!(brief.name_hint.as_deref(), Some("阿福"));
        assert_eq!(brief.importance, Importance::OneShot);
    }

    #[test]
    fn existing_and_none_build_nothing() {
        assert_eq!(
            parse_verdict("{\"verdict\":\"existing\",\"who\":\"乔峰\"}").unwrap(),
            CastVerdict::Existing("乔峰".into())
        );
        assert_eq!(
            parse_verdict("好的：{\"verdict\":\"none\"}").unwrap(),
            CastVerdict::NotNeeded
        );
    }

    #[test]
    fn an_unknown_importance_falls_back_to_minor_and_garbage_is_an_error() {
        let v =
            parse_verdict("{\"verdict\":\"new\",\"identity\":\"门房\",\"importance\":\"huge\"}")
                .unwrap();
        let CastVerdict::New(brief) = v else { panic!() };
        assert_eq!(brief.importance, Importance::Minor);
        assert!(parse_verdict("没有 JSON").is_err());
        assert!(
            parse_verdict("{\"verdict\":\"new\"}").is_err(),
            "缺 identity 不算数"
        );
    }

    #[test]
    fn the_system_segment_is_the_editable_template() {
        let input = build_input("## 玩家这句\n小二，上菜！");
        assert!(input.segments[0].text.contains("verdict"));
        assert!(input.segments[1].text.contains("小二"));
    }
    #[test]
    fn the_world_brief_is_the_whole_lorebook_by_chapter_and_names_the_scene() {
        use dio_lorebook::lorebook::{Chapter, LoreEntry, Lorebook};
        let entry = |id: &str, name: &str, content: &str, enabled: bool| LoreEntry {
            id: id.into(),
            name: name.into(),
            content: content.into(),
            keys: Vec::new(),
            enabled,
        };
        let lore = Lorebook {
            chapters: vec![
                Chapter {
                    id: "c1".into(),
                    title: "地区与地理".into(),
                    entries: vec![entry("e1", "锈带", "底层城区", true)],
                },
                Chapter {
                    id: "c2".into(),
                    title: "世界观".into(),
                    entries: vec![
                        entry("e2", "基调", "霓虹、潮湿", true),
                        entry("e3", "旧案", "作废", false),
                    ],
                },
                Chapter {
                    id: "c3".into(),
                    title: "空章".into(),
                    entries: vec![entry("e4", "空", "  ", true)],
                },
                Chapter {
                    id: "c4".into(),
                    title: String::new(),
                    entries: vec![entry("e5", "", "终年下雨", true)],
                },
            ],
        };
        let text = render_world(Some(&lore), Some("新九龙 › 锈带 › 面档后厨：油烟"));
        assert!(text.starts_with("## 世界设定\n### 地区与地理\n【锈带】底层城区\n### 世界观\n【基调】霓虹、潮湿\n终年下雨\n"), "{text}");
        assert!(!text.contains("作废"), "关掉的条目不进来：{text}");
        assert!(!text.contains("空章"), "没有内容的章不写标题：{text}");
        assert!(text.contains("## 玩家所在场景\n新九龙 › 锈带 › 面档后厨：油烟\n"));
        assert_eq!(render_world(None, None), "");
    }

    #[test]
    fn a_long_lorebook_says_the_rest_was_left_out() {
        use dio_lorebook::lorebook::{Chapter, LoreEntry, Lorebook};
        let long = "雨".repeat(WORLD_BRIEF_MAX_CHARS - 5);
        let lore = Lorebook {
            chapters: vec![Chapter {
                id: "c1".into(),
                title: "总览".into(),
                entries: vec![
                    LoreEntry {
                        id: "e1".into(),
                        name: "甲".into(),
                        content: long,
                        keys: Vec::new(),
                        enabled: true,
                    },
                    LoreEntry {
                        id: "e2".into(),
                        name: "乙".into(),
                        content: "尾巴".into(),
                        keys: Vec::new(),
                        enabled: true,
                    },
                ],
            }],
        };
        let text = render_world(Some(&lore), None);
        assert!(!text.contains("尾巴"));
        assert!(text.ends_with("（设定集较长，以下从略）\n"), "{text}");
    }
}
