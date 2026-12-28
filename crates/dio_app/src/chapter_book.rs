//! 故事书：章节摘要与章节记忆。
//!
//! # 摘要只给读者
//!
//! 章 / 节 / 小节的摘要是写给人看的，进故事书，**不进模型上下文**。模型（写入那一路）
//! 只负责预填：界面拿到草稿后进入编辑页，用户确认才保存（`save_chapter_summary`）。
//!
//! # 两种写入记忆
//!
//! - **分视角写入**（[`draft_each`] + [`save_each`]）：按每个角色自己的视角提取 —— 与平时自动提取同一把尺子
//!   （听不见的私语不进、读不到的心声剥掉、不在场的话看不见），所以允许误解。预填时
//!   先核对相似条目，能更新就标成更新（[`crate::memory_merge`]）；用户确认后保存。
//! - **统一写入**（[`draft_unified_memory`] + [`save_unified`]）：上帝视角的一整条，每个选中
//!   的角色一条。默认不含心声与私语（[`god_view`]）。模型预填，用户确认后保存。
//!
//! # 重新写入 = 更新
//!
//! 每条章节记忆都记了来源（`chapter_memories`：哪一章、哪个角色、哪种方式）。
//! 统一写入再写一次时找到上次那条去加修订；分视角再写一次时，上次从这一章写出的
//! 记忆也在「已记录记忆」里，模型点名或字面相似就更新它们。

use dio_core::memory::{
    visible_turns, ActiveMemoryHeadSource, Categories, CharacterMemoryRepository,
    CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey, MemoryContent, MemoryId,
    MemoryStatus, NewRevision, SceneTrail, SourceRef, TurnPrivacy, WriteAuthority, WriteMode,
};
use dio_core::placeholder::CastNames;
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{TranscriptStore, TurnRecord};
use dio_core::CharacterCard;
use dio_llm::{ChatModel, ChatRequest, ExtractionRequest, WriteModel};
use dio_store::{ChapterLine, ChapterMemoryMode, SqliteCharacterMemoryRepository};

use crate::prompt_templates::{render_fresh, CHAPTER_SUMMARY, CHAPTER_UNIFIED_MEMORY};

/// 一次摘要或统一记忆最多读多少字的原文。超出的部分从中间截掉并注明 ——
/// 宁可少读，不要整段请求被拒。
pub const MAX_SOURCE_CHARS: usize = 24_000;

/// 一句原文渲染成「名字：正文」。
fn line_text(speaker: &CharacterId, body: &str, names: &CastNames) -> String {
    let name = names.get(speaker).map(str::to_owned).unwrap_or_else(|| {
        if speaker.is_user() {
            "玩家".to_owned()
        } else {
            speaker.as_str().to_owned()
        }
    });
    format!("{name}：{}", body.trim())
}

/// 整段原文，超长时截中间。
#[must_use]
pub fn render_source(lines: &[ChapterLine], names: &CastNames) -> String {
    let all: Vec<String> = lines
        .iter()
        .map(|l| line_text(&l.speaker, &l.body, names))
        .collect();
    let joined = all.join("\n");
    if joined.chars().count() <= MAX_SOURCE_CHARS {
        return joined;
    }
    let half = MAX_SOURCE_CHARS / 2;
    let head: String = joined.chars().take(half).collect();
    let tail: String = joined
        .chars()
        .rev()
        .take(half)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}\n……（中间略）……\n{tail}")
}

/// 上帝视角的原文：默认去掉私语、剥掉心声；`include_private` 时原样。
#[must_use]
pub fn god_view(
    lines: Vec<ChapterLine>,
    privacy: &TurnPrivacy,
    include_private: bool,
) -> Vec<ChapterLine> {
    if include_private {
        return lines;
    }
    lines
        .into_iter()
        .filter(|l| {
            privacy
                .row(l.turn.as_str())
                .map_or(true, |row| row.audience.is_none())
        })
        .filter_map(|mut l| {
            if dio_core::memory::has_inner_voice(&l.body) {
                l.body = dio_core::memory::strip_inner_voice(&l.body);
            }
            (!l.body.trim().is_empty()).then_some(l)
        })
        .collect()
}

fn ask(model: &dyn ChatModel, system: &str, user: &str) -> Result<String, String> {
    use dio_core::render::{RenderedInput, RenderedSegment};
    let input = RenderedInput {
        segments: vec![
            RenderedSegment {
                label: "chapter.system".into(),
                text: system.to_owned(),
                speaker: None,
            },
            RenderedSegment {
                label: "chapter.source".into(),
                text: user.to_owned(),
                speaker: None,
            },
        ],
    };
    let reply = model
        .reply(&ChatRequest::new(&input))
        .map_err(|e| e.to_string())?;
    let text = reply.text.trim().to_owned();
    if text.is_empty() {
        return Err("模型没有给出内容".to_owned());
    }
    Ok(text)
}

/// 预填一章的摘要。
///
/// `children` 是下级章节的（标题，摘要）。下级都写好了摘要时只读下级摘要（省钱），
/// 否则读原文。
pub fn draft_summary(
    model: &dyn ChatModel,
    title: &str,
    lines: &[ChapterLine],
    children: &[(String, String)],
    names: &CastNames,
) -> Result<String, String> {
    let system = render_fresh(&CHAPTER_SUMMARY, &[("title", title)]);
    let use_children = !children.is_empty() && children.iter().all(|(_, s)| !s.trim().is_empty());
    let user = if use_children {
        let mut out = String::from("【下级各节摘要】\n");
        for (t, s) in children {
            out.push_str(&format!("## {t}\n{}\n", s.trim()));
        }
        out
    } else {
        format!("【原文】\n{}", render_source(lines, names))
    };
    ask(model, &system, &user)
}

/// 预填一条统一记忆（上帝视角）。`lines` 应已经过 [`god_view`]。
pub fn draft_unified_memory(
    model: &dyn ChatModel,
    who: &CharacterId,
    cast: &[CharacterId],
    lines: &[ChapterLine],
    names: &CastNames,
) -> Result<String, String> {
    let me = dio_llm::prompt::placeholder(who, names);
    let system = render_fresh(&CHAPTER_UNIFIED_MEMORY, &[("self", me.as_str())]);
    let mut user = String::from("【可用占位符】\n");
    for id in cast {
        user.push_str(&format!("- {}\n", dio_llm::prompt::placeholder(id, names)));
    }
    user.push_str(&format!(
        "\n【这一段经过】\n{}",
        render_source(lines, names)
    ));
    ask(model, &system, &user)
}

/// 保存（或更新）一条统一记忆。返回记忆 id 与「是不是更新了旧的」。
///
/// 同一章、同一角色已有一条统一记忆且还在时，加修订；否则新写一条。两种都记来源。
pub fn save_unified(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    body: &str,
    include_private: bool,
) -> Result<(MemoryId, bool), String> {
    let body = body.trim();
    if body.is_empty() {
        return Err("记忆内容为空".to_owned());
    }
    crate::self_write::check_body(body).map_err(|e| format!("这条记忆的写法读不懂：{e}"))?;
    let existing = repo
        .chapter_memory_links(
            session,
            Some(chapter),
            Some(character),
            Some(ChapterMemoryMode::Unified),
        )
        .map_err(|e| e.to_string())?;
    let scope = CharacterMemoryScope::new(session.clone(), character.clone());
    let alive: Vec<MemoryId> = repo
        .memories_for(&scope)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|m| m.status == MemoryStatus::Active)
        .map(|m| m.id)
        .collect();
    let previous = existing
        .iter()
        .map(|l| MemoryId::new(l.memory.clone()))
        .find(|id| alive.contains(id));

    let content = MemoryContent::with_subject_ref(body, 1, Categories::empty(), None);
    let (id, updated) = match previous {
        Some(id) => {
            let mut provenance = dio_core::memory::RevisionProvenance::unknown();
            provenance.write_mode = WriteMode::Update;
            provenance.write_reason = Some(format!("章节 {chapter} 重新统一写入"));
            repo.add_revision(
                &id,
                NewRevision::with_provenance(content, WriteAuthority::SlashCommand, provenance),
            )
            .map_err(|e| format!("更新记忆失败：{e}"))?;
            (id, true)
        }
        None => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            //  时钟在有的机器上是粗粒度的：同一刻连写两次（删了马上重写）会撞同一个
            //  键，存储层按「同键不同内容」拒掉。进程内再加一个序号。
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let key = format!(
                "chapter_unified/1:{}:{chapter}:{}:{nanos}:{seq}",
                session.as_str(),
                character.as_str()
            );
            let source = SourceRef::new(
                session.clone(),
                OutputAttemptId::new(key.clone()),
                character.clone(),
            );
            let write = ForceWrite::new(scope, content, WriteAuthority::SlashCommand, vec![source]);
            let result = repo
                .force_write(write, ForceWriteIdempotencyKey::new(key))
                .map_err(|e| format!("写入记忆失败：{e}"))?;
            (result.memory, false)
        }
    };
    repo.link_chapter_memory(
        chapter,
        id.as_str(),
        character,
        ChapterMemoryMode::Unified,
        include_private,
    )
    .map_err(|e| e.to_string())?;
    Ok((id, updated))
}

/// 一次各自写入的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EachOutcome {
    /// 新写的记忆。
    pub created: Vec<MemoryId>,
    /// 加了修订的旧记忆。
    pub updated: Vec<MemoryId>,
}

/// 这个角色此刻的视角：经过的场景、现在的位置、私密记录、是不是一屋。
pub fn trail_for(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
) -> SceneTrail {
    let stops = repo.scene_trail(session, character).unwrap_or_default();
    let present = repo
        .all_character_states(session)
        .ok()
        .and_then(|rows| rows.into_iter().find(|(id, _, _)| id == character))
        .map(|(_, _, pos)| pos.scene_path())
        .unwrap_or_default();
    let privacy = repo.load_turn_privacy(session).unwrap_or_default();
    let one_room = repo.scene_map_is_empty(session.as_str()).unwrap_or(false);
    SceneTrail::new(stops, present)
        .with_privacy(privacy)
        .with_one_room(one_room)
}

/// 分视角写入的一条草稿：模型预填，用户确认（可改、可去掉）之后才保存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EachDraft {
    /// 预填的正文（占位符写法）。
    pub body: String,
    /// 要更新的旧记忆与它现在的正文；`None` = 新写一条。
    pub target: Option<(MemoryId, String)>,
    /// 这条依据的发言。
    pub cites: Vec<dio_core::transcript::TurnId>,
}

/// 用户确认过的一条，交回来保存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EachItem {
    /// 最终正文。
    pub body: String,
    /// 要更新的旧记忆；`None` = 新写一条。
    pub target: Option<MemoryId>,
    /// 依据的发言。
    pub cites: Vec<dio_core::transcript::TurnId>,
}

/// 分视角预填：按这个角色自己的视角，从这一章提取，先核对相似条目。不写库。
///
/// 不动自动提取的水位线：章节写入是另一件事，平时那条线照常走。
pub fn draft_each<M: WriteModel + ?Sized>(
    repo: &SqliteCharacterMemoryRepository,
    model: &M,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    card: Option<&CharacterCard>,
    names: &CastNames,
) -> Result<Vec<EachDraft>, String> {
    let wanted: std::collections::HashSet<String> = repo
        .chapter_lines(chapter)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| l.turn.as_str().to_owned())
        .collect();
    let all: Vec<TurnRecord> = repo
        .recent_turns(session, crate::extract::BACKLOG_FETCH_LIMIT)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|t| wanted.contains(t.id.as_str()))
        .collect();
    let trail = trail_for(repo, session, character);
    let perceived = trail.perceive(character, all);
    let segment: Vec<&TurnRecord> = visible_turns(character, &perceived, &trail);
    if segment.is_empty() {
        return Ok(Vec::new());
    }

    let scope = CharacterMemoryScope::new(session.clone(), character.clone());
    let known = crate::extract::known_heads(repo, &scope).map_err(|e| e.to_string())?;
    let known_refs: Vec<&str> = known.iter().map(|(_, b)| b.as_str()).collect();
    let request = ExtractionRequest {
        scope: &scope,
        turns: &segment,
        known: &known_refs,
        card,
        marks: &[],
        names,
    };
    crate::world_activity::record_llm_activity();
    let extraction = model
        .extract(&request)
        .map_err(|e| format!("写入模型出错：{e}"))?;

    let mut out = Vec::new();
    for proposal in extraction.proposals {
        let trimmed = proposal.body.trim().to_owned();
        if trimmed.is_empty() || known.iter().any(|(_, k)| k.trim() == trimmed) {
            continue;
        }
        let target = crate::memory_merge::update_target(&trimmed, proposal.replaces, &known)
            .and_then(|id| known.iter().find(|(k, _)| *k == id).cloned());
        let cites = proposal
            .cites
            .iter()
            .filter_map(|i| segment.get(*i).map(|t| t.id.clone()))
            .collect();
        out.push(EachDraft {
            body: trimmed,
            target,
            cites,
        });
    }
    Ok(out)
}

/// 保存用户确认过的分视角记忆：有目标的加修订，没有的新写；都记来源。
pub fn save_each(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    items: &[EachItem],
) -> Result<EachOutcome, String> {
    let scope = CharacterMemoryScope::new(session.clone(), character.clone());
    let alive: Vec<MemoryId> = repo
        .memories_for(&scope)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|m| m.status == MemoryStatus::Active)
        .map(|m| m.id)
        .collect();
    let mut out = EachOutcome::default();
    for item in items {
        let body = item.body.trim();
        if body.is_empty() {
            continue;
        }
        crate::self_write::check_body(body).map_err(|e| format!("这条记忆的写法读不懂：{e}"))?;
        let content = MemoryContent::with_subject_ref(body, 1, Categories::empty(), None);
        let mut provenance = dio_core::memory::RevisionProvenance::unknown();
        provenance.source_turn = item.cites.first().cloned();
        provenance.write_reason = Some(format!("章节 {chapter} 分视角写入"));
        match item.target.as_ref().filter(|id| alive.contains(id)) {
            Some(id) => {
                provenance.write_mode = WriteMode::Update;
                repo.add_revision(
                    id,
                    NewRevision::with_provenance(content, WriteAuthority::SlashCommand, provenance),
                )
                .map_err(|e| format!("更新记忆失败：{e}"))?;
                if !out.updated.contains(id) {
                    out.updated.push(id.clone());
                }
            }
            None => {
                let key = format!(
                    "chapter_each/1:{}:{chapter}:{}:{}",
                    session.as_str(),
                    character.as_str(),
                    blake_ish(body)
                );
                let mut sources: Vec<SourceRef> = item
                    .cites
                    .iter()
                    .map(|t| {
                        SourceRef::new(
                            session.clone(),
                            OutputAttemptId::new(t.as_str()),
                            character.clone(),
                        )
                    })
                    .collect();
                if sources.is_empty() {
                    sources.push(SourceRef::new(
                        session.clone(),
                        OutputAttemptId::new(key.clone()),
                        character.clone(),
                    ));
                }
                let write = ForceWrite::new(
                    scope.clone(),
                    content,
                    WriteAuthority::SlashCommand,
                    sources,
                );
                let result = repo
                    .force_write(write, ForceWriteIdempotencyKey::new(key))
                    .map_err(|e| format!("写入记忆失败：{e}"))?;
                out.created.push(result.memory);
            }
        }
    }
    for id in out.created.iter().chain(out.updated.iter()) {
        repo.link_chapter_memory(
            chapter,
            id.as_str(),
            character,
            ChapterMemoryMode::Each,
            false,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// 预填后不经确认全部保存（测试用；界面总是先确认）。
pub fn write_each<M: WriteModel + ?Sized>(
    repo: &mut SqliteCharacterMemoryRepository,
    model: &M,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    card: Option<&CharacterCard>,
    names: &CastNames,
) -> Result<EachOutcome, String> {
    let drafts = draft_each(repo, model, session, chapter, character, card, names)?;
    let items: Vec<EachItem> = drafts
        .into_iter()
        .map(|d| EachItem {
            body: d.body,
            target: d.target.map(|(id, _)| id),
            cites: d.cites,
        })
        .collect();
    save_each(repo, session, chapter, character, &items)
}

/// 幂等键里用的短指纹（FNV-1a）。
fn blake_ish(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 一个角色的记忆里，哪些出自章节（memory id → (章节 id, 方式)）。
pub fn sources_of(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
) -> Result<Vec<dio_store::ChapterMemoryLink>, String> {
    repo.chapter_memory_links(session, None, Some(character), None)
        .map_err(|e| e.to_string())
}

#[allow(unused_imports)]
use ActiveMemoryHeadSource as _;

/// 用写入那一路的对话模型跑 `f`（摘要、统一记忆的预填）。thinking 关：要的是一段
/// 写好的文字，不是一个想很久的答案。
#[cfg(feature = "llm-http")]
pub fn with_write_chat<R>(
    settings: &crate::config::Settings,
    f: impl FnOnce(&dyn ChatModel) -> Result<R, String>,
) -> Result<R, String> {
    let hub = settings.build_hub().map_err(|e| e.to_string())?;
    let model = hub
        .http_chat_model_with(
            &dio_llm::Role::write(),
            dio_llm::ThinkingPolicy::Off,
            Some(settings.write_sampling.request_options()),
        )
        .map_err(|e| e.to_string())?;
    f(&model)
}

/// 离线构建：确定性桩模型走同一条路。
#[cfg(not(feature = "llm-http"))]
pub fn with_write_chat<R>(
    _settings: &crate::config::Settings,
    f: impl FnOnce(&dyn ChatModel) -> Result<R, String>,
) -> Result<R, String> {
    f(&dio_llm::StubChatModel::new())
}

/// 用写入那一路的提取模型做一次分视角预填（不写库）。
#[cfg(feature = "llm-http")]
pub fn draft_each_with_settings(
    settings: &crate::config::Settings,
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    card: Option<&CharacterCard>,
    names: &CastNames,
) -> Result<Vec<EachDraft>, String> {
    let hub = settings.build_hub().map_err(|e| e.to_string())?;
    let model = hub
        .http_write_model_with(
            &dio_llm::Role::write(),
            Some(settings.write_sampling.request_options()),
        )
        .map_err(|e| e.to_string())?;
    draft_each(repo, &model, session, chapter, character, card, names)
}

/// 离线构建：桩模型。
#[cfg(not(feature = "llm-http"))]
pub fn draft_each_with_settings(
    _settings: &crate::config::Settings,
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    chapter: &str,
    character: &CharacterId,
    card: Option<&CharacterCard>,
    names: &CastNames,
) -> Result<Vec<EachDraft>, String> {
    draft_each(
        repo,
        &dio_llm::StubWriteModel::new(),
        session,
        chapter,
        character,
        card,
        names,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::PrivacyRow;
    use dio_core::transcript::TurnId;

    fn line(id: &str, who: &str, body: &str) -> ChapterLine {
        ChapterLine {
            turn: TurnId::new(id),
            seq: 0,
            speaker: CharacterId::new(who),
            body: body.to_owned(),
            cluster: String::new(),
        }
    }

    #[test]
    fn the_god_view_drops_whispers_and_inner_voice_by_default() {
        let privacy = TurnPrivacy::new([(
            "T-2".to_owned(),
            PrivacyRow {
                audience: Some(vec![CharacterId::new("char_00000001")]),
                inner_readers: vec![],
            },
        )]);
        let lines = vec![
            line("T-1", "user_00000001", "你好。#其实我很怕#"),
            line("T-2", "user_00000001", "悄悄话"),
            line("T-3", "char_00000001", "嗯。"),
        ];
        let plain = god_view(lines.clone(), &privacy, false);
        assert_eq!(plain.len(), 2);
        assert!(!plain[0].body.contains("其实我很怕"));
        let full = god_view(lines, &privacy, true);
        assert_eq!(full.len(), 3);
    }

    #[test]
    fn a_long_source_is_cut_in_the_middle() {
        let long = "字".repeat(MAX_SOURCE_CHARS);
        let lines = vec![
            line("T-1", "char_00000001", &long),
            line("T-2", "char_00000001", "尾巴"),
        ];
        let text = render_source(&lines, &CastNames::empty());
        assert!(text.contains("中间略"));
        assert!(text.ends_with("尾巴"));
    }
}
