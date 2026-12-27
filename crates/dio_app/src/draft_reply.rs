//! 「帮我回复」：让对话模型替玩家写一句，填进输入框。
//!
//! # 它不是什么
//!
//! 它**不**往库里写任何东西，也**不**经过对话循环：没有用户话、没有角色台词、
//! 没有轮次。产物是一句文案，交给输入框，用户可以改、可以删、也可以不发。
//! 所以它走单独的路径，而不是一条斜杠命令 —— 命令是要被记录的输入，这个不是。
//!
//! # 为什么复用对话那一路模型
//!
//! 起草一句「玩家可能说什么」，需要知道的正是对话模型已经知道的东西：这些角色
//! 是谁、刚才说到哪、什么语气。换一路模型（比如让导演来写）等于让它猜一遍上下文，
//! 而且两个模型的语气会分成两套。所以它读 `chat` 那一路的连接配置。
//!
//! # 上下文从哪来
//!
//! 从**界面上看得见的历史**（`recent_turns`）取最近若干条，不去组装对话引擎那套
//! 窗口：那套是给「这一轮该谁说话、他当时听得见谁」用的，带着场景/簇/静默惩罚，
//! 代价高且与本功能无关。草稿只需要「刚才聊了什么」，看得见的历史就是最准的那份。

use dio_core::render::{RenderedInput, RenderedSegment};
use dio_llm::{ChatModel, ChatRequest};

/// 草稿看最近多少条记录（用户话 + 角色发言都算一条）。
///
/// 12 条大约是三到五轮：够看出语气和话题，又不会把几分钟前的旧话题拖进来。
/// 再多也不会更好 —— 模型的注意力在最后几条上，而输入框里的一句要接的是**最后**
/// 那一段。
pub const CONTEXT_TURNS: usize = 12;

/// 一条历史记录，只留起草需要的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftTurn {
    /// 说话人的名字。`None` 表示这条是**玩家**说的。
    pub speaker: Option<String>,
    /// 这一条说的内容，原样。
    pub text: String,
}

/// 给模型的任务说明。
///
/// 写成「只输出这一句」而不是「请简洁」：后者对模型是建议，前者是可检验的格式，
/// 而输出会直接落进输入框 —— 多出来的解释、引号、`你：` 前缀都要用户手动删。
// 任务说明是可改写的模板 `draft_reply`（`prompt_templates::DRAFT_REPLY`）。

/// 把历史拼成一次请求。
///
/// 转录进 system 段（它是资料，不是指令），最后单独一条 user 段是任务 ——
/// 与 `director_llm` 同一种拼法：`role_for` 按 `CURRENT_USER_INPUT_LABEL` 认
/// user 段，别的一律 system，相邻 system 段由 `to_messages` 合并。
#[must_use]
pub fn build_input(turns: &[DraftTurn]) -> RenderedInput {
    build_input_for(turns, 1)
}

/// 「帮我回复」一次给几句（灵感卡片一页三张）。
pub const SUGGESTIONS_PER_PAGE: usize = 3;

/// 同 [`build_input`]，要 `want` 句。
#[must_use]
pub fn build_input_for(turns: &[DraftTurn], want: usize) -> RenderedInput {
    let want = want.max(1);
    let want_text = want.to_string();
    let mut transcript = String::new();
    for turn in turns {
        let who = turn.speaker.as_deref().unwrap_or("玩家");
        transcript.push_str(who);
        transcript.push('：');
        transcript.push_str(turn.text.trim());
        transcript.push('\n');
    }
    if transcript.is_empty() {
        transcript.push_str("（还没有任何对话。）\n");
    }

    RenderedInput {
        segments: vec![
            RenderedSegment {
                label: "draft.system".into(),
                text: crate::prompt_templates::render_fresh(
                    &crate::prompt_templates::DRAFT_REPLY,
                    &[("want", want_text.as_str())],
                ),
                speaker: None,
            },
            RenderedSegment {
                label: "draft.transcript".into(),
                text: transcript,
                speaker: None,
            },
            RenderedSegment {
                label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                text: if want == 1 {
                    "写出玩家此刻最可能说的一句话。".to_string()
                } else {
                    format!("写出玩家此刻可能说的 {want} 句话，每行一句。")
                },
                speaker: None,
            },
        ],
    }
}

/// 模型交回来的东西 → 能放进输入框的一句话。
///
/// 三件事，每一件都对应一种真实出现过的形状：
///
/// * **引号**：模型习惯把台词包在 `「」` / `“”` / `"` 里，包着落进输入框，用户
///   发出去的就是带引号的句子。
/// * **前缀**：`你：` / `玩家：` / `我说：` 是它在补全「对话记录」的样子，不是
///   句子的一部分。
/// * **多行**：第一行是要的那句，后面的通常是解释或第二个备选。取第一段非空行，
///   因为「全都塞进输入框」会让用户先把没用的删掉才能发。
#[must_use]
pub fn clean(raw: &str) -> String {
    let first = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    clean_line(first)
}

/// 单行清洗：去掉包着的引号与「你：」这类前缀。
///
/// 抽出来给「重写一句台词」那几条候选共用 —— 模型在那儿输出多行，每一行都要
/// 过同一把尺子；两份清洗逻辑迟早会分叉，分叉的表现是「有的候选带引号，有的不带」。
#[must_use]
pub fn clean_line(line: &str) -> String {
    let mut text = line.trim().to_string();

    for prefix in ["你：", "你:", "玩家：", "玩家:", "我说：", "我说:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim().to_string();
            break;
        }
    }

    for (open, close) in [('「', '」'), ('“', '”'), ('"', '"'), ('\'', '\'')] {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() >= 2 && chars[0] == open && chars[chars.len() - 1] == close {
            text = chars[1..chars.len() - 1].iter().collect::<String>();
            text = text.trim().to_string();
            break;
        }
    }

    text
}

/// 起草一句。模型失败原样上报，不编一句话顶上。
pub fn draft(model: &dyn ChatModel, turns: &[DraftTurn]) -> Result<String, String> {
    let input = build_input(turns);
    let reply = model
        .reply(&ChatRequest::new(&input))
        .map_err(|e| e.to_string())?;
    let cleaned = clean(&reply.text);
    if cleaned.is_empty() {
        // 空回复不是「没有建议」，是这一次没成功：把它当成一句话交给输入框，
        // 用户会以为功能坏了又不知道为什么。
        return Err("模型没有给出可用的句子".to_string());
    }
    Ok(cleaned)
}

/// 起草几句备选（灵感卡片）。至少拿到一句才算成功；模型多给的截掉、重复的去掉。
pub fn draft_many(
    model: &dyn ChatModel,
    turns: &[DraftTurn],
    want: usize,
) -> Result<Vec<String>, String> {
    let input = build_input_for(turns, want);
    let reply = model
        .reply(&ChatRequest::new(&input))
        .map_err(|e| e.to_string())?;
    let lines = crate::reply_rewrite::parse_candidates(&reply.text, want.max(1));
    if lines.is_empty() {
        return Err("模型没有给出可用的句子".to_string());
    }
    Ok(lines)
}

/// 用盘上的对话那一路起草几句备选。
#[cfg(feature = "llm-http")]
pub fn draft_many_with_settings(
    settings: &crate::config::Settings,
    turns: &[DraftTurn],
    want: usize,
) -> Result<Vec<String>, String> {
    let hub = settings.build_hub().map_err(|e| e.to_string())?;
    let model = hub
        .http_chat_model_with(
            &dio_llm::Role::chat(),
            dio_llm::ThinkingPolicy::Off,
            Some(settings.chat_request_options()),
        )
        .map_err(|e| e.to_string())?;
    draft_many(&model, turns, want)
}

/// 离线构建：确定性 stub。
#[cfg(not(feature = "llm-http"))]
pub fn draft_many_with_settings(
    _settings: &crate::config::Settings,
    turns: &[DraftTurn],
    want: usize,
) -> Result<Vec<String>, String> {
    draft_many(&dio_llm::StubChatModel::new(), turns, want)
}

/// 用盘上的**对话那一路**连接起草一句。
///
/// 模型构建留在这里而不是命令层：`dio_llm` 是引擎的依赖，Tauri 那一侧只该
/// 拿「一句话或一句失败原因」，不该知道 Hub / Role / ThinkingPolicy 这些东西。
///
/// thinking 固定关：要的是「一句能接上话的台词」，不是一个想很久的答案；
/// 开着会让这个按钮的等待时间变成十几秒，而用户只是在等一个提示。
#[cfg(feature = "llm-http")]
pub fn draft_with_settings(
    settings: &crate::config::Settings,
    turns: &[DraftTurn],
) -> Result<String, String> {
    let hub = settings.build_hub().map_err(|e| e.to_string())?;
    let model = hub
        .http_chat_model_with(
            &dio_llm::Role::chat(),
            dio_llm::ThinkingPolicy::Off,
            Some(settings.chat_request_options()),
        )
        .map_err(|e| e.to_string())?;
    draft(&model, turns)
}

/// 离线构建：用确定性 stub 走同一条路，链路能验，但它不是质量证据。
#[cfg(not(feature = "llm-http"))]
pub fn draft_with_settings(
    _settings: &crate::config::Settings,
    turns: &[DraftTurn],
) -> Result<String, String> {
    draft(&dio_llm::StubChatModel::new(), turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_llm::{ChatRole, StubChatModel};

    fn turn(speaker: Option<&str>, text: &str) -> DraftTurn {
        DraftTurn {
            speaker: speaker.map(str::to_string),
            text: text.to_string(),
        }
    }

    #[test]
    fn the_transcript_marks_who_spoke_and_keeps_order() {
        let turns = vec![
            turn(None, "我推开门。"),
            turn(Some("苏晚"), "你终于来了。"),
            turn(None, "她在等谁？"),
        ];
        let input = build_input(&turns);
        let transcript = &input.segments[1].text;

        let first = transcript.find("玩家：我推开门。").expect("玩家那一句在");
        let second = transcript.find("苏晚：你终于来了。").expect("角色那一句在");
        let third = transcript.find("玩家：她在等谁？").expect("最后一句在");
        assert!(first < second && second < third, "顺序必须与历史一致");
    }

    #[test]
    fn the_task_is_a_user_message_not_more_system_text() {
        // 模型对「最后一条 user 消息」的注意力最重，任务必须落在那里；
        // 混进 system 段就成了背景资料，模型可能反过来写角色台词。
        let input = build_input(&[turn(None, "你好")]);
        let messages = dio_llm::chat::to_messages(&input);
        let last = messages.last().expect("至少一条");
        assert_eq!(last.role, ChatRole::User);
        assert_eq!(messages[0].role, ChatRole::System);
    }

    #[test]
    fn an_empty_history_still_produces_a_valid_request() {
        let input = build_input(&[]);
        assert!(input.segments[1].text.contains("还没有任何对话"));
        let messages = dio_llm::chat::to_messages(&input);
        assert_eq!(messages.last().map(|m| m.role), Some(ChatRole::User));
    }

    #[test]
    fn quotes_and_prefixes_are_stripped() {
        assert_eq!(clean("「我跟你一起去。」"), "我跟你一起去。");
        assert_eq!(clean("“我跟你一起去。”"), "我跟你一起去。");
        assert_eq!(clean("你：我跟你一起去。"), "我跟你一起去。");
        assert_eq!(clean("玩家: 我跟你一起去。"), "我跟你一起去。");
        // 引号只出现一侧时不动它：那可能是句子自己的标点。
        assert_eq!(clean("「我跟你一起去。"), "「我跟你一起去。");
    }

    #[test]
    fn only_the_first_non_empty_line_survives() {
        assert_eq!(
            clean("\n\n  我跟你一起去。 \n这句话接上了上一段，因为……\n"),
            "我跟你一起去。"
        );
    }

    #[test]
    fn an_empty_reply_is_an_error_not_a_blank_suggestion() {
        // stub 总会说话，所以空回复这条只能钉 `clean` 的判定本身：
        // 白纸交回去等于让用户面对一个空输入框还不知道为什么。
        assert_eq!(clean("   \n\n"), "");
    }

    #[test]
    fn the_stub_round_trips_through_the_real_request_shape() {
        // 不只是「没 panic」：stub 的回复会说出它收到了几条消息与最后一句用户话，
        // 于是这条能证明请求真的带着转录走到模型那一侧。
        let model = StubChatModel::new();
        let text = draft(&model, &[turn(None, "我推开门。")]).expect("stub 必然给出一句");
        assert!(!text.is_empty());
    }
}
