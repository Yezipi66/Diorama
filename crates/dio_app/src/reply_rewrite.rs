//! 「重写这条回复」：一次生成几句候选，挑一句替换上去。
//!
//! # 它改的是什么，不改的是什么
//!
//! 改的只有**一句话的文案**。轮次、场景、这个角色的发言计数、它在故事里的位置，
//! 全部沿用原来那一行 —— 落库这一层由 `replace_turn_text_in_place` 保证，
//! 这里只负责"生成候选"和"把队列里还没开始的活儿取消掉"。
//!
//! # 为什么要取消后台任务
//!
//! 一句话在落库时会牵出后台活儿：记忆提取、状态结算、角色卡变化。它们把当时那份
//! 台词冻在 payload 里。台词被换掉之后：
//!
//! * **还没开始的** —— 取消。它要处理的那句话已经不存在了，跑一遍是白花钱，
//!   而且会把一段没发生过的对话写进记忆。
//! * **已经开跑或已经算完的** —— 不动。钱已经花了，结果可能已经落进世界；
//!   把结果丢掉等于假装那件事没发生，比留着更糟。
//!
//! 这个区分就是 `Queue::cancel_unstarted_depending_on`，不是"作废并重排"
//! （那是整轮改写 `/retry` 的语义：它要拿新版本再跑一遍）。
//!
//! # 候选怎么来
//!
//! **一次请求出 N 句**，不是 N 次请求：条数是用户自己定的（设置页里），
//! 一次一句会让「多给几个选项」变成线性涨价。模型被要求一行一句，这里按行拆、
//! 逐行过一遍 [`clean_line`]、去重、截到 N 条。
//!
//! 拆不齐怎么办：少给几条，不补。补出来的第 N 条会是模型没说过的话，而用户以为
//! 那是模型给的选项。

use dio_core::memory::SourceType;
use dio_core::render::{RenderedInput, RenderedSegment};
use dio_core::session::SessionId;
use dio_core::transcript::{TranscriptStore, TurnId};
use dio_llm::{ChatModel, ChatRequest};
use dio_store::SqliteCharacterMemoryRepository;

use crate::draft_reply::{clean_line, DraftTurn};

/// 生成候选时看多少条历史。
///
/// 与「帮我回复」同一个量级：够看出语气和刚发生什么，又不会把很久以前的话题
/// 拖进来。这句话要接的是**上一句**，不是整部前史。
pub const CONTEXT_TURNS: usize = 14;

/// 一次最多给几条候选。
///
/// 上限压在 6：再多的话一次请求的输出长度会顶到上限，模型开始交半句，而用户要
/// 在一屏里比较的选项也不该超过六个。
pub const MAX_CANDIDATES: usize = 6;

/// 生成候选需要的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyContext {
    /// 说话人的名字，写进提示词让模型知道这是谁在说。
    pub speaker: String,
    /// 这句话之前发生的事（旧→新）。`speaker` 为 `None` 的是玩家。
    pub history: Vec<DraftTurn>,
    /// 这一轮玩家说的那句话 —— 这句台词是在回答它。
    pub user_line: Option<String>,
    /// 现在这一句（要被换掉的）。给模型看，让它别写成同义改写。
    pub current: String,
}

/// 替换成功之后，后台任务的下场。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplaceReport {
    /// 被取消的（还没开始）。
    pub cancelled: usize,
    /// 已经开跑或已经算完、因此**没有**动的。
    pub kept: usize,
}

/// 换掉一条角色台词，并把还没开始的后台任务取消掉。
pub fn replace_reply(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    new_text: &str,
) -> Result<ReplaceReport, String> {
    let id = TurnId::new(turn_id);
    let old = repo
        .turn(&id)
        .map_err(|e| format!("cannot read the line to replace: {e}"))?;
    if old.kind != SourceType::CharacterMessage {
        return Err("只有角色的发言可以这样重写".to_string());
    }
    if !old.superseded_by.is_empty() {
        return Err("这句话已经被替换过一次；请刷新候选后重新选".to_string());
    }

    let session = old.session.clone();
    repo.replace_turn_text_in_place(new_text, &id)
        .map_err(|e| format!("cannot replace the line: {e}"))?;

    // 队列是另一个数据库：这里失败不能撤回已经改好的台词，只能如实说
    // 「改写成功，但队列没通知到」—— 说成「替换失败」是谎话。
    let outcome = crate::chat::cancel_unstarted_jobs(repo, &session, &[turn_id.to_string()])
        .map_err(|why| format!("台词已替换，但后台任务没能取消：{why}"))?;
    Ok(ReplaceReport {
        cancelled: outcome.cancelled.len(),
        kept: outcome.kept.len(),
    })
}

/// 长按菜单「编辑」：手动改一句话的文案（用户的、角色的都行）。
///
/// 和 [`replace_reply`] 同一条路：只换文案，坐标沿用；区别是旧文案作为一个版本
/// 留着，可以切回去（[`replace_reply`] 是顶替，不留版本）。不重跑这一轮 —— 改一句旧话不该让后面的话跟着变。
pub fn edit_line(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    new_text: &str,
) -> Result<ReplaceReport, String> {
    edit_line_as(repo, turn_id, new_text, None)
}

/// 手改一句角色台词，并可改记到这个世界的另一个角色名下。
///
/// 作者 2026-12-17：编辑时可以换说话人，换成此世界任意角色。坐标（场景、回合、
/// 簇）不变 —— 换的是「这句话记在谁名下」，不是「这件事发生在哪」。
///
/// 新说话人在那句话的那一刻**在场**（按场景轨迹判，与记忆的可闻规则同一套）
/// 时，这句话就是他的；**不在场**时记一笔「说话人不知情」：他不会因此知道
/// 自己说过这句（`TurnPrivacy::speaker_owns`），簇也不因此更新。
///
/// 用户的发言只能改文字，不能换说话人。
pub fn edit_line_as(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    new_text: &str,
    speaker: Option<&str>,
) -> Result<ReplaceReport, String> {
    let text = new_text.trim();
    if text.is_empty() {
        return Err("内容不能为空".to_string());
    }
    let id = TurnId::new(turn_id);
    let old = repo
        .turn(&id)
        .map_err(|e| format!("cannot read the line to edit: {e}"))?;
    if !matches!(
        old.kind,
        SourceType::CharacterMessage | SourceType::UserMessage
    ) {
        return Err("只有用户和角色的发言可以编辑".to_string());
    }
    if !old.superseded_by.is_empty() {
        return Err("这句话已经换过版本；刷新之后再改".to_string());
    }
    let new_speaker = match speaker.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw != old.speaker.as_str() => {
            if old.kind != SourceType::CharacterMessage {
                return Err("用户的发言只改文字，说话人不变".to_string());
            }
            let who = dio_core::session::CharacterId::try_new(raw)
                .map_err(|e| format!("角色 id 无效：{e}"))?;
            if who.is_user() {
                return Err("只能改记到角色名下".to_string());
            }
            let in_world = repo
                .all_character_states(&old.session)
                .map_err(|e| format!("cannot read the roster: {e}"))?
                .into_iter()
                .any(|(id, _, _)| id == who);
            if !in_world {
                return Err(format!("{raw} 不在这个世界里"));
            }
            Some(who)
        }
        _ => None,
    };
    if old.body == text && new_speaker.is_none() {
        return Ok(ReplaceReport::default());
    }
    let session = old.session.clone();
    let new_id = repo
        .edit_turn_in_place(text, &id, new_speaker.as_ref())
        .map_err(|e| format!("cannot edit the line: {e}"))?;
    if let Some(who) = new_speaker.as_ref() {
        //  那一刻在不在场：拿原说话人的这句话，问新说话人听不听得见。
        let trail = crate::chapter_book::trail_for(repo, &session, who);
        let probe = old.clone();
        let present = dio_core::memory::judge_turns(who, std::slice::from_ref(&probe), &trail)
            .first()
            .is_some_and(|(_, v)| v.is_visible());
        if !present {
            repo.mark_turn_speaker_unowned(&session, new_id.as_str())
                .map_err(|e| format!("已改好，但没能记下「说话人不知情」：{e}"))?;
        }
    }
    let outcome = crate::chat::cancel_unstarted_jobs(repo, &session, &[turn_id.to_string()])
        .map_err(|why| format!("已改好，但后台任务没能取消：{why}"))?;
    Ok(ReplaceReport {
        cancelled: outcome.cancelled.len(),
        kept: outcome.kept.len(),
    })
}

/// 版本切换：让一句话的另一个版本回到故事里。
///
/// 切换是落库的：下一次发送时模型读到的就是屏幕上显示的这一版（作者
/// 2026-12-11：「上下文随发送时界面显示的版本」）。退下去的那一版牵出的、
/// 还没开始的后台任务取消，理由和 [`replace_reply`] 一样。
pub fn switch_version(
    repo: &mut SqliteCharacterMemoryRepository,
    target: &str,
) -> Result<ReplaceReport, String> {
    let target_id = TurnId::new(target);
    let turn = repo
        .turn(&target_id)
        .map_err(|e| format!("cannot read the version: {e}"))?;
    let outgoing = repo
        .activate_turn_version(&target_id)
        .map_err(|e| format!("cannot switch the version: {e}"))?;
    if outgoing == target_id {
        return Ok(ReplaceReport::default());
    }
    let outcome =
        crate::chat::cancel_unstarted_jobs(repo, &turn.session, &[outgoing.as_str().to_string()])
            .map_err(|why| format!("已切换，但后台任务没能取消：{why}"))?;
    Ok(ReplaceReport {
        cancelled: outcome.cancelled.len(),
        kept: outcome.kept.len(),
    })
}

/// 把上下文拼成一次请求。
#[must_use]
pub fn build_input(ctx: &ReplyContext, want: usize) -> RenderedInput {
    let want = want.clamp(1, MAX_CANDIDATES);
    let mut transcript = String::new();
    for turn in &ctx.history {
        let who = turn.speaker.as_deref().unwrap_or("玩家");
        transcript.push_str(who);
        transcript.push('：');
        transcript.push_str(turn.text.trim());
        transcript.push('\n');
    }
    if transcript.is_empty() {
        transcript.push_str("（这段对话还没有更早的内容。）\n");
    }
    if let Some(line) = ctx
        .user_line
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        transcript.push_str("玩家：");
        transcript.push_str(line);
        transcript.push('\n');
    }

    let want_text = want.to_string();
    let instruction = crate::prompt_templates::render_fresh(
        &crate::prompt_templates::REPLY_REWRITE,
        &[
            ("speaker", ctx.speaker.as_str()),
            ("want", want_text.as_str()),
            ("current", ctx.current.trim()),
        ],
    );

    RenderedInput {
        segments: vec![
            RenderedSegment {
                label: "rewrite.system".into(),
                text: instruction,
                speaker: None,
            },
            RenderedSegment {
                label: "rewrite.transcript".into(),
                text: transcript,
                speaker: None,
            },
            RenderedSegment {
                label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                text: format!("写出 {want} 句话，每行一句。"),
                speaker: None,
            },
        ],
    }
}

/// 把模型那一坨输出拆成候选。
///
/// 四种要清理的形状：序号（`1.` / `1、` / `（1）`）、项目符号（`-` `*`）、包着的
/// 引号、角色名前缀（`苏晚：`）。空行丢掉；重复的丢掉（模型有时把同一句写两遍，
/// 摆两个一样的选择等于骗用户「多给了几个」）。
#[must_use]
pub fn parse_candidates(raw: &str, want: usize) -> Vec<String> {
    let want = want.clamp(0, MAX_CANDIDATES);
    let mut out: Vec<String> = Vec::new();
    for line in raw.lines() {
        let cleaned = strip_list_marker(line);
        let text = clean_line(&cleaned);
        if text.is_empty() || out.iter().any(|seen| seen == &text) {
            continue;
        }
        out.push(text);
        if out.len() >= want {
            break;
        }
    }
    out
}

/// 去掉行首的序号与项目符号。
///
/// 模型给的编号五花八门：`1.` `1、` `1)` `（1）` `-` `*` `·`。全角括号那一步要单独
/// 处理 —— `（1）` 的开括号与数字之间没有分隔，按「数字后跟标点」的规则永远配不上。
fn strip_list_marker(line: &str) -> String {
    let mut text = line.trim();

    // （1） / (1)
    for open in ['（', '('] {
        let Some(rest) = text.strip_prefix(open) else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            continue;
        }
        let after = &rest[digits.len()..];
        text = after
            .strip_prefix('）')
            .or_else(|| after.strip_prefix(')'))
            .unwrap_or(after)
            .trim();
        break;
    }

    // 1. / 1、 / 1) / 1．
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() {
        let after = &text[digits.len()..];
        if let Some(tail) = after
            .strip_prefix('.')
            .or_else(|| after.strip_prefix('、'))
            .or_else(|| after.strip_prefix(')'))
            .or_else(|| after.strip_prefix('）'))
            .or_else(|| after.strip_prefix('．'))
        {
            text = tail.trim();
        }
    }

    text.trim_start_matches(['-', '*', '·']).trim().to_string()
}

/// 用盘上的对话连接生成候选。
#[cfg(feature = "llm-http")]
pub fn generate_with_settings(
    settings: &crate::config::Settings,
    ctx: &ReplyContext,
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
    generate(&model, ctx, want)
}

/// 离线构建：确定性 stub 走同一条路，链路能验，不是质量证据。
#[cfg(not(feature = "llm-http"))]
pub fn generate_with_settings(
    _settings: &crate::config::Settings,
    ctx: &ReplyContext,
    want: usize,
) -> Result<Vec<String>, String> {
    generate(&dio_llm::StubChatModel::new(), ctx, want)
}

/// 生成候选。模型失败原样上报；`want` 为 0 时不请求。
pub fn generate(
    model: &dyn ChatModel,
    ctx: &ReplyContext,
    want: usize,
) -> Result<Vec<String>, String> {
    if want == 0 {
        return Ok(Vec::new());
    }
    let input = build_input(ctx, want);
    let reply = model
        .reply(&ChatRequest::new(&input))
        .map_err(|e| e.to_string())?;
    let candidates = parse_candidates(&reply.text, want);
    if candidates.is_empty() {
        return Err("模型没有给出可用的句子".to_string());
    }
    Ok(candidates)
}

/// 读一条台词用来重写它：它之前的历史、这一轮玩家的话、它自己。
///
/// 只读当前版本：被替换过的旧版本留在库里当历史，但生成候选时看它没有意义
/// （用户要重写的是"现在这一句"）。
///
/// # 视角
///
/// 历史按**说话人自己的视角**过一遍，与平时发言同一套判据：私语名单与心声
/// 读者（[`dio_core::memory::TurnPrivacy::perceive`]），再加场景判定
/// （[`dio_core::memory::judge_turns`]，不在场、昏迷时说的话不给）。候选是替
/// 这个角色写的台词，他没听见的话不能出现在他的提示词里 —— 否则模型会让他
/// 接一句别人的悄悄话，或者回应玩家的心声。
///
/// `speaker` 是编辑框里选中的说话人；`None` 或与原说话人相同 = 原说话人。
/// 换了人，名字和视角都按新的人来，候选因此是新说话人的口吻。
/// 换了说话人、而新说话人当时听不到原句时，提示词里「现在这一句」放这段。
pub const HIDDEN_CURRENT: &str =
    "（原句出自别人之口，这位说话人当时听不到，这里不给出；按前文直接写他/她此刻会说的话。）";

/// 为改写 `turn_id` 这一句组装上下文：按（可能换过的）说话人的听觉过滤前文，原句对新说话人不可闻时用 [`HIDDEN_CURRENT`] 代替。
pub fn context_for(
    repo: &SqliteCharacterMemoryRepository,
    turn_id: &str,
    speaker: Option<&str>,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> Result<ReplyContext, String> {
    let id = TurnId::new(turn_id);
    let target = repo
        .turn(&id)
        .map_err(|e| format!("cannot read the line to rewrite: {e}"))?;
    if target.kind != SourceType::CharacterMessage {
        return Err("只有角色的发言可以这样重写".to_string());
    }
    if !target.superseded_by.is_empty() {
        return Err("这句话已经被替换过一次；请刷新候选后重新选".to_string());
    }

    let who = match speaker.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw != target.speaker.as_str() => {
            let who = dio_core::session::CharacterId::try_new(raw)
                .map_err(|e| format!("角色 id 无效：{e}"))?;
            if who.is_user() {
                return Err("候选只能替角色生成".to_string());
            }
            who
        }
        _ => target.speaker.clone(),
    };

    // 名字由调用方解析：turns 里只有 id，卡在另一个目录里。解析不出来就退回 id ——
    // 提示词里出现 `char_00000002` 难看，但比把它写成「玩家」好：那会让模型以为
    // 上一句是玩家说的。
    let speaker_name = name_of(who.as_str()).unwrap_or_else(|| who.as_str().to_string());

    // 多读几页再筛：一个常不在场的角色，最近 14 条里可能只听见两三句。
    let earlier = repo
        .turns_before(&target.session, target.seq, CONTEXT_TURNS.saturating_mul(4))
        .map_err(|e| format!("cannot read the recent conversation: {e}"))?;
    let trail = crate::chapter_book::trail_for(repo, &target.session, &who);
    let current: Vec<_> = earlier
        .into_iter()
        .filter(|t| t.superseded_by.is_empty())
        .collect();
    let perceived = trail.perceive(&who, current);
    let mut heard: Vec<DraftTurn> = dio_core::memory::judge_turns(&who, &perceived, &trail)
        .into_iter()
        .filter(|(_, verdict)| verdict.is_visible())
        .map(|(t, _)| DraftTurn {
            speaker: if t.speaker.is_user() {
                None
            } else {
                Some(name_of(t.speaker.as_str()).unwrap_or_else(|| t.speaker.as_str().to_string()))
            },
            text: t.body.clone(),
        })
        .collect();
    if heard.len() > CONTEXT_TURNS {
        heard.drain(..heard.len() - CONTEXT_TURNS);
    }
    let history = heard;

    let user_line = history
        .iter()
        .rev()
        .find(|t| t.speaker.is_none())
        .map(|t| t.text.clone());

    // 要换掉的那句也是上下文：换了说话人，它就成了「别人说过的话」，新说话人
    // 当时听不到就不能给 —— 否则模型照着原句去接，台词里会冒出他不该知道的事。
    // 听得到也只给他听到的版本（心声剥掉）。
    let current = if who == target.speaker {
        target.body.clone()
    } else {
        let seen = trail.perceive(&who, vec![target.clone()]);
        dio_core::memory::judge_turns(&who, &seen, &trail)
            .into_iter()
            .find(|(_, verdict)| verdict.is_visible())
            .map(|(t, _)| t.body.clone())
            .unwrap_or_else(|| HIDDEN_CURRENT.to_string())
    };

    Ok(ReplyContext {
        speaker: speaker_name,
        history,
        user_line,
        current,
    })
}

/// 会话 id 的一条台词，够不够拿来重写。
///
/// 单独一个函数是为了让命令层不必自己判断「这句话是不是这个会话的」——
/// 会话对不上时写进去的替换会让别处的历史多一行。
pub fn assert_in_session(
    repo: &SqliteCharacterMemoryRepository,
    turn_id: &str,
    session: &SessionId,
) -> Result<(), String> {
    let turn = repo
        .turn(&TurnId::new(turn_id))
        .map_err(|e| format!("cannot read the line: {e}"))?;
    if &turn.session != session {
        return Err("这句话不属于当前世界".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_llm::StubChatModel;

    fn ctx() -> ReplyContext {
        ReplyContext {
            speaker: "苏晚".into(),
            history: vec![
                DraftTurn {
                    speaker: None,
                    text: "你怎么样了？".into(),
                },
                DraftTurn {
                    speaker: Some("苏晚".into()),
                    text: "我没事。".into(),
                },
            ],
            user_line: Some("你怎么样了？".into()),
            current: "我没事。".into(),
        }
    }

    #[test]
    fn the_instruction_asks_for_exactly_as_many_lines_as_configured() {
        let input = build_input(&ctx(), 4);
        let text = &input.segments[0].text;
        assert!(text.contains("写出 4 个"), "条数要写死在指令里：{text}");
        assert!(text.contains("我没事。"), "现句要给模型看，否则它只会照抄");
        assert!(text.contains("苏晚"), "说话人要点名");
    }

    #[test]
    fn numbering_symbols_quotes_and_duplicates_are_stripped() {
        let raw = "1. 「我没事。」\n2、我没事。\n- 只是有点累。\n（3）你先走吧。\n";
        let got = parse_candidates(raw, 4);
        assert_eq!(
            got,
            vec!["我没事。", "只是有点累。", "你先走吧。"],
            "序号/引号/项目符号都去掉，重复的只留一条"
        );
    }

    #[test]
    fn asking_for_zero_does_not_call_the_model() {
        // 设置里可以设成「不自动生成」——那时界面只显示刷新按钮，一次请求都不该发。
        let got = generate(&StubChatModel::new(), &ctx(), 0).expect("zero is not an error");
        assert!(got.is_empty());
    }

    #[test]
    fn the_candidate_count_never_exceeds_the_cap() {
        let many = (0..20)
            .map(|n| format!("第 {n} 句。\n"))
            .collect::<String>();
        let got = parse_candidates(&many, 99);
        assert_eq!(got.len(), MAX_CANDIDATES);
    }

    #[test]
    fn the_stub_round_trips_through_the_real_request_shape() {
        let got = generate(&StubChatModel::new(), &ctx(), 1).expect("the stub always answers");
        assert_eq!(got.len(), 1);
        assert!(!got[0].is_empty());
    }
}
