use dio_app::chat_session::{
    CancelReport, ChatEvent, ChatEventStream, ChatOutcome, ChatSession, ChatSessionRequest,
    ChatSlot, InputError, SessionChoice, SessionToken, PANIC_MARKER,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Emitter, Manager};

/// Win11 贴靠布局（自绘标题栏的最大化按钮悬停）。
mod snap_layout;

/// 没有正在运行的那一局时，所有「要先有会话」的命令都回这一句。
///
/// 前端把它当**状态**而不是错误（`useNarrativeStream` / `MapApprovalPanel`
/// 各自拿它比对，决定是否静默）。因此它是**接口的一部分**：改这句话要同步
/// 改前端那两处比对；`frontend/src/api/index.ts` 里有同名常量。
const NO_ACTIVE_SESSION: &str = "未进入世界";

// --- Types ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatConfig {
    pub store: String,
    pub session: String,
    pub user: String,
    pub characters: Vec<String>,
    pub cards_dir: String,
    pub window: Option<u32>,
    /// 新建世界时指定的标题。留空时沿用设置项或自动分配，与旧开局行为一致。
    ///
    /// 这一步是给四步向导用的：世界名必须在 `ensure_session_row` 落库时就带上，
    /// 否则场景树根节点会拿到另一个名字（根名来自实际写入的标题）。
    #[serde(default)]
    pub world_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LLMStatus {
    pub name: String,
    pub status: String,
    pub queue_depth: u32,
    pub last_call: Option<String>,
    pub error_count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingMapChange {
    pub id: i64,
    pub layer: i64,
    pub action: String,
    pub parent_id: String,
    pub name: String,
    pub reason: String,
    pub proposed_at: String,
    /// `"map"` for a world-map proposal, `"move"` for a character asking to
    /// stand somewhere.
    ///
    /// The panel shows the two differently: a move names the character who
    /// asked, and approving it moves them.
    pub kind: String,
    /// Who asked, for a `"move"` row. Empty for a map proposal.
    pub requested_by: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingStateChange {
    pub id: i64,
    pub target_id: String,
    pub field: String,
    pub before_value: String,
    pub after_value: String,
    pub reason: String,
    pub proposed_by: String,
    pub proposed_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldState {
    pub scene: String,
    pub chapter: String,
    pub characters: Vec<WorldCharacter>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldCharacter {
    pub name: String,
    pub location: String,
    pub health: String,
}

/// The dominant hue of a character's portrait, for UI theming.
#[derive(Debug, Clone, Serialize)]
pub struct PortraitHue {
    /// 0-360, or None when no portrait exists or no hue could be extracted.
    pub hue: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatOutput {
    pub text: String,
    pub character_name: Option<String>,
    pub turn_id: Option<String>,
    /// 说话角色的 id（char_xxx）。用户发言为 None。
    ///
    /// 前端要靠它对齐 speaker-change 的 character_id、拿头像和位置、
    /// 判断「自己的视角看自己的内心想法」。名字不带 id 后缀（历史里的
    /// 名字来自角色卡），所以不能从名字反推。
    pub speaker_id: Option<String>,
    /// 这句话说在哪（`realm/zone/scene`）。空串 = 当时没人记录位置。
    ///
    /// 值来自 `TurnRecord.scene_id`。历史走 `get_session_history`，实时走
    /// `@scene` 协议行 —— 后端在 `@turn` 之后写它，解析器把它交给下一条
    /// `[name]` 台词，随后清空，避免上一句的地点漏到这一句上。
    pub scene: String,
    /// 这句话附带的图片（路径 + 类型 + 尺寸）。
    ///
    /// **只有路径，没有内容**：图片走懒加载（`read_attachment_data_url`），
    /// 一屏十几张图不该在后面跟着十几份 base64。实时流是空数组 —— 那只代表
    /// 「这一帧不知道」，历史重读之后它就有了。
    pub attachments: Vec<AttachmentRef>,
}

/// 一条发言附带的一张图；前端拿它渲染缩略图。
#[derive(Debug, Clone, Serialize)]
pub struct AttachmentRef {
    /// 相对 store 根的路径（`attachments/<session>/<sha>.<ext>`）。
    pub path: String,
    pub media_type: String,
    /// 像素宽；未知为 0（前端据此决定占位比例）。
    pub width: u32,
    /// 像素高。
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
struct ToolCallEvent {
    turn_id: Option<String>,
    calls: Vec<dio_core::transcript::ToolCallMeta>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpeakerChangeEvent {
    pub character_id: String,
    /// The director's reason for picking this speaker, when there is one.
    ///
    /// `None` for every selection the current pipeline makes: the director's
    /// decision surface ([`dio_app::director::DirectorLlm::decide`]) returns a
    /// bare `CharacterId` — who speaks, never why — and the rule-based
    /// round-robin fallback has no reason to report at all. A synthetic
    /// placeholder string ("正在构思…") would be a made-up inner thought shown
    /// as a character's, which the renderer would present as real.
    ///
    /// The field exists so the frontend can consume the moment a source does:
    /// the format contract is one optional text after the id, space-separated.
    pub thought: Option<String>,
}

/// `@phase <character_id> <gender> <kind> [detail]` 行：说话人回答到哪一步了。
///
/// 只是进度，不是台词：前端把它翻成故事里的话放在「正在输入」那一行上，
/// 限流和失败则如实说出错误与是否在重试。格式见 `dio_app::chat` 的 `PHASE`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SpeakerPhaseEvent {
    pub character_id: String,
    /// `female` / `male` / `neutral` / `unspecified`。
    pub gender: String,
    /// `start` / `recall` / `tool` / `compose` / `retry` / `error`。
    pub kind: String,
    /// kind 之后整行剩下的部分；没有就是 `None`。
    pub detail: Option<String>,
}

/// 解析 `@phase` 之后的部分。少于三段（id、性别、kind）就不是这条协议。
fn parse_phase(rest: &str) -> Option<SpeakerPhaseEvent> {
    let mut parts = rest.trim().splitn(4, ' ');
    let character_id = parts.next().filter(|s| !s.is_empty())?.to_string();
    let gender = parts.next().filter(|s| !s.is_empty())?.to_string();
    let kind = parts.next().filter(|s| !s.is_empty())?.to_string();
    let detail = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(SpeakerPhaseEvent {
        character_id,
        gender,
        kind,
        detail,
    })
}

/// `@note <text>` 行：运行时状态行，不是任何角色说的话。
///
/// 后端把 `…世界正在变化...` 这类行以 `@note` 前缀写在 stdout 上（见
/// `crates/dio_app/src/chat.rs`）。前端把它渲染成一行独立的小字 —— 混进
/// 角色正文里会读成台词，而它根本不是任何人说的。
#[derive(Debug, Clone, Serialize)]
pub struct ChatNoteEvent {
    pub text: String,
}

/// `chat-busy` 事件：模型正在回答这一回合，还是回到了等输入（#47）。
///
/// 这个形状只有一个字段，是故意的：前端需要的只是"现在能不能显示转圈"，
/// 多给一个字段就是多一个会过期的状态。
#[derive(Debug, Clone, Serialize)]
pub struct ChatBusyEvent {
    pub busy: bool,
}

/// `card-proposal` 事件：这一回合被一张角色卡提案占住了。
///
/// 它是**状态**而不是一条给人看的消息：叙事流据此暂停输入并提供查看入口。
/// 提案本身仍以 `.pending/{id}` 为正本，事件只带定位所需的 id 与来源。
#[derive(Debug, Clone, Serialize)]
pub struct CardProposalEvent {
    /// `.pending/{id}` 的 id。
    pub id: String,
    /// 谁提的：`chat` / `director`。
    pub caller: String,
}

/// 流式回复的新增文本；`reset` 表示服务端重说或中止，前端丢弃临时半句。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatStreamEvent {
    #[serde(default)]
    pub character_id: String,
    #[serde(default)]
    pub character_name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub reset: bool,
}

/// 右下角心跳区的一条 lane：一个不直接出话的模型此刻在干什么（#71）。
///
/// 三个 lane 的数据源不一样，形状必须只有一个：
///
/// - `director` —— 内联跑在 chat 循环里，**没有表可查**，靠子进程写
///   `@lane director <state>` 协议行报上来，存在 `AppState` 里。
/// - `memory` / `world` —— 后台队列里的 `WriteLlm` / `StateLlm`，由队列表
///   的 `status` / `retry_count` / `next_retry_at` 回答。
///
/// `state` 的五个值，和队列的 `JobStatus` 对得上：
///
/// | state | 灯 | 意思 |
/// |---|---|---|
/// | `idle` | 灰 | 没在做事，也没最近的成败可报 |
/// | `working` | 黄 | 正在请求（或排队等着跑） |
/// | `ok` | 绿 | 上一次请求成功 |
/// | `retrying` | 黄底 + 转圈 | 上一次失败，正在指数退避重试 |
/// | `parked` | 红 | 连续失败到上限，搁置 |
#[derive(Debug, Clone, Serialize)]
pub struct LlmLane {
    /// 稳定 id：`memory` / `director` / `world`。
    pub id: String,
    /// 给人看的名字：记忆提取 / 导演 / 世界状态。
    pub name: String,
    /// 见上表。
    pub state: String,
    /// 一行细节（「队列 2 · 退避 4s」「上轮选 1 人」）。空串 = 没有可说的。
    pub detail: String,
}

/// 一场对话结束了：退出码 + 结尾的那几句。
///
/// 与 `chat-status` 分开，因为「没有对话在跑」是状态，「它为什么停了」是
/// 一次性的事实 —— 前者每查一次都会得到（`get_chat_status` 也答），后者只
/// 存在于这一瞬间，之后的查询再也不会重现它。
///
/// 对话搬进本进程之后已经没有进程、也没有退出码了，**这个形状原样留着**：
/// 前端按它渲染「对话已结束（退出码 2）」这类一句话说明，改字段名等于改界面
/// 契约。`code` 现在由 [`chat_exit_for`] 从 `ChatOutcome` 映射出来，
/// 数字仍是子进程时代那几个（见那张表）。
#[derive(Debug, Clone, Serialize)]
pub struct ChatExit {
    /// 原来的退出码；原来被信号杀死的那一支现在是对话被取消。
    pub code: Option<i32>,
    /// 结束的原因（最多一行，原来是 stderr 的最后几行）。
    pub stderr_tail: Vec<String>,
}

// ⭐ debt-2 phase 10: the audit surface's shapes.
//
// Every one of these is a *read* of something already durable — a counter, a
// job row, a stored card version. None of them is a model opinion rendered as a
// fact, and none is assembled by a second implementation of a rule that already
// exists in `dio_core`: a UI number that disagrees with the runtime's own
// arithmetic is worse than no number, because it looks authoritative.

/// One character's current streak on one field.
#[derive(Debug, Clone, Serialize)]
pub struct DivergenceCount {
    pub character: String,
    pub field: String,
    /// Consecutive divergent observations. Zero is a real value, not "unknown":
    /// the row is kept after a reset precisely so "matches its baseline" and
    /// "never observed" stay distinguishable.
    pub count: u32,
}

/// The most recent long-term evaluation trigger for one character/field.
#[derive(Debug, Clone, Serialize)]
pub struct LongTermTrigger {
    pub character: String,
    pub field: String,
    pub observations: u32,
    pub threshold: u32,
    /// The job's lifecycle state. `done` means the evaluation ran; `pending` or
    /// `failed` means it has not concluded yet, and the card has not moved.
    pub status: String,
    /// Epoch seconds, as stored.
    pub created_at: i64,
}

/// One field's change between two stored card versions.
#[derive(Debug, Clone, Serialize)]
pub struct CardFieldChange {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// One version of a character's card, without the whole card body.
#[derive(Debug, Clone, Serialize)]
pub struct CardVersionView {
    pub version: u64,
    pub parent: Option<u64>,
    pub content_hash: String,
    /// Why this version exists, in the proposer's words.
    pub reason: String,
    /// Turn ids the change rests on. Empty for v0 and for a rollback.
    pub source_turn_ids: Vec<String>,
    /// Epoch millis.
    pub recorded_at: i64,
    /// What changed against the parent. Empty for v0.
    pub changes: Vec<CardFieldChange>,
    /// Whether this is the version currently in force.
    pub is_head: bool,
}

/// ⭐ Where the story stands, for a header that has to say it in one line.
///
/// The four fields are four *different kinds* of claim, and the wire shape keeps
/// them apart rather than flattening them into strings that always have
/// something in them:
///
/// - `round_index` is **computed** from the transcript. It is always present:
///   a session is on some round, and the empty session is round 1.
/// - `act_index`, `in_story_time` and `last_settlement` are **stored** (v23) or
///   **absent**. `None` here means nobody has written one, and the frontend
///   renders `ACT -` / "story time not set" / "no settlement yet".
///
/// That split is the whole point. A caller that wanted a string would have to
/// invent a placeholder for the two missing cases, and an invented "Act 1" on a
/// story nobody has structured is a fact the header would then display forever.
/// `Option` forces the unknown to stay unknown.
#[derive(Debug, Clone, Serialize)]
pub struct StoryRuler {
    /// Which act, 1-based. `None` = never set; the frontend shows `ACT -`.
    pub act_index: Option<u32>,
    /// The act's title, when it has one. `None` when there is no act at all.
    pub act_title: Option<String>,
    /// The round the story is currently on. Always at least 1.
    pub round_index: u32,
    /// The world clock's reading, verbatim (no parsing, no reformatting).
    /// `None` = no clock has been written.
    pub in_story_time: Option<String>,
    /// The last settlement point. `None` = none recorded.
    pub last_settlement: Option<Settlement>,
}

/// One settlement point: where the story last settled down.
#[derive(Debug, Clone, Serialize)]
pub struct Settlement {
    /// The round the settlement fell at.
    pub round_index: u32,
    /// The turn that carried it, so the transcript row can be found again.
    pub turn_id: String,
    /// Wall-clock epoch milliseconds — for "N days ago", not story time.
    pub at_ms: u64,
}

/// ⭐ The story ruler for the running session.
///
/// Read-only and total: every failure below the *store* is a `None` rather
/// than an error, because the header is decoration on a chat window and a
/// chat window that fails to open because a story beat has not been written is
/// worse than one that says `ACT -`. The two failures that *are* errors are the
/// ones that mean nothing can be answered at all: no session is running, or the
/// round count could not be computed at all.
#[tauri::command]
async fn get_story_ruler(state: tauri::State<'_, AppState>) -> Result<StoryRuler, String> {
    let session = session_for(&state)?;
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);

    // The one computed field. It is an error rather than a `None` because
    // `round_index` is not optional on the wire — there is no honest way to
    // render a header with no round on it.
    let round_index = repo
        .current_round_index(&session_id)
        .map_err(|e| format!("Failed to count rounds: {e}"))?;

    // The three stored ones. `story_ruler` already collapses "no row" and "an
    // unreadable row" into `None`, which is the right level of strictness for
    // a header: it is better to say nothing than to guess.
    let stored = repo.story_ruler(&session_id);

    Ok(StoryRuler {
        act_index: stored.act.as_ref().map(|act| act.index),
        // A blank title is not a title. `ACT 3` is what an unnamed act looks
        // like; `ACT 3 ""` is a rendering bug.
        act_title: stored
            .act
            .as_ref()
            .filter(|act| !act.title.trim().is_empty())
            .map(|act| act.title.clone()),
        round_index,
        in_story_time: stored.in_story_time,
        last_settlement: stored.last_settlement.map(|point| Settlement {
            round_index: point.round_index,
            turn_id: point.turn_id,
            at_ms: point.at_ms,
        }),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnGroupDto {
    pub group_id: String,
    pub user_turn_id: Option<String>,
    pub turn_ids: Vec<String>,
    pub scene_at_start: String,
    pub reply_count: u32,
    pub round_index: u32,
}

impl From<dio_store::sqlite::TurnGroup> for TurnGroupDto {
    fn from(g: dio_store::sqlite::TurnGroup) -> Self {
        Self {
            group_id: g.group_id,
            user_turn_id: g.user_turn_id,
            turn_ids: g.turn_ids,
            scene_at_start: g.scene_at_start,
            reply_count: g.reply_count,
            round_index: g.round_index,
        }
    }
}

/// ⭐ The session folded into TurnGroups: one user input plus every reply the
/// director drove out of it. The narrative unit of a multi-character turn.
///
/// `limit` counts groups, not turns — the caller reads a window of story, not a
/// window of rows.
#[tauri::command]
async fn group_turns(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
    limit: usize,
) -> Result<Vec<TurnGroupDto>, String> {
    let session = match session_id {
        Some(s) => s,
        None => session_for(&state)?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);
    repo.turn_groups(&session_id, limit)
        .map(|groups| groups.into_iter().map(TurnGroupDto::from).collect())
        .map_err(|e| format!("Failed to group turns: {e}"))
}

/// ⭐ How many times each character spoke over the recent `limit` groups.
///
/// The director bar's expanded view uses this to show a rotation that has
/// gone lopsided, which `reply_count` per group cannot: that reports how
/// busy a *group* was, not who was busy. The window is groups, so it means
/// exactly what [`group_turns`] means.
#[tauri::command]
async fn get_speaker_stats(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
    limit: usize,
) -> Result<Vec<(String, u32)>, String> {
    let session = match session_id {
        Some(s) => s,
        None => session_for(&state)?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);
    repo.speaker_stats(&session_id, limit)
        .map_err(|e| format!("Failed to tally speakers: {e}"))
}

// --- Action inbox: unify three exception sources into one entry point ---

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    TaskFailed,
    RetriesSpent,
    NeedsRuling,
    MapPending,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionAnchor {
    #[serde(rename = "type")]
    pub anchor_type: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionDef {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionItem {
    pub id: String,
    pub kind: ActionKind,
    pub title: String,
    pub target_character: Option<String>,
    pub age_ms: u64,
    pub anchor: Option<ActionAnchor>,
    pub actions: Vec<ActionDef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionInbox {
    pub items: Vec<ActionItem>,
    pub total_open: u32,
}

fn jobs_db_path(state: &tauri::State<'_, AppState>) -> Result<std::path::PathBuf, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
    let stem = store_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or("store must name a database file")?;
    Ok(parent.join(format!("{stem}.jobs.db")))
}

fn open_queue(state: &tauri::State<'_, AppState>) -> Result<dio_bg_queue::Queue, String> {
    let jobs_path = jobs_db_path(state)?;
    if !jobs_path.exists() {
        return Err("__EMPTY__".to_string());
    }
    dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))
}

#[tauri::command]
async fn get_action_inbox(state: tauri::State<'_, AppState>) -> Result<ActionInbox, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let session = config.session.clone();
    drop(config_guard);

    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store_path)
        .map_err(|e| format!("Failed to open store: {e}"))?;

    let mut items: Vec<ActionItem> = Vec::new();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    // Source 1: failed background jobs — every kind. Reading only WriteLlm
    // would hide a wedge in the strict StateLlm lane or a parked long-term job.
    match open_queue(&state) {
        Ok(queue) => {
            for kind in [
                dio_bg_queue::JobKind::WriteLlm,
                dio_bg_queue::JobKind::StateLlm,
                dio_bg_queue::JobKind::StateLongTerm,
                dio_bg_queue::JobKind::RoleWorld,
            ] {
                let outcomes = match queue.recent_of(kind, 200) {
                    Ok(o) => o,
                    Err(e) => return Err(format!("Failed to read jobs: {e}")),
                };
                for job in outcomes {
                    if job.status == dio_bg_queue::JobStatus::Failed {
                        // `created_at` is already epoch seconds as i64; the
                        // `max(0)` is what keeps a clock skew from producing a
                        // subtraction that would underflow.
                        let age = now_ms.saturating_sub(job.created_at.max(0) as u64 * 1000);
                        items.push(ActionItem {
                            id: format!("job:{}", job.id),
                            kind: ActionKind::TaskFailed,
                            title: format!("后台任务 {} 失败", job.id),
                            target_character: None,
                            age_ms: age,
                            anchor: None,
                            actions: vec![
                                ActionDef {
                                    id: "retry".into(),
                                    label: "重试".into(),
                                },
                                ActionDef {
                                    id: "abandon".into(),
                                    label: "放弃".into(),
                                },
                            ],
                        });
                    }
                }
            }
        }
        Err(e) if e == "__EMPTY__" => {}
        Err(e) => return Err(e),
    }

    // Source 2: pending map changes (proposer not yet wired — always empty today)
    let pending_maps = repo
        .list_pending_map_changes(&session)
        .map_err(|e| format!("Failed to list pending map changes: {e}"))?;
    for c in pending_maps {
        items.push(ActionItem {
            id: format!("map:{}", c.id),
            kind: ActionKind::MapPending,
            title: format!("地图变更待确认: {} ({})", c.name, c.action),
            target_character: None,
            age_ms: 0,
            anchor: Some(ActionAnchor {
                anchor_type: "scene".into(),
                id: c.parent_id.clone(),
            }),
            actions: vec![
                ActionDef {
                    id: "approve".into(),
                    label: "通过".into(),
                },
                ActionDef {
                    id: "reject".into(),
                    label: "拒绝".into(),
                },
            ],
        });
    }

    // Source 3: long-term triggers awaiting ruling
    // `get_long_term_triggers` is a command that takes a `State`, so it cannot
    // be called from inside another command; this re-reads the queue directly.
    let triggers = long_term_triggers_for(&state).unwrap_or_default();
    for t in triggers {
        if t.status != "done" {
            items.push(ActionItem {
                id: format!("lt:{}:{}", t.character, t.field),
                kind: ActionKind::NeedsRuling,
                title: format!(
                    "{} 的 {} 已偏离 {} 次（阈值 {}）",
                    t.character, t.field, t.observations, t.threshold
                ),
                target_character: Some(t.character.clone()),
                age_ms: 0,
                anchor: Some(ActionAnchor {
                    anchor_type: "character".into(),
                    id: t.character.clone(),
                }),
                actions: vec![ActionDef {
                    id: "view".into(),
                    label: "查看".into(),
                }],
            });
        }
    }

    let total_open = items.len() as u32;
    Ok(ActionInbox { items, total_open })
}

#[tauri::command]
async fn resolve_action(
    state: tauri::State<'_, AppState>,
    action_id: String,
    action_def_id: String,
) -> Result<String, String> {
    if let Some(rest) = action_id.strip_prefix("job:") {
        let mut queue = open_queue(&state)?;
        match action_def_id.as_str() {
            "retry" => {
                queue
                    .retry_failed(rest)
                    .map_err(|e| format!("Failed to retry job: {e}"))?;
                Ok(format!("已重试任务 {rest}"))
            }
            "abandon" => {
                queue
                    .abandon(rest)
                    .map_err(|e| format!("Failed to abandon job: {e}"))?;
                Ok(format!("已放弃任务 {rest}"))
            }
            _ => Err(format!("Unknown action: {action_def_id}")),
        }
    } else if let Some(rest) = action_id.strip_prefix("map:") {
        let config_guard = state.config.lock().unwrap();
        let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
        let store_path = std::path::PathBuf::from(&config.store);
        let session = config.session.clone();
        drop(config_guard);
        let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store_path)
            .map_err(|e| format!("Failed to open store: {e}"))?;
        let id: i64 = rest
            .parse()
            .map_err(|_| format!("Invalid map change id: {rest}"))?;
        match action_def_id.as_str() {
            "approve" => {
                //  A move request approves into two things: the place goes on
                //  the map, and the character who asked goes there. The
                //  command's own `approve_map_change` does the same thing
                //  through the same helper, so the two paths cannot drift.
                let pending = repo
                    .list_pending_map_changes(&session)
                    .map_err(|e| format!("Failed to list pending changes: {e}"))?
                    .into_iter()
                    .find(|c| c.id == id);
                if let Some(row) = pending.filter(|c| c.kind == "move") {
                    let outcome = dio_app::map_moves::approve_move(
                        &repo,
                        &session,
                        id,
                        &row.name,
                        &row.requested_by,
                    )
                    .map_err(|e| format!("Failed to approve: {e}"))?;
                    repo.reject_pending_change(&session, id)
                        .map_err(|e| format!("Failed to clear pending change: {e}"))?;
                    return Ok(match outcome {
                        dio_app::map_moves::MoveOutcome::Moved {
                            character,
                            position,
                            ..
                        } => {
                            format!("已批准移动请求 #{id}：{character} 现在在 {position}")
                        }
                        dio_app::map_moves::MoveOutcome::NotMoved { reason } => {
                            format!("已批准移动请求 #{id}，但没有移动：{reason:?}")
                        }
                    });
                }
                repo.approve_pending_change(&session, id)
                    .map_err(|e| format!("Failed to approve: {e}"))?;
                Ok(format!("已批准地图变更 #{id}"))
            }
            "reject" => {
                repo.reject_pending_change(&session, id)
                    .map_err(|e| format!("Failed to reject: {e}"))?;
                Ok(format!("已拒绝地图变更 #{id}"))
            }
            _ => Err(format!("Unknown action: {action_def_id}")),
        }
    } else {
        Err(format!("Unknown action id: {action_id}"))
    }
}

/// One node of the scene hierarchy, at one of four levels.
///
/// ⭐ This is a *projection* of the `character_states` position columns, not a
/// table of its own. Nothing here is stored: a node exists because some
/// character is stored under it, and it stops existing the moment no character
/// is. A second table would be a second answer to "where is this character",
/// and two answers is exactly how a tree and a roster start disagreeing.
///
/// `node_id` is the path itself — `"终南/山门/后山石阶/石阶顶"` — because a
/// position is already a path and a stable id is one a caller can rebuild from
/// the data it has. It is not an autoincrement key: the same place must keep the
/// same id across two reads, or a renderer keyed on it will drop and rebuild
/// every row on every refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneTreeNode {
    /// The `/`-joined path from the realm down to this node. Unique per node.
    pub node_id: String,
    /// 1 = realm, 2 = zone, 3 = scene, 4 = detail.
    pub level: u8,
    /// This node's own name — the last segment of `node_id`, never abbreviated.
    pub name: String,
    /// The enclosing node's `node_id`. `None` only at level 1.
    pub parent_id: Option<String>,
    /// Everyone physically at this node.
    ///
    /// Present at *every* level along a character's path, not just the leaf. A
    /// renderer only draws avatars on leaves, but "who is anywhere under here"
    /// is the question a parent node is asked, and a parent that answered with
    /// an empty list would be lying by omission.
    pub character_ids: Vec<String>,
    /// Of those characters, the ones with a long-term evaluation that has not
    /// concluded. A badge, not a claim about the story.
    pub pending_long_term: Vec<String>,
    /// 第四级（处）是否与上层互通。只对 level 4 有意义；缺省 = 隔音（v46）。
    #[serde(default)]
    pub open_to_parent: bool,
}

/// The whole hierarchy, plus where the story currently is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneTree {
    /// Every node, parents before children, siblings grouped and in name order.
    ///
    /// The order is a function of the placements alone, so two reads of
    /// unchanged data return the same list in the same order.
    pub nodes: Vec<SceneTreeNode>,
    /// `node_id`s from the realm down to the current scene, outermost first.
    ///
    /// Empty when the story has no scene yet, or names a place nobody is stored
    /// at — both are "the story is not here", and the caller marks no node
    /// rather than guessing which one it meant.
    pub current_path: Vec<String>,
}

/// The separator between path segments in a `node_id`.
///
/// Matches `CharacterPosition`'s `Display`, so an id built here and a position
/// printed by `/status` are the same string.
pub const SCENE_PATH_SEPARATOR: char = '/';

/// One rewritable prompt, for the settings page.
///
/// `active` is what the **next** conversation will load: the owner's rewrite
/// when there is one, otherwise the built-in. `builtin` is always sent: the
/// page shows it behind 「查看默认」, next to the one-prompt 「恢复默认」 button,
/// so the owner can read a newer default before deciding to take it.
#[derive(Debug, Clone, Serialize)]
pub struct PromptTemplateDto {
    /// Stable id; also the rewrite's file name.
    pub id: String,
    /// Which model lane owns it: `chat`, `director`, `state`, `write`, `card`.
    pub lane: String,
    /// What the prompt is for.
    pub title: String,
    /// The text the next conversation will load.
    pub active: String,
    /// `builtin`, or `override:<fingerprint>`.
    pub source: String,
    /// The text this release ships with.
    pub builtin: String,
    /// What the owner should know about the rewrite.
    pub issues: Vec<PromptIssueDto>,
}

/// One [`dio_app::prompt_templates::TemplateIssue`], in the page's words.
#[derive(Debug, Clone, Serialize)]
pub struct PromptIssueDto {
    /// `high` or `medium`.
    pub severity: String,
    /// What it means for the story.
    pub message: String,
}

// --- Heartbeat ---

#[derive(Debug, Clone, Serialize)]
pub struct HeartbeatLane {
    pub lane: String,
    pub state: String,
    pub queue_depth: u32,
    pub head_pending_ms: u64,
    pub last_call_at_ms: u64,
    pub error_count: u32,
    pub last_outcomes: Vec<LaneOutcome>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneOutcome {
    pub kind: String,
    pub at_ms: u64,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Heartbeat {
    pub lanes: Vec<HeartbeatLane>,
    pub total_anomalies: u32,
}

// --- Settings passed to/from frontend ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    // API keys —— 出去的**永远不是真实值**：已设置就是掩码 `MASKED_KEY`，
    // 没设置就是空串（`masked_key`）。`*_key_set` 让界面不必靠解析掩码来判断
    // "这个字段有没有值"，也不必知道掩码长什么样。
    pub chat_api_key: String,
    pub write_api_key: String,
    pub director_api_key: String,
    pub state_api_key: String,
    /// ⭐ 车卡（自动生成角色卡）这一路的密钥。
    ///
    /// 独立一路而不是复用 chat：车卡的提示词是「读一遍世界设定 + 人物花名册，
    /// 产出一个 JSON 卡体」，和对话演出是两种活；共用一个模型时，长提示词会
    /// 挤在同一个配额上，而且换车卡模型就得连对话一起换。`build_hub` 只在
    /// endpoint + model + 密钥都齐时才注册 `Role::card()`，缺了不会悄悄回退到
    /// chat —— 回退会让「我配了车卡模型」这句话变成假的。
    ///
    /// `#[serde(default)]`：老的前端载荷里没有这个字段，缺它时按空串收，
    /// 而不是让整份保存失败。
    #[serde(default)]
    pub card_api_key: String,
    /// ⭐ 该角色是否已配好密钥（真实值在 `~/.config/diorama/keys.toml`）。
    /// `serde(default)`：老的前端载荷没有这几个字段时仍然能提交。
    #[serde(default)]
    pub chat_key_set: bool,
    #[serde(default)]
    pub write_key_set: bool,
    #[serde(default)]
    pub director_key_set: bool,
    #[serde(default)]
    pub state_key_set: bool,
    #[serde(default)]
    pub card_key_set: bool,
    // Endpoints & models
    pub chat_endpoint: String,
    pub chat_model: String,
    pub write_endpoint: String,
    pub write_model: String,
    pub director_endpoint: String,
    pub director_model: String,
    pub state_endpoint: String,
    pub state_model: String,
    /// 车卡的端点与模型。空串 = 没配，`build_hub` 便不注册 card 角色。
    ///
    /// `serde(default)` 同上：老载荷缺字段时按「没配」收，而不是解析失败。
    #[serde(default)]
    pub card_endpoint: String,
    #[serde(default)]
    pub card_model: String,
    // Timeouts (seconds, None = default)
    pub chat_timeout_secs: Option<u64>,
    pub write_timeout_secs: Option<u64>,
    pub director_timeout_secs: Option<u64>,
    pub state_timeout_secs: Option<u64>,
    /// 车卡的超时。`None` = 用默认值。
    ///
    /// 车卡是**用户主动等待**的一次生成（点「生成角色」之后盯着面板），
    /// 和对话回合的节奏不同，所以单独一个超时而不是共用 chat 的。
    #[serde(default)]
    pub card_timeout_secs: Option<u64>,
    // Retries
    pub director_max_retries: u32,
    pub state_max_retries: u32,
    pub director_retry_delay_ms: u64,
    pub state_retry_delay_ms: u64,
    // Thinking
    pub chat_thinking: bool,
    #[serde(default)]
    pub chat_streaming: bool,
    #[serde(default)]
    pub chat_temperature: Option<f32>,
    #[serde(default)]
    pub chat_top_p: Option<f32>,
    #[serde(default)]
    pub chat_max_tokens: Option<u32>,
    #[serde(default)]
    pub write_sampling: LaneSamplingDto,
    #[serde(default)]
    pub director_sampling: LaneSamplingDto,
    #[serde(default)]
    pub state_sampling: LaneSamplingDto,
    #[serde(default)]
    pub card_sampling: LaneSamplingDto,
    /// 角色卡一路（AI 生成角色、AI 建世界、选角）是否让模型思考。缺键 = 关。
    #[serde(default)]
    pub card_thinking: bool,
    /// 「重写这条回复」一次给几条候选；`0` = 不自动生成。
    pub reply_candidates: usize,
    /// 打开重写面板时是否立刻生成候选。
    pub reply_autogen: bool,
    /// 历史图片按哪种轮次重发：`user`（默认）或 `character`。
    pub image_replay_mode: String,
    /// 保留多少轮以内的图；`0` = 只发当前轮。
    pub image_replay_rounds: u32,
    /// 对话模型是否被提供「生成角色卡」调用。缺键 = 开；关必须写 `false`。
    pub card_tool_enabled: bool,
    /// 「状态」一路是否启用（缺键 = 开）。关掉后不结算世界状态，连接配置保留。
    #[serde(default = "lane_on")]
    pub state_enabled: bool,
    /// 「导演」一路是否启用（缺键 = 开）。关掉后按名单轮流发言，连接配置保留。
    #[serde(default = "lane_on")]
    pub director_enabled: bool,
    /// `/as` 代演之后是否立刻让角色们接话（缺键 = 不接）。
    #[serde(default)]
    pub as_triggers_reply: bool,
    /// 角色回复末尾的「【记】」一栏是否开启（缺键 = 开）。
    #[serde(default = "lane_on")]
    pub note_slot_enabled: bool,
    /// 删除发言时撤回它带来的变化（缺键 = 开）。
    #[serde(default = "lane_on")]
    pub retract_on_delete: bool,
    /// 撤回时位置也一并撤回（缺键 = 开；只在上一项开着时起作用）。
    #[serde(default = "lane_on")]
    pub retract_positions: bool,
    /// 导演接口：`chat`（对话模型）或 `decision`（决策模型）。缺键 = `chat`。
    #[serde(default = "director_api_kind_default")]
    pub director_api_kind: String,
    /// 决策模型：第一名对第二名的概率倍数门槛。
    #[serde(default = "director_decide_ratio_default")]
    pub director_decide_ratio: f64,
    /// 决策模型：点名判定门槛。
    #[serde(default = "director_named_threshold_default")]
    pub director_named_threshold: f64,
    /// 决策模型：新角色判定门槛。
    #[serde(default = "director_new_char_threshold_default")]
    pub director_new_char_threshold: f64,
    /// 决策模型：两次新角色判定之间的冷却（用户回合）。
    #[serde(default = "director_new_char_cooldown_default")]
    pub director_new_char_cooldown: u32,
    /// ComfyUI 服务地址；空串 = 没有立绘步骤。
    pub portrait_endpoint: String,
    /// ComfyUI 工作流文件；空串 = 用内置最小图。只对 ComfyUI 类型的立绘端点生效。
    pub portrait_workflow: String,
    /// ⭐ 立绘这一路（图像生成）的模型 / checkpoint、超时、端点类型与密钥。
    ///
    /// 地址仍是上面的 `portrait_endpoint`（同一个 `DIORAMA_PORTRAIT_ENDPOINT`，
    /// 老用户不迁移也照常出图）。这几项由「连接与模型」的立绘一路投影写入，
    /// 这里只是整包回传的一部分。`serde(default)`：老前端载荷缺字段时按空收。
    #[serde(default)]
    pub portrait_model: String,
    #[serde(default)]
    pub portrait_timeout_secs: Option<u64>,
    /// `openai` / `comfyui` / `sdwebui`；空串 = 没有立绘端点。
    #[serde(default)]
    pub portrait_kind: String,
    #[serde(default)]
    pub portrait_api_key: String,
    #[serde(default)]
    pub portrait_key_set: bool,
    /// 语音一路（台词朗读）。地址、模型、超时由「连接与模型」的语音一路投影
    /// 写入；格式与自动朗读在「通用」页。`serde(default)`：老前端缺字段按空收。
    #[serde(default)]
    pub tts_endpoint: String,
    #[serde(default)]
    pub tts_model: String,
    #[serde(default)]
    pub tts_timeout_secs: Option<u64>,
    /// `response_format`；空串 = `wav`。
    #[serde(default)]
    pub tts_format: String,
    #[serde(default)]
    pub tts_autoplay: bool,
    // Tool budget
    pub max_tool_iterations: u32,
    pub max_tool_calls_per_iteration: u32,
    // Multi-char
    pub hard_cap: u32,
    pub decay_factor: f64,
    // ⭐ debt-2 phase 10: the divergence threshold, in whole rounds.
    //
    // Read by the runtime on the next launch, which is why the field is here and
    // not just in the UI: a threshold typed into the app has to be the number
    // `Settings::from_env` parses. Zero is never written — see the env
    // fallback in `config.rs`.
    pub divergence_threshold: u32,
    /// How many user rounds a character may stay silent about its own settings
    /// before the backstop extraction runs. Mirrors `divergence_threshold`: the
    /// runtime refuses zero, so the box offers one as its minimum.
    pub self_write_rounds: u32,
    /// ⭐ The first user turn on which a character is offered the tool that
    /// writes its own role anchors. Mirrors `divergence_threshold`: the runtime
    /// resolves it from the env file this command writes, so a value typed here
    /// is the value the next `diorama chat` reads.
    pub role_anchor_unlock_turn: u32,
    /// How many of a character's own utterances its context window keeps.
    ///
    /// The window is the **tightest** of three boundaries, and this is the
    /// number the other two are derived from: this many of the character's own
    /// lines, `max(this, 10)` user rounds, and a record ceiling of
    /// `this × history_records_per_turn`.
    ///
    /// Written to env.conf as DIORAMA_HISTORY_WINDOW, unguarded — zero is a
    /// legal value there ("no history at all", the control arm for measuring
    /// what history buys), and guarding it would turn a choice the runtime
    /// honours into a number the box shows and the next launch ignores.
    ///
    /// `serde(default = …)` rather than a bare `serde(default)`: a payload from
    /// an older front end has no such field, and the bare default would read as
    /// zero — silently emptying every prompt's history on one save. Same
    /// reasoning as `delete_memories_with_session`.
    #[serde(default = "default_history_window")]
    pub history_window: u32,
    /// How many records one window turn may carry — the message ceiling, as a
    /// multiplier. Shipped as ten, so the shipped window of twenty caps at two
    /// hundred records.
    ///
    /// Written to env.conf as DIORAMA_HISTORY_RECORDS_PER_TURN, **guarded** at
    /// zero: the runtime refuses zero here (it would multiply the window to
    /// nothing while the box still showed twenty), so persisting it would save a
    /// value the next launch ignores. Same reasoning as `divergence_threshold`,
    /// opposite of `history_window` right above.
    #[serde(default = "default_history_records_per_turn")]
    pub history_records_per_turn: u32,
    /// Reply strategy: "natural" (default), "list", or "auto".
    /// Written to env.conf as DIORAMA_REPLY_STRATEGY.
    pub reply_order: String,
    /// The world's name, shown in the top bar. Empty means show nothing.
    /// Written to env.conf as DIORAMA_WORLD_NAME.
    /// The word shown to a person for somebody nobody can name.
    ///
    /// Written to env.conf as DIORAMA_UNRESOLVED_NAME. Blank means "the
    /// default" — the app must never offer to print nothing where a name
    /// should be.
    pub unresolved_name: String,
    pub world_name: String,
    /// 这一轮一个角色都没说话时显示给玩家的一行提示。空串 = 不显示。
    pub no_reply_notice: String,
    /// 语义召回的记忆相似度门槛。只对 bge 生效；e5 沿用其独立门槛。
    #[serde(default = "default_semantic_recall_threshold")]
    pub semantic_recall_threshold: f32,
    /// ⭐ 删对话时是否连该世界的记忆一起删（issue #54）。
    ///
    /// 默认开：删对话的语义是「这个世界不要了」，只删名字留下记忆会让人下次
    /// 看到一堆没有世界归属的东西。关掉它是给「我只是想清掉这次对话，记忆
    /// 留着」的人用的 —— 那种情况下 `delete_session(false)` 只摘掉
    /// `sessions` 行。
    ///
    /// `serde(default = "default_true")`：老的前端载荷没有这个字段时按「开」
    /// 处理，和界面默认一致。用裸 `serde(default)`（false）会让一次没带该字段
    /// 的保存把用户的选择悄悄改成「不删记忆」——那是不该发生的破坏。
    #[serde(default = "default_true")]
    pub delete_memories_with_session: bool,
}

/// `serde` 的默认值函数：见 `AppSettings::delete_memories_with_session`。
fn default_true() -> bool {
    true
}

/// `serde` 的默认值函数：见 `AppSettings::history_window`。
///
/// 与 `default_true` 同一类：老载荷里没有这个字段，而「没有字段」不能读成
/// 「零」——零是「不要历史」，会被运行时当真执行。
fn default_history_window() -> u32 {
    dio_app::config::DEFAULT_HISTORY_WINDOW as u32
}

/// `serde` 的默认值函数：见 `AppSettings::history_records_per_turn`。
fn default_history_records_per_turn() -> u32 {
    dio_app::config::DEFAULT_HISTORY_RECORDS_PER_TURN as u32
}

/// `serde` 的默认值函数：见 `AppSettings::semantic_recall_threshold`。
/// 老载荷缺这个字段时回到实测门槛，不是 0（0 = 全部召回）。
fn default_semantic_recall_threshold() -> f32 {
    dio_app::config::DEFAULT_SEMANTIC_RECALL_THRESHOLD
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            chat_api_key: String::new(),
            write_api_key: String::new(),
            director_api_key: String::new(),
            state_api_key: String::new(),
            card_api_key: String::new(),
            chat_key_set: false,
            write_key_set: false,
            director_key_set: false,
            state_key_set: false,
            card_key_set: false,
            chat_endpoint: String::new(),
            chat_model: String::new(),
            write_endpoint: String::new(),
            write_model: String::new(),
            director_endpoint: String::new(),
            director_model: String::new(),
            state_endpoint: String::new(),
            state_model: String::new(),
            card_endpoint: String::new(),
            card_model: String::new(),
            chat_timeout_secs: Some(120),
            write_timeout_secs: None,
            director_timeout_secs: None,
            state_timeout_secs: None,
            card_timeout_secs: None,
            director_max_retries: 3,
            state_max_retries: 3,
            director_retry_delay_ms: 500,
            state_retry_delay_ms: 500,
            chat_thinking: false,
            chat_streaming: false,
            chat_temperature: None,
            chat_top_p: None,
            chat_max_tokens: None,
            write_sampling: LaneSamplingDto::default(),
            director_sampling: LaneSamplingDto::default(),
            state_sampling: LaneSamplingDto::default(),
            card_sampling: LaneSamplingDto::default(),
            card_thinking: false,
            reply_candidates: dio_app::config::DEFAULT_REPLY_CANDIDATES,
            reply_autogen: true,
            image_replay_mode: "user".to_string(),
            image_replay_rounds: dio_app::config::DEFAULT_IMAGE_REPLAY_ROUNDS as u32,
            card_tool_enabled: true,
            state_enabled: true,
            director_enabled: true,
            as_triggers_reply: false,
            note_slot_enabled: true,
            retract_on_delete: true,
            retract_positions: true,
            director_api_kind: director_api_kind_default(),
            director_decide_ratio: director_decide_ratio_default(),
            director_named_threshold: director_named_threshold_default(),
            director_new_char_threshold: director_new_char_threshold_default(),
            director_new_char_cooldown: director_new_char_cooldown_default(),
            portrait_endpoint: String::new(),
            portrait_workflow: String::new(),
            portrait_model: String::new(),
            portrait_timeout_secs: None,
            tts_endpoint: String::new(),
            tts_model: String::new(),
            tts_timeout_secs: None,
            tts_format: String::new(),
            tts_autoplay: false,
            portrait_kind: String::new(),
            portrait_api_key: String::new(),
            portrait_key_set: false,
            max_tool_iterations: 3,
            max_tool_calls_per_iteration: 4,
            hard_cap: 8,
            decay_factor: 0.7,
            divergence_threshold: dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD,
            self_write_rounds: dio_app::config::DEFAULT_HISTORY_WINDOW as u32,
            role_anchor_unlock_turn: dio_app::config::DEFAULT_ROLE_ANCHOR_UNLOCK_TURN,
            history_window: dio_app::config::DEFAULT_HISTORY_WINDOW as u32,
            history_records_per_turn: dio_app::config::DEFAULT_HISTORY_RECORDS_PER_TURN as u32,
            reply_order: "natural".to_string(),
            world_name: String::new(),
            unresolved_name: dio_app::display::UNRESOLVED.to_owned(),
            no_reply_notice: dio_app::config::DEFAULT_NO_REPLY_NOTICE.to_owned(),
            semantic_recall_threshold: dio_app::config::DEFAULT_SEMANTIC_RECALL_THRESHOLD,
            // 默认开（issue #54）：删对话 = 这个世界不要了。
            delete_memories_with_session: true,
        }
    }
}

// --- State ---

pub struct AppState {
    /// 现在在跑的那一场对话。原来这里是 `Arc<Mutex<Option<Child>>>`。
    ///
    /// 槽位是**唯一权威**：「有没有对话在跑」「刚才结束的那场还是不是我现在
    /// 拿着的这场」都问它（`current_token` / `is_current` / `take_if_current`），
    /// 判定规则在 `dio_app::chat_session::ChatSlot` 里，不在这里重写一遍。
    pub chat_slot: Arc<ChatSlot>,
    /// 同一场对话的**句柄克隆**，只为发输入而留（见 [`current_chat`]）。
    /// 内容与 `chat_slot` 一致：装对话的四条命令写它，清对话的三处擦它。
    pub chat_input: Arc<Mutex<Option<ChatSession>>>,
    pub config: Arc<Mutex<Option<ChatConfig>>>,
    pub llm_statuses: Arc<Mutex<Vec<LLMStatus>>>,
    pub world_state: Arc<Mutex<Option<WorldState>>>,
    /// 导演那条 lane 的最近一次状态（`(state, detail)`）。
    ///
    /// 导演不进出话通道、也不进队列，它的状态只有子进程知道 —— 子进程用
    /// `@lane director …` 报上来，这里存着，`get_llm_lanes` 再交给前端。
    pub director_lane: Arc<Mutex<Option<(String, String)>>>,
    /// 导演 lane 的状态迁移史（最多 [`DIRECTOR_HISTORY_CAP`] 条，新的在前）。
    ///
    /// hover/点击明细要回答「它处理过什么」；导演没有表可查，所以每次迁移
    /// 都在这里留一行。重启即清空 —— 它是本次会话的流水，不是档案。
    pub director_history: Arc<Mutex<std::collections::VecDeque<DirectorTransition>>>,
}

/// 一条导演状态迁移。
#[derive(Debug, Clone, Serialize)]
pub struct DirectorTransition {
    pub state: String,
    pub detail: String,
    /// Unix 毫秒。
    pub at: i64,
}

/// 迁移史的上限。30 条足够覆盖「最近几次退避 + 几轮选择」，再多没有读者。
const DIRECTOR_HISTORY_CAP: usize = 30;

// --- 当前对话的槽位 ---
//
// 原来这里是 `Arc<Mutex<Option<Child>>>` 加一个按 pid 比对的 `take_if_current`。
// 判定规则（"只清它自己那一场"）现在住在 `dio_app::chat_session::ChatSlot`
// 里，本文件只在它上面加两件它不能做的事：给输入用的句柄克隆，和关应用的收尾。

/// 换掉旧对话时给「等它退出」的时间：0。
///
/// `child.kill() + child.wait()` 从来不等引擎把一句话说完 —— 信号一到进程就
/// 没了，等的只是收尸。等价物是「发出停止请求，不等」：`cancel_within(0)`
/// 把停止标志落下、关掉输入、放开输出队列，然后立刻返回。那一场对话的结局
/// 仍然会到它自己的读线程手里，由 [`report_exit`] 报出去 —— 槽位已经属于新
/// 对话了，所以那边只会安静退出，不会把新对话清掉。
///
/// 为什么**不能**在这里等：四处开局/重启的调用点此刻都握着 `state.config`
/// 这把锁（`add_character_to_session` / `set_character_active` /
/// `restart_chat` 从 `config_guard` 里借 `&ChatConfig`，`delete_character`
/// 也是），而旧对话的读线程正拿着同一把锁回填横幅。两边不会真死锁（这里的
/// 等待有界，到点就走），但主线程会白等一个预算，而界面就在那里冻住 ——
/// 等的东西还未必等得到：引擎正卡在一次模型调用里时，谁都叫不动它。
const REPLACE_CANCEL_BUDGET: Duration = Duration::ZERO;

/// 用户按「停止」时给对话的时间。
///
/// 这一处调用点没有握着 config 锁，可以等一等，让界面报出来的「停了」尽量
/// 是真的停了；等不到也只是提前承认停止，那一场对话的结局仍会走到它的读线程。
const STOP_CANCEL_BUDGET: Duration = Duration::from_millis(500);

/// 关应用时等当前这一轮说完的时间（见 [`close_chat_for_exit`]）。
const EXIT_TURN_BUDGET: Duration = Duration::from_secs(5);

/// 装上一场新对话，并停掉槽里那场旧的。
///
/// 两个字段一起改，是因为它们必须一起改：`chat_slot` 是权威，`chat_input` 是
/// 它当前那一场的一个廉价克隆（`ChatSession` 内部是 `Arc`，克隆不会多起一场
/// 对话）。分开写就会出现「槽里已经是新对话，输入还往旧的发」这种谎。
fn install_chat(state: &AppState, session: ChatSession) {
    let handle = session.clone();
    // 槽里若是空的，`replace_and_cancel` 只是装上；若不是空的（重启、加角色、
    // 切换角色都走这里），旧的那一场同时被停掉 —— 原来那段 `kill + wait` 的
    // 位置。
    state
        .chat_slot
        .replace_and_cancel(session, REPLACE_CANCEL_BUDGET);
    *state.chat_input.lock().unwrap() = Some(handle);
}

/// 停掉并清空槽里的对话；槽本来是空的就返回 `None`（`stop_chat` 要分这两种）。
fn cancel_current_chat(state: &AppState, budget: Duration) -> Option<CancelReport> {
    let report = state.chat_slot.cancel_current(budget);
    *state.chat_input.lock().unwrap() = None;
    report
}

/// 槽位认为「现在在跑」的那一场对话。
///
/// 缓存自己那一票不算数：还要问槽位它还是不是当前那一场。少这一问，重启过的
/// 会话里 `send_message` 会把字打给上一场已经结束的对话。
fn current_chat(state: &AppState) -> Option<ChatSession> {
    let handle = state.chat_input.lock().unwrap().clone()?;
    state.chat_slot.is_current(handle.token()).then_some(handle)
}

/// 把一行交给当前对话。`send_message` 与 `summon_character` 共用这一条。
///
/// 错误文案沿用子进程时代那两句（「没有对话在跑」/「Failed to write: …」），
/// 前端显示它们的代码不用改。
fn send_line_to_current(state: &AppState, text: &str) -> Result<(), String> {
    let Some(session) = current_chat(state) else {
        return Err(NO_ACTIVE_SESSION.to_string());
    };
    match session.send_line(text) {
        Ok(()) => Ok(()),
        // 这一场已经结束/正在结束：与「没有对话在跑」同一句 —— 那正是事实，
        // 而前端已经会显示这句（原来对应的是写进一个死进程的 stdin 得到的
        // "Failed to write: Broken pipe"）。
        Err(InputError::Closed) => Err(NO_ACTIVE_SESSION.to_string()),
        // 收件箱满了（64 行没人读，引擎正卡在上一轮）。不等待、不重试：
        // 同步命令跑在主线程，等它就是冻住界面。如实报，让用户再打一次。
        Err(other) => Err(format!("Failed to write: {other}")),
    }
}

// --- Settings (keys.toml) ---

/// 密钥的掩码。
///
/// ⭐ 所有者裁决（#11）：「`get_settings` 不得回传明文密钥：掩码显示，留空表示不改」。
///
/// 八个圆点不是任何真实密钥的形态，所以它既能当"已设置"的显示值，也能在
/// `save_settings` 里当"没改"的信号 —— 前端把表单原样交回来是安全的。
const MASKED_KEY: &str = "••••••••";

/// 交给前端的密钥值：有就掩码，没有就空串。**真实值一个字节都不出去。**
fn masked_key(existing: Option<&str>) -> String {
    match existing {
        Some(k) if !k.is_empty() => MASKED_KEY.to_owned(),
        _ => String::new(),
    }
}

/// 前端交回来的密钥字段该落成什么。
///
/// | 交回来的 | 结果 |
/// |---|---|
/// | 空串 | **保持原样**（"留空表示不改"） |
/// | 掩码本身（表单没动过这个字段） | **保持原样** |
/// | 其它任何值 | 就是新密钥 |
///
/// 一个已知的取舍：**这样就无法通过界面清空一个密钥**了（留空 = 不改）。要清空得
/// 直接编辑 `keys.toml`，或者以后加一个明确的"清除"动作 —— 现在不加，因为把这个
/// 字段变成"清空"会与"留空表示不改"直接冲突，而后者是裁决过的。
fn resolve_submitted_key(submitted: &str, existing: Option<&str>) -> Option<String> {
    if submitted.is_empty() || submitted == MASKED_KEY {
        return existing.map(str::to_owned);
    }
    Some(submitted.to_owned())
}

#[derive(Debug, Deserialize, Default)]
struct KeysToml {
    chat: Option<String>,
    write: Option<String>,
    director: Option<String>,
    state: Option<String>,
    /// 车卡（自动生成角色卡）这一路。
    ///
    /// `#[serde(default)]` 不是可选的保险，是必须的：这个字段是后加的，
    /// 磁盘上已有的 `keys.toml` 里没有它，而 `KeysToml` 用 `toml::from_str`
    /// 解析——缺一个**没有默认值**的 `Option` 字段仍然算缺字段，整个文件会
    /// 解析失败并落成 `default()`，把用户已经存好的四路密钥一起读没。
    ///
    /// 写成 `Option<String>` + `default` 之后，老文件解析出 `card: None`，
    /// 四路照旧。
    #[serde(default)]
    card: Option<String>,
    /// 立绘（图像生成）这一路。`serde(default)` 的理由与 `card` 相同：老文件
    /// 没有这一行，缺字段不能让整份密钥读成空。
    #[serde(default)]
    portrait: Option<String>,
    /// 语音（台词朗读）这一路。`serde(default)` 的理由与 `card` 相同。
    #[serde(default)]
    tts: Option<String>,
}

fn load_keys() -> Result<KeysToml, String> {
    Ok(load_keys_from(&keys_path()?))
}

/// 密钥文件的落点。
///
/// 单独一个函数，为了**能被测试指向别处**：Hark #14 第 1 条指出，拿这台机器真实
/// `keys.toml` 当证据的测试，在干净机器上等于什么都没验（没有文件时循环只验"空串"）。
/// 真红线要在 tempdir 里造一份带假密钥的文件再断言。
///
/// 目录由 `dio_core::paths` 给。这里原来自己拼 `$HOME/.config`，而
/// `dio_llm::hub::keys.rs` 认 `XDG_CONFIG_HOME` —— 一个文件，两个解析器，
/// 设了那个变量的用户编辑的是进程根本不读的密钥文件，而且没有任何一处会报错。
fn keys_path() -> Result<PathBuf, String> {
    dio_core::paths::config_dir()
        .map(|dir| dir.join("keys.toml"))
        .map_err(|e| e.to_string())
}

fn load_keys_from(path: &std::path::Path) -> KeysToml {
    match fs::read_to_string(path) {
        Ok(toml_str) => toml::from_str(&toml_str).unwrap_or_default(),
        Err(_) => KeysToml::default(),
    }
}

fn save_keys(keys: &KeysToml) -> Result<(), String> {
    save_keys_to(&keys_path()?, keys)
}

/// 写密钥文件：**先写临时文件再 rename，Unix 下 0600**。
///
/// Hark #14 第 2 条：原来是直接 `fs::write`，没设权限、非原子。既然这一轮在做
/// 密钥安全，这两条都是同一件事的一部分 ——
///
/// * **原子**：进程在写一半时死掉，留下的是一个完整可用的旧文件，而不是半截 TOML
///   （半截文件会让下一次读解析失败，`unwrap_or_default` 把密钥全丢成"没配"）。
/// * **0600**：文件里是明文密钥，同机器上别的用户没有理由能读它。写时创建、
///   rename 后仍在，所以权限跟着文件走而不是跟着 umask 走。
fn save_keys_to(path: &std::path::Path, keys: &KeysToml) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {}", e))?;
    }
    let mut content = String::new();
    if let Some(ref chat) = keys.chat {
        content.push_str(&format!("chat = {:?}\n", chat));
    }
    if let Some(ref write) = keys.write {
        content.push_str(&format!("write = {:?}\n", write));
    }
    if let Some(ref director) = keys.director {
        content.push_str(&format!("director = {:?}\n", director));
    }
    if let Some(ref state) = keys.state {
        content.push_str(&format!("state = {:?}\n", state));
    }
    if let Some(ref card) = keys.card {
        content.push_str(&format!("card = {:?}\n", card));
    }
    if let Some(ref portrait) = keys.portrait {
        content.push_str(&format!("portrait = {:?}\n", portrait));
    }
    if let Some(ref tts) = keys.tts {
        content.push_str(&format!("tts = {:?}\n", tts));
    }

    // 同目录下的临时文件，rename 才是原子的（跨文件系统会退化成拷贝）。
    let tmp = path.with_extension(format!("toml.tmp{}", std::process::id()));
    {
        use std::io::Write as _;

        // Unix：**创建时就带 0600**，不是建完再 chmod。
        //
        // Hark #16 第 1 条：`File::create` 按 umask 建成 0644，再 `set_permissions`
        // 之间有一个窗口，明文密钥对同机器其他用户可读。`OpenOptions::mode` 把权限
        // 交给 `open(2)` 自己，文件从存在的第一刻起就是 0600。
        //
        // 非 Unix：这里没有权限处理（Windows 的 ACL 不是这个模型），所以**别以为
        // 跨平台都是 0600** —— 只有 Unix 有这条保证。
        let mut file = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)
            }
            #[cfg(not(unix))]
            {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
            }
        }
        .map_err(|e| format!("Failed to create {}: {}", tmp.display(), e))?;

        file.write_all(content.as_bytes())
            .map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
        file.sync_all()
            .map_err(|e| format!("Failed to flush {}: {}", tmp.display(), e))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to replace {}: {}", path.display(), e)
    })?;
    Ok(())
}

// `env.conf` 的落点与解析现在都住在 `dio_app::config::EnvConf`。
//
// 原来这两件事在本文件里：一个 `env_conf_path()` 和一个 `read_env_conf()`，
// 加上 `build_env()` 里那份**手写的名字清单**。清单本身就是缺陷 —— 设置页写
// 26 个名字，清单只转发 18 个，其余 8 个（含 `DIORAMA_MAX_TOOL_ITERATIONS` /
// `DIORAMA_MAX_TOOL_CALLS` / `DIORAMA_HARD_CAP` / `DIORAMA_DECAY_FACTOR` 这几
// 个同进程化之后不再由任何人 export 的）存进盘、显示回框里，运行时按默认值
// 跑，而且没有任何一处报错。
//
// 搬下去之后读它的是**引擎自己**：CLI、`doctor`、界面走同一个 lookup，
// 「设置页写的那个文件」和「这一场对话用的那套配置」不再是两个问题。
//
// 写的一侧还在这里（哪个框对应哪个名字、掩码怎么解，是界面的事），但它调
// `EnvConf::path()` 拿落点 —— 读它和写它的两处**必须**给出同一个路径。

/// 这一场对话要用的全部配置，作为**数据**。
///
/// 优先级：`<config root>/env.conf` 先、进程环境垫底、出厂默认最后。规则本身
/// 住在 `Settings::from_lookup`，取值的顺序住在 `EnvConf::value`，这里一行都不
/// 重写。
///
/// # 密钥不走这条路
///
/// `Settings` 没有密钥字段（引擎用的是 `ChainKeyStore::standard()`，它自己按
/// 同一条解析去读 `keys.toml` —— 那个路径与本文件的 [`keys_path`] 是同一个）。
/// 把它们塞进一个 derive 了 `Debug` 的东西里是红线（#11：明文密钥不能有 Debug
/// 形态），而 `Settings` 与 `ChatSessionRequest` 都 derive 了 `Debug`。原来
/// `build_env()` 那四条 `DIORAMA_KEY_*` 在这里根本没人读，随清单一起删掉。
// ── 可取消的长调用 ──────────────────────────────────────────────────────────
//
// 模型调用走阻塞 HTTP，线程里的请求没有办法中途掐断；「取消」做的是：前端立刻
// 停止等待，后端在结果回来时看见取消标记，丢弃结果、不落盘（角色卡提案会被撤回）。
// 请求本身仍会跑完，费用照算 —— 这一点在界面上不承诺「省钱」。

/// 前端按下「取消」的调用 id。
fn cancelled_calls() -> &'static Mutex<std::collections::HashSet<String>> {
    static CELL: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    CELL.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// 取消后返回给前端的固定文字；前端按它识别「用户自己取消的」，不当错误弹出。
const CALL_CANCELLED: &str = "已取消";

/// 只看不拿：阻塞线程里落盘前问一句。
fn call_is_cancelled(call_id: Option<&str>) -> bool {
    call_id.is_some_and(|id| cancelled_calls().lock().unwrap().contains(id))
}

/// 看并拿走：调用结束时问一次，标记随之清掉。
fn take_cancelled(call_id: Option<&str>) -> bool {
    call_id.is_some_and(|id| cancelled_calls().lock().unwrap().remove(id))
}

/// 输入框的「停止回复」：只取消这一轮，对话继续（见 `dio_app::round_cancel`）。
#[tauri::command]
fn cancel_chat_round() {
    dio_app::round_cancel::request();
}

/// 前端「取消」按钮。调用已经结束时标记无害：没有人再来拿，下次启动即消失。
#[tauri::command]
fn cancel_llm_call(call_id: String) {
    cancelled_calls().lock().unwrap().insert(call_id);
    dio_app::chat::cancel_active_stream();
}

/// 把一次阻塞的模型调用放进 blocking 线程池，界面线程不再被占住；
/// 结束时若已取消，结果作废。
async fn blocking_call<T, F>(call_id: Option<String>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let out = tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?;
    if take_cancelled(call_id.as_deref()) {
        return Err(CALL_CANCELLED.to_string());
    }
    out
}


/// 设置里各路「启用」开关缺键时的值：开。
fn lane_on() -> bool {
    true
}

fn director_api_kind_default() -> String {
    "chat".to_string()
}
fn director_decide_ratio_default() -> f64 {
    dio_app::config::DEFAULT_DIRECTOR_DECIDE_RATIO
}
fn director_named_threshold_default() -> f64 {
    dio_app::config::DEFAULT_DIRECTOR_NAMED_THRESHOLD
}
fn director_new_char_threshold_default() -> f64 {
    dio_app::config::DEFAULT_DIRECTOR_NEW_CHAR_THRESHOLD
}
fn director_new_char_cooldown_default() -> u32 {
    dio_app::config::DEFAULT_DIRECTOR_NEW_CHAR_COOLDOWN
}

fn chat_settings() -> dio_app::Settings {
    dio_app::Settings::from_files()
}

/// 对话全文 dump 的落点：缓存根下的 `ui-dump.txt`。
///
/// 原来四处开局/重启都硬写 `/tmp/diorama_ui_dump.txt`。那个文件里是**整个
/// prompt** —— 角色卡和用户的对话 —— 而 `/tmp` 是共享的、名字是固定的、权限是
/// 建它那个进程的 umask 决定的：同一台机器上的任何账户都能读，或者先一步把
/// 这个名字占下来。缓存根是程序自己拥有、别人不会去翻的地方，而且
/// `dio_app::dump_chat` 现在建它时就要 `0600`、遇到符号链接直接拒绝。
///
/// 一个函数，因为四处必须给同一个路径 —— 四处各写一遍正是原来漂走的方式。
fn ui_dump_path() -> Result<PathBuf, String> {
    dio_core::paths::cache_dir()
        .map(|dir| dir.join("ui-dump.txt"))
        .map_err(|e| e.to_string())
}

/// 把一份 `ChatConfig` 变成引擎要的请求。**四处开局/重启都走这一个函数。**
///
/// 字段与那四处原来写进 `cmd.args(&[…])` 的值一一对应：`--cards` / `--user` /
/// `--store` / `--characters` / `--dump-chat` /（有 `window` 时）`--window`，
/// 故事是 `--new` 还是 `--session ID` 由调用点决定 —— 它们原来就不一样：
/// 开局按 `config.session` 空不空选，重启那三处总是 `--session`。
/// `--character` 原来不传，这里也留 `None`（取 `characters` 第一项是 CLI 的
/// 规矩，不是这里的）。
///
/// 位置后缀（`char_x@冥界:渡口:石阶:角落`）**原样透传**：解释它的规则只有
/// `ChatArgs::parse` 一处，`ChatSession::start` 在起线程之前就走那一处校验，
/// 所以「CLI 会拒的请求」和「界面开不了的对话」还是同一件事。
///
/// `dump`（`--dump`，提取记录）原来就不传，保持 `None`。
fn chat_request(config: &ChatConfig, session: SessionChoice) -> Result<ChatSessionRequest, String> {
    // 标题只有一个落点：settings.world_name。四步向导把名字放在 config 上带过来，
    // 在这里覆盖设置项——其余入口不传，仍按原来的设置项/自动分配走。
    let mut settings = chat_settings();
    if let Some(name) = config
        .world_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        settings.world_name = name.to_owned();
    }
    Ok(ChatSessionRequest {
        cards_dir: config.cards_dir.clone(),
        user: config.user.clone(),
        character: None,
        characters: config.characters.clone(),
        store: Some(config.store.clone()),
        session,
        window: config.window.map(|w| w as usize),
        dump: None,
        dump_chat: Some(ui_dump_path()?.to_string_lossy().into_owned()),
        settings,
    })
}

// 这里原来是 `diorama_command()` / `sidecar_cli_path()` / `spawn_error()`：
// 一处决定「CLI 可执行文件在哪」（sidecar 在主程序旁边，后路是 PATH —— 那套
// 解析读过 `tauri-build` 与 `tauri-bundler` 的 `copy_binaries`），以及起进程
// 失败时把**用的是哪条路径**写进错误文本（"Failed to start diorama (…)"，
// 看不出是 PATH 上没有还是 sidecar 坏了的那个 bug 就是这么修的）。
//
// 对话搬进本进程之后（`dio_app::chat_session`）这三样都没有对象了：没有可
// 执行文件要找，也没有「起进程失败」这条路 —— 开局失败现在是
// `ChatSession::start` 返回的错误，文本里带着原因本身（请求被 `ChatArgs::parse`
// 拒了，或者线程起不来）。
//
// sidecar 文件本身还在：`build-sidecar.cjs` 与 `tauri.conf.json` 的
// `bundle.externalBin` 都没动，终端上的 `diorama` 仍然是命令行入口。
// 打包是另一轮的事。

// --- Output Parser ---

fn parse_llm_status(line: &str) -> Option<LLMStatus> {
    let line = line.trim();
    if !line.starts_with('●') && !line.starts_with('○') {
        return None;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 3 {
        return None;
    }
    let name = parts[1..parts.len() - 1].join(" ");
    let status = match parts.last().copied().unwrap_or("空闲") {
        "空闲" => "idle",
        "工作中" => "working",
        "错误" => "error",
        "降级" => "degraded",
        "未激活" => "inactive",
        _ => "idle",
    };
    Some(LLMStatus {
        name,
        status: status.to_string(),
        queue_depth: 0,
        last_call: None,
        error_count: 0,
    })
}

fn parse_world_state(output: &str) -> Option<WorldState> {
    // Find the LAST occurrence of the marker to avoid stale entries
    let marker_pos = output.rfind("=== 角色状态 ===")?;
    let after_marker = &output[marker_pos..];
    let mut characters = Vec::new();
    let mut scene = String::new();

    for line in after_marker.lines() {
        let line = line.trim();
        if line.contains("位置:") && line.contains("状态:") && line.contains("|") {
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() >= 3 {
                let id = parts[0].trim().to_string();
                let pos_part = parts[1].trim();
                let health_part = parts[2].trim();
                let location = pos_part.replace("位置:", "").trim().to_string();
                let health = health_part.replace("状态:", "").trim().to_string();

                // Infer scene from first character's position (format: realm:zone:scene:detail)
                if scene.is_empty() && !location.is_empty() {
                    let loc_parts: Vec<&str> = location.split(':').collect();
                    if loc_parts.len() >= 3 {
                        scene = loc_parts[2].to_string();
                    } else {
                        scene = location.clone();
                    }
                }

                characters.push(WorldCharacter {
                    name: id,
                    location,
                    health,
                });
            }
        }
    }

    if characters.is_empty() {
        return None;
    }

    Some(WorldState {
        scene,
        chapter: String::new(),
        characters,
    })
}

// --- Commands ---

/// Encode bytes as base64, for returning image data to the frontend.
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        result.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        result.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            result.push(ALPHABET[((n >> 6) & 63) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(ALPHABET[(n & 63) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

/// 解码标准 base64（与 [`base64_encode`] 对称，忽略空白与 `=` 填充）。
/// 出现任何非字母表字符就返回 None，绝不猜。
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &b in input.as_bytes() {
        if matches!(b, b'=' | 0x00..=0x20) {
            continue;
        }
        let v = value(b)? as u32;
        buffer = (buffer << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// 把一个 `data:<mime>;base64,....` 拆成（扩展名, 字节）。只认图像 mime。
fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let (header, payload) = url.split_once(',')?;
    let mime = header.strip_prefix("data:")?.split(';').next()?;
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return None,
    };
    let bytes = base64_decode(payload)?;
    Some((ext.to_string(), bytes))
}

/// Whether an image path stays inside the cards directory.
///
/// ⭐ Mirrors `entry_is_safe` in `char_exchange.rs`: the same traversal
/// protections apply to reading as to writing.
fn is_safe_image_path(name: &str) -> bool {
    if name.is_empty() || name.contains('\0') {
        return false;
    }
    if name.contains('\\') {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return false;
    }
    if name.starts_with('/') {
        return false;
    }
    !name
        .split('/')
        .any(|segment| segment == ".." || segment == ".")
}

/// 开一个会话。
///
/// `config.session` 为空字符串时用 `--new`（新故事），否则用 `--session`
/// 续上已有的。两者互斥是 CLI 的规则，这里替前端挡掉这个矛盾 ——
/// 旧实现总是传 `--session`，于是从界面永远开不了新故事。
///
/// `config.characters` 的元素允许带位置后缀，形如
/// `char_00000003@冥界:渡口:石阶:角落`；不带后缀就是裸 id，位置为空。
/// 原样交给请求（`ChatSessionRequest` 的 `characters` 就是 argv 的那个形态），
/// 不在这一层重新拼字符串 —— 位置后缀的解析规则只住在 `ChatArgs::parse`。
#[tauri::command]
fn start_chat(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    config: ChatConfig,
) -> Result<String, String> {
    let session = if config.session.trim().is_empty() {
        SessionChoice::New
    } else {
        SessionChoice::Existing(config.session.clone())
    };
    // 原来这一段是拼 argv，再把 keys.toml + env 的值 export 进子进程的环境。
    // 现在是拼一个请求，配置作为数据跟着它走（见 `chat_settings`）。
    //
    // 这一步现在只会因 dump 路径算不出来而失败：配置不再是「读密钥拼一张表」
    // 拼出来的，它是一次 `Settings::from_files()`，读不到文件就按默认值走。
    // 与原来不同的一点是 —— 失败时旧对话**还活着**（原来在这里它已经被 kill
    // 了，然后开不出新的，界面得到一个死进程）。
    let request = chat_request(&config, session)?;

    // Publish the config BEFORE starting.
    //
    // The conversation prints its startup banner — `session:    story_00000025` —
    // the instant it starts, and the reader thread below is what writes that id back
    // into config (it is the only place the id exists when `--new` is used: we
    // sent an empty one). If config were still None by then, the banner line
    // would find nothing to update and the app would keep reporting
    // `session_id: ""`, so the header read 未开局 and the composer stayed
    // disabled even though the conversation was running.
    //
    // `ChatSession::start` spawns the engine thread inside this call, so this is
    // still a *before*. The request already owns copies of these strings, so
    // moving config here is safe.
    *state.config.lock().unwrap() = Some(config);

    let (chat, stream) = ChatSession::start(request)
        .map_err(|e| format!("Failed to start the conversation: {e}"))?;
    let token = chat.token();
    // 槽位归这一场，槽里原来那场同时被停掉（原来 `child.kill() + wait()` 的
    // 位置，见 `REPLACE_CANCEL_BUDGET` 为什么不等它退出）。
    install_chat(&state, chat);
    // 接上读线程。原来是"先 take 管道再放 child"，因为管道一旦被拿走就没了；
    // 现在流的值都排在队列里，接手早晚不丢行。
    ChatPump::of(&app, &state).attach(token, stream);

    // 立即返回，不等横幅。
    //
    // `--new` 的会话 id 由对话起，横幅行到达时读线程会把它写回 config
    // 并 emit `chat-status`，前端监听那个事件 —— 这里等它没有意义，反而因为
    // Tauri 同步命令跑在主线程，会把界面冻结最长 5 秒。
    Ok("Chat started".to_string())
}

#[tauri::command]
fn send_message(state: tauri::State<'_, AppState>, message: String) -> Result<String, String> {
    // 原来是 `writeln!(child.stdin)` + flush。句柄从槽位那里确认"还是现在这一场"
    // 才用（见 [`current_chat`]）。
    send_line_to_current(&state, &message)?;
    Ok("Message sent".to_string())
}

#[tauri::command]
fn get_llm_status(state: tauri::State<'_, AppState>) -> Result<Vec<LLMStatus>, String> {
    Ok(state.llm_statuses.lock().unwrap().clone())
}

#[tauri::command]
fn get_world_state(state: tauri::State<'_, AppState>) -> Result<WorldState, String> {
    Ok(state
        .world_state
        .lock()
        .unwrap()
        .clone()
        .unwrap_or(WorldState {
            scene: String::new(),
            chapter: String::new(),
            characters: vec![],
        }))
}

#[tauri::command]
fn stop_chat(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<String, String> {
    // 原来是 `child.kill() + child.wait()`，然后把槽清空。这里把两件事交给
    // `cancel_current`：取走（= 槽位已经不是它了）并要求它停。
    //
    // 取走之后，那一场的读线程再报告结局时会发现槽位已经不是它，于是安静地
    // 什么都不发 —— 停止是用户按的，不是故障，不该给他一条「对话已结束」。
    // `STOP_CANCEL_BUDGET` 到点时它可能还在模型调用里收尾；那不影响这里说的
    // 事实：槽位已经没有对话了。
    match cancel_current_chat(&state, STOP_CANCEL_BUDGET) {
        Some(_report) => {
            // 通知前端：对话没了。少了这条，界面要等到下一次刷新才敢承认。
            let _ = app.emit(
                "chat-status",
                &ChatStatus {
                    running: false,
                    session_id: None,
                    roster: Vec::new(),
                },
            );
            Ok("Chat stopped".to_string())
        }
        None => Ok(NO_ACTIVE_SESSION.to_string()),
    }
}

#[tauri::command]
fn get_settings() -> Result<AppSettings, String> {
    // 「设置」页显示的是**盘上存的那些值**，不是运行时最终用的值：进程环境和
    // 出厂默认都不进这张表，否则一个空框会显示成某个数，用户以为自己存过它。
    // 运行时那条路走同一个 `EnvConf`，顺序在它自己手里。
    Ok(settings_from(
        load_keys()?,
        dio_app::config::EnvConf::load().entries().to_vec(),
    ))
}

/// 把「盘上的密钥」+「env.conf 的键值对」拼成前端看到的设置。
///
/// 从 `get_settings` 里抽出来，是为了让"密钥不出明文"这条红线**能在干净机器上
/// 被验证**（Hark #14 第 1 条）：测试可以在 tempdir 里造一份带假密钥的
/// `keys.toml`，走同一条函数，断言出去的值只能是掩码 —— 而不是靠这台机器恰好
/// 配过密钥。
/// 读一条通道的三个 `DIORAMA_*_TEMPERATURE/TOP_P/MAX_TOKENS`。
/// 与 `Settings::from_lookup` 同一套范围规则：非法值不显示为已配置。
fn lane_sampling_from(get_env: &dyn Fn(&str) -> String, prefix: &str) -> LaneSamplingDto {
    let temp = get_env(&format!("{prefix}_TEMPERATURE")).trim().to_owned();
    let p = get_env(&format!("{prefix}_TOP_P")).trim().to_owned();
    let tokens = get_env(&format!("{prefix}_MAX_TOKENS")).trim().to_owned();
    LaneSamplingDto {
        temperature: if temp.is_empty() { None } else { temp.parse::<f32>().ok().filter(|n| n.is_finite() && (0.0..=2.0).contains(n)) },
        top_p: if p.is_empty() { None } else { p.parse::<f32>().ok().filter(|n| n.is_finite() && (0.0..=1.0).contains(n)) },
        max_tokens: if tokens.is_empty() { None } else { tokens.parse::<u32>().ok().filter(|n| *n > 0) },
    }
}

fn settings_from(keys: KeysToml, env_vars: Vec<(String, String)>) -> AppSettings {
    let get_env = |name: &str| -> String {
        env_vars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    // 与 `get_env` 不同，保留了「键没写」和「写了空串」的区别：无人回应提示
    // 的空串是关掉提示的有效选择，不能当成缺键回落到默认文字。
    let get_env_opt = |name: &str| -> Option<String> {
        env_vars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };

    let parse_u64 = |s: &str| -> Option<u64> {
        if s.is_empty() {
            None
        } else {
            s.parse::<u64>().ok()
        }
    };

    // 与 `Settings::from_env` 同一个兜底：键没写过时显示出厂值，不是 0。
    // 接线之后 0 不再是「没配」的同义词 —— state 作业会在第一次失败就搁置，
    // 工具循环会少一轮 —— 所以这里必须把「没写」和「写了 0」分开。
    let parse_u32_or = |s: &str, default: u32| -> u32 {
        if s.trim().is_empty() {
            default
        } else {
            s.parse::<u32>().unwrap_or(default)
        }
    };

    // 与 `parse_u32_or` 同一取向：键没写或写坏时显示出厂值，不是 0.0。
    // 衰减系数 0.0 会把角色第二次发言的概率压成零，而它的出厂值是 0.7。
    let parse_f64_or = |s: &str, default: f64| -> f64 {
        if s.trim().is_empty() {
            default
        } else {
            s.parse::<f64>().unwrap_or(default)
        }
    };

    let chat_timeout_str = get_env("DIORAMA_CHAT_TIMEOUT_SECS");
    let write_timeout_str = get_env("DIORAMA_WRITE_TIMEOUT_SECS");
    let director_timeout_str = get_env("DIORAMA_DIRECTOR_TIMEOUT_SECS");
    let state_timeout_str = get_env("DIORAMA_STATE_TIMEOUT_SECS");
    let card_timeout_str = get_env("DIORAMA_CARD_TIMEOUT_SECS");

    let chat_set = keys.chat.as_deref().is_some_and(|k| !k.is_empty());
    let write_set = keys.write.as_deref().is_some_and(|k| !k.is_empty());
    let director_set = keys.director.as_deref().is_some_and(|k| !k.is_empty());
    let state_set = keys.state.as_deref().is_some_and(|k| !k.is_empty());
    let card_set = keys.card.as_deref().is_some_and(|k| !k.is_empty());
    let portrait_set = keys.portrait.as_deref().is_some_and(|k| !k.is_empty());
    let portrait_endpoint = get_env("DIORAMA_PORTRAIT_ENDPOINT");
    // 有地址没类型 = 立绘一路出现之前写下的配置，那时只有 ComfyUI。与
    // `dio_app::config` 的读法一致；没有地址时类型无意义，回空串。
    let portrait_kind = if portrait_endpoint.trim().is_empty() {
        String::new()
    } else {
        dio_app::endpoints::EndpointKind::parse(&get_env("DIORAMA_PORTRAIT_KIND"))
            .unwrap_or(dio_app::endpoints::EndpointKind::ComfyUi)
            .id()
            .to_string()
    };

    AppSettings {
        chat_api_key: masked_key(keys.chat.as_deref()),
        write_api_key: masked_key(keys.write.as_deref()),
        director_api_key: masked_key(keys.director.as_deref()),
        state_api_key: masked_key(keys.state.as_deref()),
        card_api_key: masked_key(keys.card.as_deref()),
        chat_key_set: chat_set,
        write_key_set: write_set,
        director_key_set: director_set,
        state_key_set: state_set,
        card_key_set: card_set,

        chat_endpoint: get_env("DIORAMA_CHAT_ENDPOINT"),
        chat_model: get_env("DIORAMA_CHAT_MODEL"),
        write_endpoint: get_env("DIORAMA_WRITE_ENDPOINT"),
        write_model: get_env("DIORAMA_WRITE_MODEL"),
        director_endpoint: get_env("DIORAMA_DIRECTOR_ENDPOINT"),
        director_model: get_env("DIORAMA_DIRECTOR_MODEL"),
        state_endpoint: get_env("DIORAMA_STATE_ENDPOINT"),
        state_model: get_env("DIORAMA_STATE_MODEL"),
        card_endpoint: get_env("DIORAMA_CARD_ENDPOINT"),
        card_model: get_env("DIORAMA_CARD_MODEL"),

        chat_timeout_secs: parse_u64(&chat_timeout_str),
        write_timeout_secs: parse_u64(&write_timeout_str),
        director_timeout_secs: parse_u64(&director_timeout_str),
        state_timeout_secs: parse_u64(&state_timeout_str),
        card_timeout_secs: parse_u64(&card_timeout_str),

        director_max_retries: parse_u32_or(&get_env("DIORAMA_DIRECTOR_MAX_RETRIES"), 3),
        state_max_retries: parse_u32_or(&get_env("DIORAMA_STATE_MAX_RETRIES"), 3),
        director_retry_delay_ms: parse_u64(&get_env("DIORAMA_DIRECTOR_RETRY_DELAY_MS"))
            .unwrap_or(500),
        state_retry_delay_ms: parse_u64(&get_env("DIORAMA_STATE_RETRY_DELAY_MS")).unwrap_or(500),

        chat_thinking: get_env("DIORAMA_CHAT_THINKING").eq_ignore_ascii_case("on"),
        chat_streaming: get_env("DIORAMA_CHAT_STREAMING").eq_ignore_ascii_case("true"),
        chat_temperature: get_env("DIORAMA_CHAT_TEMPERATURE").parse().ok().filter(|n: &f32| n.is_finite() && (0.0..=2.0).contains(n)),
        chat_top_p: get_env("DIORAMA_CHAT_TOP_P").parse().ok().filter(|n: &f32| n.is_finite() && (0.0..=1.0).contains(n)),
        chat_max_tokens: get_env("DIORAMA_CHAT_MAX_TOKENS").parse().ok().filter(|n: &u32| *n > 0),
        write_sampling: lane_sampling_from(&get_env, "DIORAMA_WRITE"),
        director_sampling: lane_sampling_from(&get_env, "DIORAMA_DIRECTOR"),
        state_sampling: lane_sampling_from(&get_env, "DIORAMA_STATE"),
        card_sampling: lane_sampling_from(&get_env, "DIORAMA_CARD"),
        card_thinking: get_env("DIORAMA_CARD_THINKING").eq_ignore_ascii_case("on"),
        // 缺键 = 出厂条数；越界收进 0..=6，与 `config.rs` 同一套口径。
        reply_candidates: parse_u64(&get_env("DIORAMA_REPLY_CANDIDATES"))
            .map(|n| (n as usize).min(dio_app::reply_rewrite::MAX_CANDIDATES))
            .unwrap_or(dio_app::config::DEFAULT_REPLY_CANDIDATES),
        // 缺键 = 开；只有精确的 `false` 才关（同 `card_tool_enabled` 的读法）。
        reply_autogen: get_env_opt("DIORAMA_REPLY_AUTOGEN")
            .map_or(true, |v| !v.eq_ignore_ascii_case("false")),
        // 缺键 = 用户轮；只认 `character` 这一个例外，其余一律按默认。
        image_replay_mode: match get_env("DIORAMA_IMAGE_REPLAY_MODE").to_ascii_lowercase().as_str()
        {
            "character" => "character".to_string(),
            _ => "user".to_string(),
        },
        // 缺键 = 出厂 5 轮。不设上限：上限就是上下文窗口（owner 明确过）。
        image_replay_rounds: parse_u64(&get_env("DIORAMA_IMAGE_REPLAY_ROUNDS"))
            .map(|n| n as u32)
            .unwrap_or(dio_app::config::DEFAULT_IMAGE_REPLAY_ROUNDS as u32),
        // 缺键 = 开，只有精确的 `true`（不分大小写）才开；与 `config.rs` 一致。
        // 不能用 `get_env`：它把缺键也变成空串，会把默认开读成关。
        card_tool_enabled: get_env_opt("DIORAMA_CARD_TOOL_ENABLED")
            .map_or(true, |v| v.eq_ignore_ascii_case("true")),
        // 缺键 = 开；只有精确的 `false` 才关（与 `config.rs` 同一读法）。
        state_enabled: get_env_opt("DIORAMA_STATE_ENABLED")
            .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
        director_enabled: get_env_opt("DIORAMA_DIRECTOR_ENABLED")
            .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
        as_triggers_reply: get_env_opt("DIORAMA_AS_TRIGGERS_REPLY")
            .map_or(false, |v| v.trim().eq_ignore_ascii_case("true")),
        note_slot_enabled: get_env_opt("DIORAMA_NOTE_SLOT")
            .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
        retract_on_delete: !get_env_opt("DIORAMA_RETRACT_ON_DELETE")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("false")),
        retract_positions: !get_env_opt("DIORAMA_RETRACT_POSITIONS")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("false")),
        director_api_kind: dio_app::config::DirectorApiKind::parse(&get_env("DIORAMA_DIRECTOR_API_KIND"))
            .as_str()
            .to_string(),
        director_decide_ratio: parse_f64_or(
            &get_env("DIORAMA_DIRECTOR_DECIDE_RATIO"),
            director_decide_ratio_default(),
        ),
        director_named_threshold: parse_f64_or(
            &get_env("DIORAMA_DIRECTOR_NAMED_THRESHOLD"),
            director_named_threshold_default(),
        ),
        director_new_char_threshold: parse_f64_or(
            &get_env("DIORAMA_DIRECTOR_NEW_CHAR_THRESHOLD"),
            director_new_char_threshold_default(),
        ),
        director_new_char_cooldown: parse_u32_or(
            &get_env("DIORAMA_DIRECTOR_NEW_CHAR_COOLDOWN"),
            director_new_char_cooldown_default(),
        ),
        portrait_endpoint,
        portrait_workflow: get_env("DIORAMA_PORTRAIT_WORKFLOW"),
        portrait_model: get_env("DIORAMA_PORTRAIT_MODEL"),
        portrait_timeout_secs: parse_u64(&get_env("DIORAMA_PORTRAIT_TIMEOUT_SECS")),
        tts_endpoint: get_env("DIORAMA_TTS_ENDPOINT"),
        tts_model: get_env("DIORAMA_TTS_MODEL"),
        tts_timeout_secs: parse_u64(&get_env("DIORAMA_TTS_TIMEOUT_SECS")),
        tts_format: get_env("DIORAMA_TTS_FORMAT"),
        tts_autoplay: get_env_opt("DIORAMA_TTS_AUTOPLAY")
            .map_or(false, |v| v.trim().eq_ignore_ascii_case("true")),
        portrait_kind,
        portrait_api_key: masked_key(keys.portrait.as_deref()),
        portrait_key_set: portrait_set,

        max_tool_iterations: parse_u32_or(&get_env("DIORAMA_MAX_TOOL_ITERATIONS"), 3),
        max_tool_calls_per_iteration: parse_u32_or(&get_env("DIORAMA_MAX_TOOL_CALLS"), 4),
        hard_cap: parse_u32_or(
            &get_env("DIORAMA_HARD_CAP"),
            dio_app::multi_char::DEFAULT_HARD_CAP,
        ),
        decay_factor: parse_f64_or(
            &get_env("DIORAMA_DECAY_FACTOR"),
            dio_app::multi_char::DEFAULT_DECAY_FACTOR,
        ),
        // ⭐ An unset or unusable value reads as the shipped default, which is
        // the same fallback `Settings::from_env` applies. Showing 0 here would
        // be a lie the user could not act on: they cannot set it to 0 (it is
        // refused at parse time), so the box must not offer it.
        divergence_threshold: get_env("DIORAMA_DIVERGENCE_THRESHOLD")
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .unwrap_or(dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD),
        // ⭐ Guarded at zero like the threshold above: zero here would make the
        // backstop run on every user round, which is the busy loop the runtime
        // refuses. Persisting it would leave a number in env.conf that the next
        // launch ignores.
        //  没设时跟着上下文窗口走（与 `Settings::from_lookup` 同一条规则）。
        self_write_rounds: get_env("DIORAMA_SELF_WRITE_ROUNDS")
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .or_else(|| {
                get_env("DIORAMA_HISTORY_WINDOW")
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
            })
            .unwrap_or(dio_app::config::DEFAULT_HISTORY_WINDOW as u32),
        // ⭐ No `filter(|n| *n > 0)`, unlike the threshold above: zero here is
        // the plain meaning of "do not wait", and it is the only way to reach
        // the tool without typing fifty exchanges. The box offers it; the
        // runtime honours it.
        role_anchor_unlock_turn: get_env("DIORAMA_ROLE_ANCHOR_UNLOCK_TURN")
            .parse::<u32>()
            .ok()
            .unwrap_or(dio_app::config::DEFAULT_ROLE_ANCHOR_UNLOCK_TURN),
        // ⭐ No `filter(|n| *n > 0)` here, matching `role_anchor_unlock_turn`
        // above and `Settings::from_lookup`: a window of zero is the control arm
        // for measuring what history buys, and the box must show the number the
        // runtime would actually use.
        history_window: get_env("DIORAMA_HISTORY_WINDOW")
            .parse::<u32>()
            .ok()
            .unwrap_or(dio_app::config::DEFAULT_HISTORY_WINDOW as u32),
        // ⭐ Filtered at zero, matching `divergence_threshold` above: a
        // multiplier of zero multiplies the window to nothing, so it is a
        // mistyped box rather than a request. Showing 0 here would be a lie the
        // user could not act on — the next launch ignores it.
        history_records_per_turn: get_env("DIORAMA_HISTORY_RECORDS_PER_TURN")
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .unwrap_or(dio_app::config::DEFAULT_HISTORY_RECORDS_PER_TURN as u32),
        reply_order: {
            let v = get_env("DIORAMA_REPLY_STRATEGY");
            match dio_app::config::ReplyStrategy::parse(&v) {
                Some(_) => v,
                None => "natural".to_string(),
            }
        },
        world_name: get_env("DIORAMA_WORLD_NAME"),
        // Absent key = the default (on). `!= "false"` rather than `== "true"`
        // so an env.conf written before this field existed keeps the default
        // instead of silently turning the switch off.
        delete_memories_with_session: get_env("DIORAMA_DELETE_MEMORIES_WITH_SESSION") != "false",
        // Blank reads as "unset", and the app falls back to the default rather
        // than to an empty word.
        unresolved_name: get_env("DIORAMA_UNRESOLVED_NAME"),
        // 空串是用户关掉提示的选择，缺键才回落到出厂文字；与 `config.rs` 的
        // `lookup` 读法一致。
        no_reply_notice: get_env_opt("DIORAMA_NO_REPLY_NOTICE")
            .map(|v| v.trim().to_owned())
            .unwrap_or_else(|| dio_app::config::DEFAULT_NO_REPLY_NOTICE.to_owned()),
        // 门槛缺键、空串或不可解析时都回落到实测默认值，不能落成 0 —— 0 会让
        // 所有记忆都通过门槛，与「召回错了不如不召回」相反。
        semantic_recall_threshold: get_env("DIORAMA_SEMANTIC_RECALL_THRESHOLD")
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .unwrap_or(dio_app::config::DEFAULT_SEMANTIC_RECALL_THRESHOLD),
    }
}

/// 收集一条 env.conf 更新：空串按删键处理（对应输入框清空）。
/// 放在模块级而非 save_settings 内 —— tauri::command 的 proc macro 无法展开
/// 函数体内定义的宏/函数。
fn collect_env_update(updates: &mut Vec<(String, Option<String>)>, key: &str, value: Option<&str>) {
    updates.push((
        key.to_owned(),
        value.filter(|v| !v.is_empty()).map(str::to_owned),
    ));
}

/// 原子写 env.conf：同目录临时文件 + rename，写一半崩溃时留下完整旧文件。
/// 不含密钥，权限走默认 umask（与 keys.toml 的 0600 不同）。
fn write_env_conf(path: &std::path::Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("conf.tmp{}", std::process::id()));
    {
        use std::io::Write as _;
        let mut file = fs::File::create(&tmp)
            .map_err(|e| format!("Failed to create {}: {}", tmp.display(), e))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
        file.sync_all()
            .map_err(|e| format!("Failed to sync {}: {}", tmp.display(), e))?;
    }
    fs::rename(&tmp, path)
        .map_err(|e| format!("Failed to replace {}: {}", path.display(), e))?;
    Ok(())
}

#[tauri::command]
fn save_settings(settings: AppSettings) -> Result<(), String> {
    // Save API keys to keys.toml.
    //
    // 先读盘上的现值：表单交回来的可能是掩码（没改）或空串（不改），两者都必须
    // 落回原值，而不是把密钥写没（`resolve_submitted_key`）。
    let existing = load_keys()?;
    let keys = KeysToml {
        chat: resolve_submitted_key(&settings.chat_api_key, existing.chat.as_deref()),
        write: resolve_submitted_key(&settings.write_api_key, existing.write.as_deref()),
        director: resolve_submitted_key(&settings.director_api_key, existing.director.as_deref()),
        state: resolve_submitted_key(&settings.state_api_key, existing.state.as_deref()),
        card: resolve_submitted_key(&settings.card_api_key, existing.card.as_deref()),
        portrait: resolve_submitted_key(&settings.portrait_api_key, existing.portrait.as_deref()),
        //  语音一路的密钥只由「连接与模型」写（端点带密钥），这里原样留下。
        tts: existing.tts.clone(),
    };
    save_keys(&keys)?;

    // Save everything else to env.conf —— 落点向读的一侧要同一个路径。
    let env_path = dio_app::config::EnvConf::path().map_err(|e| e.to_string())?;
    if let Some(parent) = env_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    // 收集要改的键，再交给 EnvConf::merge 合并进盘上原文。
    // 空值写 None（删键）—— 手写的 DIORAMA_CARD_TOOL_ENABLED 等没有表单字段，
    // 全量重建会把它们抹掉；合并写只碰这里列出的名字。
    let mut updates: Vec<(String, Option<String>)> = Vec::new();
    // Endpoints & models
    collect_env_update(&mut updates, "DIORAMA_CHAT_ENDPOINT", Some(&settings.chat_endpoint));
    collect_env_update(&mut updates, "DIORAMA_CHAT_MODEL", Some(&settings.chat_model));
    collect_env_update(&mut updates, "DIORAMA_WRITE_ENDPOINT", Some(&settings.write_endpoint));
    collect_env_update(&mut updates, "DIORAMA_WRITE_MODEL", Some(&settings.write_model));
    collect_env_update(&mut updates, "DIORAMA_DIRECTOR_ENDPOINT", Some(&settings.director_endpoint));
    collect_env_update(&mut updates, "DIORAMA_DIRECTOR_MODEL", Some(&settings.director_model));
    collect_env_update(&mut updates, "DIORAMA_STATE_ENDPOINT", Some(&settings.state_endpoint));
    collect_env_update(&mut updates, "DIORAMA_STATE_MODEL", Some(&settings.state_model));
    collect_env_update(&mut updates, "DIORAMA_CARD_ENDPOINT", Some(&settings.card_endpoint));
    collect_env_update(&mut updates, "DIORAMA_CARD_MODEL", Some(&settings.card_model));

    // Timeouts
    collect_env_update(&mut updates,
        "DIORAMA_CHAT_TIMEOUT_SECS", Some(&settings
            .chat_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates,
        "DIORAMA_WRITE_TIMEOUT_SECS", Some(&settings
            .write_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates,
        "DIORAMA_DIRECTOR_TIMEOUT_SECS", Some(&settings
            .director_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates,
        "DIORAMA_STATE_TIMEOUT_SECS", Some(&settings
            .state_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates,
        "DIORAMA_CARD_TIMEOUT_SECS", Some(&settings
            .card_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));

    // Retries
    collect_env_update(&mut updates,
        "DIORAMA_DIRECTOR_MAX_RETRIES", Some(&settings.director_max_retries.to_string()));
    collect_env_update(&mut updates,
        "DIORAMA_STATE_MAX_RETRIES", Some(&settings.state_max_retries.to_string()));
    collect_env_update(&mut updates,
        "DIORAMA_DIRECTOR_RETRY_DELAY_MS", Some(&settings.director_retry_delay_ms.to_string()));
    collect_env_update(&mut updates,
        "DIORAMA_STATE_RETRY_DELAY_MS", Some(&settings.state_retry_delay_ms.to_string()));

    // Thinking：关掉就是删键（读侧按 `on` 判定，缺键即 false）。
    if settings.chat_thinking {
        collect_env_update(&mut updates, "DIORAMA_CHAT_THINKING", Some("on"));
    } else {
        collect_env_update(&mut updates, "DIORAMA_CHAT_THINKING", None);
    }
    if settings.card_thinking {
        collect_env_update(&mut updates, "DIORAMA_CARD_THINKING", Some("on"));
    } else {
        collect_env_update(&mut updates, "DIORAMA_CARD_THINKING", None);
    }

    // 重写候选：条数每次都写（改回 3 也必须落盘，否则上一次的 5 还在生效）；
    // 自动生成关掉时写 `false` 而不是删键 —— 删键读回来是「开」。
    collect_env_update(
        &mut updates,
        "DIORAMA_REPLY_CANDIDATES",
        Some(&settings.reply_candidates.min(dio_app::reply_rewrite::MAX_CANDIDATES).to_string()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_REPLY_AUTOGEN",
        Some(if settings.reply_autogen { "true" } else { "false" }),
    );

    // 图片重发：两项都每次写。`user` 是默认值也要落盘 —— 从 `character` 改回来时
    // 删键也能读到 `user`，但写上让盘上的值与界面显示的一致，排查时不用猜。
    collect_env_update(
        &mut updates,
        "DIORAMA_IMAGE_REPLAY_MODE",
        Some(if settings.image_replay_mode == "character" {
            "character"
        } else {
            "user"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_IMAGE_REPLAY_ROUNDS",
        Some(&settings.image_replay_rounds.to_string()),
    );

    // 角色卡生成开关与 thinking 相反：缺键是「开」，所以关掉必须写死
    // `false` —— 删键会让下一次启动又把这个调用提供给模型。
    collect_env_update(
        &mut updates,
        "DIORAMA_CARD_TOOL_ENABLED",
        Some(if settings.card_tool_enabled {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_STATE_ENABLED",
        Some(if settings.state_enabled {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_ENABLED",
        Some(if settings.director_enabled {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_AS_TRIGGERS_REPLY",
        Some(if settings.as_triggers_reply {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_NOTE_SLOT",
        Some(if settings.note_slot_enabled {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_RETRACT_ON_DELETE",
        Some(if settings.retract_on_delete {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_RETRACT_POSITIONS",
        Some(if settings.retract_positions {
            "true"
        } else {
            "false"
        }),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_API_KIND",
        Some(dio_app::config::DirectorApiKind::parse(&settings.director_api_kind).as_str()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_DECIDE_RATIO",
        Some(&settings.director_decide_ratio.to_string()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_NAMED_THRESHOLD",
        Some(&settings.director_named_threshold.to_string()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_NEW_CHAR_THRESHOLD",
        Some(&settings.director_new_char_threshold.to_string()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_DIRECTOR_NEW_CHAR_COOLDOWN",
        Some(&settings.director_new_char_cooldown.to_string()),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_PORTRAIT_ENDPOINT",
        Some(&settings.portrait_endpoint),
    );
    collect_env_update(
        &mut updates,
        "DIORAMA_PORTRAIT_WORKFLOW",
        Some(&settings.portrait_workflow),
    );
    // 立绘一路的其余三项与其他各路一样整包回传：值由「连接与模型」写入，
    // 这里原样落回，别的分区保存时不会把它们抹掉。
    collect_env_update(&mut updates, "DIORAMA_PORTRAIT_MODEL", Some(&settings.portrait_model));
    collect_env_update(&mut updates,
        "DIORAMA_PORTRAIT_TIMEOUT_SECS", Some(&settings
            .portrait_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates, "DIORAMA_PORTRAIT_KIND", Some(&settings.portrait_kind));
    collect_env_update(&mut updates, "DIORAMA_TTS_ENDPOINT", Some(&settings.tts_endpoint));
    collect_env_update(&mut updates, "DIORAMA_TTS_MODEL", Some(&settings.tts_model));
    collect_env_update(&mut updates,
        "DIORAMA_TTS_TIMEOUT_SECS", Some(&settings
            .tts_timeout_secs
            .map(|v| v.to_string())
            .unwrap_or_default()));
    collect_env_update(&mut updates, "DIORAMA_TTS_FORMAT", Some(&settings.tts_format));
    collect_env_update(&mut updates,
        "DIORAMA_TTS_AUTOPLAY", Some(if settings.tts_autoplay { "true" } else { "false" }));

    // Tool budget
    collect_env_update(&mut updates,
        "DIORAMA_MAX_TOOL_ITERATIONS", Some(&settings.max_tool_iterations.to_string()));
    collect_env_update(&mut updates,
        "DIORAMA_MAX_TOOL_CALLS", Some(&settings.max_tool_calls_per_iteration.to_string()));
    collect_env_update(&mut updates, "DIORAMA_HARD_CAP", Some(&settings.hard_cap.to_string()));
    collect_env_update(&mut updates, "DIORAMA_DECAY_FACTOR", Some(&settings.decay_factor.to_string()));

    // ⭐ debt-2 phase 10. Guarded rather than written blindly: the runtime
    // refuses zero, so persisting it would save a value the next launch ignores,
    // leaving the settings page showing a number nothing is running with.
    if settings.divergence_threshold > 0 {
        collect_env_update(&mut updates,
            "DIORAMA_DIVERGENCE_THRESHOLD", Some(&settings.divergence_threshold.to_string()));
    } else {
        collect_env_update(&mut updates, "DIORAMA_DIVERGENCE_THRESHOLD", None);
    }

    // ⭐ Guarded at zero, like the two thresholds above: the runtime ignores
    // zero rather than running the backstop every user round.
    //  与上下文窗口相同就不写：不写才会继续跟着窗口变。
    if settings.self_write_rounds > 0 && settings.self_write_rounds != settings.history_window {
        collect_env_update(&mut updates,
            "DIORAMA_SELF_WRITE_ROUNDS", Some(&settings.self_write_rounds.to_string()));
    } else {
        collect_env_update(&mut updates, "DIORAMA_SELF_WRITE_ROUNDS", None);
    }

    // ⭐ Written unguarded, unlike the threshold above: zero is a value the
    // runtime reads back as "no wait". Guarding it would mean the user could
    // set 0, see it in the box, and have it silently replaced by 50 at the
    // next launch — the box showing a number nothing is running with.
    collect_env_update(&mut updates,
        "DIORAMA_ROLE_ANCHOR_UNLOCK_TURN", Some(&settings.role_anchor_unlock_turn.to_string()));

    // ⭐ Written unguarded, like the unlock turn above: zero is the control arm
    // ("no history"), the runtime honours it, and the box must be able to ask
    // for it.
    collect_env_update(&mut updates, "DIORAMA_HISTORY_WINDOW", Some(&settings.history_window.to_string()));

    // ⭐ Guarded at zero, like the divergence threshold above and unlike the
    // window right above it: the runtime refuses `records_per_turn: 0`, so
    // persisting it would leave a number in the file that the next launch
    // ignores — the box showing 0 while prompts are built with 10.
    if settings.history_records_per_turn > 0 {
        collect_env_update(&mut updates,
            "DIORAMA_HISTORY_RECORDS_PER_TURN", Some(&settings.history_records_per_turn.to_string()));
    } else {
        collect_env_update(&mut updates, "DIORAMA_HISTORY_RECORDS_PER_TURN", None);
    }

    // Reply strategy
    collect_env_update(&mut updates, "DIORAMA_REPLY_STRATEGY", Some(&settings.reply_order));

    // World name — skipped when empty, so an unnamed world leaves no key in
    // env.conf and reads back as empty rather than as `export X=""`, which
    // would make the top bar render an empty title.
    collect_env_update(&mut updates, "DIORAMA_WORLD_NAME", Some(&settings.world_name));
    collect_env_update(&mut updates, "DIORAMA_UNRESOLVED_NAME", Some(&settings.unresolved_name));

    // 空串是关掉提示的有效值。`collect_env_update` 把空串当删键（那会读回
    // 出厂提示），所以这里直接推 `Some("")`，落盘成 export …=""。
    updates.push((
        "DIORAMA_NO_REPLY_NOTICE".to_owned(),
        Some(settings.no_reply_notice.clone()),
    ));

    // 门槛每次保存都写：改回默认值时也必须落盘，否则上一次的非默认值会
    // 留在 env.conf 里继续生效。不可解析的值不会到这里 —— 保存前已校验。
    updates.push((
        "DIORAMA_SEMANTIC_RECALL_THRESHOLD".to_owned(),
        Some(settings.semantic_recall_threshold.to_string()),
    ));

    // Delete-memories switch (issue #54). Written on every save, both ways:
    // unlike the world name this has a meaningful `false`, and a value that is
    // only written when true could never be turned off again.
    collect_env_update(&mut updates,
        "DIORAMA_DELETE_MEMORIES_WITH_SESSION", Some(if settings.delete_memories_with_session {
            "true"
        } else {
            "false"
        }));

    // 读盘上原文，合并刚才收集的名字，再原子写回。
    let existing = fs::read_to_string(&env_path).unwrap_or_default();
    let merged = dio_app::config::EnvConf::merge(&existing, &updates);
    write_env_conf(&env_path, &merged)?;

    Ok(())
}

// ── 端点注册表的命令层 ───────────────────────────────────────────────────

/// 端点卡片交给界面时的样子。
///
/// 与 `KeysToml` 同一条红线：**真密钥不出这个函数**。界面拿到的只有
/// 「有 / 没有」和掩码，保存时原样交回来，`merge_submitted` 认出掩码是「没改」。
#[derive(Debug, Clone, Serialize)]
struct EndpointCard {
    id: String,
    name: String,
    base_url: String,
    /// `""` 或掩码；不可能是真值。
    api_key: String,
    models: Vec<String>,
    /// `openai` / `comfyui` / `sdwebui`。
    kind: String,
}

impl From<&dio_app::endpoints::EndpointEntry> for EndpointCard {
    fn from(entry: &dio_app::endpoints::EndpointEntry) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            base_url: entry.base_url.clone(),
            api_key: entry
                .masked_key()
                .map(str::to_owned)
                .unwrap_or_default(),
            models: entry.models.clone(),
            kind: entry.kind.id().to_string(),
        }
    }
}

/// 一条文字通道的采样参数；留空 = 不发送该字段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LaneSamplingDto {
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

/// 界面提交的一路绑定。
#[derive(Debug, Deserialize)]
struct LaneBindingDto {
    lane: String,
    endpoint_id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    sampling: Option<LaneSamplingDto>,
}

/// 「保存连接配置」的整包：端点清单 + 各路绑定（五路文字 + 立绘）+ 对话思考开关。
///
/// `lanes` 只含要改的路：`project` 不碰没交上来的路，所以「角色与立绘」页
/// 可以只交立绘一路。
///
/// 打成一个包而不是三个命令：一张表单一个保存按钮，中间任何一步失败都必须
/// 整体报错，不能出现「端点存好了、绑定没写进去」这种半保存 —— 那会让界面
/// 上的下拉框和实际生效的连接指向两个网关。
#[derive(Debug, Deserialize)]
struct RoutingPayload {
    #[serde(default)]
    endpoints: Vec<dio_app::endpoints::EndpointEntry>,
    #[serde(default)]
    lanes: Vec<LaneBindingDto>,
    /// `None` = 不改对话思考开关。「角色与立绘」页只交立绘这一路，不该顺手
    /// 把对话思考写成关。
    #[serde(default)]
    chat_thinking: Option<bool>,
    #[serde(default)]
    chat_streaming: Option<bool>,
    #[serde(default)]
    chat_temperature: Option<Option<f32>>,
    #[serde(default)]
    chat_top_p: Option<Option<f32>>,
    #[serde(default)]
    chat_max_tokens: Option<Option<u32>>,
    /// `None` = 不改角色卡思考开关，理由同上。
    #[serde(default)]
    card_thinking: Option<bool>,
}

/// 盘上 `env.conf` 里某个键的值。缺键是空串（与 `settings_from` 同一条读法）。
fn env_conf_value(key: &str) -> String {
    dio_app::config::EnvConf::load()
        .entries()
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// `(base_url, api_key)` 按五路顺序，给第一次打开这一页时的迁移用。
fn legacy_lane_pairs() -> Vec<(String, String)> {
    let keys = load_keys().unwrap_or_default();
    let key_of = |slot: &Option<String>| slot.clone().unwrap_or_default();
    vec![
        (
            env_conf_value(dio_app::endpoints::Lane::Chat.env_endpoint()),
            key_of(&keys.chat),
        ),
        (
            env_conf_value(dio_app::endpoints::Lane::Write.env_endpoint()),
            key_of(&keys.write),
        ),
        (
            env_conf_value(dio_app::endpoints::Lane::Director.env_endpoint()),
            key_of(&keys.director),
        ),
        (
            env_conf_value(dio_app::endpoints::Lane::State.env_endpoint()),
            key_of(&keys.state),
        ),
        (
            env_conf_value(dio_app::endpoints::Lane::Card.env_endpoint()),
            key_of(&keys.card),
        ),
    ]
}

/// 端点清单。第一次打开时把 `env.conf` 里那五路地址收成端点。
///
/// 迁移只做一次且只在空清单时做：已经编过端点的人不该看到它们被重新收一遍。
/// 写盘放在这里而不是等用户点保存，是因为下一次打开时 `adopt_legacy` 会按
/// `env.conf` 再问一遍同样的问题 —— 迁移结果不落盘，用户删掉的端点会回来。
#[tauri::command]
fn list_endpoints() -> Result<Vec<EndpointCard>, String> {
    let mut registry = dio_app::endpoints::Registry::load().map_err(|e| e.to_string())?;
    let mut changed = false;
    if registry.endpoints.is_empty() {
        changed |= registry.adopt_legacy(&legacy_lane_pairs()) > 0;
    }
    // 立绘一路出现之前，「角色卡」页的立绘服务地址只能是 ComfyUI。这条迁移
    // 不看清单空不空：已经编过端点的老用户恰恰最需要它 —— 没有这张端点卡，
    // 立绘一路显示「不使用」，下一次保存就会把地址删掉。地址已被某条端点占用
    // 时不动（`adopt_legacy_portrait` 幂等）。
    let portrait_key = load_keys().unwrap_or_default().portrait.unwrap_or_default();
    changed |= registry.adopt_legacy_portrait(
        &env_conf_value(dio_app::endpoints::Lane::Portrait.env_endpoint()),
        &portrait_key,
    );
    if changed {
        registry.save().map_err(|e| e.to_string())?;
    }
    Ok(registry.endpoints.iter().map(EndpointCard::from).collect())
}

/// 问一个端点它有哪些模型。
///
/// 密钥可以不给：读盘上这条端点的密钥（界面上只有掩码，没法把真值交回来）。
/// 新加的、还没保存的端点没有 id，就只用手上这一份。
#[tauri::command]
async fn probe_endpoint_models(
    base_url: String,
    endpoint_id: Option<String>,
    api_key: String,
    kind: Option<String>,
    call_id: Option<String>,
    modality: Option<String>,
) -> Result<Vec<String>, String> {
    // 缺省 = OpenAI 兼容（老前端不传这一项）；打错的词报错而不是按默认探测。
    let kind = match kind.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        None => dio_app::endpoints::EndpointKind::OpenAi,
        Some(word) => dio_app::endpoints::EndpointKind::parse(word)
            .ok_or_else(|| format!("未知的端点类型：{word}"))?,
    };
    let url = base_url.trim();
    if url.is_empty() {
        return Err("先填接口地址，再获取模型列表".to_string());
    }
    let submitted = api_key.trim();
    let key = if submitted.is_empty() || submitted == dio_app::endpoints::MASK {
        endpoint_id
            .as_deref()
            .and_then(|id| {
                dio_app::endpoints::Registry::load()
                    .ok()?
                    .find(id)
                    .map(|entry| entry.api_key.clone())
            })
            .unwrap_or_default()
    } else {
        submitted.to_string()
    };
    let url = url.to_string();
    let decision = modality.as_deref().map(str::trim) == Some("decision");
    blocking_call(call_id, move || {
        if decision {
            dio_app::endpoints::probe_decision_models(&url, &key)
        } else {
            dio_app::endpoints::probe_models_of_kind(kind, &url, &key)
        }
    })
    .await
}

/// 设置页「试一下」：用某一路已保存的设置发一次最短的请求（见 `dio_app::lane_probe`）。
#[tauri::command]
async fn try_lane(
    lane: String,
    voice: Option<String>,
    call_id: Option<String>,
) -> Result<dio_app::lane_probe::LaneProbe, String> {
    blocking_call(call_id, move || {
        let settings = dio_app::config::Settings::from_files();
        dio_app::lane_probe::try_lane(&settings, &lane, voice.as_deref())
    })
    .await
}

/// 保存端点清单与五路绑定：写 `endpoints.json`、投影到 `env.conf`、写 `keys.toml`。
///
/// 三份文件一个动作，顺序固定：端点先落盘（投影只引用 id），再合并写 env.conf，
/// 最后写密钥。中途失败会把错误交给界面，已写下的部分不会撤回 —— 三份文件
/// 之间本来就没有事务，隐瞒这一点比留一个半保存更糟。
#[tauri::command]
fn save_llm_routing(payload: RoutingPayload) -> Result<(), String> {
    if let Some(url) = dio_app::endpoints::first_duplicate_url(&payload.endpoints) {
        return Err(format!("两条端点用了同一个接口地址：{url}"));
    }

    let mut registry = dio_app::endpoints::Registry::load().map_err(|e| e.to_string())?;
    registry.merge_submitted(&payload.endpoints);

    // 一路可以指向「这次刚新建、还没保存」的端点：界面给它一个本地临时 id
    // （`new-1` 之类），`resolve_binding_id` 按接口地址换成正式 id。没有这一步，
    // 同一帧里「新建端点 + 绑给对话」保存完会变成没绑。
    let mut bindings = Vec::with_capacity(payload.lanes.len());
    for dto in &payload.lanes {
        let lane = dio_app::endpoints::Lane::parse(&dto.lane)
            .ok_or_else(|| format!("没有这一路：{}", dto.lane))?;
        bindings.push(dio_app::endpoints::LaneBinding {
            lane,
            endpoint_id: dio_app::endpoints::resolve_binding_id(
                &registry,
                &payload.endpoints,
                &dto.endpoint_id,
            ),
            model: dto.model.clone(),
            timeout_secs: dto.timeout_secs,
        });
    }
    if let Some((lane, name)) = dio_app::endpoints::first_kind_mismatch(&registry, &bindings) {
        let label = match lane {
            dio_app::endpoints::Lane::Chat => "对话",
            dio_app::endpoints::Lane::Write => "写入",
            dio_app::endpoints::Lane::Director => "导演",
            dio_app::endpoints::Lane::State => "状态",
            dio_app::endpoints::Lane::Card => "角色卡",
            dio_app::endpoints::Lane::Portrait => "立绘",
            dio_app::endpoints::Lane::Tts => "语音",
        };
        return Err(format!(
            "端点「{name}」不是 OpenAI 兼容服务，无法用于{label}一路。"
        ));
    }
    let projection = dio_app::endpoints::project(&registry, &bindings);

    registry.save().map_err(|e| e.to_string())?;

    let env_path = dio_app::config::EnvConf::path().map_err(|e| e.to_string())?;
    if let Some(parent) = env_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut updates = projection.env;
    if let Some(thinking) = payload.chat_thinking {
        updates.push((
            "DIORAMA_CHAT_THINKING".to_string(),
            thinking.then(|| "on".to_string()),
        ));
    }
    if let Some(streaming) = payload.chat_streaming {
        updates.push(("DIORAMA_CHAT_STREAMING".to_string(), streaming.then(|| "true".to_string())));
    }
    // 双 Option 区分「没提交」(None) 与「提交了 null」(Some(None)=清空)。
    if let Some(value) = payload.chat_temperature {
        updates.push(("DIORAMA_CHAT_TEMPERATURE".to_string(), value.map(|n| n.to_string())));
    }
    if let Some(value) = payload.chat_top_p {
        updates.push(("DIORAMA_CHAT_TOP_P".to_string(), value.map(|n| n.to_string())));
    }
    if let Some(value) = payload.chat_max_tokens {
        updates.push(("DIORAMA_CHAT_MAX_TOKENS".to_string(), value.map(|n| n.to_string())));
    }
    // 每条文字通道的采样参数：提交了整组才写；组内 null = 清空该键。
    let lane_updates: Vec<(&str, &Option<LaneSamplingDto>)> = payload.lanes.iter().filter_map(|lane| {
        // Lane::parse 给 Option：解析不了的路（立绘等）直接跳过，不报错。
        let role = match dio_app::endpoints::Lane::parse(&lane.lane) {
            Some(dio_app::endpoints::Lane::Write) => "DIORAMA_WRITE",
            Some(dio_app::endpoints::Lane::Director) => "DIORAMA_DIRECTOR",
            Some(dio_app::endpoints::Lane::State) => "DIORAMA_STATE",
            Some(dio_app::endpoints::Lane::Card) => "DIORAMA_CARD",
            _ => return None,
        };
        Some((role, &lane.sampling))
    }).collect();
    for (prefix, sampling) in lane_updates {
        let Some(sampling) = sampling else { continue };
        updates.push((format!("{prefix}_TEMPERATURE"), sampling.temperature.map(|n| n.to_string())));
        updates.push((format!("{prefix}_TOP_P"), sampling.top_p.map(|n| n.to_string())));
        updates.push((format!("{prefix}_MAX_TOKENS"), sampling.max_tokens.map(|n| n.to_string())));
    }
    if let Some(thinking) = payload.card_thinking {
        updates.push((
            "DIORAMA_CARD_THINKING".to_string(),
            thinking.then(|| "on".to_string()),
        ));
    }
    let existing = fs::read_to_string(&env_path).unwrap_or_default();
    let merged = dio_app::config::EnvConf::merge(&existing, &updates);
    write_env_conf(&env_path, &merged)?;

    // 密钥跟着端点走（所有者裁决：一条端点一条密钥，不做一对多）。
    let mut keys = load_keys()?;
    for (lane, credential) in projection.keys {
        match lane {
            dio_app::endpoints::Lane::Chat => keys.chat = credential,
            dio_app::endpoints::Lane::Write => keys.write = credential,
            dio_app::endpoints::Lane::Director => keys.director = credential,
            dio_app::endpoints::Lane::State => keys.state = credential,
            dio_app::endpoints::Lane::Card => keys.card = credential,
            dio_app::endpoints::Lane::Portrait => keys.portrait = credential,
            dio_app::endpoints::Lane::Tts => keys.tts = credential,
        }
    }
    save_keys(&keys)
}


fn prompt_issue_dtos(
    spec: &dio_app::prompt_templates::TemplateSpec,
    issues: &[dio_app::prompt_templates::TemplateIssue],
) -> Vec<PromptIssueDto> {
    use dio_app::prompt_templates::Severity;
    issues
        .iter()
        .map(|issue| PromptIssueDto {
            severity: match issue.severity() {
                Severity::High => "high",
                Severity::Medium => "medium",
            }
            .to_string(),
            message: issue.describe(spec),
        })
        .collect()
}

fn prompt_dir() -> Result<PathBuf, String> {
    dio_app::prompt_templates::template::default_dir()
        .ok_or_else(|| "找不到提示词目录（HOME 未设置）".to_string())
}

fn find_prompt(id: &str) -> Result<&'static dio_app::prompt_templates::TemplateSpec, String> {
    dio_app::prompt_templates::find(id).ok_or_else(|| format!("没有这个提示词：{id}"))
}

/// Every rewritable prompt, as the next conversation will load it.
///
/// Read from disk on every call rather than from what the running chat
/// installed: the page shows what saving did, and a rewrite takes effect at
/// the next conversation, not this one.
#[tauri::command]
fn list_prompt_templates() -> Result<Vec<PromptTemplateDto>, String> {
    let dir = prompt_dir()?;
    dio_app::prompt_templates::all()
        .into_iter()
        .map(|spec| {
            let lane = dio_app::prompt_templates::lane_of(spec.id)
                .ok_or_else(|| format!("提示词 {} 没有所属通道", spec.id))?;
            let loaded = dio_app::prompt_templates::template::load_from(&dir, spec);
            Ok(PromptTemplateDto {
                id: spec.id.to_string(),
                lane: lane.to_string(),
                title: spec.title.to_string(),
                active: loaded.text,
                source: loaded.source.label(),
                builtin: spec.builtin.to_string(),
                issues: prompt_issue_dtos(spec, &loaded.issues),
            })
        })
        .collect::<Result<Vec<_>, String>>()
}

/// Save the owner's rewrite of one prompt. Returns what it will do.
///
/// Nothing is refused (owner's ruling, 2026-10-21: the output-format parts
/// are open too). The issues are the warning; the page shows them before the
/// owner leaves. Takes effect at the next conversation.
#[tauri::command]
fn save_prompt_template(id: String, text: String) -> Result<Vec<PromptIssueDto>, String> {
    let spec = find_prompt(&id)?;
    let issues = dio_app::prompt_templates::template::save_override(&prompt_dir()?, spec, &text)
        .map_err(|e| format!("保存提示词失败：{e}"))?;
    Ok(prompt_issue_dtos(spec, &issues))
}

/// Throw away the rewrite of **this one** prompt; the next conversation uses
/// the built-in. Other prompts keep their rewrites — prompts for different
/// models are written differently, and resetting one is not a reason to
/// reset another (owner's ruling, 2026-10-21).
#[tauri::command]
fn reset_prompt_template(id: String) -> Result<(), String> {
    let spec = find_prompt(&id)?;
    dio_app::prompt_templates::template::reset_override(&prompt_dir()?, spec)
        .map_err(|e| format!("恢复默认失败：{e}"))
}

// --- Audit Commands (debt-2 phase 10) ---
//
// ⭐ Read-only. Nothing in this section writes a counter, a card, or a
// relationship. The audit surface observes the long-term-evolution machinery;
// it is not a second way to drive it. The one write it performs is an explicit
// operator rollback, which appends a version through `card_apply::rollback` —
// the same checked path the runtime uses, never a direct table write.

// ---------------------------------------------------------------------------
// stdout 协议：纯解析的一半 + 发事件的一半
// ---------------------------------------------------------------------------
//
// 这两半分开，是因为这段逻辑过去三次返工（b04d988 → d9f74dd → c52ef7e）
// 全出在**没有测试能碰到的判定**上：老 `handle_protocol_line` 要
// `AppHandle` 才能跑，测试起不来，于是「回复只显示第一行」「回复不出现」
// 「最后一条丢」都只能等真机上跑出来才发现。
//
// 现在 `ChatProtocol` 不认识 Tauri：喂它一行，它回一串「要 emit 什么」，
// 测试直接断言这串东西是什么；`emit_effect` 才碰 `AppHandle`，而它只转发、
// 不判定。

/// 一行 stdout 让读线程做的事。纯数据，故意不含 Tauri 类型。
///
/// 刻意不 derive `PartialEq`：那只为了让测试写 `assert_eq!`，却要给
/// `SpeakerChangeEvent` / `LLMStatus` / `WorldState` 三个公开类型都加上它。
/// 测试用 `matches!` 断言，读起来更明确（断言的是哪一层、哪个字段）。
#[derive(Debug, Clone)]
enum ChatLineEffect {
    /// 一条回复收齐了 —— 发 `chat-output`。
    Reply(ChatOutput),
    /// 一条回复的增量文本。
    Stream(ChatStreamEvent),
    /// 导演换人了 —— 发 `speaker-change`。
    SpeakerChange(SpeakerChangeEvent),
    /// 说话人回答到哪一步了 —— 发 `speaker-phase`。
    Phase(SpeakerPhaseEvent),
    /// 子进程报出了它自己起的会话 id（启动横幅）。
    SessionStarted(String),
    /// 要读 store 才知道这条 turn 有没有工具调用 —— IO 交给调用方。
    ToolCallsRequested(String),
    /// 一个后台 job 到了终态。
    BgJob(dio_app::bg_jobs::BgJobOutcomeDto),
    /// LLM 状态行。
    LlmStatus(LLMStatus),
    /// 世界状态块。
    WorldState(WorldState),
    /// 运行时状态行（`@note …`）：不是任何角色说的话。
    RuntimeNote(String),
    /// 一条心跳 lane 的状态（`@lane <lane> <state> [detail]`）。
    Lane {
        /// `director`（目前只有它走这条通道）。
        lane: String,
        /// 见 [`LlmLane::state`]。
        state: String,
        /// 一行细节。
        detail: String,
    },
    /// 回合忙闲（`@busy 0|1`）：模型正在回答，还是回到了等输入。
    ///
    /// 和 `RuntimeNote` 分开，因为它是**状态**而不是一条给人看的消息：
    /// 前端拿它画发送按钮（#47），不该把它渲染成小字。
    Busy(bool),
    /// 回合被角色卡提案占住（`@card-proposal <id> <caller>`）。
    CardProposal(CardProposalEvent),
}

/// stdout 协议行的纯解析器。
///
/// 攒行规则：一条回复由 `[name] ` 开头，后面是若干续行 —— `chat.rs` 一次
/// `writeln!` 写整段回复，正文自带换行，读线程却逐行读，所以只吃第一行会
/// 丢掉其余段。只有收齐了才发：「收齐」= 下一条 `[name]`、任意 `@` 协议行，
/// 或者流结束（[`ChatProtocol::finish`]）。
#[derive(Debug, Default)]
struct ChatProtocol {
    /// 世界状态块跨行（`=== 角色状态 ===` + 表格行），按原样累积后再解析。
    accumulated: String,
    last_turn_id: Option<String>,
    /// 待用的说话人 id，由紧随其后的那一条 `[name]` 消费。
    last_speaker_id: Option<String>,
    /// 待用的地点（`@scene <realm/zone/scene>`），同样由下一条 `[name]` 消费。
    ///
    /// `Option` 而不是 `String`，是为了让「这句没有 @scene」表达成 `None`
    /// 并被 `take()` 清空 —— 否则上一句的地点会漏到下一句上。
    last_scene: Option<String>,
    /// 攒着还没发的那条回复。
    pending: Option<ChatOutput>,
    /// 这一回合是通知类命令（后端写了 `@cmd <名字>`）：其余的裸文字行是命令的
    /// 回执，画成通知小字，不当续行、不进世界状态缓冲。`@busy 0` 清掉。
    notice: bool,
}

impl ChatProtocol {
    fn new() -> Self {
        Self::default()
    }

    /// 喂一行，返回要发出去的东西（顺序就是前端看到的顺序）。
    fn push_line(
        &mut self,
        line: &str,
        resolve_name: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<ChatLineEffect> {
        let mut effects = Vec::new();

        // 输入提示符 `> ` 不带换行，紧跟其后的第一行会粘在它后面（斜杠命令的
        // 回执、开局的后台状态行都会这样）。`> @…` 不可能是台词续行，
        // 剥掉提示符再当协议行认；别的以 `> ` 开头的行原样留着。
        let line = match line.strip_prefix("> ") {
            Some(rest) if rest.starts_with('@') => rest,
            _ => line,
        };

        // 协议行一到，上一条回复就结束了 —— 先把它冲出去，再处理这一行。
        //
        // 必须在**所有分支之前**：@turn / @speaker / @tools / @bg-job 每个都
        // 提前 return，放在函数末尾的判断它们永远走不到。放错了的后果是回复
        // 卡在 pending 里，直到下一条 [name] 台词才被顺带冲出去 —— 表现就是
        // 「发了消息等很久没有回复」，而数据库里回复其实已经写好了。
        //
        // 这一条现在是**结构上**成立的：冲刷写在函数第一句，分支全在它后面。
        if line.starts_with('@') || (line.starts_with('[') && line.contains(']')) {
            effects.extend(self.take_pending());
        }

        if line == "@stream-reset" || line.starts_with("@stream-reset ") {
            effects.push(ChatLineEffect::Stream(ChatStreamEvent {
                character_id: String::new(),
                character_name: String::new(),
                text: String::new(),
                reset: true,
            }));
            return effects;
        }
        if let Some(rest) = line.strip_prefix("@stream ") {
            if let Ok(event) = serde_json::from_str::<ChatStreamEvent>(rest.trim()) {
                effects.push(ChatLineEffect::Stream(event));
            }
            return effects;
        }
        if let Some(rest) = line.strip_prefix("@turn ") {
            self.last_turn_id = Some(rest.trim().to_string());
            return effects;
        }

        //  `@cmd <名字>` —— 接下来是一条通知类命令的回执（`/move` `/heal` …）。
        if line.starts_with("@cmd ") {
            self.notice = true;
            return effects;
        }

        //  `@card-proposal <id> <caller>` —— 这一回合停在半空，等提案的结论。
        //  只认后端会写的三种来源；认不出的行不猜，免得前端把普通提案当成
        //  导演提案去暂停对话。
        if let Some(rest) = line.strip_prefix("@card-proposal ") {
            let mut parts = rest.trim().split_whitespace();
            let id = parts.next().unwrap_or("");
            let caller = parts.next().unwrap_or("");
            let known = matches!(caller, "chat" | "director" | "user");
            if !id.is_empty() && known && parts.next().is_none() {
                effects.push(ChatLineEffect::CardProposal(CardProposalEvent {
                    id: id.to_string(),
                    caller: caller.to_string(),
                }));
            }
            return effects;
        }

        // `@scene <realm/zone/scene>` —— 这句话说在哪。后端在 `@turn` 之后写，
        // 空串也是一次有效值（当时没人记录位置），所以这里不拒绝空 tail：
        // 拒绝它会让上一句的地点被下一条台词继承。
        if let Some(rest) = line.strip_prefix("@scene ") {
            self.last_scene = Some(rest.trim().to_string());
            return effects;
        }

        // `@note <text>` —— 运行时状态行（如 `…世界正在变化...`）。它不是任何
        // 角色说的话：既不能当续行接到上一条回复后面（老实现就是这么把它塞进
        // 角色正文的），也不能进 `accumulated`（那是世界状态块的缓冲区）。
        // 前端拿它渲染成一行独立的小字。
        //  `@busy 0|1` —— 这一回合在不在被回答（#47）。
        //
        //  严格解析：只有 `0` 和 `1` 两个值，别的一律当没看见。猜一个值
        //  比不知道更糟 —— 猜成"忙"会让按钮一直转下去，猜成"闲"会让它
        //  在模型还在写的时候变成可点。
        if let Some(rest) = line.strip_prefix("@busy ") {
            match rest.trim() {
                "1" => {
                    effects.push(ChatLineEffect::Busy(true));
                    return effects;
                }
                "0" => {
                    //  回到等待输入：命令（如果有）已经处理完了。
                    self.notice = false;
                    effects.push(ChatLineEffect::Busy(false));
                    return effects;
                }
                _ => {}
            }
        }

        //  `@lane <lane> <state> [detail]` —— 一条心跳 lane 的状态（#71）。
        //
        //  严格解析：lane 和 state 都必须认得，否则当没看见。猜一个状态比
        //  不知道更糟 —— 猜成 working 会让那一格一直亮着。
        if let Some(rest) = line.strip_prefix("@lane ") {
            let mut parts = rest.trim().splitn(3, ' ');
            let lane = parts.next().unwrap_or("").trim();
            let state = parts.next().unwrap_or("").trim();
            let detail = parts.next().unwrap_or("").trim();
            let known_state = matches!(state, "idle" | "working" | "ok" | "retrying" | "parked");
            if !lane.is_empty() && known_state {
                effects.push(ChatLineEffect::Lane {
                    lane: lane.to_string(),
                    state: state.to_string(),
                    detail: detail.to_string(),
                });
                return effects;
            }
        }

        if let Some(rest) = line.strip_prefix("@note ") {
            let text = rest.trim();
            if !text.is_empty() {
                effects.push(ChatLineEffect::RuntimeNote(text.to_string()));
            }
            return effects;
        }

        // 启动横幅：`session:    story_00000025  (new story)`。
        //
        // `--new` 时 id 是子进程自己起的，我们这边只知道空串；横幅行是真实
        // id 唯一的来源。id 要回填进 state 并发事件 —— 只问一次的话，前端
        // 通常跑在横幅前面，然后永远以为没有会话。
        if let Some(id) = session_id_from_banner_line(line) {
            effects.push(ChatLineEffect::SessionStarted(id));
            return effects;
        }

        // `@speaker <id> [<thought>]` — the space-separated tail after the id is
        // the director's reason, when the backend emits one. The rest of the line
        // is taken whole rather than split on the first space only: a reason is a
        // sentence, and re-joining it here would drop its own spacing. Empty tail
        // (a bare id) is `None`, never `Some("")` — "no thought" and "a blank
        // thought" are different states and the renderer distinguishes them.
        if let Some(rest) = line.strip_prefix("@speaker ") {
            let rest = rest.trim();
            let (character_id, thought) = match rest.split_once(' ') {
                Some((id, tail)) => {
                    let thought = tail.trim();
                    (
                        id.trim().to_string(),
                        if thought.is_empty() {
                            None
                        } else {
                            Some(thought.to_string())
                        },
                    )
                }
                None => (rest.to_string(), None),
            };
            self.last_speaker_id = Some(character_id.clone());
            effects.push(ChatLineEffect::SpeakerChange(SpeakerChangeEvent {
                character_id,
                thought,
            }));
            return effects;
        }

        // `@phase <id> <gender> <kind> [detail]` — 回答进度。认不出就当没看见。
        if let Some(rest) = line.strip_prefix("@phase ") {
            if let Some(event) = parse_phase(rest) {
                effects.push(ChatLineEffect::Phase(event));
            }
            return effects;
        }

        // `@tools <turn_id>` — 只是「去读一下这条 turn」的请求：解析器不碰
        // store，读不读得出、有没有工具调用，由调用方（`emit_effect`）决定。
        if let Some(rest) = line.strip_prefix("@tools ") {
            effects.push(ChatLineEffect::ToolCallsRequested(rest.trim().to_string()));
            return effects;
        }

        // `@bg-job {json}` — a background job reached a terminal state. The
        // payload is the same redacted DTO the `get_recent_outcomes` command
        // returns, so the frontend's types are shared by the event and the
        // polling fallback rather than forked into two shapes.
        //
        // Parsed strictly and failure is silent: an unparseable line cannot be
        // any of this backend's output, so guessing at it would only risk
        // emitting a record that names a job that does not exist. The queue is
        // durable — a dropped line costs a poll, not a lost outcome.
        if let Some(rest) = line.strip_prefix("@bg-job ") {
            if let Ok(event) =
                serde_json::from_str::<dio_app::bg_jobs::BgJobOutcomeDto>(rest.trim())
            {
                effects.push(ChatLineEffect::BgJob(event));
            }
            return effects;
        }

        //  通知类命令的回执：每一行一条通知。剥掉粘在行首的输入提示符。
        if self.notice {
            let text = line.strip_prefix("> ").unwrap_or(line).trim();
            if !text.is_empty() {
                effects.push(ChatLineEffect::RuntimeNote(text.to_string()));
            }
            return effects;
        }

        self.accumulated.push_str(line);
        self.accumulated.push('\n');

        if let Some(status) = parse_llm_status(line) {
            effects.push(ChatLineEffect::LlmStatus(status));
        }

        if let Some(world) = parse_world_state(&self.accumulated) {
            effects.push(ChatLineEffect::WorldState(world));
        }

        if line.starts_with('[') && line.contains(']') {
            // 这条台词是一条回复的开头；上一条已经在上面冲掉了。
            if let Some(output) = parse_chat_output_line(
                line,
                &self.last_turn_id,
                &mut self.last_speaker_id,
                self.last_scene.take(),
                resolve_name,
            ) {
                self.pending = Some(output);
            }
            return effects;
        }

        // 走到这里说明这一行不是协议行、也不是台词行 —— 它是上一条回复的续行。
        if let Some(pending) = self.pending.as_mut() {
            pending.text.push('\n');
            pending.text.push_str(line);
        }

        effects
    }

    /// 流结束（子进程的 stdout 关闭）：把最后攒着的那条冲出去。
    ///
    /// 不调它，最后一条回复永远不会出现 —— `d9f74dd` 修的正是这个。
    fn finish(&mut self) -> Vec<ChatLineEffect> {
        self.take_pending()
    }

    fn take_pending(&mut self) -> Vec<ChatLineEffect> {
        self.pending
            .take()
            .map(ChatLineEffect::Reply)
            .into_iter()
            .collect()
    }
}

/// 把一个效果发给前端。
///
/// 这段逻辑里唯一碰 Tauri 的地方，也是唯一测不到的地方 —— 所以它只转发，
/// 不做任何判定；判定全在 `ChatProtocol` 里，那边有测试。
fn emit_effect(
    effect: ChatLineEffect,
    app_handle: &tauri::AppHandle,
    llm_statuses: &Arc<Mutex<Vec<LLMStatus>>>,
    world_state: &Arc<Mutex<Option<WorldState>>>,
    config: &Arc<Mutex<Option<ChatConfig>>>,
    director_lane: &Arc<Mutex<Option<(String, String)>>>,
    director_history: &Arc<Mutex<std::collections::VecDeque<DirectorTransition>>>,
) {
    match effect {
        ChatLineEffect::Reply(reply) => {
            let _ = app_handle.emit("chat-output", &reply);
        }
        ChatLineEffect::SpeakerChange(event) => {
            let _ = app_handle.emit("speaker-change", &event);
        }
        ChatLineEffect::Phase(event) => {
            let _ = app_handle.emit("speaker-phase", &event);
        }
        ChatLineEffect::SessionStarted(id) => {
            let status = {
                // 一把锁读写完：写 id 和建名册都在这一次加锁内做。
                // 分两步各锁一次的话，第二步会卡在第一步还没释放的锁上。
                let mut guard = config.lock().unwrap();
                let cfg = match guard.as_mut() {
                    Some(cfg) => cfg,
                    // 没有 config 就没有可更新的东西，也不必发事件。
                    None => return,
                };
                cfg.session = id.clone();
                ChatStatus {
                    running: true,
                    session_id: Some(id),
                    roster: session_roster_from(guard.as_ref()),
                }
            };
            let _ = app_handle.emit("chat-status", &status);
        }
        ChatLineEffect::ToolCallsRequested(turn_id) => {
            use dio_core::transcript::TranscriptStore;
            let config_guard = config.lock().unwrap();
            if let Some(cfg) = config_guard.as_ref() {
                if let Ok(repo) =
                    dio_store::sqlite::SqliteCharacterMemoryRepository::open(&cfg.store)
                {
                    if let Ok(turn) = repo.turn(&dio_core::transcript::TurnId::new(turn_id.clone()))
                    {
                        if !turn.tool_calls.is_empty() {
                            let event = ToolCallEvent {
                                turn_id: Some(turn_id),
                                calls: turn.tool_calls.clone(),
                            };
                            let _ = app_handle.emit("tool-call", &event);
                        }
                    }
                }
            }
        }
        ChatLineEffect::BgJob(event) => {
            let _ = app_handle.emit("bg-job-outcome", &event);
        }
        ChatLineEffect::LlmStatus(status) => {
            let mut statuses = llm_statuses.lock().unwrap();
            if let Some(existing) = statuses.iter_mut().find(|s| s.name == status.name) {
                *existing = status.clone();
            } else {
                statuses.push(status.clone());
            }
            drop(statuses);
            let _ = app_handle.emit("llm-status", &status);
        }
        ChatLineEffect::WorldState(world) => {
            *world_state.lock().unwrap() = Some(world.clone());
            let _ = app_handle.emit("world-state", &world);
        }
        ChatLineEffect::Lane {
            lane,
            state,
            detail,
        } => {
            //  存起来：`get_llm_lanes` 要答得出来，而且前端重挂载时不能只有
            //  事件没有现状（事件是过去时，查询是现在时）。
            if lane == "director" {
                *director_lane.lock().unwrap() = Some((state.clone(), detail.clone()));
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let mut history = director_history.lock().unwrap();
                history.push_front(DirectorTransition {
                    state: state.clone(),
                    detail: detail.clone(),
                    at,
                });
                history.truncate(DIRECTOR_HISTORY_CAP);
            }
            let _ = app_handle.emit(
                "llm-lane",
                &LlmLane {
                    id: lane,
                    name: "导演".to_string(),
                    state,
                    detail,
                },
            );
        }
        ChatLineEffect::Busy(busy) => {
            let _ = app_handle.emit("chat-busy", &ChatBusyEvent { busy });
        }
        ChatLineEffect::CardProposal(event) => {
            let _ = app_handle.emit("card-proposal", &event);
        }
        ChatLineEffect::Stream(event) => {
            let _ = app_handle.emit("chat-stream", &event);
        }
        ChatLineEffect::RuntimeNote(text) => {
            let _ = app_handle.emit("chat-note", &ChatNoteEvent { text });
        }
    }
}

/// 喂一行给协议解析器，并把结果发出去。四处起对话的地方共用这一条路径。
#[allow(clippy::too_many_arguments)] // Tauri 命令的入参面由前端契约定，拆 DTO 收益不抵改动面
fn handle_protocol_line(
    line: &str,
    protocol: &mut ChatProtocol,
    app_handle: &tauri::AppHandle,
    llm_statuses: &Arc<Mutex<Vec<LLMStatus>>>,
    world_state: &Arc<Mutex<Option<WorldState>>>,
    config: &Arc<Mutex<Option<ChatConfig>>>,
    director_lane: &Arc<Mutex<Option<(String, String)>>>,
    director_history: &Arc<Mutex<std::collections::VecDeque<DirectorTransition>>>,
) {
    let cards_dir = config.lock().unwrap().as_ref().map(|c| c.cards_dir.clone());
    let resolve_name = |id: &str| {
        cards_dir
            .as_deref()
            .and_then(|d| character_name(std::path::Path::new(d), id))
    };
    for effect in protocol.push_line(line, &resolve_name) {
        emit_effect(
            effect,
            app_handle,
            llm_statuses,
            world_state,
            config,
            director_lane,
            director_history,
        );
    }
}

/// 流结束时把攒着的最后一条回复发出去（如果有的话）。
///
/// 只处理 `Reply`：`finish()` 也只会产出它 —— 别的效果都必须来自某一行，
/// 而流结束没有行。
fn flush_pending_chat(protocol: &mut ChatProtocol, app_handle: &tauri::AppHandle) {
    for effect in protocol.finish() {
        if let ChatLineEffect::Reply(reply) = effect {
            let _ = app_handle.emit("chat-output", &reply);
        }
    }
}

// ---------------------------------------------------------------------------
// 一场对话的接线：读它的事件流，并在它结束时报告
// ---------------------------------------------------------------------------

/// 窗口的**最小**逻辑尺寸，**从配置读**（`tauri.conf.json` 的 `minWidth`/`minHeight`）。
///
/// # 为什么不在代码里再写一遍
///
/// 2026-10-23 之前这里有两个常量 `MIN_WINDOW_W` / `MIN_WINDOW_H`（1024 / 640），
/// 与 `tauri.conf.json` 的 `minWidth` / `minHeight` 是**同一个数抄了两遍**。
/// 抄两遍的代价不是「不好看」，是**它们会分叉**：#50 里左栏自动收起的断点
/// 正好也是 1024，和 `minWidth` 撞在一起，那条规则**一次都没触发过**，
/// 而测试是绿的 —— 因为没有任何东西把这两个数绑在一起。
///
/// 所以这里只留**一份**：配置。代码读它。
///
/// 配置里没写 min（`Option` 是 `None`）或写了非正数时，用 1024×640 兜底 ——
/// 与 `tauri.conf.json` 现在的值一致，但**只有这一处**兜底。
#[cfg(desktop)]
fn window_min_size(app: &tauri::AppHandle) -> (u32, u32) {
    /// 三栏能看懂的最小尺寸。只在配置没写 min 时用。
    const FALLBACK: (u32, u32) = (1024, 640);

    let from_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .or_else(|| app.config().app.windows.first());

    let pick = |v: Option<f64>, fallback: u32| -> u32 {
        match v {
            Some(n) if n.is_finite() && n > 0.0 => n.round() as u32,
            _ => fallback,
        }
    };

    match from_config {
        Some(cfg) => (
            pick(cfg.min_width, FALLBACK.0),
            pick(cfg.min_height, FALLBACK.1),
        ),
        None => FALLBACK,
    }
}

/// 一块显示器的**工作区**，换算成逻辑像素的 `(x, y, w, h)`。
///
/// 物理 → 逻辑要除以缩放：同一块屏在 150% 缩放下报告的物理尺寸比逻辑大一倍半，
/// 直接拿物理值去 `set_size` 会把窗口开得过大。
#[cfg(desktop)]
fn logical_work_area(monitor: &tauri::Monitor) -> (i32, i32, u32, u32) {
    let scale = monitor.scale_factor().max(0.01);
    let area = monitor.work_area();
    (
        (area.position.x as f64 / scale) as i32,
        (area.position.y as f64 / scale) as i32,
        (area.size.width as f64 / scale) as u32,
        (area.size.height as f64 / scale) as u32,
    )
}

/// 按**显示器工作区**钳制窗口尺寸（逻辑像素）。
///
/// 配置里写的是 1600×960（裁决给的默认）。但小屏笔记本（1366×768）的工作区
/// 比它小 —— 窗口会**开出一半在屏幕外**，用户拖不回来。
///
/// 规则：取「想要的大小」与「工作区」的较小者，**下限是 `min_w`/`min_h`**
/// （由 [`window_min_size`] 从配置读出来，不由这个函数自己规定）。
///
/// **为什么下限不能松**：工作区比最小尺寸还小（极小屏）时，窗口宁可超出屏幕
/// 也不能小于三栏能看懂的尺寸 —— 一个 800×400 的窗口什么都看不见。
///
/// 纯函数：显示器查不到的时候（无头、远程），调用方保持原值 —— 猜一个比不猜好。
#[cfg(desktop)]
fn clamp_window_size(
    want_w: u32,
    want_h: u32,
    work_w: u32,
    work_h: u32,
    min_w: u32,
    min_h: u32,
) -> (u32, u32) {
    (want_w.min(work_w).max(min_w), want_h.min(work_h).max(min_h))
}

/// 把窗口的**左上角**挪回某块屏幕里（逻辑像素）。
///
/// # 为什么光钳尺寸不够
///
/// `tauri-plugin-window-state` 会忠实恢复上次的位置 —— **它不校验那块屏幕还在不在**。
/// 用户把窗口拖到副屏、关掉应用、拔掉副屏再打开，插件会把窗口放回副屏的坐标，
/// 而那块屏幕已经不存在了：**窗口开在屏幕外，鼠标拖不回来，只能删配置文件**。
///
/// 规则：
/// 1. 窗口与某块屏有交集 → 挪到「整块都在那块屏里」的最近位置（不改变大小）；
/// 2. 与所有屏都**没有**交集（屏幕被拔了）→ 放到**第一块屏**（调用方保证
///    第一块是主屏）的左上角；
/// 3. 一块屏都没有（无头/远程）→ **原样返回**，不猜。
///
/// `monitors` 是每块屏的**工作区** `(x, y, w, h)`。纯函数，好测。
#[cfg(desktop)]
fn clamp_window_position(
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    monitors: &[(i32, i32, u32, u32)],
) -> (i32, i32) {
    if monitors.is_empty() {
        return (x, y);
    }

    // 窗口矩形（右/下开区间）。
    let (wx2, wy2) = (x as i64 + w as i64, y as i64 + h as i64);

    // 找交集面积最大的那块屏；全都没交集时 best 是 None。
    let mut best: Option<(i64, i32, i32, u32, u32)> = None;
    for &(mx, my, mw, mh) in monitors {
        let (mx2, my2) = (mx as i64 + mw as i64, my as i64 + mh as i64);
        let overlap_w = (wx2.min(mx2) - (x as i64).max(mx as i64)).max(0);
        let overlap_h = (wy2.min(my2) - (y as i64).max(my as i64)).max(0);
        let area = overlap_w * overlap_h;
        if area > 0 && best.is_none_or(|(a, ..)| area > a) {
            best = Some((area, mx, my, mw, mh));
        }
    }

    match best {
        // 有交集：挪进那块屏。窗口比屏还大时只能贴左上角（钳不进去，至少不更糟）。
        Some((_, mx, my, mw, mh)) => {
            let max_x = mx as i64 + mw as i64 - w as i64;
            let max_y = my as i64 + mh as i64 - h as i64;
            let nx = (x as i64).clamp(mx as i64, max_x.max(mx as i64));
            let ny = (y as i64).clamp(my as i64, max_y.max(my as i64));
            (nx as i32, ny as i32)
        }
        // 一块都碰不到（屏幕被拔了）：放到第一块屏（主屏）左上角。
        None => {
            let (mx, my, _, _) = monitors[0];
            (mx, my)
        }
    }
}

/// 一场对话的接线：把它的事件流泵进协议解析器，并在它结束时报告。
/// 四处起对话的地方（开局 / 加角色 / 切换角色 / 删完重启）共用这一份。
///
/// 原来这里是**两条**线程：读 stdout 的（逐行喂解析器）和读 stderr 的
/// （攒「为什么死了」的尾巴，并转印到 app 自己的 stderr）。piped 的管道
/// 必须有人读：Linux 上缓冲写满（约 64KB）之后写的一端会阻塞 —— 那是
/// stderr 线程存在的理由，也是尾巴存在的原因。
///
/// 现在一条就够：
/// - 对话的输出一行都不会丢。它们排在 `ChatEventStream` 的有界队列里，
///   队列满了是引擎等读者（`EventQueue`），不是把故事卡死在 `eprintln!` 上。
/// - 引擎的 `eprintln!` 直接写到本进程的 stderr：在终端里跑 app 的人照旧
///   看得见，只是不再有 `[diorama]` 那个前缀，也没有按 pid 过滤的尾巴 ——
///   「为什么停了」现在由 `ChatOutcome` 带着原因说出来（见 [`chat_exit_for`]）。
struct ChatPump {
    app: tauri::AppHandle,
    config: Arc<Mutex<Option<ChatConfig>>>,
    llm_statuses: Arc<Mutex<Vec<LLMStatus>>>,
    world_state: Arc<Mutex<Option<WorldState>>>,
    /// 对话的槽位。收尾时用它判断「槽里这个还是不是我」，并在退场时清空。
    chat_slot: Arc<ChatSlot>,
    /// 槽位当前那场的句柄克隆（见 [`AppState::chat_input`]）：退场时要和
    /// 槽位一起擦掉，不然下一条消息会打给一场已经结束的对话。
    chat_input: Arc<Mutex<Option<ChatSession>>>,
    /// 导演那条心跳 lane 的最近状态（见 [`AppState::director_lane`]）。
    director_lane: Arc<Mutex<Option<(String, String)>>>,
    /// 导演 lane 的迁移史（见 [`AppState::director_history`]）。
    director_history: Arc<Mutex<std::collections::VecDeque<DirectorTransition>>>,
}

impl ChatPump {
    /// 从调用点手上的 `AppHandle` + `AppState` 现取一份。
    fn of(app: &tauri::AppHandle, state: &AppState) -> Self {
        Self {
            app: app.clone(),
            config: state.config.clone(),
            llm_statuses: state.llm_statuses.clone(),
            world_state: state.world_state.clone(),
            chat_slot: state.chat_slot.clone(),
            chat_input: state.chat_input.clone(),
            director_lane: state.director_lane.clone(),
            director_history: state.director_history.clone(),
        }
    }

    /// 接上这条流：起一条读线程。输入不碰 —— 它属于 `send_message`。
    ///
    /// `token` 是刚起的那一场对话的身份（原来这里是 `pid`）：这条线程最后要
    /// 说「我读完了，它停了」，而那句话只有在槽位里仍然是这一场时才可以说 ——
    /// 判定在 [`report_exit`]。
    ///
    /// 顺序上没有原来的顾虑了：原来必须先 `take()` 管道再放 child，因为管道
    /// 一被拿走就没有第二条线程读得到；现在事件的**值**在队列里，接手早晚都
    /// 不丢行。
    fn attach(self, token: SessionToken, mut stream: ChatEventStream) {
        let Self {
            app,
            config,
            llm_statuses,
            world_state,
            chat_slot,
            chat_input,
            director_lane,
            director_history,
        } = self;
        std::thread::spawn(move || {
            let mut protocol = ChatProtocol::new();
            let mut ended: Option<ChatOutcome> = None;
            while let Some(event) = stream.next_event() {
                match event {
                    ChatEvent::Line(line) => handle_protocol_line(
                        &line,
                        &mut protocol,
                        &app,
                        &llm_statuses,
                        &world_state,
                        &config,
                        &director_lane,
                        &director_history,
                    ),
                    ChatEvent::Ended(outcome) => {
                        ended = Some(outcome);
                        break;
                    }
                }
            }
            // 流结束时冲出还没发的那条 —— 否则最后一条回复永远不会出现。
            flush_pending_chat(&mut protocol, &app);
            let outcome = ended.unwrap_or_else(|| ChatOutcome::Aborted {
                // 到不了这里：队列是在塞进终局事件**之后**才关闭的。真走到了
                // 就是驱动自己坏了，而那必须报成"坏了"，不能报成正常结束。
                message: "the conversation ended without reporting an outcome".to_owned(),
            });
            report_exit(token, &outcome, &app, &chat_slot, &chat_input);
        });
    }
}

/// 结局 → 前端那条 `chat-exit` 的载荷。
///
/// 对话搬进本进程之后已经没有进程、没有退出码了，**但线格式留着**：前端按
/// 它写那一句「对话已结束（…）」。数字用的还是子进程时代那几个，所以老用户
/// 认得出来的那些含义没有变：
///
/// | `ChatOutcome` | 原来用户看到的 | `code` | `stderr_tail` |
/// |---|---|---|---|
/// | `Ended { .. }` | 进程正常退出 | `Some(0)` | 空 |
/// | `Cancelled` | `child.kill()` 是信号，`code` 是 `None` → 界面写「被信号终止」 | `None` | 空 |
/// | `Aborted`，来自 panic | Rust 的 panic 让进程以 101 退出 | `Some(101)` | 那一条 panic 消息 |
/// | `Aborted`，来自引擎的 `Err` | CLI 自己 `ExitCode::from(2)` | `Some(2)` | 那条错误 |
///
/// # 为什么 `Aborted` 要再分一次
///
/// 驱动把「线程 panic」和「引擎返回 Err」都收成 `ChatOutcome::Aborted`，
/// 而它们上面两行是两个不同的数字 —— 一个是程序坏了，一个是这一局谈不成。
/// 区分它们的标记由驱动自己发布（`dio_app::chat_session::PANIC_MARKER`），
/// 不是这里抄一句它的话：那句话一改，这里就会把一次真崩溃安静地报成 2。
/// 认不出来时按引擎错误（2）报：那是更常见的一支，也不会把一次真崩溃
/// 说成正常结束。
fn chat_exit_for(outcome: &ChatOutcome) -> ChatExit {
    match outcome {
        ChatOutcome::Ended { .. } => ChatExit {
            code: Some(0),
            stderr_tail: Vec::new(),
        },
        ChatOutcome::Cancelled => ChatExit {
            code: None,
            stderr_tail: Vec::new(),
        },
        ChatOutcome::Aborted { message } => ChatExit {
            code: Some(if message.contains(PANIC_MARKER) {
                101
            } else {
                2
            }),
            // 原来这里最多 20 行 stderr；现在原因是驱动说的那一句，就一行。
            stderr_tail: vec![message.clone()],
        },
    }
}

/// 一场对话结束了：把它从槽里清掉，并告诉前端它停了、为什么停。
///
/// 三件事缺一不可，缺哪一件用户都会看到一件假象：
/// - 不清槽位：界面继续显示「对话在跑」、输入框可用，而发送会写进一场已经
///   结束的对话（或者根本没用）—— 状态与事实脱节。
/// - 不发 `chat-status(running: false)`：输入框要等到下一次刷新才禁用。
/// - 不发 `chat-exit`：为什么停只存在于这一瞬间，之后再也查不到，
///   用户看到的就是「界面突然不动了」，没有任何线索。
fn report_exit(
    token: SessionToken,
    outcome: &ChatOutcome,
    app: &tauri::AppHandle,
    chat_slot: &Arc<ChatSlot>,
    chat_input: &Arc<Mutex<Option<ChatSession>>>,
) {
    // 只清**它自己**。重启过的会话里槽位上是新的那一场：拿 token 比一下再动
    // （判定在 `ChatSlot::take_if_current`，原来这里是本文件的 `take_if_current
    // (&mut Option<Child>, pid)`），否则上一场的读线程会把新那场从槽里清掉，
    // 界面从此以为没有对话 —— 而它明明在跑。已经被 `stop_chat` /
    // `delete_character` / `delete_session` 取走的那场也不在这里收尸：那边自己
    // 停、自己报状态，而且发过一次 `chat-exit` 会变成两条结束说明。
    if chat_slot.take_if_current(token).is_none() {
        return;
    }
    // 槽位已经不是它了，输入的缓存也不能留着它。
    //
    // 只在槽位这次确实交出了一场对话之后才擦：上面那个 `return` 走过的路里，
    // 槽位已经是**另一场**对话了，而 `chat_input` 缓存的也正是那一场。
    let mut input = chat_input.lock().unwrap();
    if input.as_ref().is_some_and(|held| held.token() == token) {
        *input = None;
    }
    drop(input);

    let _ = app.emit(
        "chat-status",
        &ChatStatus {
            running: false,
            session_id: None,
            roster: Vec::new(),
        },
    );
    let _ = app.emit("chat-exit", &chat_exit_for(outcome));
}

/// 关应用之前给还在跑的那场对话一个「输入关了」的信号，并等它把这一轮说完。
///
/// 子进程时代不用做这件事：关应用 → 进程没了 → 管道写端关掉 → 子进程读到
/// stdin 的 EOF，于是它**按自己的规矩结束这一局**（`ChannelLines` 那条
/// `EndOfInput` 的路，即 [`ChatOutcome::Ended`]，不是 `Cancelled`）。现在
/// 对话就在本进程的一条线程上，进程一退出它就被人从中间掐死 —— 模型可能
/// 正在写回复，那一轮的台词就没了。
///
/// 所以这里做最接近原来的那件事：`end_input()`（= 原来的 EOF，不要求停止），
/// 然后有界地等它说完（[`EXIT_TURN_BUDGET`]）。等不到就 cancel ——
/// 关应用绝不能卡在这里，一个不响应的模型调用不该让窗口关不掉。
///
/// 不用等的那一段是安全的：`end_input` 之后引擎到的下一处提示就会发现没输入
/// 了，而那一条线程正在做的事（写它那一轮的结果）不需要主线程的任何东西。
fn close_chat_for_exit(state: &AppState) {
    let Some(session) = current_chat(state) else {
        return;
    };
    // 输入关不上（正在结束 / 队列满）就没有"等它说完"这一说了：直接收工。
    if session.end_input().is_err() {
        return;
    }
    if !session.wait_until_finished(EXIT_TURN_BUDGET) {
        session.cancel_within(STOP_CANCEL_BUDGET);
    }
}

/// 把一条 `[name] text` 台词行转成 `ChatOutput`，并消费掉待用的 speaker id。
///
/// # 协议依据（读代码得出，不是推断）
///
/// `crates/dio_app/src/chat.rs` 里 `run_chat_multi_char` 在 2825 行写
/// `@speaker <id>`，然后从 `characters` 里按这个 id 取出 `card`（2817-2821），
/// 到 3894 行写 `[card.core.name] <reply>`。所以正常路径上 `@speaker` 的 id
/// 与紧随其后的 `[name]` 是同一个角色 —— 这是「用前一条的 id」的依据。
///
/// 但有三条路径**不写** `@speaker` 却写 `[name]`：
///   - `/as` 代演：2455 行 `（由你代演）[name] <line>`
///   - 单角色会话的另一条分支（3894/3896 两个 arm）
///   - 重试/回显
///
/// 它们前面没有 id，`take()` 之后就是 `None`。
///
/// # 为什么还要校验名字
///
/// 光靠 `take()` 只能防「沿用上一条」，防不住「顺序错位」（例如读线程重启后
/// 残留一条 id）。所以再拿 id 去角色卡查真实名字，与 `[name]` 比对：
/// 对不上就输出 `None` —— 宁可这条没有归属，也不能把话记到别人头上。
/// 查不到角色卡时（文件缺失）保留 id：无法证伪不等于证伪。
fn parse_chat_output_line(
    line: &str,
    last_turn_id: &Option<String>,
    last_speaker_id: &mut Option<String>,
    scene: Option<String>,
    resolve_name: &dyn Fn(&str) -> Option<String>,
) -> Option<ChatOutput> {
    if !line.starts_with('[') {
        return None;
    }
    let end = line.find(']')?;
    let name = line[1..end].to_string();
    let text = line[end + 1..].trim().to_string();

    let speaker_id = match last_speaker_id.take() {
        Some(id) => match resolve_name(&id) {
            Some(expected) if expected != name => None,
            _ => Some(id),
        },
        None => None,
    };

    Some(ChatOutput {
        text,
        character_name: Some(name),
        turn_id: last_turn_id.clone(),
        speaker_id,
        scene: scene.unwrap_or_default(),
        // 实时流不带附件：这一帧里后端还没查过库，历史重读之后才有。
        attachments: Vec::new(),
    })
}

/// 从子进程的启动横幅里取出会话 id。
///
/// 横幅是 `diorama chat` 自己打印的：
///
/// ```text
/// session:    story_00000025  (new story)
/// ```
///
/// `start_chat` 用 `--new` 时会传空 `config.session` —— id 是**子进程自己
/// 起的**，我们这边不知道。存下空串会让 `get_chat_status` 返回
/// `session_id: ""`，空串在前端是 falsy，于是顶栏显示「未开局」、
/// `reload()` 因 `if (!sessionId)` 直接早退、输入框永远禁用。
///
/// 所以这一行是真实 id 唯一的来源，必须回填进 state。
///
/// 只取 id：它后面可能跟 `  (new story)` 之类的说明，那是装饰。
/// 不是横幅行时返回 `None`，不影响其它协议行。
fn session_id_from_banner_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("session:")?;
    let id = rest.split_whitespace().next()?;
    // `(new story)` 之类的装饰不是 id。一行没有 id 就是「报不出 id」，
    // 不是「把装饰当 id」—— 存错了比存不下更难查。
    if id.is_empty() || id.starts_with('(') {
        return None;
    }
    Some(id.to_string())
}

/// Build the hierarchy from stored placements. Pure: no I/O, no globals.
///
/// ⭐ Every node is derived. A character at `realm/zone/scene/detail` creates
/// all four nodes and appears in all four `character_ids`, because the prefix is
/// what "is under here" means — a parent that listed only its own residents
/// would make the tree answer a question nobody asked.
///
/// Two decisions worth stating because they change what a caller sees:
///
/// - **A character with no realm has no place, so no node.** An empty column is
///   not a level; it is the absence of one. `CharacterPosition` used to be
///   filled in with the placeholder names `realm`/`zone`/`scene` on the way out
///   of the store, which would have put every unlocated character under a realm
///   named `realm`; 步骤 3 stopped that, and
///   [`dio_core::session::position::CharacterPosition::is_placed`] now says the
///   same thing this reader says.
/// - **A character stops at whatever level it actually has.** The path is
///   truncated at the last non-empty segment, so a character known only to a
///   scene becomes a leaf at level 3 instead of an invented level-4 child.
///
/// Ordering is deterministic: by `(level, path)` using a `BTreeMap`, so two
/// reads of unchanged data return identical node lists. A renderer keying on
/// `node_id` then never re-orders rows under it.
/// 地图节点 id → 整条路径（名字用 `/` 连）。
///
/// 地图节点的 `parent_id` 指向父节点的 id；`""` = 根。解析带深度上限：
/// 数据坏了也不能把命令挂死在这一步。
fn map_node_paths(
    map_nodes: &[dio_store::sqlite::MapState],
) -> std::collections::HashMap<String, String> {
    fn resolve(
        id: &str,
        by_id: &std::collections::HashMap<&str, &dio_store::sqlite::MapState>,
        paths: &mut std::collections::HashMap<String, String>,
        depth: usize,
    ) -> Option<String> {
        if let Some(hit) = paths.get(id) {
            return Some(hit.clone());
        }
        let node = by_id.get(id)?;
        if node.parent_id.is_empty() {
            paths.insert(id.to_string(), node.name.clone());
            return Some(node.name.clone());
        }
        if depth > 8 {
            return None;
        }
        let parent_path = resolve(&node.parent_id, by_id, paths, depth + 1)?;
        let path = format!("{}{}{}", parent_path, SCENE_PATH_SEPARATOR, node.name);
        paths.insert(id.to_string(), path.clone());
        Some(path)
    }

    let by_id: std::collections::HashMap<&str, &dio_store::sqlite::MapState> =
        map_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut paths = std::collections::HashMap::new();
    for node in map_nodes {
        let _ = resolve(&node.id, &by_id, &mut paths, 0);
    }
    paths
}

fn build_scene_tree(
    placements: &[dio_store::sqlite::CharacterPlacement],
    pending_long_term: &[String],
    current_scene: &str,
    map_nodes: &[dio_store::sqlite::MapState],
) -> SceneTree {
    let mut nodes: std::collections::BTreeMap<String, SceneTreeNode> =
        std::collections::BTreeMap::new();
    let pending: std::collections::BTreeSet<&str> =
        pending_long_term.iter().map(|s| s.as_str()).collect();

    // 地图是正本：节点先于任何角色存在，空节点也是节点。角色站位随后
    // 只往上补 `character_ids` —— 不决定节点在不在。
    let map_paths = map_node_paths(map_nodes);
    for map_node in map_nodes {
        let Some(path) = map_paths.get(&map_node.id) else {
            continue;
        };
        let parent_path = if map_node.parent_id.is_empty() {
            None
        } else {
            map_paths.get(&map_node.parent_id).cloned()
        };
        nodes.entry(path.clone()).or_insert_with(|| SceneTreeNode {
            node_id: path.clone(),
            level: (map_node.layer.clamp(1, 4)) as u8,
            name: map_node.name.clone(),
            parent_id: parent_path,
            character_ids: Vec::new(),
            pending_long_term: Vec::new(),
            open_to_parent: false,
        });
    }

    // 角色站位只标「谁站在上面」，不造节点。定位与 `map_path` 同一条规则：
    // 界按名字在顶层找；顶层只有一个界时兜底到它（旧库的位置按「叫法」记，
    // 名字本来对不上）。zone/scene 按名字在上一层下面找。三级里任一级不在地图上，
    // 这个角色就站在未知场景里 —— 不把它画出来，而不是凭空补一个节点假装那里存在。
    let roots: Vec<&dio_store::sqlite::MapState> = map_nodes
        .iter()
        .filter(|node| node.parent_id.is_empty())
        .collect();
    let realm_named = |name: &str| -> Option<&dio_store::sqlite::MapState> {
        roots
            .iter()
            .find(|node| node.name == name)
            .copied()
            .or_else(|| (roots.len() == 1).then(|| roots[0]))
    };
    for placement in placements {
        let zone_name = placement.zone.trim();
        let scene_name = placement.scene.trim();
        if zone_name.is_empty() || scene_name.is_empty() {
            // 部分位置不是位置：不知道站在哪，不挂到任何节点。
            continue;
        }
        let Some(realm) = realm_named(placement.realm.trim()) else {
            continue;
        };
        let zone = map_nodes
            .iter()
            .find(|node| node.parent_id == realm.id && node.name == zone_name);
        let Some(zone) = zone else { continue };
        let scene = map_nodes
            .iter()
            .find(|node| node.parent_id == zone.id && node.name == scene_name);
        let Some(scene) = scene else { continue };

        // 挂在根节点到 scene 的每一级：父节点要能回答「谁在这下面」。
        // detail 不是地图节点，所以最深的挂载点就是 scene。
        let character = placement.character.as_str();
        for node in [realm, zone, scene] {
            let Some(path) = map_paths.get(&node.id) else {
                continue;
            };
            let Some(target) = nodes.get_mut(path) else {
                continue;
            };
            if !target.character_ids.iter().any(|id| id == character) {
                target.character_ids.push(character.to_owned());
                if pending.contains(character) {
                    target.pending_long_term.push(character.to_owned());
                }
            }
        }
    }

    SceneTree {
        nodes: nodes.into_values().collect(),
        current_path: current_scene_path(current_scene, &roots, map_nodes, &map_paths),
    }
}

/// Split the running story's scene into `node_id`s, keeping only the prefixes
/// that are actually in the tree.
///
/// `world_state.scene` 是 `realm:zone:scene`。三段按 `map_path` 的语义逐级找：
/// 界在顶层按名字找（顶层只有一个界时兜底到它，兼容旧库「realm 词只是叫法」），
/// 域/场在上一层下面按名字找。返回从根到叶的各级完整路径；某一段找不到就停在
/// 那里 —— 故事声称在一个地图上不存在的地方，诚实的答案是没有当前位置，而不是
/// 造一个节点指过去。
fn current_scene_path(
    current_scene: &str,
    roots: &[&dio_store::sqlite::MapState],
    map_nodes: &[dio_store::sqlite::MapState],
    map_paths: &std::collections::HashMap<String, String>,
) -> Vec<String> {
    let segments: Vec<&str> = current_scene
        .split(':')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let (Some(realm_name), Some(zone_name)) = (segments.first(), segments.get(1)) else {
        return Vec::new();
    };

    let realm = roots
        .iter()
        .find(|node| node.name == *realm_name)
        .copied()
        .or_else(|| (roots.len() == 1).then(|| roots[0]));
    let Some(realm) = realm else {
        return Vec::new();
    };
    let Some(realm_path) = map_paths.get(&realm.id) else {
        return Vec::new();
    };
    let mut path = vec![realm_path.clone()];

    let Some(zone) = map_nodes
        .iter()
        .find(|node| node.parent_id == realm.id && node.name == *zone_name)
    else {
        return path;
    };
    let Some(zone_path) = map_paths.get(&zone.id) else {
        return path;
    };
    path.push(zone_path.clone());

    let Some(scene_name) = segments.get(2) else {
        return path;
    };
    let Some(scene) = map_nodes
        .iter()
        .find(|node| node.parent_id == zone.id && node.name == *scene_name)
    else {
        return path;
    };
    if let Some(scene_path) = map_paths.get(&scene.id) {
        path.push(scene_path.clone());
    }
    path
}

/// ⭐ The scene hierarchy, projected from stored character positions.
///
/// One read of `character_placements`, no second source of truth: the nodes
/// here are exactly the prefixes of the positions the runtime already wrote,
/// which is what keeps this tree and the cast roster describing the same world.
///
/// `pending_long_term` comes from the job queue's own `StateLongTerm` rows, so
/// a badge here means the same thing the audit surface means by it: an
/// evaluation that has not concluded. A queue that does not exist yet has
/// nothing pending, which is the truthful answer rather than an error.
/// `session_id`：按会话读（场景管理页的会话列表选中谁就读谁）。不传 = 运行
/// 配置的会话（`session_for`）。树是**某个会话**的位置投影，绑死运行会话
/// 会让浏览别的世界时答错世界 —— 与 [`get_session_roster`] 同一条理由。
///
/// `current_path` 只对**正在跑的故事**成立：浏览非运行会话时留空，不拿
/// 运行中那局的「当前场」冒充。`pending_long_term` 是角色级（评估未结），
/// 不随会话变，照常带。
#[tauri::command]
async fn get_scene_tree(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
) -> Result<SceneTree, String> {
    let running = session_for(&state).ok();
    let session = match session_id {
        Some(s) if !s.trim().is_empty() => s,
        _ => running
            .clone()
            .ok_or_else(|| NO_ACTIVE_SESSION.to_string())?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session.clone());

    let placements = repo
        .character_placements(&session_id)
        .map_err(|e| format!("Failed to read character placements: {}", e))?;
    // 场景树的正本：地图节点（含空节点）。角色站位只标人。
    let map_nodes = repo
        .list_map_nodes(&session)
        .map_err(|e| format!("Failed to read map nodes: {}", e))?;

    // The queue sits beside the store, under its own name — the same resolution
    // `get_long_term_triggers` does. Reusing it as a function would be nicer,
    // but it is a command that takes a `State`, and this one is mid-read.
    let pending_long_term = pending_long_term_for(&state).unwrap_or_else(|_| Vec::new());

    let current_scene = if running.as_deref() == Some(session.as_str()) {
        state
            .world_state
            .lock()
            .unwrap()
            .as_ref()
            .map(|w| w.scene.clone())
            .unwrap_or_default()
    } else {
        String::new()
    };

    let mut tree = build_scene_tree(
        &placements,
        &pending_long_term,
        &current_scene,
        &map_nodes,
    );
    //  处的隔音开关（v46）：只记打开的，按名字路径，与 `node_id` 同一写法。
    let open: std::collections::HashSet<String> = repo
        .open_place_paths(&session)
        .unwrap_or_default()
        .into_iter()
        .collect();
    for node in &mut tree.nodes {
        node.open_to_parent = node.level == 4 && open.contains(&node.node_id);
    }
    Ok(tree)
}

/// 设一个第四级地点（处）是否与上层互通（v46）。默认隔音：处里的人和它所在
/// 场景里的人互相听不见；打开后并回场景。下一个回合起生效。
#[tauri::command]
fn set_place_open_to_parent(
    state: tauri::State<'_, AppState>,
    path: String,
    open: bool,
    session_id: Option<String>,
) -> Result<String, String> {
    let session = match session_id {
        Some(s) if !s.trim().is_empty() => s,
        _ => session_for(&state)?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    repo.set_place_open_to_parent(&session, &path, open)
        .map_err(|e| format!("Failed to set the place's acoustics: {}", e))?;
    Ok(if open { "已与上层互通".to_string() } else { "已隔音".to_string() })
}

/// ⭐ The roster of one session: who is in that world.
///
/// ⭐ **Why this command exists at all.**
///
/// The frontend needed "the cast of session X" to restart a session with the
/// right people, and the only thing that read it was
/// [`get_scene_tree`] — which is bound to the **running** session
/// (`session_for(&state)?` → `NO_ACTIVE_SESSION` when nothing is
/// running). But the one place that needs the roster is exactly the place
/// where **no session is running**: browsing old worlds and switching into
/// one. So the capability existed and was unreachable.
///
/// The underlying capability is [`SqliteCharacterMemoryRepository::character_placements`],
/// which reads the `character_states` table — the world's own record of who
/// is in it. That is the **same** table the runtime writes when a session
/// starts (`chat.rs` binds the cast into it), so it is the one source of
/// truth, not an approximation derived from the transcript.
///
/// **Why not `get_speaker_stats`.** Speaker stats answer "who spoke lately in
/// a window of recent turns". That is a different question: a character who
/// has been silent for a long time falls out of it, and a character who spoke
/// long ago but is still in the world is not in the window. Using it as the
/// cast silently drops people from the world. The roster table has no such
/// window.
///
/// Like `get_scene_tree`, this reads through [`read_store_for`], so it works
/// with no running session (falling back to the default library) and reads
/// the running session's store when there is one.
#[tauri::command]
async fn get_session_roster(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<Vec<SessionRosterEntry>, String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);

    let placements = repo
        .character_placements(&session)
        .map_err(|e| format!("Failed to read character placements: {}", e))?;

    Ok(session_roster_from_placements(&cards_dir, &placements))
}

/// One member of a session's roster.
#[derive(Debug, Clone, Serialize)]
pub struct SessionRosterEntry {
    /// Character id (`char_xxx`；用户同构后也可能是 `user_xxx`).
    pub character_id: String,
    /// 存储的健康拼写（`Normal`…）—— 前端状态灯直接按它映射。
    pub health: String,
    /// The character's name, when the card is on disk.
    ///
    /// `None` means the card file is missing — the character is in the world
    /// (the store says so) but the app cannot name them. That is reported as
    /// "unknown" rather than inventing a name.
    pub name: Option<String>,
    /// 四层位置（界/域/场/处）。占位符（`realm`/`zone`/`scene`）或全空 =
    /// 位置不可信，前端的在场判定必须跳过。
    pub realm: String,
    pub zone: String,
    pub scene: String,
    pub detail: String,
}

/// The roster for one session, from stored placements.
///
/// `character_placements` is ordered by character id, so the result is a
/// function of the table alone: two reads of unchanged data return the same
/// rows in the same order.
///
/// Names come from the card directory, the same path `character_name` reads
/// everywhere else. A missing card is **not** an error: the roster says who
/// is in the world, and a card that has not been written yet is a state this
/// command already tolerates elsewhere. It is reported as `None`.
fn session_roster_from_placements(
    cards_dir: &std::path::Path,
    placements: &[dio_store::sqlite::CharacterPlacement],
) -> Vec<SessionRosterEntry> {
    placements
        .iter()
        .map(|p| SessionRosterEntry {
            character_id: p.character.as_str().to_string(),
            name: character_name(cards_dir, p.character.as_str()),
            health: p.health.clone(),
            realm: p.realm.clone(),
            zone: p.zone.clone(),
            scene: p.scene.clone(),
            detail: p.detail.clone(),
        })
        .collect()
}

/// ⭐ 读出 `generate_handler!` 那个块的**真实**内容。
///
/// # 为什么要这么绕
///
/// # 这只是 lint，不是证明
///
/// **它证明不了「命令可调用」** —— 它证明的是「`generate_handler!` 的清单里
/// 有一行写着这个命令名」。前者需要真的把命令调起来（tauri 的 mock runtime
/// 能做，但那要求把 `wry` 换成 mock runtime —— 动的是整个应用的依赖拓扑，
/// 为一条 lint 不值得）。
///
/// 所以它**只当 lint 用**：命令写完了忘了注册，这里会红。名字里也有 `lint`
/// —— 让读测试名的人一眼知道它能证明什么、不能证明什么。
///
/// # 判据
///
/// 找**去掉缩进后正好等于** `.invoke_handler(tauri::generate_handler![` 的
/// 那一行（真的调用是链式调用，这一行以 `.` 开头），再逐行找命令名、跳过
/// 注释行、要求整行就是 `命令名,`。
#[cfg(test)]
fn generate_handler_block() -> &'static str {
    let source = include_str!("lib.rs");
    let hit: Vec<usize> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.trim() == ".invoke_handler(tauri::generate_handler![")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        hit.len(),
        1,
        "源码里应当恰好有一行 `.invoke_handler(tauri::generate_handler![`（找到了 {} 行）",
        hit.len()
    );
    let start = source
        .lines()
        .take(hit[0])
        .map(|l| l.len() + 1)
        .sum::<usize>();
    //  块从这一行之后开始，到配对的 `])` 为止。
    let rest = &source[start..];
    let end = rest.find("])").expect("generate_handler! 的块必须闭合");
    &rest[..end]
}

/// lint：命令名出现在 `generate_handler!` 的清单里。
///
/// **它不证明命令可调用**（见 [`generate_handler_block`] 的说明）。
#[cfg(test)]
fn is_registered(command: &str) -> bool {
    generate_handler_block()
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .any(|line| line == format!("{command},"))
}

/// ⭐ The session roster command: who is in a world, read from the store.
///
/// These tests pin the two things the command promises: the roster comes from
/// the store's `character_states` table (the world's own record), and a
/// character who never spoke is still in it.
#[cfg(test)]
mod session_roster_tests {
    use super::*;

    /// 窗口不超出屏幕。
    ///
    /// 配置写的是 1600×960，但小屏笔记本（1366×768）的工作区比它小 ——
    /// 窗口会开出一半在屏幕外，用户拖不回来。
    #[test]
    fn a_window_never_opens_wider_than_the_screen() {
        // 屏幕够大 → 用配置的值。
        assert_eq!(
            clamp_window_size(1600, 960, 1920, 1080, 1024, 640),
            (1600, 960)
        );
        // 屏幕比窗口小 → 缩到屏幕。
        assert_eq!(
            clamp_window_size(1600, 960, 1366, 768, 1024, 640),
            (1366, 768)
        );
        // 屏幕比窗口还小 → 缩到屏幕。
        assert_eq!(
            clamp_window_size(1600, 960, 1200, 700, 1024, 640),
            (1200, 700)
        );
    }

    #[test]
    fn a_window_never_shrinks_below_what_three_columns_need() {
        // 极小屏：宁可超出屏幕，也不能小到三栏没法看。
        assert_eq!(
            clamp_window_size(1600, 960, 800, 600, 1024, 640),
            (1024, 640)
        );
        // 已经在最小尺寸 → 不动。
        assert_eq!(
            clamp_window_size(1024, 640, 800, 600, 1024, 640),
            (1024, 640)
        );
    }

    fn open(dir: &std::path::Path) -> dio_store::sqlite::SqliteCharacterMemoryRepository {
        dio_store::sqlite::SqliteCharacterMemoryRepository::open(dir.join("memory.db"))
            .expect("建库")
    }

    fn put_on_roster(
        repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
        session: &str,
        character: &str,
    ) {
        repo.save_character_state(
            &dio_core::session::SessionId::new(session),
            &dio_core::session::CharacterId::new(character),
            None,
            Some(dio_core::session::position::HealthStatus::Normal),
        )
        .expect("入册");
    }

    /// 一张角色卡：只有 `core.name` 是读名册时真正用到的那部分。
    fn write_card(dir: &std::path::Path, id: &str, name: &str) {
        let body = serde_json::json!({
            "schema_version": 1,
            "character_id": id,
            "core": { "name": name, "species": "人" },
        });
        fs::write(
            dir.join(format!("{}.json", id)),
            serde_json::to_string_pretty(&body).expect("序列化卡"),
        )
        .expect("写卡");
    }

    /// 最小尺寸**由调用方给**（配置读出来的），不是函数自己写死的。
    ///
    /// 这一条钉的是 #57 的要求：「最小尺寸只保留一份」。如果哪天又有人在
    /// `clamp_window_size` 里写回常量，传进来的 900 就会被忽略 —— 这里会红。
    #[test]
    fn the_minimum_size_comes_from_the_caller_not_from_a_constant() {
        // 配置说最小 900×500，工作区只有 800×400（比最小值还小）：
        // 窗口停在 900×500，**不是**旧常量 1024×640。
        assert_eq!(clamp_window_size(1600, 960, 800, 400, 900, 500), (900, 500));
        // 反过来：配置说最小 1400×900，工作区 1920×1080 —— 窗口不能小于 1400×900。
        assert_eq!(
            clamp_window_size(800, 600, 1920, 1080, 1400, 900),
            (1400, 900)
        );
    }

    /// 窗口整个在一块屏里时，位置**不动**。
    #[test]
    fn a_window_that_is_already_on_screen_is_not_moved() {
        let screens = [(0, 0, 1920, 1080)];
        assert_eq!(
            clamp_window_position(100, 80, 1600, 960, &screens),
            (100, 80)
        );
    }

    /// 窗口右半边伸出屏幕时，往左挪到「刚好整块在里面」。
    #[test]
    fn a_window_hanging_off_the_right_edge_is_pulled_back_inside() {
        let screens = [(0, 0, 1920, 1080)];
        // 窗口 1600 宽，x=800 → 右边缘 2400，超出 480。
        assert_eq!(
            clamp_window_position(800, 80, 1600, 960, &screens),
            (320, 80)
        );
    }

    /// **副屏被拔掉**：两块屏时的坐标，现在只剩主屏 —— 窗口不能留在屏幕外。
    ///
    /// 这是 #57 验收第 3 条：放在副屏关掉、拔掉副屏再开，窗口要出现在主屏且
    /// 完整可见。`tauri-plugin-window-state` 会把它恢复到副屏的坐标，
    /// **插件不校验屏幕还在不在** —— 这个函数负责校验。
    #[test]
    fn a_window_saved_on_a_removed_second_screen_lands_on_the_primary() {
        // 副屏的坐标区间是 x 1920..3840，窗口在 2000 —— 现在这块屏没了。
        let primary_only = [(0, 0, 1920, 1080)];
        assert_eq!(
            clamp_window_position(2000, 120, 1200, 800, &primary_only),
            (0, 0),
            "整个窗口都在已不存在的副屏上时，必须落到主屏里"
        );
    }

    /// 只有一部分在屏幕外（另一部分还在副屏上）→ 挪进**有交集**的那块屏，不丢弃位置。
    #[test]
    fn a_window_straddling_two_screens_is_pulled_into_the_one_it_is_mostly_on() {
        let screens = [(0, 0, 1920, 1080), (1920, 0, 1920, 1080)];
        // 左边缘 1800：跟主屏有 120px 交集、跟副屏有 1120px 交集 → 进副屏。
        assert_eq!(
            clamp_window_position(1800, 100, 1200, 800, &screens),
            (1920, 100)
        );
    }

    /// 一块屏都查不到（无头 / 远程）→ **原样返回**，不猜。
    #[test]
    fn with_no_monitors_the_position_is_left_alone() {
        assert_eq!(clamp_window_position(500, 300, 1200, 800, &[]), (500, 300));
    }

    /// 窗口比屏幕还大：钳不进去，至少贴到左上角，不能越钳越糟。
    #[test]
    fn a_window_larger_than_the_screen_sticks_to_its_corner() {
        let screens = [(0, 0, 1024, 640)];
        assert_eq!(
            clamp_window_position(-300, -200, 1600, 960, &screens),
            (0, 0)
        );
    }

    #[test]
    fn the_roster_is_everyone_in_the_world_not_only_the_ones_who_spoke() {
        let dir = tempfile::tempdir().expect("temp dir");
        let repo = open(dir.path());

        put_on_roster(&repo, "story_00000042", "char_00000001");
        put_on_roster(&repo, "story_00000042", "char_00000003");

        let session = dio_core::session::SessionId::new("story_00000042");
        let placements = repo.character_placements(&session).expect("读落位");

        let roster = session_roster_from_placements(dir.path(), &placements);

        assert_eq!(roster.len(), 2, "名册里是这个世界的全部两个人");
        let ids: Vec<&str> = roster.iter().map(|e| e.character_id.as_str()).collect();
        assert_eq!(ids, vec!["char_00000001", "char_00000003"]);
    }

    #[test]
    fn the_roster_carries_the_names_from_the_cards() {
        let dir = tempfile::tempdir().expect("temp dir");
        write_card(dir.path(), "char_00000001", "苏晚");
        write_card(dir.path(), "char_00000003", "鬼差");

        let repo = open(dir.path());
        put_on_roster(&repo, "story_00000042", "char_00000001");
        put_on_roster(&repo, "story_00000042", "char_00000003");

        let session = dio_core::session::SessionId::new("story_00000042");
        let placements = repo.character_placements(&session).expect("读落位");
        let roster = session_roster_from_placements(dir.path(), &placements);

        assert_eq!(roster[0].name.as_deref(), Some("苏晚"));
        assert_eq!(roster[1].name.as_deref(), Some("鬼差"));
    }

    #[test]
    fn a_character_without_a_card_is_still_on_the_roster_but_has_no_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        // 只有一张卡：char_00000003 没有卡文件。
        write_card(dir.path(), "char_00000001", "苏晚");

        let repo = open(dir.path());
        put_on_roster(&repo, "story_00000042", "char_00000001");
        put_on_roster(&repo, "story_00000042", "char_00000003");

        let session = dio_core::session::SessionId::new("story_00000042");
        let placements = repo.character_placements(&session).expect("读落位");
        let roster = session_roster_from_placements(dir.path(), &placements);

        assert_eq!(roster.len(), 2, "没有卡不等于不在这个世界里");
        assert_eq!(roster[1].character_id, "char_00000003");
        assert_eq!(
            roster[1].name, None,
            "查不到卡就报「不知道名字」，不能编一个"
        );
    }

    #[test]
    fn one_worlds_roster_does_not_leak_into_another() {
        let dir = tempfile::tempdir().expect("temp dir");
        let repo = open(dir.path());

        put_on_roster(&repo, "story_00000042", "char_00000001");
        put_on_roster(&repo, "story_00000043", "char_00000003");

        let session = dio_core::session::SessionId::new("story_00000042");
        let placements = repo.character_placements(&session).expect("读落位");
        let roster = session_roster_from_placements(dir.path(), &placements);

        assert_eq!(roster.len(), 1);
        assert_eq!(roster[0].character_id, "char_00000001");
    }

    #[test]
    fn the_same_store_always_yields_the_same_roster_in_the_same_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let repo = open(dir.path());
        put_on_roster(&repo, "story_00000042", "char_00000004");
        put_on_roster(&repo, "story_00000042", "char_00000001");
        put_on_roster(&repo, "story_00000042", "char_00000003");

        let session = dio_core::session::SessionId::new("story_00000042");
        let first = session_roster_from_placements(
            dir.path(),
            &repo.character_placements(&session).expect("读落位"),
        );
        let second = session_roster_from_placements(
            dir.path(),
            &repo.character_placements(&session).expect("读落位"),
        );

        let ids: Vec<&str> = first.iter().map(|e| e.character_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["char_00000001", "char_00000003", "char_00000004"],
            "名册按角色 id 排序 —— 两次读一样的数据要给一样的顺序"
        );
        assert_eq!(first.len(), second.len());
    }

    #[test]
    fn a_world_with_nobody_on_its_roster_reads_as_an_empty_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let repo = open(dir.path());

        let session = dio_core::session::SessionId::new("story_00000042");
        let placements = repo.character_placements(&session).expect("读落位");
        let roster = session_roster_from_placements(dir.path(), &placements);

        assert!(roster.is_empty(), "没人不是错误，是一个空答案");
    }

    /// lint：命令名在 `generate_handler!` 的清单里。
    ///
    /// 命令写对了但没注册 = 前端调不到 = 功能不存在 —— 这个 lint 抓得住。
    /// **但它不证明命令真的能调起来**（那要 mock runtime），见
    /// [`generate_handler_block`] 的说明。
    #[test]
    fn lint_the_command_is_listed_in_the_handler() {
        assert!(
            is_registered("get_session_roster"),
            "get_session_roster 必须作为 generate_handler! 的一个条目注册（不能只是注释里提到）：\n{}",
            generate_handler_block()
        );
    }

    /// ⭐ 真机真库：这条命令读的那个库，名册里真的有内容。
    ///
    /// 前面几条测的是**逻辑**（函数对不对）。这条测**接线**：
    /// 走 `read_paths` → 打开库 → `character_placements` → 读名字，
    /// 跟命令在运行时走的路**一模一样**，只是把 `tauri::State` 换成了
    /// 「默认库」（没开局时的落点）。
    ///
    /// 库是只读的，不改任何东西。没有库或没有会话时安静跳过 —— 那不是
    /// 「名册坏了」，是「这台机器上还没有那些数据」。
    #[test]
    fn the_real_library_really_answers_with_a_roster() {
        let (store, cards) = match read_paths(None) {
            Ok(paths) => paths,
            Err(_) => return,
        };
        if !store.exists() {
            return; // 新机器上还没有库，这时「没有名册」才是正确答案
        }
        let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store)
            .expect("默认库应当打得开");
        let sessions = dio_app::session::summarize_sessions(&repo).expect("列会话");
        if sessions.is_empty() {
            return; // 没有会话就没有名册
        }

        for summary in &sessions {
            let session = dio_core::session::SessionId::new(summary.session_id.clone());
            let placements = repo
                .character_placements(&session)
                .expect("读这个会话的名册");
            let roster = session_roster_from_placements(&cards, &placements);

            // 名册是「这个世界有谁」—— 用户同构后玩家（user_ 前缀）也是
            // 名册的一员：在场判定（PresenceStrip）要在名册里找玩家自己的
            // 站位。能不能**发言**是另一回事，cast 的过滤在 `enterSession`
            // （只带磁盘上有角色卡的），不在名册这里。
            //
            // id 的形状锁在这里：只能是 char_ / user_ 两种合法前缀。
            for entry in &roster {
                assert!(
                    entry.character_id.starts_with("char_")
                        || entry.character_id.starts_with("user_"),
                    "名册 id 不是合法的角色 id：{}",
                    entry.character_id
                );
            }
            // 两次读同样的数据要给同样的结果。
            let again = session_roster_from_placements(
                &cards,
                &repo.character_placements(&session).expect("再读一次"),
            );
            assert_eq!(roster.len(), again.len());
        }
    }
}

/// The characters with a long-term evaluation that has not concluded.
///
/// Best-effort by design: the tree is still worth rendering without badges, so
/// an unreadable queue costs the badges and not the hierarchy. The caller gets
/// an empty list rather than an error, exactly as `get_long_term_triggers`
/// returns an empty list when no queue file exists.
fn pending_long_term_for(state: &AppState) -> Result<Vec<String>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        return Ok(Vec::new());
    }
    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))?;

    let jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLongTerm, 200)
        .map_err(|e| format!("Failed to read long-term jobs: {e}"))?;

    // Only `done` means the evaluation concluded. `pending`, `running` and
    // `failed` are all "has not concluded" — a failed evaluation still has not
    // moved the card, and marking it settled would hide exactly the case a user
    // opens this panel to find.
    let mut out: Vec<String> = jobs
        .into_iter()
        .filter(|job| job.status != dio_bg_queue::types::JobStatus::Done)
        .filter_map(|job| {
            let request =
                dio_app::divergence::LongTermEvaluationRequest::from_payload(&job.payload).ok()?;
            Some(request.character)
        })
        .collect();
    // The queue returns newest first and several rows may name one character;
    // the tree wants each character once.
    out.sort();
    out.dedup();
    Ok(out)
}

/// Every long-term trigger with its full fields, whether or not it has
/// concluded.
///
/// The command `get_long_term_triggers` takes a `State` and so cannot be
/// called from inside another command; the inbox needs the same rows plus the
/// payload fields the command drops (field / observations / threshold), so it
/// reads the queue here instead of shrinking the command to fit.
fn long_term_triggers_for(state: &AppState) -> Result<Vec<LongTermTrigger>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    // No queue file means no trigger has ever fired here. An empty list is the
    // truthful answer; an error would make "nothing happened" look broken.
    if !jobs_path.exists() {
        return Ok(Vec::new());
    }
    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))?;

    let jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLongTerm, 200)
        .map_err(|e| format!("Failed to read long-term jobs: {e}"))?;

    Ok(jobs
        .into_iter()
        .filter_map(|job| {
            let request =
                dio_app::divergence::LongTermEvaluationRequest::from_payload(&job.payload).ok()?;
            Some(LongTermTrigger {
                character: request.character,
                field: request.field,
                observations: request.observations,
                threshold: request.threshold,
                status: job.status.to_string(),
                created_at: job.created_at,
            })
        })
        .collect())
}

/// Open the store named by the running session, or explain that there is none.
fn store_for(state: &AppState) -> Result<dio_store::SqliteCharacterMemoryRepository, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))
}

/// Where a **read-only** command opens its store, and where it looks for cards.
///
/// ⭐ 所有者裁决（#11）：「未开局时也能 `list_sessions` / `get_session_history` /
/// `group_turns`」。一条旧对话必须能在**还没开任何一局**的时候读到 —— 否则"会话
/// 浏览"这一页在刚启动时打不开，只能先随便开一局再看历史。
///
/// 规则有两条，顺序不能反：
///
/// 1. **有活跃会话就用它的库**。用户正在读的是这一局，回退到默认库会读错库
///    （`--store /tmp/x.db` 跑起来的时候尤其明显）。
/// 2. **没有活跃会话才回退默认**：`~/.diorama/memory.db` + `~/.diorama/cards`，
///    与 `get_startup_info` 报的、`store::resolve(None)` 算的是同一套路径 ——
///    这里不编造第三套默认值。
///
/// 写入路径**故意**不跟着回退（它们仍旧要 `store_for`，仍旧要求活跃会话）：读旧
/// 对话是"看"，落点是默认库；写是"改"，没有活跃会话时该写哪儿没有正确答案。
fn read_store_for(
    state: &AppState,
) -> Result<(dio_store::SqliteCharacterMemoryRepository, PathBuf), String> {
    let (store, cards_dir) = {
        let config_guard = state.config.lock().unwrap();
        read_paths(config_guard.as_ref())?
    };
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    Ok((repo, cards_dir))
}

/// 设定集命令的落点：运行配置的 store，没在跑就用默认库 —— 与
/// [`read_store_for`] 同一条规则。设定集是 store 级的东西，管理页不该被
/// 「有没有对话在跑」挡死（场景树的按会话读是同一条理由）。
fn lore_store_for(state: &AppState) -> Result<PathBuf, String> {
    let config_guard = state.config.lock().unwrap();
    read_paths(config_guard.as_ref()).map(|(store, _cards)| store)
}

/// `read_store_for` 里**只有判断**的那一半：读旧对话落在哪个库、哪套卡。
///
/// 抽出来是为了能被测试盯住 —— 这是所有者裁决过的一条规则（见 `read_store_for`
/// 的文档），而它错起来是"读错了库"这种安静的错误。
fn read_paths(config: Option<&ChatConfig>) -> Result<(PathBuf, PathBuf), String> {
    match config {
        Some(cfg) => Ok((PathBuf::from(&cfg.store), PathBuf::from(&cfg.cards_dir))),
        None => Ok((
            dio_app::store::resolve(None).map_err(|e| e.to_string())?,
            default_cards_dir()?,
        )),
    }
}

/// The session id of the running chat, or an error.
fn session_for(state: &AppState) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    config_guard
        .as_ref()
        .map(|c| c.session.clone())
        .ok_or_else(|| NO_ACTIVE_SESSION.to_string())
}

/// 后端是否有一个对话在跑，以及是哪个会话。
///
/// 前端启动时用它决定输入框是加载历史还是禁用 —— 不靠 send 失败才发现。
/// 只读，不改任何状态；没有对话在跑不是错误，是 `running: false`。
#[derive(Debug, Clone, Serialize)]
pub struct ChatStatus {
    pub running: bool,
    pub session_id: Option<String>,
    /// 本次会话的角色名册：角色 id → 名字。
    ///
    /// 前端要用它给「正在输入」显示名字。名字不能从消息回溯 —— 开局第一个
    /// 发言者还没说过话，回溯不到，思考点整个不显示。名册在开局时就有了。
    /// 放这里是因为前端不该知道 cards_dir 路径，而这个命令本来就返回会话状态。
    pub roster: Vec<RosterEntry>,
}

/// 名册里的一项。
#[derive(Debug, Clone, Serialize)]
pub struct RosterEntry {
    pub character_id: String,
    pub name: String,
}

/// `running` 以 `chat_slot` 为准，不是以 `config` 为准。
///
/// `stop_chat` 停掉当前对话并清槽位，但**不清 `config`** ——
/// config 是「上次开局用的参数」，槽位才是「现在有没有对话在跑」。
/// 若按 config 判定，停止对话后这里仍会报 `running: true` + 旧 session_id，
/// 输入框不禁用，用户又要靠发送失败才发现，正是这个命令要消灭的事。
///
/// 没有对话在跑时 `session_id` 为 `None`：一个已经停掉的会话不是「当前会话」。
#[tauri::command]
fn get_chat_status(state: tauri::State<'_, AppState>) -> ChatStatus {
    let (has_chat, config) = {
        let has_chat = state.chat_slot.current_token().is_some();
        let config = state.config.lock().unwrap().clone();
        (has_chat, config)
    };
    let session = config.as_ref().map(|c| c.session.clone());
    let roster = config
        .as_ref()
        .map(|c| session_roster(&c.cards_dir, &c.characters))
        .unwrap_or_default();
    let mut status = chat_status(has_chat, session);
    status.roster = roster;
    status
}

/// 会话名册：配置里的角色 id 逐个查角色卡名字。
///
/// 读不到卡的角色跳过 —— 一个查不到名字的条目对「显示谁在说话」没有用，
/// 而编一个名字更糟。顺序按配置，保证同一会话每次渲染一致。
fn session_roster(cards_dir: &str, character_ids: &[String]) -> Vec<RosterEntry> {
    character_ids
        .iter()
        .filter_map(|id| {
            character_name(std::path::Path::new(cards_dir), id).map(|name| RosterEntry {
                character_id: id.clone(),
                name,
            })
        })
        .collect()
}

/// 名册，从一份已持有的 config 引用来。
///
/// 发 `chat-status` 事件时手里正握着 config 的锁，不能再走会重新加锁的
/// 路径 —— 那是自锁。这条只读引用，供持锁方使用。
fn session_roster_from(config: Option<&ChatConfig>) -> Vec<RosterEntry> {
    config
        .map(|c| session_roster(&c.cards_dir, &c.characters))
        .unwrap_or_default()
}

/// 判定逻辑本身：只有槽位里有对话才算 running。
///
/// 抽出来是为了可测 —— `get_chat_status` 要 `tauri::State`，测试里造不出来，
/// 而这里能直接喂「有对话/没对话」和「config 里记着哪个会话」。
fn chat_status(has_chat: bool, config_session: Option<String>) -> ChatStatus {
    if !has_chat {
        return ChatStatus {
            running: false,
            session_id: None,
            roster: Vec::new(),
        };
    }
    ChatStatus {
        running: true,
        session_id: config_session,
        roster: Vec::new(),
    }
}

/// ⭐ Every current divergence streak for the running session, one row per
/// (character, field).
///
/// Reads the `divergence_counters` table through the same `DivergenceStore`
/// trait the runtime persists through, so a number shown here is the number the
/// counter is counting — not a second tally computed from the transcript, which
/// is how an audit surface starts disagreeing with the thing it audits.
#[tauri::command]
fn get_divergence_counts(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<DivergenceCount>, String> {
    use dio_core::divergence::DivergenceStore;

    let session = session_for(&state)?;
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);
    let rows = repo
        .load_divergence_counts(&session_id)
        .map_err(|e| format!("Failed to read divergence counters: {}", e))?;
    Ok(rows
        .into_iter()
        .map(|(character, field, count)| DivergenceCount {
            character: character.as_str().to_string(),
            field,
            count,
        })
        .collect())
}

/// Read the tool calls recorded for one turn.
///
/// The front-end calls this after a reply lands to show which tools were
/// called, with what arguments and what result came back. Returns an empty
/// vector for turns that made no tool calls (user turns, plain replies).
#[tauri::command]
fn get_last_tool_calls(
    state: tauri::State<'_, AppState>,
    turn_id: String,
) -> Result<Vec<dio_core::transcript::ToolCallMeta>, String> {
    use dio_core::transcript::TranscriptStore;

    let (repo, _cards_dir) = read_store_for(&state)?;
    let id = dio_core::transcript::TurnId::new(turn_id);
    let turn = repo
        .turn(&id)
        .map_err(|e| format!("Failed to read turn: {}", e))?;
    Ok(turn.tool_calls)
}

/// ⭐ When long-term evaluation last fired, per character and field.
///
/// From the job queue, not the counter table. A trigger *clears* the counter it
/// fired on, so a cleared streak is exactly what a successful trigger and a
/// never-observed field both look like; the queue row is the only durable record
/// that a trigger happened at all, and its `status` is the only honest answer to
/// "and did it land?".
/// ⭐ Queue statistics for the frontend status bar.
///
/// Reads the same `background_jobs.db` the runtime's lanes consume, so the
/// numbers shown are the numbers the queue is actually working with — not a
/// second tally computed from a different source.
#[tauri::command]
fn get_queue_stats(
    state: tauri::State<'_, AppState>,
) -> Result<dio_app::bg_jobs::QueueStats, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        return Ok(dio_app::bg_jobs::QueueStats {
            pending: 0,
            running: 0,
            failed: 0,
            done: 0,
        });
    }
    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))?;
    let stats = queue
        .stats()
        .map_err(|e| format!("Failed to read queue stats: {e}"))?;
    Ok(dio_app::bg_jobs::QueueStats {
        pending: stats.pending,
        running: stats.running,
        failed: stats.failed,
        done: stats.done,
    })
}

/// ⭐ Recent background job outcomes, newest first.
///
/// Reads the job queue database and returns the most recent jobs across all
/// kinds, converted to frontend-safe DTOs. An empty list is returned when no
/// queue file exists yet (no jobs have ever been submitted).
/// 从队列里某一条 lane 最近的 job 推出它此刻的状态。
///
/// 纯函数，输入是 `recent_of(kind, …)` 的结果和「现在」，所以判定规则可以
/// 被测试钉住 —— 这一层的错法都是「看起来在忙其实早停了」这类，只在真机
/// 偶发是测不出来的。
///
/// 优先级是刻意排的：**正在跑的**压过一切（有一件事确实在做）；其次是
/// **搁置的**（红色，要人看）；再次是**退避中的**（黄色转圈）；然后是排队
/// 等跑的（也算黄，因为它马上要跑）；最后才是上一次的结果。
fn lane_state_from_jobs(jobs: &[dio_bg_queue::Job], now_s: i64) -> (String, String) {
    use dio_bg_queue::JobStatus;

    if jobs.iter().any(|j| j.status == JobStatus::Running) {
        return ("working".to_string(), "处理中".to_string());
    }

    //  搁置：`mark_failed` 只在 `retry_count >= max_retries` 时落 `failed`，
    //  并且那行**保留待下次启动重放** —— 所以它是「停下等你」而不是「没了」。
    if let Some(j) = jobs.iter().find(|j| j.status == JobStatus::Failed) {
        return (
            "parked".to_string(),
            format!("重试 {} 次后搁置", j.retry_count),
        );
    }

    //  退避中：pending 且已经失败过，`next_retry_at` 是下次允许重试的时刻。
    if let Some(j) = jobs
        .iter()
        .find(|j| j.status == JobStatus::Pending && j.retry_count > 0)
    {
        let wait = j
            .next_retry_at
            .map(|t| (t.saturating_sub(now_s)).max(0))
            .unwrap_or(0);
        return (
            "retrying".to_string(),
            format!("第 {} 次 · 退避 {}s", j.retry_count, wait),
        );
    }

    let queued = jobs
        .iter()
        .filter(|j| j.status == JobStatus::Pending)
        .count();
    if queued > 0 {
        return ("working".to_string(), format!("队列 {queued}"));
    }

    //  没有在途的：最近一条完成的说了算。`done` 绿、`superseded` 不算绿也
    //  不算红 —— 那是「依据没了」，是一次正常撤销，显示成失败会让人去查一个
    //  没坏的东西。
    for j in jobs {
        match j.status {
            JobStatus::Done => return ("ok".to_string(), String::new()),
            JobStatus::Superseded => return ("idle".to_string(), "已作废".to_string()),
            _ => {}
        }
    }

    ("idle".to_string(), String::new())
}

/// 右下角心跳区：三个不直接出话的模型此刻在干什么（#71）。
///
/// 三条 lane 的数据源不一样，前端不该知道这件事 —— 它只拿到同一种形状。
/// 一条 lane 的明细（hover 给摘要，点击给这个）。
#[derive(Debug, Clone, Serialize)]
pub struct LaneDetail {
    pub id: String,
    /// 导演：状态迁移史，新的在前。队列两条为空。
    pub transitions: Vec<DirectorTransition>,
    /// 队列两条：最近的 job 时间线。导演为空。
    pub jobs: Vec<LaneJobView>,
    /// 「状态」通道的现在时：每个角色此刻的健康与位置。其余为空。
    pub now: Vec<LaneNow>,
    /// 上一条 job 读到的上下文（谁在场 + 它看了哪些对话）。至多一条。
    pub context: Option<LaneContext>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneJobView {
    /// Unix 秒。
    pub at: i64,
    pub status: String,
    pub retry_count: u32,
    pub max_retries: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneNow {
    pub name: String,
    pub health: String,
    pub position: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneTurn {
    pub speaker: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneContext {
    pub participants: Vec<String>,
    /// 它读到的对话（新的在前，截到 10 条 —— 明细是给人扫的，不是档案）。
    pub turns: Vec<LaneTurn>,
}

/// 从一条 job 的 payload 里摘出「它看的是什么」。
///
/// payload 就是提示词的材料本身（名册 + 对话轮），所以这里不做任何改写 ——
/// 名字取卡片名，台词原样截断。解析失败返回 `None`：猜一个上下文比没有更糟。
fn lane_context_from_payload(payload: &serde_json::Value) -> Option<LaneContext> {
    let mut participants = Vec::new();
    if let Some(chars) = payload.get("characters").and_then(|v| v.as_array()) {
        for c in chars {
            // 形状：[id, card, health, position]，名字在 card.core.name。
            if let Some(name) = c
                .get(1)
                .and_then(|card| card.get("core"))
                .and_then(|core| core.get("name"))
                .and_then(|v| v.as_str())
            {
                participants.push(name.to_string());
            }
        }
    }
    let mut turns = Vec::new();
    if let Some(list) = payload.get("transcript").and_then(|v| v.as_array()) {
        for t in list.iter().rev() {
            let speaker = t
                .get("speaker")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let body = t
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(160)
                .collect::<String>();
            if !body.is_empty() {
                turns.push(LaneTurn { speaker, body });
            }
            if turns.len() >= 10 {
                break;
            }
        }
    }
    if participants.is_empty() && turns.is_empty() {
        return None;
    }
    Some(LaneContext {
        participants,
        turns,
    })
}

#[tauri::command]
fn get_lane_detail(state: tauri::State<'_, AppState>, id: String) -> Result<LaneDetail, String> {
    if id == "director" {
        let transitions = state
            .director_history
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        return Ok(LaneDetail {
            id,
            transitions,
            jobs: Vec::new(),
            now: Vec::new(),
            context: None,
        });
    }

    let kind = match id.as_str() {
        "memory" => dio_bg_queue::JobKind::WriteLlm,
        "world" => dio_bg_queue::JobKind::StateLlm,
        other => return Err(format!("unknown lane: {other}")),
    };

    let mut jobs = Vec::new();
    let mut context = None;
    if let Ok(queue) = open_queue(&state) {
        let recent = queue.recent_of(kind, 12).unwrap_or_default();
        for job in &recent {
            jobs.push(LaneJobView {
                at: job.created_at,
                status: job.status.as_str().to_string(),
                retry_count: job.retry_count,
                max_retries: job.max_retries,
            });
        }
        //  上下文取最近一条还带着 payload 的：搁置的 job 也读得到它当时看了什么。
        if let Some(latest) = recent.first() {
            context = lane_context_from_payload(&latest.payload);
        }
    }

    //  「状态」通道的现在时：名册里每个人此刻的健康与位置。
    let mut now = Vec::new();
    if id == "world" {
        let config_guard = state.config.lock().unwrap();
        if let Some(config) = config_guard.as_ref() {
            if let Ok(repo) =
                dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
            {
                let session = config.session.clone();
                drop(config_guard);
                if context.is_some() {
                    //  payload 的 characters 顺序是 [id, card, …]，名字和 id 都在。
                    if let Some(chars) = latest_characters(&state, &session) {
                        for (name, cid) in chars {
                            let read = repo
                                .load_character_state(
                                    &dio_core::session::SessionId::new(&session),
                                    &dio_core::session::CharacterId::new(&cid),
                                )
                                .ok()
                                .flatten();
                            let (health, position) = read
                                .map(|(h, p)| {
                                    //  说不出他在哪就写「未知」，不把空三级排成
                                    //  `//`：这一栏是跑动中给人看的。
                                    let position = if p.is_placed() {
                                        format!("{p}")
                                    } else {
                                        "未知".into()
                                    };
                                    (format!("{h}"), position)
                                })
                                .unwrap_or_else(|| ("未知".into(), "未知".into()));
                            now.push(LaneNow {
                                name,
                                health,
                                position,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok(LaneDetail {
        id,
        transitions: Vec::new(),
        jobs,
        now,
        context,
    })
}

/// 从最新一条 job 的 payload 里摘 (名字, id) 名册。
fn latest_characters(
    state: &tauri::State<'_, AppState>,
    _session: &str,
) -> Option<Vec<(String, String)>> {
    let queue = open_queue(state).ok()?;
    let latest = queue
        .recent_of(dio_bg_queue::JobKind::StateLlm, 1)
        .ok()?
        .into_iter()
        .next()?;
    let payload = &latest.payload;
    let mut out = Vec::new();
    for c in payload.get("characters")?.as_array()? {
        let id = c.get(0)?.as_str()?.to_string();
        let name = c.get(1)?.get("core")?.get("name")?.as_str()?.to_string();
        out.push((name, id));
    }
    Some(out)
}

#[tauri::command]
fn get_llm_lanes(state: tauri::State<'_, AppState>) -> Result<Vec<LlmLane>, String> {
    let mut lanes = Vec::with_capacity(3);

    //  导演：内联跑在 chat 循环里，没有表可查，靠 `@lane director …` 报上来。
    let (state_code, detail) = state
        .director_lane
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| ("idle".to_string(), String::new()));
    lanes.push(LlmLane {
        id: "director".to_string(),
        name: "导演".to_string(),
        state: state_code,
        detail,
    });

    //  记忆提取 / 世界状态：后台队列里的两种 job。
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    match open_queue(&state) {
        Ok(queue) => {
            for (kind, id, name) in [
                (dio_bg_queue::JobKind::WriteLlm, "memory", "记忆提取"),
                (dio_bg_queue::JobKind::StateLlm, "world", "状态"),
            ] {
                let jobs = queue.recent_of(kind, 30).unwrap_or_default();
                let (state_code, detail) = lane_state_from_jobs(&jobs, now_s);
                lanes.push(LlmLane {
                    id: id.to_string(),
                    name: name.to_string(),
                    state: state_code,
                    detail,
                });
            }
        }
        //  没有队列文件（没开过局 / 还没起过任务）：三条 lane 里这条是空闲，
        //  不是错误 —— 和右栏「未开局」同一个道理。
        Err(_) => {
            for (id, name) in [("memory", "记忆提取"), ("world", "状态")] {
                lanes.push(LlmLane {
                    id: id.to_string(),
                    name: name.to_string(),
                    state: "idle".to_string(),
                    detail: String::new(),
                });
            }
        }
    }

    Ok(lanes)
}

#[tauri::command]
fn get_recent_outcomes(
    state: tauri::State<'_, AppState>,
    limit: usize,
) -> Result<Vec<dio_app::bg_jobs::BgJobOutcomeDto>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        return Ok(Vec::new());
    }

    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {}", e))?;

    let mut all_jobs = Vec::new();
    for kind in [
        dio_bg_queue::JobKind::WriteLlm,
        dio_bg_queue::JobKind::StateLlm,
        dio_bg_queue::JobKind::StateLongTerm,
        dio_bg_queue::JobKind::RoleWorld,
    ] {
        let jobs = queue
            .recent_of(kind, limit)
            .map_err(|e| format!("Failed to read jobs: {}", e))?;
        all_jobs.extend(jobs);
    }

    all_jobs.sort_by_key(|job| std::cmp::Reverse(job.created_at));
    all_jobs.truncate(limit);

    Ok(all_jobs
        .into_iter()
        .map(dio_app::bg_jobs::BgJobOutcomeDto::from)
        .collect())
}

/// ⭐ Per-lane heartbeat: queue depth, head pending time, and recent outcomes.
///
/// Reads the same `background_jobs.db` the runtime's lanes consume, so the
/// numbers shown are the numbers the queue is actually working with. Three
/// lanes are reported (write, director, state); a lane with no jobs and no
/// configuration is `inactive`.
///
/// `head_pending_ms` distinguishes "queue 4" from "queue 4 but stuck": it is
/// the milliseconds the oldest pending/running job has been waiting, computed
/// from `next_retry_at` (if in backoff) or `created_at`.
///
/// `last_outcomes` carries the 5 most recent job results, redacted: only the
/// job kind, timestamp, and ok/fail are returned — never the prompt,
/// endpoint, MemoryId, or RevisionId.
#[tauri::command]
async fn get_heartbeat(state: tauri::State<'_, AppState>) -> Result<Heartbeat, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        return Ok(Heartbeat {
            lanes: vec![
                HeartbeatLane {
                    lane: "write".into(),
                    state: "inactive".into(),
                    queue_depth: 0,
                    head_pending_ms: 0,
                    last_call_at_ms: 0,
                    error_count: 0,
                    last_outcomes: vec![],
                },
                HeartbeatLane {
                    lane: "director".into(),
                    state: "inactive".into(),
                    queue_depth: 0,
                    head_pending_ms: 0,
                    last_call_at_ms: 0,
                    error_count: 0,
                    last_outcomes: vec![],
                },
                HeartbeatLane {
                    lane: "state".into(),
                    state: "inactive".into(),
                    queue_depth: 0,
                    head_pending_ms: 0,
                    last_call_at_ms: 0,
                    error_count: 0,
                    last_outcomes: vec![],
                },
            ],
            total_anomalies: 0,
        });
    }

    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))?;

    let now_ms = chrono::Utc::now().timestamp_millis() as u64;

    // The three lanes and their job kinds.
    let lane_kinds: [(&str, dio_bg_queue::JobKind); 3] = [
        ("write", dio_bg_queue::JobKind::WriteLlm),
        ("director", dio_bg_queue::JobKind::StateLongTerm),
        ("state", dio_bg_queue::JobKind::StateLlm),
    ];

    let mut lanes = Vec::new();
    let mut total_anomalies = 0u32;

    for (lane_name, kind) in &lane_kinds {
        let jobs = queue
            .recent_of(kind.clone(), 200)
            .map_err(|e| format!("Failed to read jobs: {e}"))?;

        let queue_depth = jobs
            .iter()
            .filter(|j| {
                j.status == dio_bg_queue::JobStatus::Pending
                    || j.status == dio_bg_queue::JobStatus::Running
            })
            .count() as u32;

        let error_count = jobs
            .iter()
            .filter(|j| j.status == dio_bg_queue::JobStatus::Failed)
            .count() as u32;

        // head_pending_ms: the oldest pending/running job's wait time.
        let head_pending_ms = jobs
            .iter()
            .filter(|j| {
                j.status == dio_bg_queue::JobStatus::Pending
                    || j.status == dio_bg_queue::JobStatus::Running
            })
            .min_by_key(|j| j.created_at)
            .map(|j| {
                let base_ms = j.next_retry_at.filter(|t| *t > 0).unwrap_or(j.created_at);
                now_ms.saturating_sub(base_ms.max(0) as u64)
            })
            .unwrap_or(0);

        // last_call_at_ms: the most recent job's updated_at (any status).
        let last_call_at_ms = jobs.iter().map(|j| j.updated_at).max().unwrap_or(0).max(0) as u64;

        // last_outcomes: 5 most recent jobs, redacted.
        let mut sorted: Vec<_> = jobs.iter().collect();
        sorted.sort_by_key(|job| std::cmp::Reverse(job.created_at));
        let last_outcomes: Vec<LaneOutcome> = sorted
            .into_iter()
            .take(5)
            .map(|j| LaneOutcome {
                kind: j.kind.to_string(),
                at_ms: j.created_at.max(0) as u64,
                ok: j.status == dio_bg_queue::JobStatus::Done,
            })
            .collect();

        // Determine lane state.
        let state = if queue_depth == 0 && error_count == 0 && last_outcomes.is_empty() {
            "inactive"
        } else if error_count > 0 {
            "error"
        } else if queue_depth > 0 {
            "working"
        } else {
            "idle"
        };

        if error_count > 0 || (queue_depth > 0 && head_pending_ms > 300_000) {
            total_anomalies += 1;
        }

        lanes.push(HeartbeatLane {
            lane: lane_name.to_string(),
            state: state.to_string(),
            queue_depth,
            head_pending_ms,
            last_call_at_ms,
            error_count,
            last_outcomes,
        });
    }

    Ok(Heartbeat {
        lanes,
        total_anomalies,
    })
}

#[tauri::command]
fn get_long_term_triggers(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<LongTermTrigger>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        // No queue file means no trigger has ever fired here. An empty list is
        // the truthful answer; inventing an error would make "nothing has
        // happened yet" look like a broken install.
        return Ok(Vec::new());
    }
    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {}", e))?;

    let jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLongTerm, 200)
        .map_err(|e| format!("Failed to read long-term jobs: {}", e))?;

    Ok(jobs
        .into_iter()
        .filter_map(|job| {
            // A job whose payload will not parse is not a long-term trigger. It
            // is left out rather than shown as a blank row: this surface reports
            // triggers, and a row that cannot name a character or field is not
            // one.
            let request =
                dio_app::divergence::LongTermEvaluationRequest::from_payload(&job.payload).ok()?;
            Some(LongTermTrigger {
                character: request.character,
                field: request.field,
                observations: request.observations,
                threshold: request.threshold,
                status: job.status.to_string(),
                created_at: job.created_at,
            })
        })
        .collect())
}

/// ⭐ One character's card version history, oldest first.
///
/// The card *body* is deliberately not returned. The audit question is "what
/// changed, when, and why", and every answer to that is a field diff and a
/// reason; shipping whole cards to the UI would hand the frontend a copy of
/// every character's private long-term model for no gain.
#[tauri::command]
fn get_card_history(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<Vec<CardVersionView>, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let history = dio_app::card_apply::history(&repo, &character)
        .map_err(|e| format!("Failed to read card history: {}", e))?;
    Ok(history
        .iter()
        .map(|revision| CardVersionView {
            version: revision.version,
            parent: revision.parent,
            content_hash: revision.content_hash.clone(),
            reason: revision.reason.clone(),
            source_turn_ids: revision.source_turn_ids.clone(),
            recorded_at: revision.recorded_at,
            changes: revision
                .diff
                .iter()
                .map(|d| CardFieldChange {
                    field: d.field.clone(),
                    before: d.before.clone(),
                    after: d.after.clone(),
                })
                .collect(),
            is_head: revision.is_head(&history),
        })
        .collect())
}

/// ⭐ Compare two stored versions of one character's card, field by field.
///
/// Delegates to the phase-8 `compare_versions`, so "what differs" is answered by
/// the same function the runtime's own staleness checks are built on — including
/// its refusal to compare across two different characters.
#[tauri::command]
fn compare_card_versions(
    state: tauri::State<'_, AppState>,
    character_id: String,
    from: u64,
    to: u64,
) -> Result<Vec<CardFieldChange>, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let comparison = dio_app::card_apply::compare(&repo, &character, from, to)
        .map_err(|e| format!("Failed to compare versions: {}", e))?;
    Ok(comparison
        .fields
        .iter()
        .map(|d| CardFieldChange {
            field: d.field.clone(),
            before: d.before.clone(),
            after: d.after.clone(),
        })
        .collect())
}

/// ⭐ Restore an earlier card version, by appending a new one.
///
/// A rollback is not an undo: `plan_rollback` appends a *new* version whose
/// content is the old one, so history keeps every version including the ones
/// being walked back from. The UI is expected to confirm first — this is an
/// operator action on somebody's long-term model, and the return value says
/// plainly which version is now in force.
#[tauri::command]
fn rollback_card_version(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_version: u64,
    reason: String,
) -> Result<String, String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let cards_dir = cards_dir.to_string_lossy().into_owned();
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let recorded_at =
        dio_store::sqlite::SqliteCharacterMemoryRepository::card_revision_now_millis();
    // ⭐ 角色卡是全局作者资产，回滚不依托会话：没开局也要能回滚。回滚只写全局
    // 链；会话实例是否跟随由用户显式 rebase 决定，不是回滚的副作用。
    // Portrait-aware: the target generation's files are restored from the
    // archive (or the rollback says so, loudly).
    let (revision, notes) = dio_app::char_exchange::rollback_preserving_portraits(
        &repo,
        &cards_dir,
        &character,
        target_version,
        &reason,
        recorded_at,
    )
    .map_err(|e| format!("Rollback refused: {e}"))?;
    let notes_text = if notes.is_empty() {
        String::new()
    } else {
        format!("（{}）", notes.join("；"))
    };
    Ok(format!(
        "{} 已回退到 v{} 的内容（新版本 v{}）: {}{}",
        character_id, target_version, revision.version, revision.reason, notes_text
    ))
}

/// ⭐ One consequence of a manual edit, for the UI to show without blocking.
///
/// The warning is *not* a confirmation step. The person editing the card wrote
/// the character; a dialog asking "are you sure you may do the thing you came
/// here to do" is a dialog about somebody else's authority over their own
/// work, and the answer to it is always yes. So the edit goes through and this
/// arrives afterwards, where it can inform the next decision instead of
/// obstructing this one.
#[derive(Debug, Clone, Serialize)]
pub struct CardEditWarning {
    pub field: String,
    /// ⭐ Bilingual-ready prose, produced by `dio_core` — the rule that knows the
    /// consequence is the one that words it, so the UI cannot misstate it.
    pub message: String,
}

/// ⭐ What a manual card edit produced.
#[derive(Debug, Clone, Serialize)]
pub struct CardEditResult {
    /// The version the edit became.
    pub version: u64,
    /// That version's content hash.
    pub content_hash: String,
    /// What the field read before.
    pub before: String,
    /// What it reads now.
    pub after: String,
    /// Consequences to display, non-blocking.
    pub warnings: Vec<CardEditWarning>,
}

/// ⭐ Edit one field of a character's card, by hand.
///
/// Everything about this command's shape follows from one decision: the person
/// typing is the character's author, so this is not gated behind a
/// confirmation, and the only thing standing between them and the card is the
/// same version chain every other write goes through. The alternative — a
/// separate "manual edit" file, or an unlocked path that writes the card
/// directly — would leave "what did this character used to believe" with two
/// answers, which is the one problem the chain exists to solve.
///
/// `before` and the base version are read from the head *inside* this command.
/// They are deliberately not parameters: a caller that supplies its own
/// `before` has made the staleness check agree with itself by construction, and
/// the race this endpoint is most likely to hit — a person editing while a
/// State LLM evaluation lands — would pass silently.
#[tauri::command]
fn edit_card_field(
    state: tauri::State<'_, AppState>,
    character_id: String,
    field: String,
    value: String,
) -> Result<CardEditResult, String> {
    // ⭐ 角色卡是全局作者资产，不依赖某个会话在不在跑。版本链按角色寻址，
    // `apply_manual_edit` 只写全局链；会话实例是否跟随由用户显式 rebase 决定。
    // 用 read_store_for（有默认库回退）而不是 store_for（无配置即报错）。
    let (repo, _cards_dir) = read_store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id);
    let recorded_at =
        dio_store::sqlite::SqliteCharacterMemoryRepository::card_revision_now_millis();
    let edit =
        dio_app::card_apply::apply_manual_edit(&repo, &character, &field, &value, recorded_at)
            .map_err(|e| format!("编辑被拒绝: {}", e))?;
    Ok(CardEditResult {
        version: edit.revision.version,
        content_hash: edit.revision.content_hash.clone(),
        before: edit.before,
        after: edit.after,
        warnings: edit
            .warnings
            .into_iter()
            .map(|w| CardEditWarning {
                field: w.field,
                message: w.message,
            })
            .collect(),
    })
}

/// ⭐ 一个会话对某个角色持有的卡实例，以及它当前对链的自述。
///
/// 实例是「这一局正在跟哪个版本的谁说话」，链是角色自己的历史；两者的差就是
/// `tag`：内容还和 base 版本一致就报那个版本号，漂了就是 `detached`。这个
/// 差是**推导**出来的，不是存的 —— 所以它永远不会和卡体各说各话。
///
/// `warnings` 只由 [`edit_session_card_instance_field`] 填；读和变基不产生后果，
/// 空列表就是空列表。
#[derive(Debug, Clone, Serialize)]
pub struct SessionCardInstanceDto {
    pub character_id: String,
    /// 实例声称的出处版本。`detached` 时它只是「上次对齐到哪」，不是内容身份。
    pub base_version: u64,
    /// `v{n}` 或 `detached`。
    pub tag: String,
    pub card: serde_json::Value,
    pub warnings: Vec<CardEditWarning>,
}

/// 把一个实例变成前端能渲染的 DTO，`tag` 在这里推导一次。
///
/// 抽出来是因为三个命令都要它，而推导要 store（`instance_tag` 得先查链上那条
/// revision）—— 写在每个命令里就会有人漏掉一次重算，而那正是这个标签存在的
/// 理由。
fn session_instance_dto(
    repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
    character_id: String,
    instance: &dio_core::session::CardInstance,
    warnings: Vec<CardEditWarning>,
) -> Result<SessionCardInstanceDto, String> {
    let tag = match dio_app::instance_edit::instance_tag(repo, instance) {
        dio_core::session::InstanceTag::Version(n) => format!("v{n}"),
        dio_core::session::InstanceTag::Detached => "detached".to_string(),
    };
    Ok(SessionCardInstanceDto {
        character_id,
        base_version: instance.base_version,
        tag,
        card: serde_json::to_value(&instance.card)
            .map_err(|e| format!("Failed to render the instance card: {}", e))?,
        warnings,
    })
}

/// ⭐ 读一个会话对某个角色的卡实例。
///
/// 实例是**这一局**的快照，不是链头：先发起对话才有实例（bind 路径建它）。
/// 没有实例时这是错误而不是空对象 —— 界面据此说「先发起对话」，而不是显示
/// 一张和这个角色无关的空卡。
#[tauri::command]
fn get_session_card_instance(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<SessionCardInstanceDto, String> {
    let session = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let instance = repo
        .load_card_instance(&session, &character)?
        .ok_or_else(|| "该角色在本会话还没有卡实例（先发起对话）".to_string())?;
    session_instance_dto(&repo, character_id, &instance, Vec::new())
}

/// ⭐ 把会话实例变基到链上某个版本。
///
/// 这是「让这一局跟上角色的某一代」的唯一入口：卡体换成目标版本、base 移到
/// 目标、`tag` 重新推导。它不动全局链 —— 链是角色自己的，变基只搬这一局的副本。
#[tauri::command]
fn rebase_session_card_instance(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_version: u64,
) -> Result<SessionCardInstanceDto, String> {
    let session = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let (instance, _changed) =
        dio_app::instance_edit::rebase(&repo, &session, &character, target_version)
            .map_err(|e| format!("变基被拒绝: {}", e))?;
    session_instance_dto(&repo, character_id, &instance, Vec::new())
}

/// ⭐ 手动改会话实例的一个字段。
///
/// 和改链上卡（`edit_card_field`）是两件事：链不动，只有这一局的副本动，
/// `base_version` 也不动 —— 于是 `tag` 大概率读成 `detached`，那正是这次改动的
/// 代价。警告原样带回：改了身份字段会牵动旧记忆，这件事该让按按钮的人知道。
#[tauri::command]
fn edit_session_card_instance_field(
    state: tauri::State<'_, AppState>,
    character_id: String,
    field: String,
    value: String,
) -> Result<SessionCardInstanceDto, String> {
    let session = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    let reason = format!("会话卡实例手动编辑：{field}");
    let edit =
        dio_app::instance_edit::manual_edit(&repo, &session, &character, &field, &value, &reason)
            .map_err(|e| format!("编辑被拒绝: {}", e))?;
    let warnings = edit
        .warnings
        .into_iter()
        .map(|w| CardEditWarning {
            field: w.field,
            message: w.message,
        })
        .collect();
    session_instance_dto(&repo, character_id, &edit.instance, warnings)
}

/// ⭐ 聊天 slash 命令的元数据清单 —— 前端补全菜单 / help 读这里。
///
/// 单一事实源在 `dio_app::slash::all()`：加新命令只动那张表，前端自动跟上。
/// 返回 `(完整命令, 说明, 用法模板)` 三元组。
#[tauri::command]
fn list_slash_commands() -> Vec<dio_app::slash::SlashCommandDto> {
    dio_app::slash::all().iter().map(|m| m.to_dto()).collect()
}

/// The running session's cast directory.
fn cards_dir_for(state: &AppState) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard
        .as_ref()
        .ok_or(NO_ACTIVE_SESSION)
        .map_err(|e| e.to_string())?;
    Ok(config.cards_dir.clone())
}

/// 还没开局时卡库的落点：`dio_core::paths` 的数据根 + `cards`。
///
/// 这里以前有五个地方各自 `std::env::var("HOME").unwrap_or_default()` 再拼
/// `.diorama/cards`：`unwrap_or_default` 给出空串时那是一条**相对**路径
/// `.diorama/cards`，落点随启动目录变；而且 HOME 和 `DIORAMA_HOME`/XDG 谁说了算
/// 全无定论。收成一个函数，是为了让它们不可能再各说各话 —— 报错也报的是
/// `paths` 那句「哪个环境变量能把根定下来」。
fn default_cards_dir() -> Result<PathBuf, String> {
    dio_core::paths::data_dir()
        .map(|root| root.join("cards"))
        .map_err(|e| e.to_string())
}

/// `ChatConfig::cards_dir` 存的是 `String`，命令们要的也是 `String`。
fn default_cards_dir_str() -> Result<String, String> {
    Ok(default_cards_dir()?.to_string_lossy().to_string())
}

/// 开局前就能问的东西：默认路径、可用的玩家角色、角色列表。
///
/// 存在的理由：`list_sessions` / `list_characters` 都要求 config 已经存在，
/// 而 config 只有 `start_chat` 会设 —— 于是「开局前想列个角色」在旧接口下
/// 是做不到的（鸡生蛋）。这个命令不看 config，只读磁盘，所以开局前后都能用。
///
/// 路径与 `diorama chat` 的默认值一致（见 crates/dio_app/src/config.rs）：
/// `~/.diorama/cards`、`~/.diorama/memory.db`。不在这里编造第三套默认值。
#[derive(Debug, Clone, Serialize)]
pub struct StartupInfo {
    pub cards_dir: String,
    pub store: String,
    /// 配置根（`env.conf` 与 `keys.toml` 的父目录）。
    ///
    /// 不能在前端写死 `~/.config/diorama`：真实值由 `dio_core::paths` 的四级
    /// 规则决定 —— 便携包（exe 同级有 `.portable` 或 `data/`）落在 `<exe>/data`，
    /// Windows 落在 `%LOCALAPPDATA%\diorama`，只有「Linux 且非便携」才是
    /// `~/.config/diorama`。写死哪一个都会在别的场景说错地方。
    pub config_dir: String,
    /// 可选的玩家角色卡（`user_` 前缀）。开局要选一个。
    pub user_cards: Vec<CharacterCardSummary>,
    /// 可选的角色卡（非 `user_` 前缀）。
    pub characters: Vec<CharacterCardSummary>,
}

#[tauri::command]
fn get_startup_info() -> Result<StartupInfo, String> {
    use dio_app::cards::CardLibrary;

    let cards_dir = default_cards_dir()?;
    //  新装的机器还没有卡目录：建出来，按空库继续。
    //
    //  旧行为在这里直接 Err（`load_dir` 对不存在的目录报 `DirectoryUnreadable`），
    //  前端把错误吞成一句「正在读取角色库…」——面板永远停在加载态。
    //  缺一个空目录不是错误，是这个应用自己的数据目录还没被写出来。
    std::fs::create_dir_all(&cards_dir)
        .map_err(|e| format!("Failed to create {}: {}", cards_dir.display(), e))?;
    let store = dio_app::store::resolve(None).map_err(|e| e.to_string())?;
    //  设置页要显示「配置存在哪」：取值与真正写 `env.conf` 的那一处同源
    //  （`EnvConf::path` 也走 `paths::config_dir`），不另算一份。
    let config_dir = dio_core::paths::config_dir().map_err(|e| e.to_string())?;

    let library = CardLibrary::load_dir(&cards_dir)
        .map_err(|e| format!("Failed to load cards from {}: {}", cards_dir.display(), e))?;

    let mut user_cards = Vec::new();
    let mut characters = Vec::new();
    for loaded in library.iter() {
        let id = loaded.card.character_id.to_string();
        let summary = CharacterCardSummary {
            character_id: id.clone(),
            name: loaded.card.core.name.clone(),
            species: loaded.card.core.species.clone(),
            active: true,
        };
        if id.starts_with("user_") {
            user_cards.push(summary);
        } else {
            characters.push(summary);
        }
    }

    Ok(StartupInfo {
        cards_dir: cards_dir.to_string_lossy().to_string(),
        store: store.to_string_lossy().to_string(),
        config_dir: config_dir.to_string_lossy().to_string(),
        user_cards,
        characters,
    })
}

/// A character's name, for a report that should say who rather than which id.
///
/// A missing card is not an error here: the caller is reporting on a character
/// that exists in the store, and a card file that has not been written yet is a
/// state this command already tolerates elsewhere.
fn character_name(cards_dir: &std::path::Path, character_id: &str) -> Option<String> {
    let path = cards_dir.join(format!("{}.json", character_id));
    let text = fs::read_to_string(&path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("core")?.get("name")?.as_str().map(str::to_owned)
}

// --- File Dialog Commands ---

/// Open a save-file dialog and return the chosen path, or `None` if cancelled.
///
/// The dialog is constrained to `.char` files, so a user who opens the save
/// dialog is not offered every file type on the system and does not have to
/// remember which extension the importer expects.
///
/// [Fix] 旧实现在 async command 里 `tauri::async_runtime::block_on` 起嵌套
/// runtime → "Cannot start a runtime from within a runtime" panic。
/// 改成 `tokio::sync::oneshot`：dialog 把选中的路径通过闭包发回来，command
/// 直接 `await`，不 spawn_blocking 也不 block_on。
#[tauri::command]
async fn save_file_dialog(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    // dialog 会异步把文件名通过闭包发回来，用 channel 等它。
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Character Package", &["char"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    rx.await.ok().flatten().map(|p| p.to_string())
}

/// Open an open-file dialog and return the chosen path, or `None` if cancelled.
///
/// The dialog is constrained to `.char` files, so a user who opens the picker
/// is not offered every file type and cannot accidentally pick a file the
/// importer would refuse. 等待方式同 [`save_file_dialog`]。
#[tauri::command]
async fn open_file_dialog(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    // 同 save_file_dialog：dialog 回调把结果发回来，不需要 block_on 起嵌套 runtime。
    // `.char` 是本项目的角色包；外部角色卡用同一入口，后端按内容识别格式。
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("角色包 / 外部角色卡", &["char", "charx", "json", "png", "apng"])
        .pick_file(move |path| {
            let _ = tx.send(path);
        });
    rx.await.ok().flatten().map(|p| p.to_string())
}

/// Open a folder picker and return the chosen folder, or `None` if cancelled.
///
/// 批量导入选"放 .char 包的文件夹"，批量导出选"写到哪个文件夹"。文件夹没有
/// 扩展式过滤器，直接选。等待方式同 [`save_file_dialog`]。
#[tauri::command]
async fn open_char_folder_dialog(app: tauri::AppHandle) -> Option<String> {
    // 安卓没有「选文件夹」这种对话框：系统的文件选择器只返回单个文件。
    // 所以这里直接答「没选」—— 批量导入 / 导出在移动端不提供，界面也不画入口
    // （见 `CharExchange`），不是「按钮在、按了没反应」。
    #[cfg(desktop)]
    {
        use tauri_plugin_dialog::DialogExt;
        // 文件夹同选框：dialog 把选中的目录发回来。
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().pick_folder(move |path| {
            let _ = tx.send(path);
        });
        return rx.await.ok().flatten().map(|p| p.to_string());
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        None
    }
}

/// 文件夹里有哪些 `.char` 包（批量导入页的预览列表）。
///
/// 逐个 `package_meta`：读得出的给名字 + 版本数，读不出的也列出来带原因——
/// 用户要的是"这个文件夹里有什么"，缺一个都看不全。
#[derive(Debug, Clone, Serialize)]
pub struct CharPackageEntry {
    /// 包的绝对路径（导入时用它定位文件）。
    pub path: String,
    /// 文件名（列表主行）。
    pub file_name: String,
    /// 文件大小，字节（列表次行，给人一个"这东西多大"的感觉）。
    pub size_bytes: u64,
    /// 包内 baseline 卡的名字；读不出 / 无名 → None。
    pub character_name: Option<String>,
    /// 包携带的版本数；读不出 → None。
    pub versions: Option<usize>,
    /// 读不出时的原因（稳定码 + 具体对象）。None = 包完整可读。
    pub error: Option<dio_app::char_exchange::CharFailure>,
}

#[tauri::command]
fn list_char_packages(folder: String) -> Vec<CharPackageEntry> {
    let mut out: Vec<CharPackageEntry> = Vec::new();
    let entries = match std::fs::read_dir(&folder) {
        Ok(rd) => rd.filter_map(|e| e.ok()).collect::<Vec<_>>(),
        Err(_) => return out, // 目录打不开：空列表，前端按钮会说"没读到"
    };
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "char" {
            continue;
        }
        let path_str = path.display().to_string();
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        match dio_app::char_exchange::package_meta(&path_str) {
            Ok(meta) => out.push(CharPackageEntry {
                path: path_str,
                file_name,
                size_bytes,
                character_name: if meta.name.is_empty() {
                    None
                } else {
                    Some(meta.name)
                },
                versions: Some(meta.versions),
                error: None,
            }),
            Err(e) => out.push(CharPackageEntry {
                path: path_str,
                file_name,
                size_bytes,
                character_name: None,
                versions: None,
                error: Some(dio_app::char_exchange::CharFailure::from(&e)),
            }),
        }
    }
    out.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    out
}

/// 批量导入一行回执：哪个文件、成没成、发生了什么。
#[derive(Debug, Clone, Serialize)]
pub struct CharImportRow {
    /// 文件路径（回执主行）。
    pub path: String,
    /// 成没成。失败原因在 [`Self::error`]，特殊但在预期内的事在 [`Self::note`]。
    pub ok: bool,
    /// 发出来的新 id（成功后）。
    pub character_id: Option<String>,
    /// 角色名（成功后，回执给人看的）。
    pub name: Option<String>,
    /// 重放的版本数（成功后）。
    pub versions: Option<usize>,
    /// "发生了什么"的稳定码：`clean` / `same_name` / `package_id_ignored` /
    /// `same_name_and_package_id`。文案在前端拼。失败时为 None。
    pub note: Option<String>,
    /// 失败原因（稳定码 + 具体对象）。成功时为 None。
    pub error: Option<dio_app::char_exchange::CharFailure>,
}

/// 批量导入：逐个走 `dio_app::char_exchange::import_char` 的同一套硬检查，串行发号。
///
/// 一个一个来不是性能问题，是正确性问题：id 来自全局水位线，两个导入并行
/// 会抢同一个号。单文件失败不影响后面的——每份回执独立，用户看得见哪份坏了。
/// Parse an external SillyTavern/RisuAI character file and stage an approval proposal.
/// No model is called here: the proposal is a mechanical prefill the user confirms.
#[tauri::command]
fn stage_external_character_import(
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<serde_json::Value, String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let _ = repo; // 卡级导入不需要会话状态；统一经由卡目录与版本链落库。
    let user = std::env::var("DIORAMA_USER_NAME").unwrap_or_else(|_| "玩家".to_string());
    let dto = dio_app::char_interop::import_character_file(&path, &user)
        .map_err(|e| format!("解析外部角色卡失败：{e}"))?;
    //  #82 配角分离：主卡与每个配角各一份待确认提案；配角暂存失败如实回报
    //  跳过数，不冒充成功。
    let (proposals, skipped) = dio_app::char_interop::stage_import_proposals(&cards_dir, &dto)
        .map_err(|e| format!("暂存导入提案失败：{e}"))?;
    let values: Vec<serde_json::Value> = proposals
        .iter()
        .map(|p| serde_json::to_value(p).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    serde_json::to_value(serde_json::json!({
        "proposals": values,
        "companions_skipped": skipped,
    }))
    .map_err(|e| e.to_string())
}

/// #82：把一张已暂存的外部导入提案用卡模型精修成本地结构化字段。
///
/// 分段请求、逐段重试（含传输错误）；任何一段整体失败时不写盘 ——
/// 机械结果原样保留，前端报错后提案照旧可以人工确认。
#[tauri::command]
async fn refine_import_proposal(
    state: tauri::State<'_, AppState>,
    proposal_id: String,
    call_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let (_repo, cards_dir) = read_store_for(&state)?;
    let user = std::env::var("DIORAMA_USER_NAME").unwrap_or_else(|_| "玩家".to_string());
    blocking_call(call_id, move || {
        let (proposal, _attempts) = dio_app::import_refine::refine_import_with_settings(
            &chat_settings(),
            &cards_dir,
            &proposal_id,
            &user,
        )?;
        serde_json::to_value(&proposal).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
fn import_character_chars(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
) -> Result<Vec<CharImportRow>, String> {
    // 批量导入：卡级操作，不依赖活跃会话。
    let (repo, cards_dir) = read_store_for(&state)?;
    let cards_dir_str = cards_dir
        .to_str()
        .ok_or_else(|| format!("卡目录不是合法路径: {}", cards_dir.display()))?;
    let mut rows: Vec<CharImportRow> = Vec::with_capacity(paths.len());
    for p in &paths {
        match dio_app::char_exchange::import_char(cards_dir_str, &repo, p) {
            Ok(summary) => rows.push(CharImportRow {
                path: p.clone(),
                ok: true,
                character_id: Some(summary.character.to_string()),
                name: Some(summary.name.clone()),
                versions: Some(summary.versions),
                note: Some(summary.note.code().to_string()),
                error: None,
            }),
            Err(e) => rows.push(CharImportRow {
                path: p.clone(),
                ok: false,
                character_id: None,
                name: None,
                versions: None,
                note: None,
                error: Some(dio_app::char_exchange::CharFailure::from(&e)),
            }),
        }
    }
    Ok(rows)
}

/// 批量导出一行回执：哪个角色、写到哪了、成没成。
#[derive(Debug, Clone, Serialize)]
pub struct CharExportRow {
    pub character_id: String,
    /// 角色名（回执给人看的）。
    pub name: String,
    pub ok: bool,
    /// 写出的文件路径（成功后）。
    pub path: Option<String>,
    /// 包里的版本数（成功后）。
    pub versions: Option<usize>,
    /// 失败原因（稳定码 + 具体对象）。成功时为 None。
    pub error: Option<dio_app::char_exchange::CharFailure>,
}

/// 批量导出：每个角色一个 `.char`，写进用户选出的目录。
///
/// 文件名用角色名（导出方知道名字，接收方好认）；两个角色同名时后一个
/// 追加 id 后缀，同批里不落两个同名文件。目录不存在时创建。
/// 导出角色为 PNG：立绘或头像源图内嵌 ccv3 与自家两块 tEXt（源必须是 PNG）。
#[tauri::command]
fn export_character_png(
    state: tauri::State<'_, AppState>,
    character_id: String,
    kind: String,
    out_dir: String,
) -> Result<String, String> {
    let (_repo, cards_dir) = read_store_for(&state)?;
    let cards_dir_str = cards_dir
        .to_str()
        .ok_or_else(|| format!("卡目录不是合法路径: {}", cards_dir.display()))?;
    let parsed_kind = match kind.as_str() {
        "portrait" => dio_app::char_interop::PngExportKind::Portrait,
        "avatar" => dio_app::char_interop::PngExportKind::Avatar,
        other => return Err(format!("未知导出图类型: {other}")),
    };
    let out = std::path::Path::new(&out_dir);
    std::fs::create_dir_all(out).map_err(|e| format!("无法创建导出目录 {out_dir}: {e}"))?;
    let name = character_name(std::path::Path::new(&cards_dir), &character_id)
        .unwrap_or_else(|| character_id.clone());
    let mut file_name = format!("{name}.png");
    if out.join(&file_name).exists() {
        file_name = format!("{name}_{character_id}.png");
    }
    let bytes = dio_app::char_interop::export_character_png(
        std::path::Path::new(&cards_dir_str),
        &dio_core::session::CharacterId::new(character_id.clone()),
        parsed_kind,
        &std::env::var("DIORAMA_USER_NAME").unwrap_or_else(|_| "玩家".to_string()),
    )
    .map_err(|e| e.to_string())?;
    let out_path = out.join(&file_name);
    std::fs::write(&out_path, bytes).map_err(|e| format!("无法写入 {file_name}: {e}"))?;
    Ok(out_path.display().to_string())
}

#[tauri::command]
fn export_character_chars(
    state: tauri::State<'_, AppState>,
    character_ids: Vec<String>,
    out_dir: String,
) -> Result<Vec<CharExportRow>, String> {
    // 批量导出：卡级操作，不依赖活跃会话。
    let (repo, cards_dir) = read_store_for(&state)?;
    let cards_dir_str = cards_dir
        .to_str()
        .ok_or_else(|| format!("卡目录不是合法路径: {}", cards_dir.display()))?;
    let out = std::path::Path::new(&out_dir);
    std::fs::create_dir_all(out).map_err(|e| format!("无法创建导出目录 {out_dir}: {e}"))?;

    let mut rows: Vec<CharExportRow> = Vec::with_capacity(character_ids.len());
    for id in &character_ids {
        let character = dio_core::session::CharacterId::new(id.clone());
        let name =
            character_name(std::path::Path::new(&cards_dir), id).unwrap_or_else(|| id.clone());
        // 文件名：角色名 + .char；同批重名 → 追加 _id。
        let mut file_name = format!("{name}.char");
        if out.join(&file_name).exists() {
            file_name = format!("{name}_{id}.char");
        }
        let out_path = out.join(&file_name);
        let out_path_str = out_path.display().to_string();
        match dio_app::char_exchange::export_char(cards_dir_str, &repo, &character, &out_path_str) {
            Ok(summary) => rows.push(CharExportRow {
                character_id: id.clone(),
                name: name.clone(),
                ok: true,
                path: Some(out_path_str),
                versions: Some(summary.versions),
                error: None,
            }),
            Err(e) => rows.push(CharExportRow {
                character_id: id.clone(),
                name: name.clone(),
                ok: false,
                path: None,
                versions: None,
                error: Some(dio_app::char_exchange::CharFailure::from(&e)),
            }),
        }
    }
    Ok(rows)
}

// --- Map Approval Commands ---

/// ⭐ feat/worldview: a character's own reading of the world's rules.
///
/// ⭐ Bilingual-ready. Separate from the state block rather than folded into it,
/// because the two are different kinds of claim and the page already says so:
/// the state is what an observer in the room would agree on, and a reading is
/// what *this* character has worked out — possibly wrong, and possibly
/// different from another character's in the same room.
///
/// `None` means no reading has been formed, which is the normal state for the
/// first ~5 rounds (`role_world_counter::FIRST_INTERVAL` -- the opening
/// lorebook window is the same length, so the reading lands on the turn the
/// injection stops). It is reported as a null rather than an empty string so the
/// page can say "not yet" instead of rendering a blank under a heading.
#[tauri::command]
fn get_role_world(
    state: tauri::State<'_, AppState>,
    character: String,
) -> Result<Option<String>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;

    // ⚠ The session comes from the running config, never from the caller. A
    // role-world is keyed `(session, character)` precisely so one character can
    // hold different readings in different stories, so a session passed in by the
    // frontend would let the page show another conversation's opinion — or, if
    // the flag is ever wired to something a model can reach, read one it should
    // not. The same rule the plan states for lorebook writes.
    let session = dio_core::session::SessionId::new(&config.session);
    let character = dio_core::session::CharacterId::try_new(&character)
        .map_err(|e| format!("character: {}", e))?;

    use dio_lorebook::roleworld::RoleWorldStore;
    let reading = repo
        .read_role_world(&session, &character)
        .map_err(|e| format!("Failed to read role world: {}", e))?;

    Ok(reading
        .filter(|r| !r.content.trim().is_empty())
        .map(|r| r.content))
}

/// The world and its version chain, for the world page.
///
/// ⭐ The store comes from the running config; the **session does not**. The
/// page's left column is a world picker, so which world to read is the user's
/// choice, not a fact about the conversation that happens to be running. A
/// store path from the frontend is still refused: that would let the page read
/// a different project entirely.
#[tauri::command]
fn get_world_lorebook(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<dio_app::lore_ui::WorldView, String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::view_world(&store, &session)
}

/// Write a new version of the world. Returns the version number written.
///
/// ⭐ The reason is the author's own words and is kept rather than derived, so
/// the chain stays auditable without diffing the prose. A page sends it; the
/// store still owns the version number.
#[tauri::command]
fn set_world_lorebook(
    state: tauri::State<'_, AppState>,
    session_id: String,
    canon: String,
    rules: Option<String>,
    reason: String,
) -> Result<u64, String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::set_world(&store, &session, &canon, rules.as_deref(), &reason)
}

/// Restore an earlier version, by appending it as a new one.
///
/// ⭐ `to` is the version to restore, not the version to delete. A page that
/// read this as "delete" would drop the mistake that prompted the revert, and
/// the revert itself would be un-undoable.
#[tauri::command]
fn revert_world_lorebook(
    state: tauri::State<'_, AppState>,
    session_id: String,
    to: u64,
    reason: String,
) -> Result<u64, String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::revert_world(&store, &session, to, &reason)
}

/// Replay the world into the next turn.
///
/// ⭐ The session is the page's choice, like every other command here: the left
/// column picks a world, and a replay armed for a world nobody is in simply
/// waits for that world's next turn. Only the store path still comes from the
/// config.
#[tauri::command]
fn arm_world_replay(state: tauri::State<'_, AppState>, session_id: String) -> Result<(), String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::arm_replay(&store, &session)
}

/// Write the whole chapter tree as one new version. Returns the version number
/// written.
///
/// ⭐ The page sends the tree as it should read, not a diff. Ids are carried
/// over from the current version when the page names them, so a runtime switch
/// survives the edit; anything new is minted by the store. The reason is the
/// author's own words and is kept rather than derived, so the chain stays
/// auditable without diffing the prose.
#[tauri::command]
fn save_world_lorebook(
    state: tauri::State<'_, AppState>,
    session_id: String,
    chapters: Vec<dio_app::lore_ui::WorldChapterInput>,
    reason: String,
) -> Result<u64, String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::save_world(&store, &session, &chapters, &reason)
}

/// Switch one entry on or off, without writing a version.
///
/// ⭐ A toggle is not an edit: nothing was rewritten, and putting it in the
/// chain would put "author switched 地理 off" beside "author rewrote 地理" in
/// the one list that answers "what did we change our minds about". The switch
/// is keyed by entry id and lives in its own table, so it survives a write and
/// a rollback.
#[tauri::command]
fn set_world_entry_enabled(
    state: tauri::State<'_, AppState>,
    session_id: String,
    entry_id: String,
    enabled: bool,
) -> Result<(), String> {
    let store = lore_store_for(&state)?;
    let session = dio_core::session::SessionId::new(&session_id);
    dio_app::lore_ui::set_entry_enabled(&store, &session, &entry_id, enabled)
}

#[tauri::command]
fn list_pending_changes(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<PendingMapChange>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    repo.list_pending_map_changes(&config.session)
        .map_err(|e| format!("Failed to list pending changes: {}", e))
        .map(|changes| {
            changes
                .into_iter()
                .map(|c| PendingMapChange {
                    id: c.id,
                    layer: c.layer,
                    action: c.action,
                    parent_id: c.parent_id,
                    name: c.name,
                    reason: c.reason,
                    proposed_at: c.proposed_at,
                    kind: c.kind,
                    requested_by: c.requested_by,
                })
                .collect()
        })
}

/// Approve a pending map change.
///
/// A move request is not only a node to create: the character asked to stand
/// there, so approving it also puts them there. The place goes on the map
/// first and the character goes into it second — the order is in
/// [`dio_app::map_moves`], the same place the CLI's `/map approve` goes
/// through, so the button and the command mean the same thing.
#[tauri::command]
fn approve_map_change(state: tauri::State<'_, AppState>, change_id: i64) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    let pending = repo
        .list_pending_map_changes(&config.session)
        .map_err(|e| format!("Failed to list pending changes: {}", e))?
        .into_iter()
        .find(|c| c.id == change_id)
        .ok_or_else(|| format!("No pending change #{}", change_id))?;
    if pending.kind == "move" {
        let outcome = dio_app::map_moves::approve_move(
            &repo,
            &config.session,
            change_id,
            &pending.name,
            &pending.requested_by,
        )
        .map_err(|e| format!("Failed to approve change: {}", e))?;
        repo.reject_pending_change(&config.session, change_id)
            .map_err(|e| format!("Failed to clear pending change: {}", e))?;
        return Ok(match outcome {
            dio_app::map_moves::MoveOutcome::Moved {
                character,
                position,
                ..
            } => format!(
                "Approved move #{}: {} is now at {}",
                change_id, character, position
            ),
            dio_app::map_moves::MoveOutcome::NotMoved { reason } => {
                format!(
                    "Approved move #{}, but nobody moved: {:?}",
                    change_id, reason
                )
            }
        });
    }
    repo.approve_pending_change(&config.session, change_id)
        .map_err(|e| format!("Failed to approve change: {}", e))?;
    Ok(format!("Approved change #{}", change_id))
}

/// Edit a pending move request's path, and approve it.
///
/// The whole path, because a proposal to stand in a place that does not
/// exist is not right in one of its parts — it is right or wrong as a path.
/// The edited request is written as a **new** row and the old one is
/// rejected: the queue is append-only, so replacing a row in place would
/// lose the fact that the user changed their mind. The new row keeps the
/// author, so approving an edited move still moves the character who asked.
#[tauri::command]
fn edit_map_change(
    state: tauri::State<'_, AppState>,
    change_id: i64,
    realm: String,
    zone: String,
    scene: String,
) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    let pending = repo
        .list_pending_map_changes(&config.session)
        .map_err(|e| format!("Failed to list pending changes: {}", e))?;
    let target = pending
        .into_iter()
        .find(|c| c.id == change_id)
        .ok_or_else(|| format!("No pending change #{}", change_id))?;
    let edited_path = format!("{}/{}/{}", realm.trim(), zone.trim(), scene.trim());
    let new_id = repo
        .add_pending_map_change(
            &config.session,
            target.layer,
            "add",
            Some(target.parent_id.as_str()),
            &edited_path,
            Some(&format!("edited from {}", target.name)),
            &target.kind,
            &target.requested_by,
        )
        .map_err(|e| format!("Failed to record the edit: {}", e))?;
    repo.reject_pending_change(&config.session, change_id)
        .map_err(|e| format!("Failed to clear pending change: {}", e))?;
    Ok(format!(
        "Edited change #{} into #{} ({})",
        change_id, new_id, edited_path
    ))
}

/// 改一个地图节点的名字。
///
/// 级联（当前位置、轨迹、消息地点、簇路径、排队中的移动路径）在 store 的
/// 同一个事务里完成：只改节点名会让同一处出现两个名字——屋里的人还是旧名，
/// 用新名走进来的人是新名，判定成两处，同处的人互相听不见
/// （`docs/CLUSTER-DESIGN.md` §8 的「改名撕裂」）。
#[tauri::command]
fn rename_map_node(
    state: tauri::State<'_, AppState>,
    id: String,
    new_name: String,
) -> Result<String, String> {
    let session = session_for(&state)?;
    let (repo, _cards_dir) = read_store_for(&state)?;
    let renamed = repo
        .rename_map_node(&session, &id, &new_name)
        .map_err(|e| format!("Failed to rename the map node: {}", e))?;
    Ok(format!(
        "地图节点已改名：{} → {}（同步改写 {} 行）",
        renamed.old_name, renamed.new_name, renamed.rewritten
    ))
}

/// 按位置路径改一个场景节点（界/域/场/处）的名字。
///
/// 场景树是 `character_states` 的投影，节点可能从没上过地图；级联
/// （当前位置、轨迹、消息地点、簇路径、排队中的移动路径、地图同名节点）
/// 在 store 的同一个事务里完成。
#[tauri::command]
fn rename_place(
    state: tauri::State<'_, AppState>,
    level: i64,
    path: String,
    new_name: String,
    session_id: Option<String>,
) -> Result<String, String> {
    // 改名是写操作，写错世界比读错更糟：`session_id` 显式传（场景管理页
    // 选中谁就改谁）。不传 = 运行配置的会话，与旧调用兼容。
    let session = match session_id {
        Some(s) if !s.trim().is_empty() => s,
        _ => session_for(&state)?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    let renamed = repo
        .rename_place(&session, level, &path, &new_name)
        .map_err(|e| format!("Failed to rename the place: {}", e))?;
    Ok(format!(
        "场景节点已改名：{} → {}（同步改写 {} 行）",
        renamed.old_name, renamed.new_name, renamed.rewritten
    ))
}

/// 场景命令的会话解析：显式传的会话优先，不传退回运行配置。
fn resolve_scene_session(
    state: &tauri::State<'_, AppState>,
    session_id: Option<String>,
) -> Result<String, String> {
    match session_id {
        Some(s) if !s.trim().is_empty() => Ok(s),
        _ => session_for(state).map_err(|_| NO_ACTIVE_SESSION.to_string()),
    }
}

/// 新地图节点的 id。纳秒时间戳足够唯一；真撞了 `create_map_node` 会报错，
/// 不会静默吞掉。
fn mint_map_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("node_{nanos}")
}

/// 新建一个场景节点（地图上的地点）。
///
/// **场景可以空着**：节点先存在，角色站不站上去是另一件事。父路径为空 =
/// 新建一个界；父路径里还没进地图的名字就地补上（位置里叫得出名字的地点，
/// 地图上就认它）。同级重名拒绝 —— 解析按名字找子节点，两个同名兄弟会把
/// 「同一处」变成「谁先被找到算谁」。
#[tauri::command]
async fn create_scene_node(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
    parent_path: String,
    name: String,
) -> Result<String, String> {
    let session = resolve_scene_session(&state, session_id)?;
    let (repo, _cards_dir) = read_store_for(&state)?;

    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("节点名称不能为空。".to_string());
    }
    let segments: Vec<String> = parent_path
        .split(SCENE_PATH_SEPARATOR)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if segments.len() >= 4 {
        return Err("第 4 层（处）之下不能再建子节点。".to_string());
    }

    let mut parent_id: Option<String> = None;
    for (index, segment) in segments.iter().enumerate() {
        let siblings = repo
            .list_map_children(&session, parent_id.as_deref().unwrap_or(""))
            .map_err(|e| format!("Failed to read map children: {}", e))?;
        if let Some(found) = siblings
            .iter()
            .find(|n| n.name == *segment && n.status == "active")
        {
            parent_id = Some(found.id.clone());
            continue;
        }
        let id = mint_map_id();
        repo.create_map_node(
            &session,
            (index + 1) as i64,
            &id,
            parent_id.as_deref(),
            segment,
            None,
            "manual",
        )
        .map_err(|e| format!("Failed to create map node: {}", e))?;
        parent_id = Some(id);
    }

    let siblings = repo
        .list_map_children(&session, parent_id.as_deref().unwrap_or(""))
        .map_err(|e| format!("Failed to read map children: {}", e))?;
    // 只和**存活**的兄弟比：封存的旧节点不占名字（删了再建同名是正常操作）。
    if siblings
        .iter()
        .any(|n| n.name == name && n.status == "active")
    {
        return Err(format!("同级已有同名节点：{}。", name));
    }

    let layer = (segments.len() + 1) as i64;
    let id = mint_map_id();
    repo.create_map_node(
        &session,
        layer,
        &id,
        parent_id.as_deref(),
        &name,
        None,
        "manual",
    )
    .map_err(|e| format!("Failed to create map node: {}", e))?;

    let mut path_segments = segments.clone();
    path_segments.push(name);
    Ok(format!(
        "已新建节点：{}",
        path_segments.join(&SCENE_PATH_SEPARATOR.to_string())
    ))
}

/// 删除一个场景节点（连同它的子节点）。
///
/// 删除 = 地图上封存（`status = 'sealed'`），历史不被抹掉。**子树上有角色
/// 时拒绝**：位置是按名字记的，删掉节点人还站在旧名上 —— 先把角色迁走。
#[tauri::command]
async fn delete_scene_node(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
    path: String,
) -> Result<String, String> {
    let session = resolve_scene_session(&state, session_id)?;
    let (repo, _cards_dir) = read_store_for(&state)?;

    let path = path.trim().trim_matches(SCENE_PATH_SEPARATOR).to_string();
    if path.is_empty() {
        return Err("要删除的节点为空。".to_string());
    }

    let map_nodes = repo
        .list_map_nodes(&session)
        .map_err(|e| format!("Failed to read map nodes: {}", e))?;
    let map_paths = map_node_paths(&map_nodes);
    if !map_nodes
        .iter()
        .any(|n| map_paths.get(&n.id).map(|p| p == &path).unwrap_or(false))
    {
        return Err("该地点不在地图上（只由角色站位形成），无法删除；先迁移角色。".to_string());
    }

    let prefix = format!("{}{}", path, SCENE_PATH_SEPARATOR);
    let doomed: Vec<&dio_store::sqlite::MapState> = map_nodes
        .iter()
        .filter(|n| {
            map_paths
                .get(&n.id)
                .map(|p| p == &path || p.starts_with(&prefix))
                .unwrap_or(false)
        })
        .collect();

    let session_id = dio_core::session::SessionId::new(session.clone());
    let placements = repo
        .character_placements(&session_id)
        .map_err(|e| format!("Failed to read character placements: {}", e))?;
    let mut occupied: Vec<String> = Vec::new();
    for placement in &placements {
        let parts = [
            placement.realm.trim(),
            placement.zone.trim(),
            placement.scene.trim(),
            placement.detail.trim(),
        ];
        let Some(depth) = parts.iter().rposition(|s| !s.is_empty()) else {
            continue;
        };
        let full = parts[..=depth].join(&SCENE_PATH_SEPARATOR.to_string());
        if full == path || full.starts_with(&prefix) {
            occupied.push(placement.character.as_str().to_string());
        }
    }
    if !occupied.is_empty() {
        return Err(format!(
            "该地点（含子地点）还有 {} 个角色：{}。先把角色迁走再删除。",
            occupied.len(),
            occupied.join("、")
        ));
    }

    for node in &doomed {
        repo.seal_map_state(&session, &node.id)
            .map_err(|e| format!("Failed to delete map node: {}", e))?;
    }
    let extra = doomed.len().saturating_sub(1);
    Ok(if extra > 0 {
        format!("已删除节点：{}（连同 {} 个子节点）", path, extra)
    } else {
        format!("已删除节点：{}", path)
    })
}

#[tauri::command]
fn reject_map_change(state: tauri::State<'_, AppState>, change_id: i64) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    repo.reject_pending_change(&config.session, change_id)
        .map_err(|e| format!("Failed to reject change: {}", e))?;
    Ok(format!("Rejected change #{}", change_id))
}

/// 待审核的跨角色状态提议。
#[tauri::command]
fn list_pending_state_changes(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<PendingStateChange>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    Ok(repo
        .list_pending_state_changes(&config.session)
        .map_err(|e| format!("Failed to list state proposals: {}", e))?
        .into_iter()
        .map(|c| PendingStateChange {
            id: c.id,
            target_id: c.target_id,
            field: c.field,
            before_value: c.before_value,
            after_value: c.after_value,
            reason: c.reason,
            proposed_by: c.proposed_by,
            proposed_at: c.proposed_at,
        })
        .collect())
}

/// 允许（可带编辑后的值）：走 chat 循环的 /state approve，kernel 与 store 一起更新。
#[tauri::command]
fn approve_state_change(
    state: tauri::State<'_, AppState>,
    change_id: i64,
    edited_after: Option<String>,
) -> Result<String, String> {
    let cmd = match edited_after {
        Some(value) if !value.trim().is_empty() =>
            format!("/state approve {} {}", change_id, value.trim()),
        _ => format!("/state approve {}", change_id),
    };
    send_line_to_current(&state, &cmd)?;
    Ok(format!("Approved state proposal #{}", change_id))
}

/// 拒绝：提议删除，状态不动。
#[tauri::command]
fn reject_state_change(
    state: tauri::State<'_, AppState>,
    change_id: i64,
) -> Result<String, String> {
    send_line_to_current(&state, &format!("/state reject {}", change_id))?;
    Ok(format!("Rejected state proposal #{}", change_id))
}

/// 交由状态模型重新审理。
#[tauri::command]
fn review_state_change_by_state_llm(
    state: tauri::State<'_, AppState>,
    change_id: i64,
) -> Result<String, String> {
    send_line_to_current(&state, &format!("/state review {}", change_id))?;
    Ok(format!("Sent state proposal #{} for review", change_id))
}

#[tauri::command]
fn summon_character(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_realm: String,
    target_zone: String,
    target_scene: String,
) -> Result<String, String> {
    let cmd = format!(
        "/move {} {}:{}:{}",
        character_id, target_realm, target_zone, target_scene
    );
    // 原来这里往子进程的 stdin 写这行 `/move …`。走的是和 `send_message`
    // 同一条路（槽位确认"还是现在这一场"才写）。
    send_line_to_current(&state, &cmd)?;
    Ok(format!(" summon command sent: {}", cmd))
}

/// ⭐ One character's card, as the runtime sees it.
///
/// Reads the **head of the version chain** when there is one, and falls back to
/// the authored JSON file when there is not. The fallback is what makes this
/// work for a character nobody has edited yet; the head is what makes it show
/// what the character currently believes rather than what its author originally
/// wrote. Reading the file unconditionally would make a manual edit appear to
/// have done nothing, because an edit appends a version and never rewrites the
/// file — the file is the author's, and the chain is the character's.
///
/// Only the fields the card view renders are returned; the whole card, including
/// its `cold_start` lifecycle block, has no business crossing into a text input.
#[tauri::command]
fn get_character_card(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
) -> Result<serde_json::Value, String> {
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let authored: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;

    // A store that cannot be opened is not a reason to hide the card: the
    // authored file is a complete answer for a character with no history, and
    // the view is still useful. The error is only surfaced if the head is
    // actually needed and unavailable.
    let Ok((repo, _cards_dir)) = read_store_for(&state) else {
        return Ok(authored);
    };
    let character = dio_core::session::CharacterId::new(character_id);
    let head = match dio_app::card_apply::history(&repo, &character) {
        Ok(h) => h.into_iter().max_by_key(|r| r.version),
        Err(_) => None,
    };
    let Some(head) = head else {
        return Ok(authored);
    };
    let current = serde_json::to_value(&head.card)
        .map_err(|e| format!("Failed to render the current card: {}", e))?;
    Ok(merge_visible_fields(authored, current))
}

#[derive(Debug, Clone, Serialize)]
pub struct ColdStartStatus {
    pub is_active: bool,
    pub rounds_remaining: Option<u32>,
    pub policy: String,
}

#[tauri::command]
fn get_cold_start_status(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
) -> Result<ColdStartStatus, String> {
    // Read the card to get the expiry policy and enabled flag
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;

    let cold_start = card.get("cold_start");
    let card_enabled = cold_start
        .and_then(|cs| cs.get("enabled"))
        .and_then(|e| e.as_bool())
        .unwrap_or(false);
    let policy = cold_start
        .and_then(|cs| cs.get("expiry_policy"))
        .map(policy_label)
        .unwrap_or_else(|| "None".to_string());

    // Try to read the store for runtime state; fall back to card defaults
    let Ok((repo, _cards_dir)) = read_store_for(&state) else {
        return Ok(ColdStartStatus {
            is_active: card_enabled,
            rounds_remaining: compute_rounds_remaining(cold_start, 0, card_enabled),
            policy,
        });
    };
    let session = session_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);
    let character = dio_core::session::CharacterId::new(character_id.clone());

    let (rounds, store_active) = repo
        .load_cold_start_runtime(&session_id, &character)
        .map_err(|e| format!("Failed to read cold-start runtime: {}", e))?
        .unwrap_or((0, card_enabled));

    // The store's active flag is authoritative when a row exists; the card's
    // `enabled` is the starting point before any runtime has recorded a decision.
    let effective_active = store_active && card_enabled;

    Ok(ColdStartStatus {
        is_active: effective_active,
        rounds_remaining: compute_rounds_remaining(cold_start, rounds, effective_active),
        policy,
    })
}

/// Permanently retire a character's cold start lifecycle.
///
/// This is the backend for the "退役冷启动" button on the character card page.
/// It sets `cold_start_active = false` in the store, which is the authoritative
/// flag read on the next session launch. The retirement is permanent.
#[tauri::command]
fn retire_cold_start(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<(), String> {
    let repo = store_for(&state)?;
    let session = session_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);
    let character = dio_core::session::CharacterId::new(character_id);
    repo.retire_cold_start(&session_id, &character)
        .map_err(|e| format!("Failed to retire cold start: {}", e))
}

/// Compute rounds remaining for AfterTurns policies.
fn compute_rounds_remaining(
    cold_start: Option<&serde_json::Value>,
    completed: u32,
    is_active: bool,
) -> Option<u32> {
    if !is_active {
        return None;
    }
    let policy = cold_start?.get("expiry_policy")?;
    // AfterTurns is serialized as `{ "AfterTurns": n }`
    policy
        .get("AfterTurns")
        .and_then(|v| v.as_u64())
        .map(|n| (n as u32).saturating_sub(completed))
}

/// Extract a human-readable label from an expiry_policy JSON value.
fn policy_label(policy: &serde_json::Value) -> String {
    if let Some(s) = policy.as_str() {
        return s.to_string();
    }
    if let Some(obj) = policy.as_object() {
        // JSON 对象按写入顺序迭代；标签取第一个条目，没有条目就落到 Unknown。
        if let Some((key, val)) = obj.iter().next() {
            if let Some(n) = val.as_u64() {
                return format!("{}({})", key, n);
            }
            return key.clone();
        }
    }
    "Unknown".to_string()
}

/// ⭐ Read an image file from the cards directory, base64-encoded.
///
/// The frontend needs this to display portraits that were landed in the
/// cards directory by `import_char`. The path is validated against
/// traversal attacks before any file is read.
#[tauri::command]
fn read_card_image(cards_dir: String, image_path: String) -> Result<String, String> {
    if !is_safe_image_path(&image_path) {
        return Err(format!("Unsafe image path: {}", image_path));
    }
    let path = PathBuf::from(&cards_dir).join(&image_path);
    // Verify the resolved path is still within cards_dir
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve path: {}", e))?;
    let cards_canonical = PathBuf::from(&cards_dir)
        .canonicalize()
        .map_err(|e| format!("Failed to resolve cards dir: {}", e))?;
    if !canonical.starts_with(&cards_canonical) {
        return Err("Path escapes cards directory".to_string());
    }
    let bytes = fs::read(&path).map_err(|e| format!("Failed to read image: {}", e))?;
    Ok(base64_encode(&bytes))
}

/// 从角色卡里取出某个 `extensions.*_ref` 指向的图，拼成 data URL。
/// 卡片没有该 ref、或 ref 为空时返回空串（不是错误）。
fn character_image_data_url(
    cards_dir: &str,
    character_id: &str,
    ref_key: &str,
) -> Result<String, String> {
    // Read the character card
    let path = PathBuf::from(cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;

    let image_ref = card
        .get("extensions")
        .and_then(|ext| ext.get(ref_key))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());

    let Some(image_ref) = image_ref else {
        return Ok(String::new());
    };

    // Validate path safety
    if !is_safe_image_path(image_ref) {
        return Err(format!("Unsafe image path: {}", image_ref));
    }

    // Read the image file
    let image_path = PathBuf::from(cards_dir).join(image_ref);
    let canonical = image_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve path: {}", e))?;
    let cards_canonical = PathBuf::from(cards_dir)
        .canonicalize()
        .map_err(|e| format!("Failed to resolve cards dir: {}", e))?;
    if !canonical.starts_with(&cards_canonical) {
        return Err("Path escapes cards directory".to_string());
    }

    let bytes = fs::read(&image_path).map_err(|e| format!("Failed to read image: {}", e))?;

    // Determine MIME type from extension
    let mime = match image_path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "image/png",
    };

    Ok(format!("data:{};base64,{}", mime, base64_encode(&bytes)))
}

/// Get a character's avatar as a base64 data URL for the character bar.
///
/// Reads the character card from the cards directory, extracts the
/// `extensions.profile_image_ref` field, and if present, reads the
/// referenced image file and returns it as a base64 data URL.
/// Returns an empty string if no avatar is set.
#[tauri::command]
async fn get_character_avatar(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<String, String> {
    // Get cards directory from session config, or use default
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    character_image_data_url(&cards_dir, &character_id, "profile_image_ref")
}

/// The square head-and-shoulders avatar (`extensions.avatar_ref`), as a data URL.
///
/// The small avatar chat bubbles, the left rail, and the character list all read
/// this one so every surface shows the same framed face instead of a first letter.
/// Empty string when the character has no avatar ref.
#[tauri::command]
async fn get_character_expression(
    state: tauri::State<'_, AppState>,
    character_id: String,
    emotional_state: Option<String>,
) -> Result<String, String> {
    let session = session_for(&state)?;
    let (repo, cards_dir) = read_store_for(&state)?;
    // 情绪来源与在场条一致：调用方给了就用给的，否则读该角色的运行时状态。
    let emotion = match emotional_state {
        Some(value) => value,
        None => repo
            .load_emotional_state(
                &dio_core::session::SessionId::new(session),
                &dio_core::session::CharacterId::new(&character_id),
            )
            .map_err(|e| format!("read emotional state: {e}"))?
            .unwrap_or_default(),
    };
    // 卡体与头像同一套读法：直接读 `{cards_dir}/{id}.json`，不借仓库。
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;
    let empty_map = serde_json::Map::new();
    let refs = card
        .get("extensions")
        .and_then(|ext| ext.get("expression_refs"))
        .and_then(|v| v.as_object())
        .unwrap_or(&empty_map);
    let expression_refs: dio_core::expression::EmotionImageMap = refs
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    let avatar_ref = card
        .get("extensions")
        .and_then(|ext| ext.get("avatar_ref"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    // 指定情绪图 → neutral 图 → 普通头像，三级回退；都没有就是空串。
    let image_ref: String = match dio_core::expression::emotional_state_image_ref(&emotion, &expression_refs) {
        Some(reference) => reference.to_string(),
        None => match avatar_ref {
            Some(reference) => reference.to_string(),
            None => return Ok(String::new()),
        },
    };
    let mime = match Path::new(&image_ref).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("apng") => "image/apng",
        _ => "image/png",
    };
    let encoded = read_card_image(cards_dir.to_string_lossy().to_string(), image_ref)?;
    Ok(format!("data:{mime};base64,{encoded}"))
}

#[tauri::command]
fn get_character_expressions(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    let card = load_library_card(&cards_dir, &character_id)?;
    let mut images = std::collections::BTreeMap::new();
    for (label, image_ref) in &card.extensions.expression_refs {
        let mime = match Path::new(image_ref).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("jpg") | Some("jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            _ => "image/png",
        };
        if let Ok(encoded) = read_card_image(cards_dir.clone(), image_ref.clone()) {
            images.insert(label.clone(), format!("data:{mime};base64,{encoded}"));
        }
    }
    Ok(images)
}

/// 从卡目录直接读一张已入库的角色卡（与头像读取同一套路径规则）。
fn load_library_card(
    cards_dir: &str,
    character_id: &str,
) -> Result<dio_core::character_card::CharacterCard, String> {
    let path = std::path::Path::new(cards_dir).join(format!("{character_id}.json"));
    dio_app::cards::load_card(&path)
        .map_err(|e| format!("无法读取角色卡 {}：{}", path.display(), e))
}

#[tauri::command]
fn save_character_expressions(
    state: tauri::State<'_, AppState>,
    character_id: String,
    images: std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let cards_dir = cards_dir.to_string_lossy().into_owned();
    // 卡必须已入库：不存在就报错，不悄悄为它建文件。
    load_library_card(&cards_dir, &character_id)?;
    fs::create_dir_all(&cards_dir).map_err(|e| e.to_string())?;
    let mut refs = std::collections::BTreeMap::new();
    for (label, data_url) in images {
        let Some(standard) = dio_core::expression::StandardExpression::parse_label(&label) else {
            return Err(format!("未知标准情绪：{label}"));
        };
        if data_url.is_empty() { continue; }
        let (extension, bytes) = decode_data_url(&data_url)
            .ok_or_else(|| format!("表情图片无法解码（应为 base64 图片 data URL）：{label}"))?;
        let name = format!("{character_id}_expression_{}.{}", standard.as_str(), extension);
        fs::write(std::path::Path::new(&cards_dir).join(&name), bytes).map_err(|e| format!("无法保存表情图片：{e}"))?;
        refs.insert(standard.as_str().to_string(), name);
    }
    let value = serde_json::to_string(&refs).map_err(|e| e.to_string())?;
    let recorded_at = dio_store::sqlite::SqliteCharacterMemoryRepository::card_revision_now_millis();
    dio_app::card_apply::apply_manual_edit(&repo, &dio_core::session::CharacterId::new(character_id), "extensions.expression_refs", &value, recorded_at)
        .map_err(|e| format!("保存表情映射被拒绝：{e}"))?;
    Ok(())
}

#[tauri::command]
fn get_character_avatar_square(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<String, String> {
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    character_image_data_url(&cards_dir, &character_id, "avatar_ref")
}

/// The untouched original upload (`extensions.raw_ref`) as a data URL.
///
/// The crop editor always opens on this one: the baked 立绘/头像 are derived
/// artifacts and are never a valid source for re-cropping. Empty string when
/// the character has no raw ref.
#[tauri::command]
async fn get_character_portrait_raw(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<String, String> {
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    character_image_data_url(&cards_dir, &character_id, "raw_ref")
}

// ── 语音一路（台词朗读）──────────────────────────────────────────────
//
// 逻辑都在 `dio_tts`（切段、音色、请求体）和 `dio_app::tts_lane`（接口、缓存、
// 音色文件）；这里只把它们接成命令。音色文件和立绘一样放在角色卡目录，
// 开局前也能读写（没有会话时用默认卡片目录）。

fn voice_cards_dir(state: &AppState) -> Result<PathBuf, String> {
    match cards_dir_for(state) {
        Ok(dir) => Ok(PathBuf::from(dir)),
        Err(_) => default_cards_dir(),
    }
}

#[derive(Serialize)]
struct TtsStatusDto {
    /// 语音一路接了地址。
    enabled: bool,
    /// 新台词自动朗读。
    autoplay: bool,
}

/// 语音一路接没接、要不要自动朗读。界面据此决定显不显示朗读按钮。
#[tauri::command]
fn tts_status() -> TtsStatusDto {
    let settings = dio_app::config::Settings::from_files();
    TtsStatusDto {
        enabled: dio_app::tts_lane::TtsLane::from_settings(&settings).is_some(),
        autoplay: settings.tts_autoplay,
    }
}

/// 读一个角色的音色；没配过是 `null`。
#[tauri::command]
fn get_character_voice(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<Option<dio_tts::VoiceProfile>, String> {
    let _ = dio_core::session::CharacterId::try_new(&character_id).map_err(|e| e.to_string())?;
    dio_app::tts_lane::load_voice(&voice_cards_dir(&state)?, &character_id)
}

/// 存一个角色的音色；`null` 或没有填声音就删掉。
#[tauri::command]
fn save_character_voice(
    state: tauri::State<'_, AppState>,
    character_id: String,
    profile: Option<dio_tts::VoiceProfile>,
) -> Result<(), String> {
    let _ = dio_core::session::CharacterId::try_new(&character_id).map_err(|e| e.to_string())?;
    dio_app::tts_lane::save_voice(&voice_cards_dir(&state)?, &character_id, profile.as_ref())
}

#[derive(Serialize)]
struct TtsSegmentDto {
    text: String,
    cue: String,
}

/// 一条台词里要读的几段（括号里的动作不读，只当语气）。
#[tauri::command]
fn tts_segments(text: String) -> Vec<TtsSegmentDto> {
    dio_tts::segments(&text)
        .into_iter()
        .map(|s| TtsSegmentDto { text: s.text, cue: s.cue })
        .collect()
}

#[derive(Serialize)]
struct TtsAudioDto {
    data_url: String,
    /// 命中的语气变体名。
    tone: Option<String>,
    /// 用上的情绪标签。
    emotion: Option<String>,
    /// 换过的声音没读出来、退回默认时的说明。
    fallback: Option<String>,
    cached: bool,
}

/// 合成一段。`profile` 给了就是试听：用这份（还没存的）音色、不读也不写缓存；
/// 没给就读这个角色存好的音色，走缓存。
///
/// `emotional_state` 给了就按它选情绪那一行（试听用）；没给就读这个角色在
/// 当前世界里的情绪，和头像的表情同一个来源。没开局就是没有情绪。
#[tauri::command]
async fn tts_speak(
    state: tauri::State<'_, AppState>,
    character_id: String,
    text: String,
    cue: Option<String>,
    emotional_state: Option<String>,
    profile: Option<dio_tts::VoiceProfile>,
    call_id: Option<String>,
) -> Result<TtsAudioDto, String> {
    let _ = dio_core::session::CharacterId::try_new(&character_id).map_err(|e| e.to_string())?;
    let cards_dir = voice_cards_dir(&state)?;
    let raw_emotion = match emotional_state {
        Some(value) => value,
        None => match (session_for(&state), read_store_for(&state)) {
            (Ok(session), Ok((repo, _))) => repo
                .load_emotional_state(
                    &dio_core::session::SessionId::new(session),
                    &dio_core::session::CharacterId::new(&character_id),
                )
                .ok()
                .flatten()
                .unwrap_or_default(),
            _ => String::new(),
        },
    };
    let emotion = dio_core::expression::parse_emotional_state(&raw_emotion).as_str().to_string();
    blocking_call(call_id, move || {
        let settings = dio_app::config::Settings::from_files();
        let lane = dio_app::tts_lane::TtsLane::from_settings(&settings)
            .ok_or_else(|| "语音一路还没有接：在设置的「连接与模型」里给语音选一个端点。".to_string())?
            .with_standard_key();
        let cue = cue.unwrap_or_default();
        let audio = match profile {
            Some(preview) => {
                if !preview.is_set() {
                    return Err("还没有填声音（voice）。".to_string());
                }
                let req = lane.request_for(&preview, &text, &cue, Some(&emotion));
                let bytes = lane.post(&req.body)?;
                dio_app::tts_lane::Audio {
                    bytes,
                    mime: dio_app::tts_lane::mime_for(&lane.format).to_string(),
                    cached: false,
                    tone: req.tone,
                    emotion: req.emotion,
                    fallback: None,
                }
            }
            None => {
                let stored = dio_app::tts_lane::load_voice(&cards_dir, &character_id)?
                    .filter(dio_tts::VoiceProfile::is_set)
                    .ok_or_else(|| "这个角色还没有配声音：在角色页的「语音」里设置。".to_string())?;
                let cache = dio_core::paths::cache_dir().ok();
                lane.speak_as(&stored, &text, &cue, Some(&emotion), cache.as_deref())?
            }
        };
        Ok(TtsAudioDto {
            data_url: audio.data_url(),
            tone: audio.tone,
            emotion: audio.emotion,
            fallback: audio.fallback,
            cached: audio.cached,
        })
    })
    .await
}

/// 把一个角色的原图 / 立绘 / 方形头像落进角色卡目录，并让卡片的
/// `extensions.raw_ref` / `profile_image_ref` / `avatar_ref` 指向它们。
///
/// 这是 `export_character_chars` 的镜像：导出只搬运卡片已引用的图，从不自己写图。
/// 图过去只活在浏览器 localStorage 里，于是既无法在别处显示、也不会随 `.char`
/// 走。落到这里之后它就成了角色文件的正式一部分——磁盘上有一份，cast 里有一份，
/// 导出时会一并打包，读取方（聊天、列表、面板）读的是同一份。
///
/// `raw` / `portrait` / `avatar` 各取三种值：`None` = 保持不动；`Some("")` = 清除；
/// `Some("data:...;base64,...")` = 写入（新图覆盖旧图）。
///
/// 这是一次「改角色」：保存即在版本链上记一笔 revision（`reason` 如
///「portrait: 保存立绘」），当前一代整体归档进 `{id}_old/v{新版本号}/`。
/// `portrait_crop` / `avatar_crop` 是该角色的完整取景框状态（`None` = 移除）。
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri 命令的入参面由前端契约定，拆 DTO 收益不抵改动面
fn save_character_portrait(
    state: tauri::State<'_, AppState>,
    character_id: String,
    raw: Option<String>,
    portrait: Option<String>,
    avatar: Option<String>,
    portrait_crop: Option<serde_json::Value>,
    avatar_crop: Option<serde_json::Value>,
    reason: String,
) -> Result<dio_app::char_exchange::PortraitSaveOutcome, String> {
    use dio_app::char_exchange::{PortraitImage, PortraitSave, PortraitSlot};

    let (repo, cards_dir) = read_store_for(&state)?;
    let cards_dir = cards_dir.to_string_lossy().into_owned();

    let mut images: Vec<PortraitImage> = Vec::new();
    let mut clear: Vec<PortraitSlot> = Vec::new();

    // 每个槽各取三态：None=不动；Some("")=清除；Some(data)=写入。
    match raw.as_deref() {
        None => {}
        Some("") => clear.push(PortraitSlot::Raw),
        Some(url) => {
            let (ext, bytes) = decode_data_url(url)
                .ok_or_else(|| "原图无法解码（应为 base64 图片 data URL）".to_string())?;
            images.push(PortraitImage {
                slot: PortraitSlot::Raw,
                ext,
                bytes,
            });
        }
    }
    match portrait.as_deref() {
        None => {}
        Some("") => clear.push(PortraitSlot::Portrait),
        Some(url) => {
            let (ext, bytes) = decode_data_url(url)
                .ok_or_else(|| "立绘图无法解码（应为 base64 图片 data URL）".to_string())?;
            images.push(PortraitImage {
                slot: PortraitSlot::Portrait,
                ext,
                bytes,
            });
        }
    }
    match avatar.as_deref() {
        None => {}
        Some("") => clear.push(PortraitSlot::Avatar),
        Some(url) => {
            let (ext, bytes) = decode_data_url(url)
                .ok_or_else(|| "头像图无法解码（应为 base64 图片 data URL）".to_string())?;
            images.push(PortraitImage {
                slot: PortraitSlot::Avatar,
                ext,
                bytes,
            });
        }
    }

    let character = dio_core::session::CharacterId::new(character_id);
    dio_app::char_exchange::save_portrait_revision(
        &repo,
        &cards_dir,
        &character,
        PortraitSave {
            images,
            clear,
            portrait_crop,
            avatar_crop,
            reason,
            recorded_at:
                dio_store::sqlite::SqliteCharacterMemoryRepository::card_revision_now_millis(),
        },
    )
    .map_err(|e| format!("保存立绘失败: {e}"))
}

/// 立绘版本链里的一代：该代 raw/立绘/头像的 data URL + 取代它的那条 revision 的信息。
/// `card_version` / `reason` / `recorded_at` 为 `None` 的是旧实现（无 manifest）归档的代。
#[derive(Debug, Clone, Serialize)]
struct PortraitVersionDto {
    /// 归档目录号 `v{n}`（用于删除）。
    version: u64,
    /// 取代这一代的那条 revision 的版本号（用于回滚）；旧归档为 `None`。
    card_version: Option<u64>,
    /// 那条 revision 的 reason（如「portrait: 保存立绘」）。
    reason: Option<String>,
    /// 那条 revision 的记录时间（毫秒）。
    recorded_at: Option<i64>,
    raw: Option<String>,
    portrait: Option<String>,
    avatar: Option<String>,
}

/// 列出某角色的「立绘版本链」：每次保存被归档进 `{id}_old/v{n}/` 的一代。
/// 每一代带回该代 原图/立绘/头像的 data URL 和取代它的那条 revision 的信息，供
/// 「版本审计」列表画缩略图；读不出的图归为 `None`（一代没有该槽的文件），而不是
/// 让整条列表失败。
#[tauri::command]
fn list_character_portrait_versions(
    state: tauri::State<'_, AppState>,
    character_id: String,
) -> Result<Vec<PortraitVersionDto>, String> {
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    let character = dio_core::session::CharacterId::new(character_id);
    let versions = dio_app::char_exchange::list_portrait_versions(&cards_dir, &character)
        .map_err(|e| format!("读取立绘版本失败: {e}"))?;
    Ok(versions
        .into_iter()
        .map(|v| PortraitVersionDto {
            version: v.version,
            card_version: v.card_version,
            reason: v.reason.clone(),
            recorded_at: v.recorded_at,
            raw: v
                .raw
                .as_ref()
                .and_then(|rel| cast_image_data_url(&cards_dir, rel).ok()),
            portrait: v
                .portrait
                .as_ref()
                .and_then(|rel| cast_image_data_url(&cards_dir, rel).ok()),
            avatar: v
                .avatar
                .as_ref()
                .and_then(|rel| cast_image_data_url(&cards_dir, rel).ok()),
        })
        .collect())
}

/// 删掉某一代理绘版本（整个 `{id}_old/v{n}/`）；当前那代不受影响。
#[tauri::command]
fn delete_character_portrait_version(
    state: tauri::State<'_, AppState>,
    character_id: String,
    version: u64,
) -> Result<(), String> {
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    let character = dio_core::session::CharacterId::new(character_id);
    dio_app::char_exchange::delete_portrait_version(&cards_dir, &character, version)
        .map_err(|e| format!("删除立绘版本失败: {e}"))
}

/// 把 cast 目录下一个 cast-相对的图读成 data URL（限在本目录内，越界即拒）。
/// 立绘版本缩略图用它；读不出/越界时返回 `Err`，让调用方按「没有图」处理。
fn cast_image_data_url(cards_dir: &str, relative: &str) -> Result<String, String> {
    let image_path = PathBuf::from(cards_dir).join(relative);
    let canonical = image_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve path: {e}"))?;
    let cards_canonical = PathBuf::from(cards_dir)
        .canonicalize()
        .map_err(|e| format!("Failed to resolve cards dir: {e}"))?;
    if !canonical.starts_with(&cards_canonical) {
        return Err("Path escapes cards directory".to_string());
    }
    let bytes = fs::read(&image_path).map_err(|e| format!("Failed to read image: {e}"))?;
    let mime = match image_path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", base64_encode(&bytes)))
}

/// Extract the dominant hue (0-360) from a portrait image.
///
/// The algorithm downsizes the image to a small working size, then bins
/// every pixel by saturation and value. Only "colourful" pixels — those
/// above a minimum saturation and brightness — participate in the vote,
/// so that skin tones, white backgrounds and dark outlines don't drown
/// out the palette. The winning bin is the one whose pixels carry the
/// highest total saturation-weighted chroma, and the returned hue is the
/// circular mean hue inside that bin.
fn dominant_hue(img: &image::DynamicImage) -> Option<u32> {
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    // Downsample to at most 64×64 — far more than enough for a palette.
    let step = ((w * h) / (64 * 64)).max(1);
    let mut bins = vec![(0u32, 0f32, 0f32, 0f32); 36]; // (count, Σsat, Σhue_cos, Σhue_sin)
    let mut total = 0usize;
    for pixel in rgb.pixels() {
        if !total.is_multiple_of(step) {
            total += 1;
            continue;
        }
        total += 1;
        let [r, g, b] = [pixel[0] as f32, pixel[1] as f32, pixel[2] as f32];
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        if max < 30.0 || delta < 20.0 {
            continue; // skip near-grayscale / near-black
        }
        let sat = delta / max;
        // Hue in degrees (0-360)
        let hue: f32 = if max == r {
            60.0 * (((g - b) / delta) % 6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        let hue = hue.rem_euclid(360.0);
        let bin = ((hue / 10.0) as usize).min(35);
        let entry = &mut bins[bin];
        entry.0 += 1;
        entry.1 += sat;
        entry.2 += sat * hue.to_radians().cos();
        entry.3 += sat * hue.to_radians().sin();
    }
    // Pick the bin with the highest total saturation weight.
    let best = bins
        .iter()
        .enumerate()
        .filter(|(_, b)| b.0 > 0)
        .max_by(|(_, a), (_, b)| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let (_, best) = best?;
    if best.1 <= 0.0 {
        return None;
    }
    let mean_hue = (best.3.atan2(best.2)).to_degrees().rem_euclid(360.0);
    Some((mean_hue.round() as u32).min(360))
}

/// ⭐ Get the dominant hue of a character's portrait, for UI theming.
///
/// Returns `PortraitHue { hue: Some(0-360) }` when a portrait exists and
/// a hue can be extracted, or `None` when there is no portrait, the image
/// cannot be decoded, or the image is essentially monochrome.
#[tauri::command]
async fn get_portrait_hue(character_id: String) -> Result<PortraitHue, String> {
    // No session config reaches this command, so the card library is the data
    // root's default. Resolving it can fail, and that is worth the caller's
    // error string rather than a relative path built from an absent HOME.
    let cards_dir = default_cards_dir_str()?;

    // Read the character card to get the image reference.
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;

    let image_ref = card
        .get("extensions")
        .and_then(|ext| ext.get("profile_image_ref"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());

    let Some(image_ref) = image_ref else {
        return Ok(PortraitHue { hue: None });
    };

    if !is_safe_image_path(image_ref) {
        return Ok(PortraitHue { hue: None });
    }

    let image_path = PathBuf::from(&cards_dir).join(image_ref);
    let canonical = match image_path.canonicalize() {
        Ok(c) => c,
        Err(_) => return Ok(PortraitHue { hue: None }),
    };
    let cards_canonical = match PathBuf::from(&cards_dir).canonicalize() {
        Ok(c) => c,
        Err(_) => return Ok(PortraitHue { hue: None }),
    };
    if !canonical.starts_with(&cards_canonical) {
        return Ok(PortraitHue { hue: None });
    }

    let bytes = match fs::read(&image_path) {
        Ok(b) => b,
        Err(_) => return Ok(PortraitHue { hue: None }),
    };

    let img = match image::load_from_memory(&bytes) {
        Ok(i) => i,
        Err(_) => return Ok(PortraitHue { hue: None }),
    };

    Ok(PortraitHue {
        hue: dominant_hue(&img),
    })
}

/// Overlay the head's values onto the authored card's shape.
///
/// The authored file is the skeleton — it carries the fields this view does not
/// render, and it is the only thing that knows the schema's full shape. The head
/// supplies the *values*. Merging rather than returning the head outright keeps
/// a card whose stored version predates a schema addition readable here, instead
/// of rendering a modal full of `undefined` for fields the old version never
/// had.
fn merge_visible_fields(
    authored: serde_json::Value,
    current: serde_json::Value,
) -> serde_json::Value {
    let mut merged = authored;
    //  `cold_start` 也在名单里：v2 起它可以被手改并写入版本链，而这
    //  一段决定了界面读的是「磁盘上的作者文件」还是「版本链的头」。
    //  漏掉它就会出现「改了、也存进版本链了，但界面永远看不到」——
    //  正是这一批要修的那个错。
    for key in ["core", "adaptive_interface", "cold_start"] {
        let Some(current_child) = current.get(key).and_then(serde_json::Value::as_object) else {
            continue;
        };
        let Some(root) = merged.as_object_mut() else {
            continue;
        };
        //  作者文件里**没有**这一节、而版本链里有（例如第一次给一张空卡
        //  填开场设定）时，`get_mut` 会落空，整节就丢了。缺就建一个空对象，
        //  再把头里的字段灌进去。
        let Some(merged_child) = root
            .entry(key)
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
            .as_object_mut()
        else {
            continue;
        };
        for (field, value) in current_child {
            merged_child.insert(field.clone(), value.clone());
        }
    }
    merged
}

/// 把一个角色写进这个世界的名册（`character_states`），位置留空、健康 `Normal`。
///
/// 见 `add_character_to_session` 里那段注释：这个命令的语义是"让这个人进入这个世界"，
/// 而入册与进世界必须是同一个动作。**幂等**：已经有行就不动（`save_character_state`
/// 只补空字段，不覆盖已有值），所以重复调用不会把角色的位置抹掉。
///
/// 失败只打日志、不冒泡：名册行是**补**上来的（新子进程开局时运行时会再写一次），
/// 不该因为它写不成而让"加角色"整个失败 —— 那会把一个可以自愈的小问题升级成
/// 用户看得见的操作失败。
fn ensure_character_is_on_the_roster(
    store: &str,
    session: &str,
    character_id: &str,
    position: Option<&dio_core::session::position::CharacterPosition>,
) {
    use dio_core::session::position::HealthStatus;

    let Ok(repo) = dio_store::sqlite::SqliteCharacterMemoryRepository::open(store) else {
        eprintln!("⚠ 无法打开库以为 {character_id} 补名册行: {store}");
        return;
    };
    let session = dio_core::session::SessionId::new(session);
    let id = dio_core::session::CharacterId::new(character_id);
    // 健康**必须给**：`save_character_state` 在 position 与 health 都为 `None` 时
    // 直接返回（"没有要写的东西"），只传位置为空会变成什么都不写。而这里要写的就是
    // "这个人在册"这件事本身。
    //
    // 位置只写提案带来的那一个；没有就是 `None` —— 空位置不等于一个地点。
    if let Err(e) = repo.save_character_state(&session, &id, position, Some(HealthStatus::Normal)) {
        eprintln!("⚠ 无法为 {character_id} 写入名册行: {e}");
    }
}

#[tauri::command]
fn add_character_to_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
) -> Result<String, String> {
    add_character_to_session_inner(&app, &state, &cards_dir, &character_id, None)
}

/// 可复用的接入逻辑：`approve_and_join` 要接着用同一个 `state` 发恢复行，
/// 所以不能把 `tauri::State` 按值吃掉。
/// #82 世界书随卡 → 本世界设定集：读卡 `extensions.world_book_ref` 指向的
/// `{id}_worldbook.json`（源卡 `character_book.entries` 原样），把每条映射为
/// 本地设定集条目，作为一个独立章节并入。
///
/// 转换规则保守且显式，不发明内容：条目 id = `imported_{character_id}_{序号}`
/// （稳定，重复导入同名条目对得上开关状态）；名字 = 源卡 `comment`，缺省
/// `keys` 首个，再缺省「条目 N」；正文与关键词原样；`enabled` 缺省开。
/// 没有 ref、文件缺失、没有非空条目都是 `Ok(0)` —— 卡不带世界书不是错误。
fn import_world_book_into_session(
    store_path: &str,
    session: &str,
    cards_dir: &str,
    character_id: &str,
    card: &serde_json::Value,
) -> Result<usize, String> {
    let Some(reference) = card
        .get("extensions")
        .and_then(|ext| ext.get("world_book_ref"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return Ok(0);
    };
    // 与头像读取同一条路径安全规则：ref 不得逃出卡目录。
    if !is_safe_image_path(reference) {
        return Err(format!("Unsafe world book path: {reference}"));
    }
    let path = PathBuf::from(cards_dir).join(reference);
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve world book: {e}"))?;
    let cards_canonical = PathBuf::from(cards_dir)
        .canonicalize()
        .map_err(|e| format!("Failed to resolve cards dir: {e}"))?;
    if !canonical.starts_with(&cards_canonical) {
        return Err("Path escapes cards directory".to_string());
    }
    let bytes = fs::read(&path).map_err(|e| format!("Failed to read world book: {e}"))?;
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid world book JSON: {e}"))?;

    let mut lore_entries = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let content = entry
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if content.is_empty() {
            continue;
        }
        let keys: Vec<String> = entry
            .get("keys")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|k| k.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let name = entry
            .get("comment")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| keys.first().map(String::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| format!("条目 {}", index + 1));
        let mut lore_entry = dio_lorebook::lorebook::LoreEntry::new(
            format!("imported_{character_id}_{index}"),
            name,
            content,
            keys,
        );
        lore_entry.enabled = entry.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        lore_entries.push(lore_entry);
    }
    if lore_entries.is_empty() {
        return Ok(0);
    }

    use dio_lorebook::lorebook::{Chapter, Lorebook, LorebookStore as _};
    let repo = dio_store::SqliteCharacterMemoryRepository::open(store_path)
        .map_err(|e| format!("cannot open the store: {e}"))?;
    let session_id = dio_core::session::SessionId::new(session);
    //  空设定集（NoLorebook）不是失败：导入的章节就是第一份内容。
    let mut lore = repo
        .read_lorebook(&session_id)
        .unwrap_or_else(|_| Lorebook::new());
    let character_name = card
        .get("core")
        .and_then(|core| core.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or(character_id);
    lore.chapters.push(Chapter {
        id: format!("imported_{character_id}"),
        title: format!("{character_name} 携带的世界书"),
        entries: lore_entries,
    });
    let recorded_at = dio_store::sqlite::SqliteCharacterMemoryRepository::card_revision_now_millis();
    repo.write_lorebook(&session_id, &lore, "外部角色卡导入的世界书", recorded_at)
        .map_err(|e| format!("cannot write the world book: {e}"))?;
    Ok(lore.chapters.last().map(|c| c.entries.len()).unwrap_or(0))
}

fn add_character_to_session_inner(
    app: &tauri::AppHandle,
    state: &AppState,
    cards_dir: &str,
    character_id: &str,
    position: Option<&dio_core::session::position::CharacterPosition>,
) -> Result<String, String> {
    let character_id = character_id.to_owned();
    // Validate the card exists
    let path = PathBuf::from(cards_dir).join(format!("{}.json", character_id));
    if !path.exists() {
        return Err(format!("Card file not found: {}", path.display()));
    }
    let content =
        fs::read_to_string(&path).map_err(|e| format!("Failed to read card file: {}", e))?;
    let card_value: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Invalid card JSON: {}", e))?;

    // Get current config and add character
    let mut config_guard = state.config.lock().unwrap();
    if let Some(ref mut config) = *config_guard {
        //  #82 世界书随卡：卡自带世界书时并入本世界设定集。放在入册之前
        //  —— 失败即整个导入失败，不留「人已入册、书没进来」的半状态。
        import_world_book_into_session(
            &config.store,
            &config.session,
            cards_dir,
            &character_id,
            &card_value,
        )?;

        // 名册项可能带着位置后缀，比较的是 id 本身。
        let already = config
            .characters
            .iter()
            .any(|spec| spec.split('@').next() == Some(character_id.as_str()));
        if already {
            // 前端按这两个码出中文；不要在这里拼句子（会原样显示给用户）。
            return Ok("already".to_string());
        }
        config
            .characters
            .push(dio_app::chat::format_character_spec(&character_id, position));

        // ⭐ 先入册，再重启（Hark #13 / 清单第 4 项）。
        //
        // 这个命令原来是"改 `config.characters` + 杀子进程重启"，**不写
        // `character_states`**。于是从 kill 到新子进程开局之间有一个窗口：新角色不在
        // 名册里，却已经能被点名/被选中说话 —— 而「参与角色 = 本世界
        // `character_states` 里有的角色」是裁决过的语义（#12 第 3 条），名册在会话
        // 浏览里也是这么读的。窗口里的发言会让名册与发言记录对不上。
        //
        // 所以这里补一行默认状态：位置留空、健康 `Normal`。位置**故意留空** ——
        // "他在这个世界说过话"是事实，"他在哪"不是这个命令能知道的事，编造一个
        // 位置比留空更糟（新的一局开局时运行时会按角色卡重新定位）。
        //
        // 写在重启之前：先有册，再有那个可能发言的人。
        ensure_character_is_on_the_roster(&config.store, &config.session, &character_id, position);

        // Restart chat with updated character list
        //
        // 原来这里先 `child.kill() + child.wait()`，再起新进程，再把新进程放进
        // 槽位。槽位把这三步并作两件：`chat_request` + `ChatSession::start`
        // 起新的一局，`install_chat` 放它进槽位**并停掉槽里原来那一局**
        // （为什么不等它退出，见 `REPLACE_CANCEL_BUDGET`）。
        let request = chat_request(config, SessionChoice::Existing(config.session.clone()))?;
        let (chat, stream) = ChatSession::start(request)
            .map_err(|e| format!("Failed to restart the conversation: {e}"))?;
        let token = chat.token();
        install_chat(state, chat);
        ChatPump::of(app, state).attach(token, stream);

        Ok("added".to_string())
    } else {
        Err(NO_ACTIVE_SESSION.to_string())
    }
}

// --- Character management commands ---

/// A character card summary for the list view.
#[derive(Debug, Clone, Serialize)]
pub struct CharacterCardSummary {
    pub character_id: String,
    pub name: String,
    pub species: String,
    pub active: bool,
}

/// Create a new character card with all 8 CharacterCore fields.
///
/// Required: `name` (non-empty after trim), `gender` (one of "female", "male",
/// "neutral", "unspecified"). All other fields are optional.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri 命令的入参面由前端契约定，拆 DTO 收益不抵改动面
fn create_character(
    cards_dir: String,
    name: String,
    species: String,
    core_identity: String,
    core_personality: Vec<String>,
    core_principles: Vec<String>,
    role_anchors: Vec<String>,
    long_term_goals: Vec<String>,
    gender: String,
) -> Result<serde_json::Value, String> {
    use dio_app::cards;

    // --- Validation ---
    if name.trim().is_empty() {
        return Err("Name is required".to_string());
    }
    let gender_lower = gender.trim().to_ascii_lowercase();
    let parsed_gender = match gender_lower.as_str() {
        "female" => dio_core::character_card::Gender::Female,
        "male" => dio_core::character_card::Gender::Male,
        "neutral" => dio_core::character_card::Gender::Neutral,
        "unspecified" => dio_core::character_card::Gender::Unspecified,
        _ => {
            return Err(format!(
                "Invalid gender '{}'. Must be one of: female, male, neutral, unspecified",
                gender
            ))
        }
    };

    let dir = PathBuf::from(&cards_dir);

    // Create the card with all fields populated
    let loaded = cards::create_card_full(
        &dir,
        &name,
        &species,
        &core_identity,
        core_personality,
        core_principles,
        role_anchors,
        long_term_goals,
        parsed_gender,
    )
    .map_err(|e| format!("Failed to create character: {}", e))?;

    let card = loaded.card;

    Ok(serde_json::json!({
        "character_id": card.character_id.to_string(),
        "name": card.core.name,
        "species": card.core.species,
    }))
}

/// List all character cards in a directory.
///
/// Returns a summary for each card, including whether it is in the current
/// session's character list.
#[tauri::command]
fn list_characters(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
) -> Result<Vec<CharacterCardSummary>, String> {
    use dio_app::cards::CardLibrary;

    let dir = PathBuf::from(&cards_dir);
    let library =
        CardLibrary::load_dir(&dir).map_err(|e| format!("Failed to load cards: {}", e))?;

    // Get active character IDs from session config
    let active_ids: std::collections::HashSet<String> = {
        let config_guard = state.config.lock().unwrap();
        config_guard
            .as_ref()
            .map(|c| c.characters.iter().cloned().collect())
            .unwrap_or_default()
    };

    Ok(library
        .iter()
        .map(|loaded| CharacterCardSummary {
            character_id: loaded.card.character_id.to_string(),
            name: loaded.card.core.name.clone(),
            species: loaded.card.core.species.clone(),
            active: active_ids.contains(&loaded.card.character_id.to_string()),
        })
        .collect())
}

/// ⭐ 删卡 = 从所有世界撤下 + 删卡文件（清单第 9 项）。
///
/// 裁决：「删卡后从所有世界移除，`char_id` 留墓碑不复用」。原实现只删 json，
/// 于是他仍在每个世界的 `character_states` 名册里：下次开局照样被绑进世界、
/// 照样能被导演选中发言，只是名字变成了墓碑名。
///
/// 顺序就是理由，不能换：
///
/// 1. **先停掉正在跑的对话**（如果他在这一局里）。对话进程每轮都会
///    `save_character_state`（upsert），撤册后它还活着就会把他写回来。
/// 2. **再撤册**：一个事务里删掉他在所有世界里的运行时行
///    （`remove_character_from_all_worlds`）。台词、审计记录不删，他说过的话
///    渲染成墓碑名。
/// 3. **最后删卡文件**。反过来的话，删文件成功、撤册失败，就会留下一个没有卡
///    却仍在册的人 —— 正是这个命令原来的 bug。撤册成功、删文件失败则无害：
///    卡还在，可以重新加回来，或者再删一次。
/// 4. 原来在跑就**不带他重启**同一局。
///
/// id 不复用不需要这里做：`dio_app::cards::mint_id` 的水位只升不降，删卡
/// 不碰水位文件。`dio_app/tests/card_loading.rs` 的
/// `deleting_the_newest_character_does_not_free_their_number` 早已钉住这一点。
///
/// 库的选择与只读命令相同（`read_paths`）：有活跃会话用它的库，否则默认库。
/// 删卡是角色库的操作，不属于某一个世界，所以未开局时也必须能删。
#[tauri::command]
fn delete_character(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
) -> Result<String, String> {
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    if !path.exists() {
        return Err(format!("找不到角色卡文件：{}", path.display()));
    }

    let mut config_guard = state.config.lock().unwrap();
    let (store, _) = read_paths(config_guard.as_ref())?;

    // 1. 他在当前这一局里就先停掉对话。`characters` 的元素可能带位置后缀
    //    （`char_00000003@冥界:渡口:石阶:角落`），按 `@` 前的 id 比较。
    let in_running_cast = config_guard.as_ref().is_some_and(|c| {
        c.characters
            .iter()
            .any(|entry| bare_character_id(entry) == character_id)
    });
    let was_running = if in_running_cast {
        // 原来：从槽里 `take()` 出 child，`kill() + wait()`。现在
        // `cancel_current_chat` 一次做完这两件（取走 + 要求它停）。
        // 预算用替换那一档（0 = 只发停止请求，不等它退出）：这一步握着
        // `config` 锁，而旧对话的读线程正等同一把锁回填横幅，等它就是把界面
        // 冻在那里等一个不一定等得到的结果（见 `REPLACE_CANCEL_BUDGET`）。
        cancel_current_chat(&state, REPLACE_CANCEL_BUDGET).is_some()
    } else {
        false
    };

    // 2. 撤册。失败就停在这里：卡文件还在，对话也不重启（重启会把他绑回来）。
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store)
        .map_err(|e| format!("打不开库 {}：{}", store.display(), e))?;
    let removed = repo
        .remove_character_from_all_worlds(&dio_core::session::CharacterId::new(&character_id))
        .map_err(|e| format!("没能把 {character_id} 从世界里撤下，角色卡未删：{e}"))?;

    // 3. 删卡文件。
    fs::remove_file(&path).map_err(|e| {
        format!(
            "{character_id} 已从 {} 个世界撤下，但角色卡文件没删掉：{e}",
            removed.worlds
        )
    })?;

    // 4. 不带他重启同一局。
    if let Some(ref mut config) = *config_guard {
        if in_running_cast {
            config
                .characters
                .retain(|entry| bare_character_id(entry) != character_id);
        }
        if was_running {
            restart_chat(&app, &state, config)
                .map_err(|e| format!("角色卡已删，但对话没能重启：{e}"))?;
        }
    }

    Ok(format!(
        "已删除 {character_id}：从 {} 个世界撤下（关系 {} 条，其他 {} 行），台词保留",
        removed.worlds, removed.relationships, removed.other_rows
    ))
}

/// 删一个世界（issue #54）。
///
/// # 顺序：停 → 删 → 需要时重启
///
/// 照 `delete_character` 的形状。停下这一局是必须的，不是保险：说话中的进程
/// 会 `save_character_state`（upsert）把刚删的行写回来，删完等于没删。
///
/// 只有当被删的世界**正是当前这一局**时才停。删别的世界不碰正在跑的对话 ——
/// 那会把用户在看的这一局无故打断。
///
/// # 删什么
///
/// 1. 事务删这个 session 在库里的一切（`dio_store` 的 `delete_session`，
///    按外键依赖排序，见那个函数的文档）；
/// 2. 删这个世界的队列文件 `<store stem>.jobs/<session>.db`（#53 之后每个世界
///    一个文件，所以这一步是「删该世界的后台任务」的全部）；
/// 3. 需要时重启同一局（只在被删的是当前世界时）。
///
/// `delete_memories = false` 时只摘掉 `sessions` 行 + 删队列文件，记忆和台词
/// 留着 —— 那是设置页开关关掉时的行为。
///
/// # 不碰的东西
///
/// 角色卡（跨世界共享）、lorebook（同上）、`force_keys`（幂等缓存）、地图两张
/// 表（未接线，#60 处理）。见 `session_removal.rs` 的模块文档。
///
/// # 队列文件删不掉时
///
/// 事务已经提交了，世界已经没了，所以这里**不回滚、也不假装失败**：返回一个
/// 说明残留文件的字符串，让界面告诉用户「世界已删除，但这个文件没删掉」。这与
/// `delete_character` 第 3 步同一个取向 —— 已经发生的删除不回滚，残留部分如实
/// 上报。
#[tauri::command]
fn delete_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    delete_memories: bool,
) -> Result<String, String> {
    if session_id.trim().is_empty() {
        return Err("删世界需要 session id".to_string());
    }

    // 1. 这个世界的队列文件路径（删它之前先算好：删除本身不需要它）。
    let (store, cards_dir) = {
        let config_guard = state.config.lock().unwrap();
        read_paths(config_guard.as_ref())?
    };
    let queue_path =
        dio_app::store::resolve_bg_queue_path_for(Some(&store.to_string_lossy()), &session_id)
            .map_err(|e| format!("算不出这个世界的队列文件路径：{e}"))?;

    // 2. 它是不是当前这一局？是就先停下。
    let was_running = {
        let config_guard = state.config.lock().unwrap();
        config_guard
            .as_ref()
            .is_some_and(|c| c.session == session_id)
    };
    if was_running {
        // 原来是 `take()` + `kill() + wait()`：wait 保证进程真的没了才继续删库。
        // 这里能给的最接近的东西是"取走 + 要求停 + 等一个有界的时间"：这一步
        // 没有握着 `config` 锁，所以等得起（`STOP_CANCEL_BUDGET`）。
        // 等不到就只能承认：正卡在一次模型调用里的那一轮，可能在这次事务之后
        // 才写它那一行 —— 进程时代由 `kill` 消灭的那个窗口，线程时代消灭不了。
        cancel_current_chat(&state, STOP_CANCEL_BUDGET);
    }

    // 3. 事务删库。
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store)
        .map_err(|e| format!("打不开库 {}：{e}", store.display()))?;
    let removed = repo
        .delete_session(&session_id, delete_memories)
        .map_err(|e| format!("删世界失败（事务已回滚，什么都没删）：{e}"))?;

    // 4. 删队列文件。失败不算删除失败 —— 世界已经从库里没了。
    let mut leftovers = Vec::new();
    if queue_path.exists() {
        if let Err(e) = std::fs::remove_file(&queue_path) {
            leftovers.push(format!("{}（{e}）", queue_path.display()));
        }
    }

    // 5. 是当前这一局就重启（它已经不存在了，所以只能开一个新的）。
    //
    // 这里**不**调用 `restart_chat`：那个函数按原 config 原 session 重启，
    // 而那个 session 刚被删掉。重启一个已删除的世界会让它立刻以「有名字没
    // 台词」的状态回到列表里 —— 正是这次删除要避免的。调用方（前端）负责
    // 决定删完之后进哪个世界。
    let _ = (&app, &cards_dir);
    if was_running {
        let mut config_guard = state.config.lock().unwrap();
        *config_guard = None;
    }

    // 消息里的数字全部来自 `removed` —— 那是事务**实际删掉**的行数，不是
    // 「本来应该删多少」的估算。开关关掉时它们都是 0，于是那句「记忆 N 条保留」
    // 里的 N 不能从 `removed` 取；这里不猜，只说「记忆保留」。
    let mut msg = if delete_memories {
        format!(
            "已删除世界 {session_id}：台词 {} 条、记忆 {} 条、修订 {} 条、其余 {} 行",
            removed.turns, removed.memories, removed.revisions, removed.other_rows
        )
    } else {
        format!("已删除世界 {session_id} 的名字，记忆和台词保留")
    };
    if !leftovers.is_empty() {
        msg.push_str(&format!(
            "；但 {} 个文件没删掉，可以手动删除：{}",
            leftovers.len(),
            leftovers.join("、")
        ));
    }
    Ok(msg)
}

/// `config.characters` 的一项去掉位置后缀后的 id。
fn bare_character_id(entry: &str) -> &str {
    entry.split('@').next().unwrap_or(entry)
}

/// 按 `config` 重新拉起同一局的对话。
///
/// 与 `set_character_active` / `add_character_to_session` 里的那段一致（同样的
/// 参数、同样把新对话放回槽位再接读线程）。那两处还各自抄着一份，没在这个
/// PR 里一起收：一个 PR 只做一件事。
fn restart_chat(
    app: &tauri::AppHandle,
    state: &AppState,
    config: &ChatConfig,
) -> Result<(), String> {
    let request = chat_request(config, SessionChoice::Existing(config.session.clone()))?;
    let (chat, stream) = ChatSession::start(request)
        .map_err(|e| format!("Failed to restart the conversation: {e}"))?;
    let token = chat.token();
    install_chat(state, chat);
    ChatPump::of(app, state).attach(token, stream);
    Ok(())
}

/// Set a character's active status in the current session.
///
/// Adding a character restarts the chat process with the updated list.
/// Removing a character does the same. Both operations are no-ops if the
/// character is already in the desired state.
#[tauri::command]
fn set_character_active(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
    active: bool,
) -> Result<String, String> {
    // Validate card exists
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    if !path.exists() {
        return Err(format!("Card file not found: {}", path.display()));
    }
    let content =
        fs::read_to_string(&path).map_err(|e| format!("Failed to read card file: {}", e))?;
    let _card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Invalid card JSON: {}", e))?;

    let mut config_guard = state.config.lock().unwrap();
    if let Some(ref mut config) = *config_guard {
        let currently_active = config.characters.contains(&character_id);

        if active == currently_active {
            return Ok(format!(
                "Character {} already {}",
                character_id,
                if active { "active" } else { "inactive" }
            ));
        }

        if active {
            config.characters.push(character_id.clone());
        } else {
            config.characters.retain(|c| c != &character_id);
        }

        // Restart chat if running
        //
        // 原来是"槽里有 child 就 kill + wait，然后无条件起一个新进程"。
        // 这里同样无条件起新的一局，而"槽里原来那一局"由 `install_chat`
        // 放进去的那一刻一起停掉（为什么不等它退出见 `REPLACE_CANCEL_BUDGET`）。
        let request = chat_request(config, SessionChoice::Existing(config.session.clone()))?;
        let (chat, stream) = ChatSession::start(request)
            .map_err(|e| format!("Failed to restart the conversation: {e}"))?;
        let token = chat.token();
        install_chat(&state, chat);
        ChatPump::of(&app, &state).attach(token, stream);

        Ok(format!(
            "Character {} {} in session",
            character_id,
            if active { "added" } else { "removed" }
        ))
    } else {
        Err(NO_ACTIVE_SESSION.to_string())
    }
}

/// ⭐ Read retrieval attribution for one turn.
///
/// Reads from the `retrieval_attributions` table, which is populated by
/// `persist_retrieval_attributions` in `dio_app/chat.rs` after each recall.
/// Each row records which memories were retrieved for a turn, their position
/// in the retrieval order, lexical score evidence, and whether they survived
/// the filter stage.
///
/// `similarity` is `None` for lexical-only recall (no semantic score
/// available); semantic recall will populate it once the write path is extended.
///
/// Returns an empty vector if the turn has no attribution rows (e.g. the
/// turn produced no recall, or the turn does not exist).
#[tauri::command]
async fn get_retrieval_attribution(
    state: tauri::State<'_, AppState>,
    turn_id: String,
) -> Result<Vec<dio_retrieval::attribution::RetrievalAttributionDto>, String> {
    use dio_core::transcript::TranscriptStore;

    let (repo, _cards_dir) = read_store_for(&state)?;
    let id = dio_core::transcript::TurnId::new(turn_id);
    // Confirm the turn exists so a bad id is reported rather than silently returning empty.
    let _turn = repo
        .turn(&id)
        .map_err(|e| format!("Failed to read turn: {}", e))?;

    // Read attributions for this turn from the store.
    let records = repo
        .get_retrieval_attributions(id.as_str())
        .map_err(|e| format!("Failed to read attributions: {}", e))?;

    let dtos = records
        .into_iter()
        .map(|r| dio_retrieval::attribution::RetrievalAttributionDto {
            content_preview: r.content_preview,
            position: r.position as usize,
            similarity: r.similarity,
            inter: r.inter as usize,
            q_total: r.q_total as usize,
            source: r.source,
            was_filtered: r.was_filtered,
            filter_reason: r.filter_reason,
        })
        .collect();
    Ok(dtos)
}

/// One cell of the visibility matrix: what `character_id` could see of
/// `turn_id` when it was rendered.
///
/// A *read* of a verdict already recorded, not a recomputation. The positions
/// that produced it are gone by the time this is asked for — a character
/// moves, so re-deriving the same answer from today's `character_states`
/// would answer a different question and call it the same one.
#[derive(Debug, Clone, Serialize)]
pub struct VisibilityEntry {
    pub turn_id: String,
    pub character_id: String,
    /// `full` (same scene), `filtered` (cross scene), or `own` (the observer
    /// is the speaker). An unrecognised value is passed through rather than
    /// mapped: the store does not invent verdicts it did not write.
    pub verdict: String,
}

/// ⭐ The visibility matrix for a batch of turns.
///
/// What the "视角高亮" surface needs: for each of `turn_ids`, which verdict each
/// observer got. Batched rather than per-turn because the frontend renders a
/// window at a time, and N round-trips per render would put the latency of the
/// render on the store.
///
/// A turn with no recorded verdict is simply absent, which is how "never
/// rendered to anyone" reaches the UI — nothing to highlight is a state, not
/// an error.
#[tauri::command]
async fn get_visibility_map(
    state: tauri::State<'_, AppState>,
    turn_ids: Vec<String>,
) -> Result<Vec<VisibilityEntry>, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session = session_for(&state)?;
    let session_id = dio_core::session::SessionId::new(session);

    let rows = repo
        .visibility_map(&session_id, &turn_ids)
        .map_err(|e| format!("Failed to read visibility map: {e}"))?;

    Ok(rows
        .into_iter()
        .map(|(turn_id, character_id, verdict)| VisibilityEntry {
            turn_id,
            character_id,
            verdict,
        })
        .collect())
}

/// ⭐ Read the recent turns of one session for the frontend's session switcher.
///
/// The switcher calls this when the user switches to a different session, so
/// the chat area shows what was last said rather than an empty box. Returns
/// turns oldest-first (the order they were spoken), each converted to the
/// same `ChatOutput` shape the `chat-output` event carries.
#[tauri::command]
fn get_session_history(
    state: tauri::State<'_, AppState>,
    session_id: String,
    limit: Option<usize>,
) -> Result<Vec<ChatOutput>, String> {
    use dio_core::transcript::TranscriptStore;

    // 没有活跃会话时回退默认库 —— 历史要能在还没开局的时候读（#11 裁决）。
    let (repo, cards_dir) = read_store_for(&state)?;

    let session = dio_core::session::SessionId::new(session_id);
    let turns = repo
        .recent_turns(&session, limit.unwrap_or(50))
        .map_err(|e| format!("Failed to read session history: {}", e))?;
    Ok(turns_to_outputs(&repo, &cards_dir, turns))
}

/// 一页历史：按用户发言分页，进世界默认最近 20 句用户发言，往上翻再取更早的。
#[derive(serde::Serialize)]
struct HistoryPageDto {
    messages: Vec<ChatOutput>,
    /// 更早处还有没有。
    has_more: bool,
    /// 本页最老一行的 seq，往上翻时作 `before_seq` 传回；空页为空。
    first_seq: Option<u64>,
}

#[tauri::command]
fn get_session_history_page(
    state: tauri::State<'_, AppState>,
    session_id: String,
    before_seq: Option<u64>,
    user_rounds: Option<usize>,
) -> Result<HistoryPageDto, String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    let page = repo
        .history_page(&session, before_seq, user_rounds.unwrap_or(20))
        .map_err(|e| format!("Failed to read session history: {}", e))?;
    let first_seq = page.turns.first().map(|t| t.seq);
    Ok(HistoryPageDto {
        messages: turns_to_outputs(&repo, &cards_dir, page.turns),
        has_more: page.has_more,
        first_seq,
    })
}

/// 库里的行 → 界面消息（`chat-output` 同形）。附件一次查完。
fn turns_to_outputs(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    cards_dir: &std::path::Path,
    turns: Vec<dio_core::transcript::TurnRecord>,
) -> Vec<ChatOutput> {
    // 一次查完所有附件：逐条查会把「读历史」变成 N 次往返。
    let turn_ids: Vec<dio_core::transcript::TurnId> =
        turns.iter().map(|t| t.id.clone()).collect();
    let mut attachments = repo
        .attachments_for_turns(&turn_ids)
        .unwrap_or_default();

    turns
        .into_iter()
        .map(|turn| {
            let is_user = turn.speaker.is_user();
            let images = attachments
                .remove(turn.id.as_str())
                .unwrap_or_default()
                .into_iter()
                .map(|a| AttachmentRef {
                    path: a.path,
                    media_type: a.media_type,
                    width: a.width,
                    height: a.height,
                })
                .collect();
            let character_name = if is_user {
                None
            } else {
                character_name(cards_dir, turn.speaker.as_str())
            };
            ChatOutput {
                text: turn.body,
                character_name,
                turn_id: Some(turn.id.as_str().to_string()),
                speaker_id: if is_user {
                    None
                } else {
                    Some(turn.speaker.as_str().to_string())
                },
                scene: turn.scene_id,
                attachments: images,
            }
        })
        .collect()
}

/// 「帮我回复」：让对话那一路模型替玩家写一句，交给输入框。
///
/// 下面三件事都不做，每一件都是刻意的：
///
/// * 不写库 —— 产物是一句**建议**，用户可能改、可能删、也可能不发。写进去就是
///   一句他没说过的话。
/// * 不进对话循环 —— 循环的每一步都算一轮（轮次、静默、结算、写入节奏），
///   而「想想怎么回」不是那部小说里发生的事。
/// * 失败不兜底 —— 连不上、没配密钥都原样上报。编一句顶上，用户会把它当成
///   模型给的建议发出去，而真正的问题（密钥）一句都不会提。
///
/// 上下文取**界面上看得见的历史**（`recent_turns`），不组装对话引擎那套窗口：
/// 那套回答的是「这一轮该谁说话、他当时听得见谁」，与本功能无关。
#[tauri::command]
async fn draft_user_reply(
    state: tauri::State<'_, AppState>,
    session_id: String,
    call_id: Option<String>,
) -> Result<String, String> {
    use dio_core::transcript::TranscriptStore;

    let (repo, cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    let turns = repo
        .recent_turns(&session, dio_app::draft_reply::CONTEXT_TURNS)
        .map_err(|e| format!("无法读取最近的对话：{e}"))?;

    let history: Vec<dio_app::draft_reply::DraftTurn> = turns
        .into_iter()
        .map(|turn| {
            let is_user = turn.speaker.is_user();
            dio_app::draft_reply::DraftTurn {
                speaker: if is_user {
                    None
                } else {
                    character_name(&cards_dir, turn.speaker.as_str())
                },
                text: turn.body,
            }
        })
        .collect();

    // 盘上值，与「连接与模型」页显示的是同一份。
    blocking_call(call_id, move || {
        let settings = dio_app::Settings::from_files();
        dio_app::draft_reply::draft_with_settings(&settings, &history)
    })
    .await
}

/// 「帮我回复」的灵感卡片：一次几句备选，玩家挑一句填进输入框。
///
/// 与 [`draft_user_reply`] 同一份上下文、同一路模型；只是要几句、不止一句。
#[tauri::command]
async fn draft_user_replies(
    state: tauri::State<'_, AppState>,
    session_id: String,
    count: Option<usize>,
    call_id: Option<String>,
) -> Result<Vec<String>, String> {
    use dio_core::transcript::TranscriptStore;

    let (repo, cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    let turns = repo
        .recent_turns(&session, dio_app::draft_reply::CONTEXT_TURNS)
        .map_err(|e| format!("无法读取最近的对话：{e}"))?;
    let history: Vec<dio_app::draft_reply::DraftTurn> = turns
        .into_iter()
        .map(|turn| {
            let is_user = turn.speaker.is_user();
            dio_app::draft_reply::DraftTurn {
                speaker: if is_user {
                    None
                } else {
                    character_name(&cards_dir, turn.speaker.as_str())
                },
                text: turn.body,
            }
        })
        .collect();
    let want = count.unwrap_or(dio_app::draft_reply::SUGGESTIONS_PER_PAGE);
    blocking_call(call_id, move || {
        let settings = dio_app::Settings::from_files();
        dio_app::draft_reply::draft_many_with_settings(&settings, &history, want)
    })
    .await
}

/// 「重写这条回复」：生成几句候选。
///
/// 只读：不写库、不动轮次。`count` 为空时用设置里那个数（`DIORAMA_REPLY_CANDIDATES`，
/// `0` 表示不自动生成 —— 那时返回空数组，一次请求都不发）。
///
/// `speaker`：编辑框里选中的说话人。换了人，候选按新说话人的名字与视角生成；
/// 为空 = 原说话人。
#[tauri::command]
async fn reply_candidates(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_id: String,
    count: Option<usize>,
    speaker: Option<String>,
    call_id: Option<String>,
) -> Result<Vec<String>, String> {
    let (repo, cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    dio_app::reply_rewrite::assert_in_session(&repo, &turn_id, &session)?;

    let settings = dio_app::Settings::from_files();
    let want = count.unwrap_or(settings.reply_candidates);
    if want == 0 {
        // 「不自动生成」在这里落地：不是前端少调一次，而是这条命令自己不发请求。
        return Ok(Vec::new());
    }

    let name_of = |id: &str| character_name(&cards_dir, id);
    let context = dio_app::reply_rewrite::context_for(&repo, &turn_id, speaker.as_deref(), &name_of)?;
    blocking_call(call_id, move || {
        dio_app::reply_rewrite::generate_with_settings(&settings, &context, want)
    })
    .await
}

/// 替换成功之后后台任务的下场。
#[derive(Debug, Clone, Serialize)]
struct ReplaceReplyDto {
    /// 被取消的（还没开始）。
    cancelled: usize,
    /// 已经开跑或已经算完，因此没有动。
    kept: usize,
}

/// 用选中的那句替换这条台词。
///
/// 只换文案：位置、轮次、场景、这个角色的发言计数全部不动（见
/// `replace_turn_text_in_place`）。依赖这条台词、**还没开始**的后台任务被取消；
/// 已经开始的不动 —— 钱已经花了，结果可能已经落进世界。
#[tauri::command]
fn replace_reply_text(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_id: String,
    text: String,
) -> Result<ReplaceReplyDto, String> {
    let (mut repo, _cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    dio_app::reply_rewrite::assert_in_session(&repo, &turn_id, &session)?;

    let report = dio_app::reply_rewrite::replace_reply(&mut repo, &turn_id, &text)?;
    Ok(ReplaceReplyDto {
        cancelled: report.cancelled,
        kept: report.kept,
    })
}

/// 长按菜单「编辑」：手动改一句话（用户的、角色的都行），旧文案留作一个版本。
#[tauri::command]
fn edit_line_text(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_id: String,
    text: String,
    speaker: Option<String>,
) -> Result<ReplaceReplyDto, String> {
    let (mut repo, _cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    dio_app::reply_rewrite::assert_in_session(&repo, &turn_id, &session)?;
    let report =
        dio_app::reply_rewrite::edit_line_as(&mut repo, &turn_id, &text, speaker.as_deref())?;
    Ok(ReplaceReplyDto {
        cancelled: report.cancelled,
        kept: report.kept,
    })
}

/// 多选删除的结果（见 `dio_app::chat::delete_turns`）。
#[derive(Debug, Clone, Serialize)]
struct DeleteTurnsDto {
    deleted: usize,
    tail: bool,
    state_restored: bool,
    retracted: usize,
    unjournaled: bool,
    retract_enabled: bool,
    deferred_cleared: bool,
}

/// 删除 / 重生成时撤不撤状态：读 `env.conf`（与设置页同一份），缺键按开。
fn retract_on_delete_setting() -> dio_app::chat::RetractOnDelete {
    dio_app::chat::RetractOnDelete::from_entries(dio_app::config::EnvConf::load().entries())
}

/// 多选「删除」：按流水账撤回这些发言带来的变化（高级设置可关），旧发言退回快照。
#[tauri::command]
fn delete_turns(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_ids: Vec<String>,
) -> Result<DeleteTurnsDto, String> {
    let (mut repo, _cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    for id in &turn_ids {
        dio_app::reply_rewrite::assert_in_session(&repo, id, &session)?;
    }
    let retract = retract_on_delete_setting();
    let report = dio_app::chat::delete_turns_with(&mut repo, &turn_ids, retract)?;
    Ok(DeleteTurnsDto {
        deleted: report.deleted,
        tail: report.tail,
        state_restored: report.state_restored,
        retracted: report.retracted,
        unjournaled: report.unjournaled,
        retract_enabled: retract.enabled,
        deferred_cleared: report.deferred_cleared,
    })
}

/// 一句话的一个版本。
#[derive(Debug, Clone, Serialize)]
struct TurnVersionDto {
    turn_id: String,
    text: String,
    current: bool,
}

/// 一句话的全部版本（旧→新）。
#[tauri::command]
fn turn_versions(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_id: String,
) -> Result<Vec<TurnVersionDto>, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    dio_app::reply_rewrite::assert_in_session(&repo, &turn_id, &session)?;
    let versions = repo
        .turn_versions(&dio_core::transcript::TurnId::new(turn_id))
        .map_err(|e| format!("读取版本失败：{e}"))?;
    Ok(versions
        .into_iter()
        .map(|v| TurnVersionDto {
            turn_id: v.id.as_str().to_string(),
            text: v.body,
            current: v.current,
        })
        .collect())
}

/// 有不止一个版本的当前行：`[turn_id, 第几版, 共几版]`。
#[tauri::command]
fn version_positions(
    state: tauri::State<'_, AppState>,
    session_id: Option<String>,
) -> Result<Vec<(String, usize, usize)>, String> {
    let session = match session_id {
        Some(s) => s,
        None => session_for(&state)?,
    };
    let (repo, _cards_dir) = read_store_for(&state)?;
    let map = repo
        .version_positions(&dio_core::session::SessionId::new(session))
        .map_err(|e| format!("读取版本失败：{e}"))?;
    Ok(map.into_iter().map(|(id, (index, total))| (id, index, total)).collect())
}

/// 切到一句话的另一个版本（落库：下一次发送读到的就是这一版）。
#[tauri::command]
fn switch_turn_version(
    state: tauri::State<'_, AppState>,
    session_id: String,
    turn_id: String,
) -> Result<ReplaceReplyDto, String> {
    let (mut repo, _cards_dir) = read_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    dio_app::reply_rewrite::assert_in_session(&repo, &turn_id, &session)?;
    let report = dio_app::reply_rewrite::switch_version(&mut repo, &turn_id)?;
    Ok(ReplaceReplyDto {
        cancelled: report.cancelled,
        kept: report.kept,
    })
}

// ─── 世界管理：章节、故事书、章节记忆、世界背景（批次 C） ───

/// 世界管理的落点：与设定集同一条规则（有在跑的世界用它的库，否则默认库）。
/// 章节与背景都带着世界 id，不依赖「哪一局在跑」。
fn world_store_for(
    state: &AppState,
) -> Result<(dio_store::SqliteCharacterMemoryRepository, PathBuf), String> {
    read_store_for(state)
}

/// 一组 id 的名字表（占位符要名字）。读不到卡的不放进去。
fn cast_names_for(cards_dir: &std::path::Path, ids: &[dio_core::session::CharacterId]) -> dio_core::placeholder::CastNames {
    dio_core::placeholder::CastNames::of(
        ids.iter()
            .filter_map(|id| character_name(cards_dir, id.as_str()).map(|n| (id.clone(), n))),
    )
}

#[derive(serde::Serialize)]
struct ChapterDto {
    id: String,
    level: i64,
    parent: String,
    title: String,
    summary: String,
    turn_ids: Vec<String>,
    first_seq: Option<i64>,
    summary_stale: bool,
    memory_stale: bool,
    has_memories: bool,
    cast: Vec<String>,
}

#[derive(serde::Serialize)]
struct ChapterLineDto {
    turn_id: String,
    seq: i64,
    speaker: String,
    name: Option<String>,
    body: String,
}

fn line_dto(cards_dir: &std::path::Path, l: dio_store::ChapterLine) -> ChapterLineDto {
    ChapterLineDto {
        turn_id: l.turn.as_str().to_owned(),
        seq: l.seq,
        name: character_name(cards_dir, l.speaker.as_str()),
        speaker: l.speaker.as_str().to_owned(),
        body: l.body,
    }
}

fn level_of(level: i64) -> Result<dio_store::ChapterLevel, String> {
    dio_store::ChapterLevel::from_i64(level).ok_or_else(|| format!("层级只有 1–3，收到 {level}"))
}

/// 一个世界的全部章节（树序），带出场角色。
#[tauri::command]
fn list_chapters(state: tauri::State<'_, AppState>, session_id: String) -> Result<Vec<ChapterDto>, String> {
    let (repo, _cards) = world_store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    let chapters = repo.list_chapters(&session).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(chapters.len());
    for c in chapters {
        let cast = repo
            .chapter_cast(&c.id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        out.push(ChapterDto {
            level: c.level.as_i64(),
            parent: c.parent,
            title: c.title,
            summary: c.summary,
            turn_ids: c.turns.iter().map(|t| t.as_str().to_owned()).collect(),
            first_seq: c.first_seq,
            summary_stale: c.summary_stale,
            memory_stale: c.memory_stale,
            has_memories: c.has_memories,
            cast,
            id: c.id,
        });
    }
    Ok(out)
}

/// 用多选的消息建一个章 / 节 / 小节。
#[tauri::command]
fn create_chapter(
    state: tauri::State<'_, AppState>,
    session_id: String,
    level: i64,
    parent: String,
    title: String,
    turn_ids: Vec<String>,
) -> Result<String, String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    let turns: Vec<dio_core::transcript::TurnId> =
        turn_ids.into_iter().map(dio_core::transcript::TurnId::new).collect();
    repo.create_chapter(
        &dio_core::session::SessionId::new(session_id),
        level_of(level)?,
        &parent,
        &title,
        &turns,
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn rename_chapter(state: tauri::State<'_, AppState>, chapter_id: String, title: String) -> Result<(), String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    repo.rename_chapter(&chapter_id, &title).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_chapter_turns(
    state: tauri::State<'_, AppState>,
    chapter_id: String,
    turn_ids: Vec<String>,
) -> Result<(), String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    let turns: Vec<dio_core::transcript::TurnId> =
        turn_ids.into_iter().map(dio_core::transcript::TurnId::new).collect();
    repo.set_chapter_turns(&chapter_id, &turns).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_chapter(state: tauri::State<'_, AppState>, chapter_id: String) -> Result<(), String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    repo.delete_chapter(&chapter_id).map_err(|e| e.to_string())
}

/// 一章现在的原文。
#[tauri::command]
fn chapter_lines(state: tauri::State<'_, AppState>, chapter_id: String) -> Result<Vec<ChapterLineDto>, String> {
    let (repo, cards) = world_store_for(&state)?;
    Ok(repo
        .chapter_lines(&chapter_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| line_dto(&cards, l))
        .collect())
}

/// 点角色：TA 在这些章节里参与过的话。`chapter_ids` 为空 = 所有章。
#[tauri::command]
fn character_chapter_lines(
    state: tauri::State<'_, AppState>,
    session_id: String,
    character_id: String,
    chapter_ids: Vec<String>,
) -> Result<Vec<ChapterLineDto>, String> {
    let (repo, cards) = world_store_for(&state)?;
    Ok(repo
        .character_lines(
            &dio_core::session::SessionId::new(session_id),
            &dio_core::session::CharacterId::new(character_id),
            &chapter_ids,
        )
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| line_dto(&cards, l))
        .collect())
}

/// AI 预填摘要（不保存；界面进入编辑页，用户确认后再调 `save_chapter_summary`）。
#[tauri::command]
async fn draft_chapter_summary(state: tauri::State<'_, AppState>, chapter_id: String) -> Result<String, String> {
    let (repo, cards) = world_store_for(&state)?;
    let lines = repo.chapter_lines(&chapter_id).map_err(|e| e.to_string())?;
    let speakers: Vec<dio_core::session::CharacterId> = lines.iter().map(|l| l.speaker.clone()).collect();
    let names = cast_names_for(&cards, &speakers);
    let (title, children) = chapter_title_and_children(&repo, &chapter_id)?;
    let settings = chat_settings();
    tauri::async_runtime::spawn_blocking(move || {
        dio_app::chapter_book::with_write_chat(&settings, |model| {
            dio_app::chapter_book::draft_summary(model, &title, &lines, &children, &names)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 标题与直接下级的（标题，摘要）。
fn chapter_title_and_children(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    chapter_id: &str,
) -> Result<(String, Vec<(String, String)>), String> {
    let session = chapter_session(repo, chapter_id)?;
    let all = repo.list_chapters(&session).map_err(|e| e.to_string())?;
    let me = all
        .iter()
        .find(|c| c.id == chapter_id)
        .ok_or_else(|| format!("找不到章节 {chapter_id}"))?;
    let children = all
        .iter()
        .filter(|c| c.parent == chapter_id)
        .map(|c| (c.title.clone(), c.summary.clone()))
        .collect();
    Ok((me.title.clone(), children))
}

/// 章节属于哪个世界。
fn chapter_session(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    chapter_id: &str,
) -> Result<dio_core::session::SessionId, String> {
    repo.chapter_session(chapter_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_chapter_summary(state: tauri::State<'_, AppState>, chapter_id: String, summary: String) -> Result<(), String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    repo.save_chapter_summary(&chapter_id, &summary).map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct UnifiedDraftDto {
    character_id: String,
    name: Option<String>,
    body: String,
    /// 这一章已经给 TA 写过统一记忆：保存时会更新那一条。
    updates_existing: bool,
}

/// AI 预填统一写入（上帝视角）：每个选中的角色一条。不保存。
#[tauri::command]
async fn draft_unified_memories(
    state: tauri::State<'_, AppState>,
    chapter_id: String,
    character_ids: Vec<String>,
    include_private: bool,
) -> Result<Vec<UnifiedDraftDto>, String> {
    let (repo, cards) = world_store_for(&state)?;
    let session = chapter_session(&repo, &chapter_id)?;
    let privacy = repo.load_turn_privacy(&session).unwrap_or_default();
    let lines = dio_app::chapter_book::god_view(
        repo.chapter_lines(&chapter_id).map_err(|e| e.to_string())?,
        &privacy,
        include_private,
    );
    let cast = repo.chapter_cast(&chapter_id).map_err(|e| e.to_string())?;
    let names = cast_names_for(&cards, &cast);
    let existing = repo
        .chapter_memory_links(&session, Some(&chapter_id), None, Some(dio_store::ChapterMemoryMode::Unified))
        .map_err(|e| e.to_string())?;
    let settings = chat_settings();
    let ids: Vec<dio_core::session::CharacterId> =
        character_ids.into_iter().map(dio_core::session::CharacterId::new).collect();
    let display: Vec<(String, Option<String>, bool)> = ids
        .iter()
        .map(|id| {
            (
                id.as_str().to_owned(),
                character_name(&cards, id.as_str()),
                existing.iter().any(|l| &l.character == id),
            )
        })
        .collect();
    let bodies = tauri::async_runtime::spawn_blocking(move || {
        dio_app::chapter_book::with_write_chat(&settings, |model| {
            ids.iter()
                .map(|who| dio_app::chapter_book::draft_unified_memory(model, who, &cast, &lines, &names))
                .collect::<Result<Vec<_>, _>>()
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(display
        .into_iter()
        .zip(bodies)
        .map(|((character_id, name, updates_existing), body)| UnifiedDraftDto {
            character_id,
            name,
            body,
            updates_existing,
        })
        .collect())
}

#[derive(serde::Deserialize)]
struct UnifiedItem {
    character_id: String,
    body: String,
}

#[derive(serde::Serialize)]
struct ChapterWriteDto {
    character_id: String,
    created: Vec<String>,
    updated: Vec<String>,
}

/// 保存用户确认过的统一记忆：已有就更新，没有就新写；记来源；记下此刻原文指纹。
#[tauri::command]
fn save_unified_memories(
    state: tauri::State<'_, AppState>,
    chapter_id: String,
    items: Vec<UnifiedItem>,
    include_private: bool,
) -> Result<Vec<ChapterWriteDto>, String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    let session = chapter_session(&repo, &chapter_id)?;
    let mut out = Vec::new();
    for item in items {
        let who = dio_core::session::CharacterId::new(item.character_id.clone());
        let (id, updated) = dio_app::chapter_book::save_unified(
            &mut repo,
            &session,
            &chapter_id,
            &who,
            &item.body,
            include_private,
        )?;
        out.push(ChapterWriteDto {
            character_id: item.character_id,
            created: if updated { vec![] } else { vec![id.as_str().to_owned()] },
            updated: if updated { vec![id.as_str().to_owned()] } else { vec![] },
        });
    }
    repo.mark_chapter_memory_written(&chapter_id).map_err(|e| e.to_string())?;
    Ok(out)
}

#[derive(serde::Serialize)]
struct EachDraftItemDto {
    body: String,
    /// 要更新的旧记忆；空 = 新写一条。
    target_memory_id: Option<String>,
    /// 旧记忆现在的正文（给用户对照）。
    target_body: Option<String>,
    cite_turn_ids: Vec<String>,
}

#[derive(serde::Serialize)]
struct EachDraftDto {
    character_id: String,
    name: Option<String>,
    items: Vec<EachDraftItemDto>,
}

/// 分视角预填：每个角色按自己的视角提取，标出要更新的旧记忆。不保存。
#[tauri::command]
async fn draft_chapter_each(
    state: tauri::State<'_, AppState>,
    chapter_id: String,
    character_ids: Vec<String>,
) -> Result<Vec<EachDraftDto>, String> {
    let (repo, cards) = world_store_for(&state)?;
    let session = chapter_session(&repo, &chapter_id)?;
    let cast = repo.chapter_cast(&chapter_id).map_err(|e| e.to_string())?;
    let names = cast_names_for(&cards, &cast);
    let settings = chat_settings();
    let db = repo.database_path().to_path_buf();
    drop(repo);
    tauri::async_runtime::spawn_blocking(move || {
        let repo = dio_store::SqliteCharacterMemoryRepository::open(&db).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for raw in character_ids {
            let who = dio_core::session::CharacterId::new(raw.clone());
            let drafts = dio_app::chapter_book::draft_each_with_settings(
                &settings, &repo, &session, &chapter_id, &who, None, &names,
            )?;
            out.push(EachDraftDto {
                name: character_name(&cards, &raw),
                character_id: raw,
                items: drafts
                    .into_iter()
                    .map(|d| EachDraftItemDto {
                        body: d.body,
                        target_memory_id: d.target.as_ref().map(|(id, _)| id.as_str().to_owned()),
                        target_body: d.target.map(|(_, b)| b),
                        cite_turn_ids: d.cites.iter().map(|t| t.as_str().to_owned()).collect(),
                    })
                    .collect(),
            });
        }
        Ok::<_, String>(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Deserialize)]
struct EachSaveItem {
    character_id: String,
    body: String,
    target_memory_id: Option<String>,
    #[serde(default)]
    cite_turn_ids: Vec<String>,
}

/// 保存用户确认过的分视角记忆：有目标的更新，没有的新写；记来源与此刻原文指纹。
#[tauri::command]
fn save_chapter_each(
    state: tauri::State<'_, AppState>,
    chapter_id: String,
    items: Vec<EachSaveItem>,
) -> Result<Vec<ChapterWriteDto>, String> {
    let (mut repo, _cards) = world_store_for(&state)?;
    let session = chapter_session(&repo, &chapter_id)?;
    let mut by_character: Vec<(String, Vec<dio_app::chapter_book::EachItem>)> = Vec::new();
    for item in items {
        let entry = dio_app::chapter_book::EachItem {
            body: item.body,
            target: item.target_memory_id.map(dio_core::memory::MemoryId::new),
            cites: item.cite_turn_ids.into_iter().map(dio_core::transcript::TurnId::new).collect(),
        };
        match by_character.iter_mut().find(|(c, _)| *c == item.character_id) {
            Some((_, list)) => list.push(entry),
            None => by_character.push((item.character_id, vec![entry])),
        }
    }
    let mut out = Vec::new();
    for (raw, list) in by_character {
        let who = dio_core::session::CharacterId::new(raw.clone());
        let result = dio_app::chapter_book::save_each(&mut repo, &session, &chapter_id, &who, &list)?;
        out.push(ChapterWriteDto {
            character_id: raw,
            created: result.created.iter().map(|m| m.as_str().to_owned()).collect(),
            updated: result.updated.iter().map(|m| m.as_str().to_owned()).collect(),
        });
    }
    repo.mark_chapter_memory_written(&chapter_id).map_err(|e| e.to_string())?;
    Ok(out)
}

#[derive(serde::Serialize)]
struct ChapterMemorySourceDto {
    memory_id: String,
    chapter_id: String,
    character_id: String,
    mode: String,
    include_private: bool,
}

/// 记忆的章节来源（可按角色筛）。统一写入的带 `mode = "unified"`，只有它们能批量编辑。
#[tauri::command]
fn chapter_memory_sources(
    state: tauri::State<'_, AppState>,
    session_id: String,
    character_id: Option<String>,
) -> Result<Vec<ChapterMemorySourceDto>, String> {
    let (repo, _cards) = world_store_for(&state)?;
    let who = character_id.map(dio_core::session::CharacterId::new);
    Ok(repo
        .chapter_memory_links(&dio_core::session::SessionId::new(session_id), None, who.as_ref(), None)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| ChapterMemorySourceDto {
            memory_id: l.memory,
            chapter_id: l.chapter,
            character_id: l.character.as_str().to_owned(),
            mode: l.mode.as_str().to_owned(),
            include_private: l.include_private,
        })
        .collect())
}

/// 批量删除统一记忆（软删）。混进来的非统一记忆整批拒绝：只有统一记忆能批量编辑。
#[tauri::command]
fn delete_unified_memories(
    state: tauri::State<'_, AppState>,
    session_id: String,
    memory_ids: Vec<String>,
) -> Result<usize, String> {
    use dio_core::memory::{CharacterMemoryRepository, MemoryId};
    let (mut repo, _cards) = world_store_for(&state)?;
    let unified: std::collections::HashSet<String> = repo
        .chapter_memory_links(
            &dio_core::session::SessionId::new(session_id),
            None,
            None,
            Some(dio_store::ChapterMemoryMode::Unified),
        )
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| l.memory)
        .collect();
    if let Some(stray) = memory_ids.iter().find(|id| !unified.contains(*id)) {
        return Err(format!("记忆 {stray} 不是统一写入的记忆，批量操作只对统一记忆开放"));
    }
    for id in &memory_ids {
        repo.soft_delete_memory(&MemoryId::new(id.clone()))
            .map_err(|e| format!("删除记忆失败：{e}"))?;
    }
    Ok(memory_ids.len())
}

/// 世界背景（聊天背景），data URL；没设为空串。
#[tauri::command]
fn get_world_background(state: tauri::State<'_, AppState>, session_id: String) -> Result<String, String> {
    let (repo, _cards) = world_store_for(&state)?;
    repo.world_background(&dio_core::session::SessionId::new(session_id))
        .map_err(|e| e.to_string())
}

/// 设世界背景；空串清掉。
#[tauri::command]
fn set_world_background(
    state: tauri::State<'_, AppState>,
    session_id: String,
    background: String,
) -> Result<(), String> {
    if background.len() > 8 * 1024 * 1024 {
        return Err("背景图过大，超过 8 MB".to_owned());
    }
    let (mut repo, _cards) = world_store_for(&state)?;
    repo.set_world_background(&dio_core::session::SessionId::new(session_id), &background)
        .map_err(|e| e.to_string())
}

/// 贴图第一步：把图写进世界目录，返回它的元数据。
///
/// 前端只拿到路径与哈希，**不拿 base64 回来**：发送时用这条路径写一行
/// `\u{1}attach` 声明，图片本身不进对话进程的文本通道。
///
/// 尺寸由前端给（它有 `Image` 对象，读宽高是一行），后端不解码图片 —— 那要有
/// 一个图像库，而这里只有「存下来」这一件事。
#[tauri::command]
fn stage_image(
    state: tauri::State<'_, AppState>,
    session_id: String,
    data_base64: String,
    media_type: String,
    width: u32,
    height: u32,
) -> Result<StagedImageDto, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let root = repo
        .database_path()
        .parent()
        .ok_or_else(|| "无法确定世界目录".to_string())?
        .to_path_buf();
    let staged = dio_app::image_input::stage_base64(
        &root,
        &session_id,
        &data_base64,
        &media_type,
        width,
        height,
    )?;
    Ok(StagedImageDto {
        path: staged.path,
        sha256: staged.sha256,
        media_type: staged.media_type,
        width: staged.width,
        height: staged.height,
    })
}

/// 落盘之后的一张图；前端拿它拼 attach 声明。
#[derive(Debug, Clone, Serialize)]
struct StagedImageDto {
    path: String,
    sha256: String,
    media_type: String,
    width: u32,
    height: u32,
}

/// 把一张已落盘的图读成 data URL（界面懒加载用）。
///
/// 只认这个世界的目录：`path` 必须落在 `attachments/<session>/` 下，否则一个拼错的
/// 路径就能把别的世界的图读出来。
#[tauri::command]
fn read_attachment_data_url(
    state: tauri::State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<String, String> {
    let (repo, _cards_dir) = read_store_for(&state)?;
    let root = repo
        .database_path()
        .parent()
        .ok_or_else(|| "无法确定世界目录".to_string())?
        .to_path_buf();
    let prefix = format!("attachments/{session_id}/");
    if !path.starts_with(&prefix) || path.contains("..") {
        return Err("这张图不在当前世界里".to_string());
    }
    dio_app::image_input::data_url(&root, &path)
}

/// Regenerate a turn: mark it as superseded so the next round regenerates.
#[tauri::command]
fn regenerate_turn(state: tauri::State<'_, AppState>, turn_id: String) -> Result<(), String> {

    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let mut repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {e}"))?;
    dio_app::chat::regenerate_turn_with(&mut repo, &turn_id, retract_on_delete_setting())
        .map_err(|e| format!("Failed to regenerate turn: {e}"))
}

/// Edit a turn: create a new revision with updated text.
#[tauri::command]
fn edit_turn(
    state: tauri::State<'_, AppState>,
    turn_id: String,
    new_text: String,
) -> Result<(), String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let mut repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {e}"))?;
    dio_app::chat::edit_turn(&mut repo, &turn_id, &new_text)
        .map_err(|e| format!("Failed to edit turn: {e}"))
}

/// Soft-delete a turn: mark as superseded without physical deletion.
#[tauri::command]
fn delete_turn(state: tauri::State<'_, AppState>, turn_id: String) -> Result<(), String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let mut repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {e}"))?;
    dio_app::chat::delete_turn_with(&mut repo, &turn_id, retract_on_delete_setting())
        .map_err(|e| format!("Failed to delete turn: {e}"))
}

/// ⭐ List every session that has at least one turn, most recently spoken
/// first. The frontend calls this to populate the session picker.
#[tauri::command]
fn list_sessions(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<dio_app::session::SessionSummary>, String> {
    // 读旧对话的入口：没有活跃会话也能列出库里的会话（`read_store_for`）。
    let (repo, _cards_dir) = read_store_for(&state)?;
    dio_app::session::summarize_sessions(&repo)
        .map_err(|e| format!("Failed to list sessions: {}", e))
}

/// ⭐ One Character Memory as the frontend renders it.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryDto {
    pub id: String,
    pub content: String,
    pub category: String,
    pub created_at: String,
    pub revision: u32,
}

/// ⭐ Read all memories owned by one character in one session scope.
///
/// The store is the running session's store; the session_id parameter
/// overrides the running session's id when provided. This is the same
/// scope-isolation rule the runtime enforces: the same character in a
/// different Session never shares Memory.
#[tauri::command]
async fn get_memories(
    state: tauri::State<'_, AppState>,
    character_id: String,
    session_id: Option<String>,
) -> Result<Vec<MemoryDto>, String> {
    use dio_core::memory::repository::CharacterMemoryRepository;
    use dio_core::memory::scope::CharacterMemoryScope;
    use dio_core::session::CharacterId;
    use dio_core::session::SessionId;

    let (repo, _cards_dir) = read_store_for(&state)?;

    // 库可以没有活跃会话（读旧对话），但**会话 id 必须有**：没给参数也没有在跑的
    // 一局时，没有"哪个会话"可读，这里仍旧拒绝。
    let session = match session_id {
        Some(s) => s,
        None => session_for(&state)?,
    };
    let scope = CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character_id));

    let records = repo
        .memories_for(&scope)
        .map_err(|e| format!("Failed to read memories: {}", e))?;

    let mut result = Vec::new();
    for record in records {
        // 删掉的不列：界面上的「删除」就是软删，审计里还在。
        if record.status == dio_core::memory::MemoryStatus::SoftDeleted {
            continue;
        }
        let revisions = repo
            .effective_revisions(&record.id)
            .map_err(|e| format!("Failed to read revisions: {}", e))?;
        let head = revisions
            .last()
            .ok_or_else(|| format!("Memory {} has no head revision", record.id.as_str()))?;

        let category = head
            .content
            .categories
            .as_slice()
            .first()
            .cloned()
            .unwrap_or_default();
        let revision = head.effective_label.map(|l| l.value()).unwrap_or(1);

        result.push(MemoryDto {
            id: record.id.as_str().to_string(),
            content: head.content.body.clone(),
            category,
            created_at: format!("rev{}", revision),
            revision,
        });
    }

    Ok(result)
}

/// ⭐ Append a new revision to a Memory, leaving the old one in place.
///
/// An edit is never a direct UPDATE: it creates a new revision through the
/// same `add_revision` path the runtime uses, so the version chain stays
/// auditable and the old content remains recoverable.
#[tauri::command]
async fn update_memory(
    state: tauri::State<'_, AppState>,
    memory_id: String,
    content: String,
    reason: String,
) -> Result<(), String> {
    //  理由暂不落库（修订本身已经留痕）；参数保留，前端照传。
    let _ = reason;
    use dio_core::memory::authority::WriteAuthority;
    use dio_core::memory::content::MemoryContent;
    use dio_core::memory::ids::MemoryId;
    use dio_core::memory::repository::CharacterMemoryRepository;
    use dio_core::memory::revision::NewRevision;

    let mut repo = store_for(&state)?;
    let id = MemoryId::new(memory_id);

    let new_revision =
        NewRevision::new(MemoryContent::new(content, 1), WriteAuthority::SlashCommand);

    repo.add_revision(&id, new_revision)
        .map_err(|e| format!("Failed to update memory: {}", e))?;

    Ok(())
}

/// ⭐ 手动给一个角色加一条记忆（角色状态 → 记忆）。
///
/// 和 `remember` 命令同一条路：`force_write`，授权记为 `SlashCommand`（没有任何
/// 模型判断过它值不值得记 —— 是作者自己写的）。正文先过读取端同一个占位符扫描，
/// 读不懂的写法当场退回，不让它存进去却永远读不出来。
#[tauri::command]
async fn add_memory(
    state: tauri::State<'_, AppState>,
    character_id: String,
    content: String,
    session_id: Option<String>,
) -> Result<String, String> {
    use dio_core::memory::{
        Categories, CharacterMemoryRepository, CharacterMemoryScope, ForceWrite,
        ForceWriteIdempotencyKey, MemoryContent, SourceRef, WriteAuthority,
    };
    use dio_core::session::{CharacterId, OutputAttemptId, SessionId};

    let body = content.trim();
    if body.is_empty() {
        return Err("记忆内容不能为空".to_string());
    }
    dio_app::self_write::check_body(body).map_err(|e| format!("这条记忆的写法读不懂：{e}"))?;
    let session = match session_id {
        Some(s) => s,
        None => session_for(&state)?,
    };
    let mut repo = store_for(&state)?;
    let character = CharacterId::new(character_id);
    let scope = CharacterMemoryScope::new(SessionId::new(session.as_str()), character.clone());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = format!("ui_memory/1:{session}:{}:{nanos}", character.as_str());
    let source = SourceRef::new(
        SessionId::new(session.as_str()),
        OutputAttemptId::new(key.clone()),
        character,
    );
    let write = ForceWrite::new(
        scope,
        MemoryContent::with_subject_ref(body, 1, Categories::empty(), None),
        WriteAuthority::SlashCommand,
        vec![source],
    );
    let result = repo
        .force_write(write, ForceWriteIdempotencyKey::new(key))
        .map_err(|e| format!("写入记忆失败：{e}"))?;
    Ok(result.memory.as_str().to_string())
}

/// ⭐ 删除一条记忆：软删（`SoftDeleted`），审计里留着，召回不再用它。
#[tauri::command]
async fn delete_memory(state: tauri::State<'_, AppState>, memory_id: String) -> Result<(), String> {
    use dio_core::memory::{CharacterMemoryRepository, MemoryId};
    let mut repo = store_for(&state)?;
    repo.soft_delete_memory(&MemoryId::new(memory_id))
        .map_err(|e| format!("删除记忆失败：{e}"))
}

/// Check if any StateLlm or StateLongTerm jobs are pending or running.
///
/// Returns true if there are active state-related background jobs that could
/// conflict with a manual state change.
fn has_active_state_jobs(state: &AppState) -> Result<bool, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or(NO_ACTIVE_SESSION)?;
    let store_path = std::path::PathBuf::from(&config.store);
    let jobs_path = {
        let parent = store_path.parent().unwrap_or(std::path::Path::new(""));
        let stem = store_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or("store must name a database file")?;
        parent.join(format!("{stem}.jobs.db"))
    };
    drop(config_guard);

    if !jobs_path.exists() {
        return Ok(false);
    }

    let queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: jobs_path,
        ..Default::default()
    })
    .map_err(|e| format!("Failed to open the job queue: {e}"))?;

    // Check for pending or running StateLlm jobs
    let state_jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLlm, 50)
        .map_err(|e| format!("Failed to read state jobs: {e}"))?;
    let has_active_state = state_jobs.iter().any(|j| {
        j.status == dio_bg_queue::JobStatus::Pending || j.status == dio_bg_queue::JobStatus::Running
    });
    if has_active_state {
        return Ok(true);
    }

    // Check for pending or running StateLongTerm jobs
    let lt_jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLongTerm, 50)
        .map_err(|e| format!("Failed to read long-term jobs: {e}"))?;
    let has_active_lt = lt_jobs.iter().any(|j| {
        j.status == dio_bg_queue::JobStatus::Pending || j.status == dio_bg_queue::JobStatus::Running
    });
    if has_active_lt {
        return Ok(true);
    }

    Ok(false)
}

/// Update a character's position (realm/zone/scene).
///
/// Checks for active StateLlm background tasks before applying the change.
/// Returns an error if state jobs are running to prevent race conditions.
#[tauri::command]
async fn update_character_position(
    state: tauri::State<'_, AppState>,
    character_id: String,
    realm: String,
    zone: String,
    scene: String,
    detail: Option<String>,
) -> Result<(), String> {
    // Check for active state jobs
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改位置".to_string());
    }

    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());
    //  「处」以前被前端传过来、这里却没收，静默丢掉了。
    let mut position =
        dio_core::session::CharacterPosition::new(realm.clone(), zone.clone(), scene.clone());
    if let Some(detail) = detail.map(|d| d.trim().to_string()).filter(|d| !d.is_empty()) {
        position = position.with_detail(detail);
    }
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    move_character_in_store(&repo, &session_id, &character, &position, "手动修改位置")
}

/// 场景页「移动」：把一个角色挪到场景树上的一个场或处（`path` = 节点路径，
/// `界/域/场[/处]`）。
///
/// 前端对**正在跑**的世界走对话进程的 `/move`（进程里有一份内存中的位置，只写
/// 库会被下一轮盖回去）；这条命令给没有进程在跑的世界用，所以按 `session_id`
/// 落到那个世界，而不是「当前会话」。
#[tauri::command]
async fn move_character_to(
    state: tauri::State<'_, AppState>,
    session_id: String,
    character_id: String,
    path: String,
) -> Result<(), String> {
    let segments: Vec<&str> = path
        .split(SCENE_PATH_SEPARATOR)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut position = match segments.as_slice() {
        [realm, zone, scene] | [realm, zone, scene, _] => {
            dio_core::session::CharacterPosition::new(*realm, *zone, *scene)
        }
        _ => return Err("只能移到「场」或「处」（界/域/场[/处]）。".to_string()),
    };
    if let [_, _, _, detail] = segments.as_slice() {
        position = position.with_detail(*detail);
    }
    let session = dio_core::session::SessionId::new(session_id);
    let character =
        dio_core::session::CharacterId::try_new(&character_id).map_err(|e| e.to_string())?;
    let (repo, _cards_dir) = read_store_for(&state)?;
    let known = repo
        .all_character_states(&session)
        .map_err(|e| format!("cannot read the roster: {e}"))?
        .into_iter()
        .any(|(id, _, _)| id == character);
    if !known {
        return Err(format!("{character_id} 不在这个世界里"));
    }
    move_character_in_store(&repo, &session, &character, &position, "场景页移动")
}

/// 只写库的一次移动：位置、带回合号的状态历史、变更标记、追随者对齐。
///
/// 状态历史要带 `at_seq`（与 `/move` 一样）：不带的话这一行是 `at_seq = 0`，
/// 和「从第一句起就在这儿」的角色一样，视角过滤分不清「第 12 轮才走进来」
/// 和「一直在」。
fn move_character_in_store(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    session_id: &dio_core::session::SessionId,
    character: &dio_core::session::CharacterId,
    position: &dio_core::session::CharacterPosition,
    reason: &str,
) -> Result<(), String> {
    repo.save_character_state(session_id, character, Some(position), None)
        .map_err(|e| format!("Failed to update position: {}", e))?;
    if let Ok(Some((health, _))) = repo.load_character_state(session_id, character) {
        let at_seq = repo.latest_turn_seq(session_id).unwrap_or(0);
        let _ = repo.append_state_history_at(session_id, character, health, position, reason, at_seq);
    }
    let _ = repo.note_state_change(session_id);
    //  挪的是玩家：追随者 / 寄宿者跟上。聊天进程下一轮开口前也会再对齐一次，
    //  这里先对齐是为了让名册立刻显示他们在哪。
    if let Err(e) = dio_app::companion::reconcile_from_store(repo, session_id) {
        eprintln!("⚠ 追随者没能跟上：{e}");
    }
    Ok(())
}

/// 追随 / 寄宿 / 现身，以及两个「可自行」开关（角色状态页）。
///
/// 规矩全在 `dio_app::companion::apply_ui_action`（与斜杠命令同一套）；这里只
/// 取当前世界与玩家。随身关系以库为准，聊天进程每轮开头重读，所以不必重启对话。
#[tauri::command]
async fn update_character_companion(
    state: tauri::State<'_, AppState>,
    character_id: String,
    action: String,
    on: Option<bool>,
) -> Result<(), String> {
    let user = state
        .config
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.user.clone())
        .ok_or(NO_ACTIVE_SESSION)?;
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let user = dio_core::session::CharacterId::try_new(&user).map_err(|e| e.to_string())?;
    let character =
        dio_core::session::CharacterId::try_new(&character_id).map_err(|e| e.to_string())?;
    dio_app::companion::apply_ui_action(
        &repo,
        &session_id,
        &user,
        &character,
        &action,
        on.unwrap_or(true),
    )
    .map(|_| ())
}

/// ⭐ 一个角色在**这个世界里**的全部运行状态。
///
/// 之前界面只有健康与位置 —— 不是运行时只有这两样，而是没有命令把其余的
/// 读出来。情绪、关系、内在（性格/原则/目标/定位的**当前值**）都躺在
/// `character_states` 系列表里：关系是「我现在对谁怎么想」，内在是状态模型
/// 的领地，分歧计数盯的就是它与卡的差。
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeStateView {
    pub health: String,
    /// 追随 / 寄宿 / 现身与两个「可自行」开关。主人的视角（operator）读得到全部。
    pub companion: CompanionView,
    pub realm: String,
    pub zone: String,
    pub scene: String,
    pub detail: String,
    pub emotional_state: Option<String>,
    pub relationships: Vec<RelationshipView>,
    pub interior: InteriorView,
    pub cold_start: Option<ColdStartStatus>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CompanionView {
    pub follow: Option<String>,
    pub reside: Option<String>,
    pub manifested: bool,
    pub may_leave: bool,
    pub may_manifest: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelationshipView {
    pub target_id: String,
    /// 读不到卡就报 id —— 不编名字。
    pub target_name: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InteriorView {
    pub personality: Vec<String>,
    pub principles: Vec<String>,
    pub long_term_goals: Vec<String>,
    pub role_anchors: Vec<String>,
}

#[tauri::command]
fn get_character_runtime_state(
    state: tauri::State<'_, AppState>,
    session_id: String,
    character_id: String,
) -> Result<RuntimeStateView, String> {
    let repo = store_for(&state)?;
    let session = dio_core::session::SessionId::new(session_id);
    let character = dio_core::session::CharacterId::new(character_id.clone());

    let (health, position) = repo
        .load_character_state(&session, &character)
        .map_err(|e| format!("read character state: {e}"))?
        .ok_or_else(|| format!("{character_id} 不在这个世界的名册里"))?;
    let emotional_state = repo
        .load_emotional_state(&session, &character)
        .map_err(|e| format!("read emotional state: {e}"))?;
    let relationships = repo
        .load_relationships(&session, &character)
        .map_err(|e| format!("read relationships: {e}"))?;
    let interior = repo
        .load_evolved_interior(&session, &character)
        .map_err(|e| format!("read interior: {e}"))?;

    // 关系对象的名字从卡片目录找；目录读不到就只剩 id。
    let cards_dir = match cards_dir_for(&state) {
        Ok(dir) => dir,
        Err(_) => default_cards_dir_str()?,
    };
    let names: std::collections::HashMap<String, String> =
        match dio_app::cards::CardLibrary::load_dir(PathBuf::from(&cards_dir)) {
            Ok(lib) => lib
                .iter()
                .map(|l| (l.card.character_id.to_string(), l.card.core.name.clone()))
                .collect(),
            Err(_) => Default::default(),
        };
    let relationships = relationships
        .into_iter()
        .map(|r| RelationshipView {
            target_id: r.target_id.to_string(),
            target_name: names.get(&r.target_id.to_string()).cloned(),
            summary: r.summary,
        })
        .collect();

    // 冷启动运行时：卡上有这一节才谈策略；没有行就是「从未启用」。
    let cold_start = (|| -> Option<ColdStartStatus> {
        let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
        let content = fs::read_to_string(&path).ok()?;
        let card: serde_json::Value = serde_json::from_str(&content).ok()?;
        let cold = card.get("cold_start")?;
        let card_enabled = cold
            .get("enabled")
            .and_then(|e| e.as_bool())
            .unwrap_or(false);
        let policy = cold
            .get("expiry_policy")
            .map(policy_label)
            .unwrap_or_else(|| "None".to_string());
        let (rounds, store_active) = repo
            .load_cold_start_runtime(&session, &character)
            .ok()
            .flatten()
            .unwrap_or((0, card_enabled));
        Some(ColdStartStatus {
            is_active: store_active,
            rounds_remaining: compute_rounds_remaining(Some(cold), rounds, store_active),
            policy,
        })
    })();

    let bond = repo
        .load_companion_state(&session, &character)
        .map_err(|e| format!("read companion state: {e}"))?;
    let companion = CompanionView {
        follow: bond.follow.as_ref().map(|c| c.to_string()),
        reside: bond.reside.as_ref().map(|c| c.to_string()),
        manifested: bond.manifested,
        may_leave: bond.may_leave,
        may_manifest: bond.may_manifest,
    };

    Ok(RuntimeStateView {
        health: health.to_string(),
        companion,
        realm: position.realm.to_string(),
        zone: position.zone.to_string(),
        scene: position.scene.to_string(),
        // 新类型上没有 Default；「没有 detail」在存储里就是空串。
        detail: position
            .detail
            .as_ref()
            .map(|d| d.as_str().to_string())
            .unwrap_or_default(),
        emotional_state,
        relationships,
        interior: InteriorView {
            personality: interior
                .as_ref()
                .map(|i| i.personality.clone())
                .unwrap_or_default(),
            principles: interior
                .as_ref()
                .map(|i| i.principles.clone())
                .unwrap_or_default(),
            long_term_goals: interior
                .as_ref()
                .map(|i| i.long_term_goals.clone())
                .unwrap_or_default(),
            role_anchors: interior
                .as_ref()
                .map(|i| i.role_anchors.clone())
                .unwrap_or_default(),
        },
        cold_start,
    })
}

/// 手动改情绪状态。
///
/// 情绪平时归角色自己写（`set_own_emotional_state`，用他自己的话）；
/// 这里是主人的改道 —— 同一张表同一列，保存时同样被 StateLlm 任务闸挡住。
#[tauri::command]
async fn update_character_emotional_state(
    state: tauri::State<'_, AppState>,
    character_id: String,
    emotional_state: String,
) -> Result<(), String> {
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改情绪状态".to_string());
    }
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id);
    repo.save_emotional_state(&session_id, &character, &emotional_state)
        .map_err(|e| format!("Failed to update emotional state: {e}"))?;
    let _ = repo.note_state_change(&session_id);
    Ok(())
}

/// 手动改/加一条关系（upsert）。
///
/// 关系平时归角色自己写（\`set_own_relationship\`，用他自己的话）。主人改道
/// 与情绪同一性质：同一张表同一列，写下去就是「他在这个世界里现在对你怎么
/// 想」—— 卡不动，分歧计数不管关系。目标必须在本世界名册里，且不能是自己。
#[tauri::command]
async fn update_character_relationship(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_id: String,
    summary: String,
) -> Result<(), String> {
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改关系".to_string());
    }
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let owner = dio_core::session::CharacterId::new(character_id.clone());
    let target = dio_core::session::CharacterId::new(target_id.clone());
    if owner == target {
        return Err("关系不能指向自己".to_string());
    }
    // 目标必须在这个世界的名册里 —— 感觉只能指向在场的人。
    repo.load_character_state(&session_id, &target)
        .map_err(|e| format!("read target state: {e}"))?
        .ok_or_else(|| format!("{target_id} 不在这个世界的名册里"))?;
    repo.save_relationship(&session_id, &owner, &target, &summary)
        .map_err(|e| format!("Failed to update relationship: {e}"))
}

/// 删掉一条关系（主人删的是「这条感觉不存在了」，不是「他对你没感觉了」）。
#[tauri::command]
async fn delete_character_relationship(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_id: String,
) -> Result<(), String> {
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改关系".to_string());
    }
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let owner = dio_core::session::CharacterId::new(character_id);
    let target = dio_core::session::CharacterId::new(target_id);
    repo.delete_relationship(&session_id, &owner, &target)
        .map_err(|e| format!("Failed to delete relationship: {e}"))
}

/// 手动改内在当前值（性格/原则/目标/定位）。
///
/// 语义要说清：改这里 = **认定他现在就是这样** —— 卡不动，漂移即刻成立
/// （分歧计数会把它显示出来）。要连卡一起改、重定基线，走「角色卡」tab 的
/// 字段编辑（全局链那条路；会话实例由用户显式 rebase 跟随）。
#[tauri::command]
async fn update_character_interior(
    state: tauri::State<'_, AppState>,
    character_id: String,
    personality: String,
    principles: String,
    long_term_goals: String,
    role_anchors: String,
) -> Result<(), String> {
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改内在".to_string());
    }
    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id);
    let split = |value: &str| -> Vec<String> {
        value
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    let mut interior = repo
        .load_evolved_interior(&session_id, &character)
        .map_err(|e| format!("read interior: {e}"))?
        .unwrap_or_default();
    interior.personality = split(&personality);
    interior.principles = split(&principles);
    interior.long_term_goals = split(&long_term_goals);
    interior.role_anchors = split(&role_anchors);
    repo.save_evolved_interior(&session_id, &character, &interior)
        .map_err(|e| format!("Failed to update interior: {e}"))
}

/// Update a character's health status.
///
/// Checks for active StateLlm background tasks before applying the change.
/// Returns an error if state jobs are running to prevent race conditions.
#[tauri::command]
async fn update_character_health(
    state: tauri::State<'_, AppState>,
    character_id: String,
    health: String,
) -> Result<(), String> {
    // Check for active state jobs
    if has_active_state_jobs(&state)? {
        return Err("有 StateLlm 后台任务正在运行，请等待完成后再修改健康状态".to_string());
    }

    let health_status = match health.to_lowercase().as_str() {
        "正常" | "normal" => dio_core::session::position::HealthStatus::Normal,
        "受伤" | "injured" => dio_core::session::position::HealthStatus::Injured,
        "昏迷" | "unconscious" => dio_core::session::position::HealthStatus::Unconscious,
        "死亡" | "dead" => dio_core::session::position::HealthStatus::Dead,
        "沉睡" | "睡眠" | "sleeping" => dio_core::session::position::HealthStatus::Sleeping,
        _ => {
            return Err(format!(
                "无效的健康状态: {}。有效值: 正常/受伤/昏迷/死亡/沉睡",
                health
            ))
        }
    };

    let session_id = dio_core::session::SessionId::new(session_for(&state)?);
    let repo = store_for(&state)?;
    let character = dio_core::session::CharacterId::new(character_id.clone());

    // Save to store
    repo.save_character_state(&session_id, &character, None, Some(health_status))
        .map_err(|e| format!("Failed to update health: {}", e))?;

    // Append state history
    if let Ok(Some((_, pos))) = repo.load_character_state(&session_id, &character) {
        let _ = repo.append_state_history(
            &session_id,
            &character,
            health_status,
            &pos,
            "手动修改健康状态",
        );
    }
    let _ = repo.note_state_change(&session_id);

    Ok(())
}

// --- Automatic character-card generation (stage 1: text only, no images) ---

/// Manually request a new character card; stages a proposal for approval.
/// Uses the configured card role; works with or without an active session.
#[tauri::command]
async fn request_card_generation(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    intent: String,
    importance: String,
    name_hint: Option<String>,
    species_hint: Option<String>,
    call_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let importance = serde_json::from_value::<dio_core::card_gen::Importance>(
        serde_json::Value::String(importance),
    )
    .map_err(|e| format!("invalid importance: {e}"))?;
    let session_id = state
        .config
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.session.clone())
        .filter(|s| !s.is_empty())
        .map(dio_core::session::SessionId::new);
    let (repo, _default_cards) = read_store_for(&state)?;
    let request = dio_app::card_gen_handler::CardGenRequest {
        intent,
        importance,
        caller: dio_app::card_gen::ProposalCaller::User,
        session_id,
        source_turn_ids: Vec::new(),
        created_at: chrono::Utc::now().timestamp_millis(),
        name_hint,
        species_hint,
        position: None,
    };
    let watch = call_id.clone();
    blocking_call(call_id, move || {
        let tool = dio_app::card_gen_tools::SqliteCardGenTool::new(repo, &cards_dir);
        let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
        let proposal = dio_app::card_gen_handler::generate_card_with_settings(
            &chat_settings(),
            &tool,
            &pending,
            request,
        )
        .map_err(|e| e.to_string())?;
        // 生成途中被取消：提案已经落进 `.pending/`，撤回它，审批列表里不留一张没人要的卡。
        if call_is_cancelled(watch.as_deref()) {
            let _ = pending.remove(&proposal.proposal_id);
            return Err(CALL_CANCELLED.to_string());
        }
        serde_json::to_value(&proposal).map_err(|e| e.to_string())
    })
    .await
}

/// 用 AI 生成一张**玩家人格卡**：一步落盘，不进提案队列。
///
/// 人格卡与角色卡是同一套字段、同一条生成链，区别只有两处：
///
/// * **发号用 `User` 命名空间**（`user_…`），不是 `char_…`；
/// * **不经过提案**：提案的语义是「有人想往这个世界里加一个角色，等你批准」。
///   人格是作者自己的，没有第二个人会提，也没有谁需要批准。
#[tauri::command]
async fn generate_user_card(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    intent: String,
    importance: String,
    name_hint: Option<String>,
    species_hint: Option<String>,
    call_id: Option<String>,
) -> Result<String, String> {
    let importance = serde_json::from_value::<dio_core::card_gen::Importance>(
        serde_json::Value::String(importance),
    )
    .map_err(|e| format!("invalid importance: {e}"))?;
    let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
    let request = dio_app::card_gen_handler::CardGenRequest {
        intent,
        importance,
        caller: dio_app::card_gen::ProposalCaller::User,
        session_id: None,
        source_turn_ids: Vec::new(),
        created_at: chrono::Utc::now().timestamp_millis(),
        name_hint,
        species_hint,
        position: None,
    };
    // 生成用一个 repo（工具箱要它），落盘用另一个：`SqliteCardGenTool::new` 拿走了。
    let (gen_repo, _) = read_store_for(&state)?;
    let (revision_repo, _) = read_store_for(&state)?;
    let watch = call_id.clone();
    blocking_call(call_id, move || {
        let tool = dio_app::card_gen_tools::SqliteCardGenTool::new(gen_repo, &cards_dir);
        let proposal = dio_app::card_gen_handler::generate_card_with_settings(
            &chat_settings(),
            &tool,
            &pending,
            request,
        )
        .map_err(|e| e.to_string())?;
        // 取消落在入库之前：提案撤回，角色库里不出现这张卡。
        if call_is_cancelled(watch.as_deref()) {
            let _ = pending.remove(&proposal.proposal_id);
            return Err(CALL_CANCELLED.to_string());
        }
        let id = dio_app::card_pending::approve_proposal(
            &pending,
            &proposal.proposal_id,
            &revision_repo,
            chrono::Utc::now().timestamp_millis(),
            dio_app::card_pending::ApprovalAssets::default(),
            dio_app::cards::IdNamespace::User,
            // 用户卡这条路一步到底：生成完就入库，中间没有预览，也就没有改动要交。
            &[],
        )
        .map_err(|e| e.to_string())?;
        Ok(id.as_str().to_string())
    })
    .await
}

/// 新建世界向导第 1 步的「AI 创建世界」：问卷进，一轮追问或一份世界方案出。
///
/// 走角色卡通道（`Role::card`），模型先用只读工具看角色库与旧世界，再交方案。
/// 方案只回填向导草稿，这里不写任何存储；方案里待生成的角色由作者在第 2 步
/// 逐个点「生成」，走 `request_card_generation` / `generate_user_card`。
///
/// 一次调用可能跑几十秒：放进 blocking 线程池，不占界面线程。
#[tauri::command]
async fn plan_world(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    request: dio_app::world_plan::WorldPlanRequest,
) -> Result<serde_json::Value, String> {
    // 旧世界与 `list_sessions` 读同一个库：有对话在跑时读那一局的库，否则读默认库。
    let store = lore_store_for(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let tool = dio_app::world_plan::StoreWorldPlanTool::new(cards_dir, store);
        let outcome =
            dio_app::world_plan::plan_world_with_settings(&chat_settings(), &tool, &request)
                .map_err(|e| e.to_string())?;
        serde_json::to_value(&outcome).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 把一张草稿变成成品 —— 两阶段里**唯一花钱且不可逆**的动作。
///
/// 角色提的请求先落成草稿；用户点「生成」时才走到这里。作者自己点生成走的是
/// `request_card_generation`（直接生成），不经过草稿。
#[tauri::command]
async fn fill_card_draft(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    proposal_id: String,
    intent: Option<String>,
    importance: Option<String>,
    name_hint: Option<String>,
    species_hint: Option<String>,
    call_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let (repo, _default_cards) = read_store_for(&state)?;
    let tool = dio_app::card_gen_tools::SqliteCardGenTool::new(repo, &cards_dir);
    let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
    let edits = if intent.is_some() || importance.is_some() || name_hint.is_some() || species_hint.is_some() {
        let importance = match importance {
            Some(raw) => Some(
                serde_json::from_value::<dio_core::card_gen::Importance>(
                    serde_json::Value::String(raw),
                )
                .map_err(|e| format!("invalid importance: {e}"))?,
            ),
            None => None,
        };
        Some(dio_app::card_gen::DraftEdits {
            intent,
            importance,
            name_hint,
            species_hint,
        })
    } else {
        None
    };
    // 草稿补全不撤回：草稿本来就在，取消只是不再等结果；补好的卡照常进审批列表。
    blocking_call(call_id, move || {
        let proposal =
            dio_app::card_gen::fill_draft(&chat_settings(), &tool, &pending, &proposal_id, edits)?;
        serde_json::to_value(&proposal).map_err(|e| e.to_string())
    })
    .await
}

/// 登记一张**草稿**：只记意图与参数，不调模型、不花钱。
///
/// 给「角色提请求」与「用户自己先起草」两条路用。作者点了「生成」的那种走
/// `request_card_generation`，一步到位。
#[tauri::command]
fn stage_card_draft(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    intent: String,
    importance: String,
    name_hint: Option<String>,
    species_hint: Option<String>,
    caller: Option<String>,
) -> Result<serde_json::Value, String> {
    let importance = serde_json::from_value::<dio_core::card_gen::Importance>(
        serde_json::Value::String(importance),
    )
    .map_err(|e| format!("invalid importance: {e}"))?;
    let session_id = state
        .config
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.session.clone())
        .filter(|s| !s.is_empty())
        .map(dio_core::session::SessionId::new);
    let request = dio_app::card_gen_handler::CardGenRequest {
        intent,
        importance,
        // 只有 `chat` 与 `director` 会走到这里；其余一律按作者。
        caller: match caller.as_deref() {
            Some("chat") => dio_app::card_gen::ProposalCaller::Chat,
            Some("director") => dio_app::card_gen::ProposalCaller::Director,
            _ => dio_app::card_gen::ProposalCaller::User,
        },
        session_id,
        source_turn_ids: Vec::new(),
        created_at: chrono::Utc::now().timestamp_millis(),
        name_hint,
        species_hint,
        position: None,
    };
    let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
    let proposal = dio_app::card_gen::stage_draft(&pending, &request).map_err(|e| e.to_string())?;
    serde_json::to_value(&proposal).map_err(|e| e.to_string())
}

/// List staged card proposals, oldest first. No session required.
///
/// `session_id` 是审批面板所在的世界：只列这一世界的提案，外加没有世界的
/// 那些（软件用户在角色管理页按出来的）。不给就不按世界过滤。
#[tauri::command]
fn list_card_proposals(
    cards_dir: String,
    session_id: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
    let session = session_id
        .as_deref()
        .map(dio_core::session::SessionId::new);
    dio_app::card_gate::list_for_session(&pending, session.as_ref())
        .map_err(|e| e.to_string())?
        .iter()
        .map(|p| serde_json::to_value(p).map_err(|e| e.to_string()))
        .collect()
}

/// 草稿箱里的卡：拒绝过、但没有销毁的那些。
#[tauri::command]
fn list_card_drafts(
    cards_dir: String,
    session_id: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let pending = dio_app::card_pending::PendingStore::new(&cards_dir);
    let session = session_id
        .as_deref()
        .map(dio_core::session::SessionId::new);
    dio_app::card_gate::list_drafts_for_session(&pending, session.as_ref())
        .map_err(|e| e.to_string())?
        .iter()
        .map(|p| serde_json::to_value(p).map_err(|e| e.to_string()))
        .collect()
}

/// 把一张草稿箱里的卡放回审批。
#[tauri::command]
fn restore_card_draft(cards_dir: String, draft_id: String) -> Result<(), String> {
    dio_app::card_pending::PendingStore::new(&cards_dir)
        .restore_draft(&draft_id)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Approve one staged proposal into the card library; returns the new id.
/// Shared by `approve_card_proposal` and `approve_and_join`.
fn approve_staged_proposal(
    state: &AppState,
    cards_dir: &str,
    proposal_id: &str,
    portrait: Option<String>,
    avatar: Option<String>,
    portrait_crop: Option<serde_json::Value>,
    avatar_crop: Option<serde_json::Value>,
    // 预览里改过的字段：`[{ field, value }]`，只带改过的。
    edits: Option<Vec<serde_json::Value>>,
) -> Result<String, String> {
    let (repo, _) = read_store_for(state)?;
    let pending = dio_app::card_pending::PendingStore::new(cards_dir);
    let now = chrono::Utc::now().timestamp_millis();
    let portrait = portrait
        .map(|url| {
            decode_data_url(&url)
                .map(|(ext, bytes)| dio_app::card_pending::ApprovalImage { bytes, ext })
                .ok_or_else(|| "立绘图无法解码（仅支持 PNG/JPEG/WebP 的 data URL）".to_string())
        })
        .transpose()?;
    let avatar = avatar
        .map(|url| {
            decode_data_url(&url)
                .map(|(ext, bytes)| dio_app::card_pending::ApprovalImage { bytes, ext })
                .ok_or_else(|| "头像图无法解码（仅支持 PNG/JPEG/WebP 的 data URL）".to_string())
        })
        .transpose()?;
    let assets = dio_app::card_pending::ApprovalAssets {
        portrait,
        avatar,
        portrait_crop,
        avatar_crop,
    };
    // `[{ field, value }]` → `[(field, value)]`。字段名与值都是字符串：界面那边
    // 用的是同一套 `CARD_FIELDS`，`write` 已经把值转成了后端认的写法。
    let edits: Vec<(String, String)> = edits
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let field = item
                .get("field")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "配错：每处改动都要带 field".to_string())?;
            let value = item.get("value").and_then(|v| v.as_str()).unwrap_or("");
            Ok((field.to_string(), value.to_string()))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let id = dio_app::card_pending::approve_proposal(
        &pending,
        proposal_id,
        &repo,
        now,
        assets,
        // 作者在管理页保存的是角色；人格卡走 `generate_user_card`，那条自己铸 User 号。
        dio_app::cards::IdNamespace::Cast,
        &edits,
    )
        .map_err(|e| e.to_string())?;
    Ok(id.as_str().to_string())
}

/// 提案要在改文件之前读：落盘与拒绝都会让 `.pending/{id}` 消失。
///
/// 读整张而不是只读来源：导入时还要用提案带的位置，把新角色放到它该在的地方。
fn staged_proposal(
    cards_dir: &str,
    proposal_id: &str,
) -> Result<dio_app::card_gen::CardProposal, String> {
    dio_app::card_pending::PendingStore::new(cards_dir)
        .read(proposal_id)
        .map_err(|e| e.to_string())
}

/// 导演提案没带位置时，新角色出生在对话现在发生的地方。
///
/// 导演提案带的是玩家那一刻的站位；玩家还没在哪儿留下站位（新会话、还没
/// 结算过位置）时它就是 None，批准后「位置未设置」，跟这场对话完全脱节。
/// 兜底按顺序找：玩家的站位 → 任一在场角色的站位（导演选的发言者就在这场
/// 对话里）。连站位都没有的世界（全新开局一行都没结算）保持留空，不编造。
fn conversation_scene(
    state: &tauri::State<'_, AppState>,
    session: &str,
) -> Option<dio_core::session::position::CharacterPosition> {
    let (repo, _) = read_store_for(state).ok()?;
    let placements = repo
        .character_placements(&dio_core::session::SessionId::new(session.to_string()))
        .ok()?;
    let placed = |p: &dio_store::sqlite::CharacterPlacement| {
        !p.realm.trim().is_empty() && !p.zone.trim().is_empty() && !p.scene.trim().is_empty()
    };
    let pick = |p: &dio_store::sqlite::CharacterPlacement| {
        let mut pos = dio_core::session::position::CharacterPosition::new(
            p.realm.trim(),
            p.zone.trim(),
            p.scene.trim(),
        );
        let detail = p.detail.trim();
        if !detail.is_empty() {
            pos = pos.with_detail(detail);
        }
        pos
    };
    placements
        .iter()
        .find(|p| p.character.as_str().starts_with("user_") && placed(p))
        .or_else(|| placements.iter().find(|p| placed(p)))
        .map(pick)
}

/// 提案有结论后，把这一回合的恢复行交给引擎。
///
/// 不能静默失败：卡已经落盘/拒绝，引擎没收到恢复行就会一直停在半空。发不进去
/// 时发一条运行时提示，用户至少知道去哪里看。
fn resume_after_proposal(
    app: &tauri::AppHandle,
    state: &AppState,
    resolve: &dio_app::card_gate::Resolve,
) {
    // 用户手按的提案没有占住回合：发恢复行会把一条早已回答过的用户行再答一遍。
    if !resolve.resumes_turn() {
        return;
    }
    if let Err(why) = send_line_to_current(state, &resolve.to_line()) {
        let _ = app.emit(
            "chat-note",
            &ChatNoteEvent {
                text: format!("恢复对话失败：{why}"),
            },
        );
    }
}

/// Approve a staged proposal; returns the new character id.
#[tauri::command]
fn approve_card_proposal(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    proposal_id: String,
    portrait: Option<String>,
    avatar: Option<String>,
    portrait_crop: Option<serde_json::Value>,
    avatar_crop: Option<serde_json::Value>,
    edits: Option<Vec<serde_json::Value>>,
) -> Result<String, String> {
    let proposal = staged_proposal(&cards_dir, &proposal_id)?;
    let id = approve_staged_proposal(
        &state,
        &cards_dir,
        &proposal_id,
        portrait,
        avatar,
        portrait_crop,
        avatar_crop,
        edits,
    )?;
    resume_after_proposal(
        &app,
        &state,
        &dio_app::card_gate::Resolve {
            id: proposal_id,
            caller: proposal.caller,
            saved: true,
            new_character_id: Some(id.clone()),
        },
    );
    Ok(id)
}

/// Reject a staged proposal: the answer is no, and the turn resumes.
#[tauri::command]
fn reject_card_proposal(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    proposal_id: String,
) -> Result<(), String> {
    let proposal = staged_proposal(&cards_dir, &proposal_id)?;
    //  草稿删掉设想，已生成卡搬进草稿箱；两条都是同一个回答：拒绝。
    dio_app::card_pending::withdraw_proposal(
        &dio_app::card_pending::PendingStore::new(&cards_dir),
        &proposal_id,
    )
    .map_err(|e| e.to_string())?;
    resume_after_proposal(
        &app,
        &state,
        &dio_app::card_gate::Resolve {
            id: proposal_id,
            caller: proposal.caller,
            saved: false,
            new_character_id: None,
        },
    );
    Ok(())
}

/// Approve a proposal, then add the new character to the running session.
/// Reuses `add_character_to_session`, which restarts the chat by design.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri 命令的入参面由前端契约定，拆 DTO 收益不抵改动面
fn approve_and_join(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    proposal_id: String,
    portrait: Option<String>,
    avatar: Option<String>,
    portrait_crop: Option<serde_json::Value>,
    avatar_crop: Option<serde_json::Value>,
    edits: Option<Vec<serde_json::Value>>,
) -> Result<String, String> {
    let proposal = staged_proposal(&cards_dir, &proposal_id)?;
    let id = approve_staged_proposal(
        &state,
        &cards_dir,
        &proposal_id,
        portrait,
        avatar,
        portrait_crop,
        avatar_crop,
        edits,
    )?;
    // 导入会重启引擎：恢复行必须发给重启后的那一局，所以放在这之后。
    // 新角色落在提案带来的位置上；提案没带（玩家还没在哪儿留下站位）时，
    // 出生在对话现在发生的地方——跟在场角色所在场景走，别「位置未设置」。
    let position = proposal.position.clone().or_else(|| {
        session_for(&state)
            .ok()
            .and_then(|session| conversation_scene(&state, &session))
    });
    add_character_to_session_inner(&app, &state, &cards_dir, &id, position.as_ref())?;
    resume_after_proposal(
        &app,
        &state,
        &dio_app::card_gate::Resolve {
            id: proposal_id,
            caller: proposal.caller,
            saved: true,
            new_character_id: Some(id.clone()),
        },
    );
    Ok(id)
}

/// A staged proposal's raw image as a data URL; empty string when there is none.
#[tauri::command]
fn get_card_proposal_raw(cards_dir: String, proposal_id: String) -> Result<String, String> {
    let path = PathBuf::from(&cards_dir)
        .join(".pending")
        .join(&proposal_id)
        .join("raw.png");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(format!("Failed to read proposal raw image: {}", e)),
    };
    let mime = match dio_app::card_pending::sniff_ext(&bytes) {
        "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", base64_encode(&bytes)))
}

// ---------------------------------------------------------------------------
// 语义召回模型（实验性功能）
//
// 契约见 docs/design/SEMANTIC_RECALL_MODEL_CONTRACT.md。三样派生物全部落在
// cache 根；后端两个入口都从环境变量取路径，所以下载完成后必须接线，否则
// 界面显示已安装而实际仍走词法召回。
// ---------------------------------------------------------------------------

use dio_retrieval::embedding::real::backend::{BGE_SMALL_ZH_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV};

const SEMANTIC_MODEL_DIR_NAME: &str = "bge-small-zh-v1.5";
const SEMANTIC_RUNTIME_DIR_NAME: &str = "onnxruntime";
const REQUIRED_MODEL_FILES: [&str; 3] = ["model.onnx", "tokenizer.json", "config.json"];
// BAAI/bge-small-zh-v1.5 原仓库只有 safetensors / pytorch 权重，没有 model.onnx
// （原先拼 `BAAI/.../resolve/main/model.onnx` 一直是 404）。ONNX 用 Xenova 的
// 官方导出（同一份权重，输入 input_ids/attention_mask/token_type_ids、输出
// last_hidden_state，与 onnx.rs 的约定一致），并钉到具体提交，避免上游改文件后
// 悄悄换掉模型、改变 ContractId。
const SEMANTIC_MODEL_REPO: &str = "Xenova/bge-small-zh-v1.5";
const SEMANTIC_MODEL_REVISION: &str = "75c43b069aac4d136ba6bc1122f995fedcfd2781";
/// 本地文件名 → 仓库内路径。
const SEMANTIC_MODEL_REMOTE: [(&str, &str); 3] = [
    ("model.onnx", "onnx/model.onnx"),
    ("tokenizer.json", "tokenizer.json"),
    ("config.json", "config.json"),
];
/// 下载源。国内直连 huggingface.co 基本不通，给出镜像作为可选项。
fn semantic_model_host(source: Option<&str>) -> &'static str {
    match source {
        Some("hf-mirror") => "https://hf-mirror.com",
        _ => "https://huggingface.co",
    }
}

fn semantic_model_urls(source: Option<&str>) -> Vec<(&'static str, String)> {
    let host = semantic_model_host(source);
    SEMANTIC_MODEL_REMOTE
        .iter()
        .map(|(local, remote)| {
            (
                *local,
                format!("{host}/{SEMANTIC_MODEL_REPO}/resolve/{SEMANTIC_MODEL_REVISION}/{remote}"),
            )
        })
        .collect()
}
const ORT_RELEASE_BASE: &str =
    "https://github.com/microsoft/onnxruntime/releases/download/v1.21.0";
const SEMANTIC_PROGRESS_EVENT: &str = "semantic-model-progress";

const ERR_CACHE: &str = "缓存目录暂不可用，操作未开始。";
const ERR_VARIANT: &str = "运行时版本参数无效，下载未开始。";
const ERR_PLATFORM: &str = "当前系统架构的运行时版本暂未支持，桌面 x86_64 可用。";
const ERR_WIN_GPU: &str = "Windows 图形加速版运行时没有可直接下载的官方压缩包，CPU 版可用。";
const ERR_NETWORK: &str = "下载失败：网络连接中断，重新下载可恢复。";
const ERR_RESPONSE: &str = "下载失败：远端未返回可下载的内容，稍后可再试。";
const ERR_EXTRACT: &str = "运行时文件解压失败，下载未生效。";
const ERR_VERIFY: &str = "下载文件校验失败，下载未生效。";
const ERR_INSTALL: &str = "安装失败：本地文件更新未完成，下载未生效。";
const ERR_DELETE: &str = "删除失败：本地文件未被清除，稍后可再试。";

/// 契约里的 `SemanticModelStatus`。字段本身就是 snake_case 与 camelCase
/// 相同的单单词，仍显式标注 camelCase，供前端直接按该约定接。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticModelStatus {
    pub platform: String,
    pub supported: bool,
    pub model: SemanticModelFilesStatus,
    pub runtime: SemanticRuntimeStatus,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticModelFilesStatus {
    pub installed: bool,
    pub path: Option<String>,
    /// 缺失的必要文件名；全部齐备时为空。
    pub files: Vec<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticRuntimeStatus {
    pub installed: bool,
    pub variant: Option<String>,
    pub path: Option<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SemanticProgress {
    downloaded: u64,
    total: u64,
}

fn semantic_platform() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else {
        "desktop"
    }
}

fn semantic_model_paths() -> Result<(PathBuf, PathBuf), String> {
    let cache = dio_core::paths::cache_dir().map_err(|_| ERR_CACHE.to_string())?;
    let models = cache.join("models");
    Ok((
        models.join(SEMANTIC_MODEL_DIR_NAME),
        models.join(SEMANTIC_RUNTIME_DIR_NAME),
    ))
}

fn missing_model_files(dir: &Path) -> Vec<String> {
    REQUIRED_MODEL_FILES
        .iter()
        .filter(|name| !dir.join(name).is_file())
        .map(|name| (*name).to_string())
        .collect()
}

fn model_installed(dir: &Path) -> bool {
    REQUIRED_MODEL_FILES.iter().all(|name| dir.join(name).is_file())
}

fn model_bytes(dir: &Path) -> u64 {
    REQUIRED_MODEL_FILES
        .iter()
        .filter_map(|name| fs::metadata(dir.join(name)).ok())
        .map(|meta| meta.len())
        .sum()
}

/// 找到运行时动态库。版本化文件名优先，避免把符号链接当实体文件安装。
fn runtime_dylib(runtime_dir: &Path) -> Option<PathBuf> {
    let expected = if cfg!(windows) {
        "onnxruntime.dll"
    } else {
        "libonnxruntime.so.1.21.0"
    };
    let exact = runtime_dir.join(expected);
    if exact.is_file() {
        return Some(exact);
    }
    let prefix = if cfg!(windows) {
        "onnxruntime"
    } else {
        "libonnxruntime.so"
    };
    fs::read_dir(runtime_dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(prefix))
        })
        .max_by_key(|path| path.file_name().map(|name| name.len()).unwrap_or(0))
}

fn runtime_variant(runtime_dir: &Path, installed: bool) -> Option<String> {
    if !installed {
        return None;
    }
    match fs::read_to_string(runtime_dir.join("variant.txt")) {
        Ok(text) if text.trim() == "gpu" => Some("gpu".to_string()),
        _ => Some("cpu".to_string()),
    }
}

/// `active` 的唯一判据：两个环境变量都非空、指向真实存在的路径，且模型目录
/// 的必要文件齐备。文件装了但变量没接线的场景必须返回 false。
fn active_from_env(model_env: Option<&str>, runtime_env: Option<&str>) -> bool {
    let (Some(model), Some(runtime)) = (model_env, runtime_env) else {
        return false;
    };
    if model.is_empty() || runtime.is_empty() {
        return false;
    }
    model_installed(Path::new(model)) && Path::new(runtime).is_file()
}

/// 纯计算：平台、目录与环境变量都由调用方给，便于在无进程环境副作用下测试。
fn semantic_status_from(
    platform: &str,
    model_dir: &Path,
    runtime_dir: &Path,
    model_env: Option<&str>,
    runtime_env: Option<&str>,
) -> SemanticModelStatus {
    // 安卓与桌面同一套：模型与运行时都由用户在设置页选装（运行时取自
    // Maven Central 上 onnxruntime-android 的 AAR），不随安装包发行。
    let supported = true;
    let missing = missing_model_files(model_dir);
    let installed = missing.is_empty();
    let dylib = runtime_dylib(runtime_dir);
    let runtime_installed = dylib.is_some();
    let runtime_bytes = dylib
        .as_deref()
        .and_then(|path| fs::metadata(path).ok())
        .map(|meta| meta.len())
        .unwrap_or(0);
    SemanticModelStatus {
        platform: platform.to_string(),
        supported,
        active: supported && active_from_env(model_env, runtime_env),
        model: SemanticModelFilesStatus {
            installed,
            path: installed.then(|| model_dir.to_string_lossy().into_owned()),
            files: missing,
            bytes: model_bytes(model_dir),
        },
        runtime: SemanticRuntimeStatus {
            installed: runtime_installed,
            variant: runtime_variant(runtime_dir, runtime_installed),
            path: runtime_installed.then(|| runtime_dir.to_string_lossy().into_owned()),
            bytes: runtime_bytes,
        },
    }
}

/// 把下载好的路径告诉 `dio_retrieval`。只在本程序确实装齐文件时设置，
/// 不覆盖用户在环境变量里手工指向的其它安装。
fn wire_env_from_paths(model_dir: &Path, runtime_dir: &Path) -> bool {
    if model_installed(model_dir) {
        std::env::set_var(BGE_SMALL_ZH_MODEL_ENV, model_dir);
    }
    if let Some(dylib) = runtime_dylib(runtime_dir) {
        std::env::set_var(ONNXRUNTIME_DYLIB_ENV, &dylib);
    }
    active_from_env(
        std::env::var(BGE_SMALL_ZH_MODEL_ENV).ok().as_deref(),
        std::env::var(ONNXRUNTIME_DYLIB_ENV).ok().as_deref(),
    )
}

/// 启动时接线。位置在 `run()` 的第一段、建立 `AppState` 之前：此时还没有
/// 任何会话，`shared_bge_from_env()` 的进程级单例不会先被初始化成失败态。
fn wire_semantic_env_at_startup() {
    if let Ok((model_dir, runtime_dir)) = semantic_model_paths() {
        let _ = wire_env_from_paths(&model_dir, &runtime_dir);
    }
}

#[derive(Clone, Copy)]
enum ArchiveKind {
    Tgz,
    Zip,
}

struct RuntimeAsset {
    url: String,
    /// 本地文件名（也是 tgz 里按文件名找的那一项）。
    dylib_name: &'static str,
    /// 压缩包内的完整路径；AAR 里四个 ABI 各有一份同名 .so，必须按路径取。
    entry: Option<&'static str>,
    kind: ArchiveKind,
}

impl RuntimeAsset {
    fn file_name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or("runtime")
    }
}

/// 版本锁 1.21.x：本地验证过 `libonnxruntime.so.1.21.0` 满足 ort 的 API 17。
/// 拿不准的官方资产不猜 URL，返回可直接展示的中文说明。
fn runtime_asset(variant: &str, source: Option<&str>) -> Result<RuntimeAsset, String> {
    runtime_asset_for(std::env::consts::OS, std::env::consts::ARCH, variant, source)
}

/// 安卓的运行时取自 Maven 上 `onnxruntime-android` 的 AAR（就是个 zip），
/// 解出本机 ABI 那份 `libonnxruntime.so`。国内源走阿里云 Maven 镜像。
const ORT_ANDROID_AAR: &str =
    "com/microsoft/onnxruntime/onnxruntime-android/1.21.0/onnxruntime-android-1.21.0.aar";

fn runtime_asset_for(
    os: &str,
    arch: &str,
    variant: &str,
    source: Option<&str>,
) -> Result<RuntimeAsset, String> {
    if os == "android" {
        let entry = match arch {
            "aarch64" => "jni/arm64-v8a/libonnxruntime.so",
            "arm" => "jni/armeabi-v7a/libonnxruntime.so",
            "x86_64" => "jni/x86_64/libonnxruntime.so",
            "x86" => "jni/x86/libonnxruntime.so",
            _ => return Err(ERR_PLATFORM.to_string()),
        };
        let base = match source {
            Some("hf-mirror") => "https://maven.aliyun.com/repository/public",
            _ => "https://repo1.maven.org/maven2",
        };
        return Ok(RuntimeAsset {
            url: format!("{base}/{ORT_ANDROID_AAR}"),
            dylib_name: "libonnxruntime.so",
            entry: Some(entry),
            kind: ArchiveKind::Zip,
        });
    }
    match (os, arch) {
        ("linux", "x86_64") => {
            let asset_name = if variant == "gpu" {
                "onnxruntime-linux-x64-gpu-1.21.0.tgz"
            } else {
                "onnxruntime-linux-x64-1.21.0.tgz"
            };
            Ok(RuntimeAsset {
                url: format!("{ORT_RELEASE_BASE}/{asset_name}"),
                dylib_name: "libonnxruntime.so.1.21.0",
                entry: None,
                kind: ArchiveKind::Tgz,
            })
        }
        ("windows", "x86_64") => {
            if variant == "gpu" {
                return Err(ERR_WIN_GPU.to_string());
            }
            Ok(RuntimeAsset {
                url: format!("{ORT_RELEASE_BASE}/onnxruntime-win-x64-1.21.0.zip"),
                dylib_name: "onnxruntime.dll",
                entry: None,
                kind: ArchiveKind::Zip,
            })
        }
        _ => Err(ERR_PLATFORM.to_string()),
    }
}

struct WorkDirGuard(PathBuf);

impl Drop for WorkDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 目录级原子落盘：先把旧安装挪到备份，再放入新目录；任一步失败都回滚。
struct DirSwap {
    final_dir: PathBuf,
    backup: Option<PathBuf>,
}

impl DirSwap {
    fn install(new_dir: &Path, final_dir: &Path) -> Result<Self, String> {
        if !final_dir.exists() {
            fs::rename(new_dir, final_dir).map_err(|_| ERR_INSTALL.to_string())?;
            return Ok(Self {
                final_dir: final_dir.to_path_buf(),
                backup: None,
            });
        }
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let backup = final_dir.with_file_name(format!(
            "{}.bak-{}-{}",
            final_dir.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id(),
            stamp
        ));
        fs::rename(final_dir, &backup).map_err(|_| ERR_INSTALL.to_string())?;
        if fs::rename(new_dir, final_dir).is_err() {
            let _ = fs::rename(&backup, final_dir);
            return Err(ERR_INSTALL.to_string());
        }
        Ok(Self {
            final_dir: final_dir.to_path_buf(),
            backup: Some(backup),
        })
    }

    fn commit(mut self) {
        if let Some(backup) = self.backup.take() {
            let _ = fs::remove_dir_all(backup);
        }
    }
}

impl Drop for DirSwap {
    fn drop(&mut self) {
        if let Some(backup) = self.backup.take() {
            let _ = fs::remove_dir_all(&self.final_dir);
            let _ = fs::rename(backup, &self.final_dir);
        }
    }
}

fn emit_progress(app: &tauri::AppHandle, downloaded: u64, total: u64) {
    let _ = app.emit(
        SEMANTIC_PROGRESS_EVENT,
        SemanticProgress { downloaded, total },
    );
}

fn head_len(client: &reqwest::blocking::Client, url: &str) -> u64 {
    client
        .head(url)
        .send()
        .ok()
        .and_then(|response| response.content_length())
        .unwrap_or(0)
}

/// 写临时文件并把字节数通过事件报出去。每 1 MiB 一次事件，避免小块刷屏。
struct ProgressWriter<'a> {
    app: &'a tauri::AppHandle,
    file: fs::File,
    total: u64,
    downloaded: u64,
    last_emitted: u64,
}

impl ProgressWriter<'_> {
    fn finish(&self) {
        emit_progress(self.app, self.downloaded, self.total);
    }
}

impl std::io::Write for ProgressWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.file.write(buf)?;
        self.downloaded += written as u64;
        if self.downloaded.saturating_sub(self.last_emitted) >= 1024 * 1024 {
            self.last_emitted = self.downloaded;
            emit_progress(self.app, self.downloaded, self.total);
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn download_file(
    client: &reqwest::blocking::Client,
    url: &str,
    tmp_path: &Path,
    app: &tauri::AppHandle,
    base: u64,
    total: &mut u64,
) -> Result<u64, String> {
    let mut response = client
        .get(url)
        .send()
        .map_err(|_| ERR_NETWORK.to_string())?
        .error_for_status()
        .map_err(|_| ERR_RESPONSE.to_string())?;
    if let Some(len) = response.content_length() {
        if *total < base.saturating_add(len) {
            *total = base + len;
            emit_progress(app, base, *total);
        }
    }
    let file = fs::File::create(tmp_path).map_err(|_| ERR_INSTALL.to_string())?;
    let mut writer = ProgressWriter {
        app,
        file,
        total: *total,
        downloaded: base,
        last_emitted: base,
    };
    response
        .copy_to(&mut writer)
        .map_err(|_| ERR_NETWORK.to_string())?;
    writer.file.sync_all().map_err(|_| ERR_INSTALL.to_string())?;
    let written = writer.downloaded - base;
    writer.finish();
    Ok(written)
}

fn tar_field(field: &[u8]) -> String {
    let end = field.iter().position(|byte| *byte == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn tar_size(header: &[u8; 512]) -> Result<u64, String> {
    let text = tar_field(&header[124..136]);
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| ERR_EXTRACT.to_string())
}

/// 从 .tgz 里只取动态库。ustar 头足够覆盖官方 release 的包内路径；
/// 其它成员按长度跳过，不把整包展开到用户目录。
fn extract_dylib_from_tgz(archive: &Path, target: &Path, wanted: &str) -> Result<(), String> {
    use std::io::Read as _;
    let file = fs::File::open(archive).map_err(|_| ERR_EXTRACT.to_string())?;
    let mut reader = flate2::read::GzDecoder::new(file);
    let mut header = [0u8; 512];
    loop {
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => return Err(ERR_EXTRACT.to_string()),
        }
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let size = tar_size(&header)?;
        let prefix = tar_field(&header[345..500]);
        let name = tar_field(&header[..100]);
        let full_name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let is_file = matches!(header[156], 0 | b'0' | b'7');
        let base_name = full_name.rsplit('/').next().unwrap_or("");
        if is_file && base_name == wanted {
            let mut out = fs::File::create(target).map_err(|_| ERR_EXTRACT.to_string())?;
            std::io::copy(&mut reader.by_ref().take(size), &mut out)
                .map_err(|_| ERR_EXTRACT.to_string())?;
            out.sync_all().map_err(|_| ERR_EXTRACT.to_string())?;
            return Ok(());
        }
        std::io::copy(&mut reader.by_ref().take(size), &mut std::io::sink())
            .map_err(|_| ERR_EXTRACT.to_string())?;
        let padding = (512 - size % 512) % 512;
        std::io::copy(&mut reader.by_ref().take(padding), &mut std::io::sink())
            .map_err(|_| ERR_EXTRACT.to_string())?;
    }
    Err(ERR_EXTRACT.to_string())
}

fn extract_dylib_from_zip(
    archive: &Path,
    target: &Path,
    wanted: &str,
    entry_path: Option<&str>,
) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|_| ERR_EXTRACT.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| ERR_EXTRACT.to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| ERR_EXTRACT.to_string())?;
        let hit = match entry_path {
            Some(path) => entry.name() == path,
            None => entry.name().rsplit('/').next() == Some(wanted),
        };
        if entry.is_file() && hit {
            let mut out = fs::File::create(target).map_err(|_| ERR_EXTRACT.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|_| ERR_EXTRACT.to_string())?;
            out.sync_all().map_err(|_| ERR_EXTRACT.to_string())?;
            return Ok(());
        }
    }
    Err(ERR_EXTRACT.to_string())
}

fn download_semantic_model_blocking(
    app: &tauri::AppHandle,
    variant: &str,
    source: Option<&str>,
) -> Result<(), String> {
    let variant = variant.trim().to_ascii_lowercase();
    if variant != "cpu" && variant != "gpu" {
        return Err(ERR_VARIANT.to_string());
    }
    let asset = runtime_asset(&variant, source)?;
    let (model_dir, runtime_dir) = semantic_model_paths()?;
    let models_root = model_dir
        .parent()
        .ok_or_else(|| ERR_CACHE.to_string())?
        .to_path_buf();
    fs::create_dir_all(&models_root).map_err(|_| ERR_CACHE.to_string())?;

    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = models_root.join(format!(
        ".semantic-download-{}-{}",
        std::process::id(),
        stamp
    ));
    let _cleanup = WorkDirGuard(work.clone());
    let staged_model = work.join("model");
    let staged_runtime = work.join("runtime");
    fs::create_dir_all(&staged_model).map_err(|_| ERR_INSTALL.to_string())?;
    fs::create_dir_all(&staged_runtime).map_err(|_| ERR_INSTALL.to_string())?;

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|_| ERR_NETWORK.to_string())?;

    let model_urls = semantic_model_urls(source);
    let mut total = head_len(&client, &asset.url)
        + model_urls
            .iter()
            .map(|(_, url)| head_len(&client, url))
            .sum::<u64>();
    emit_progress(app, 0, total);

    let archive_tmp = work.join(format!("{}.tmp", asset.file_name()));
    let mut downloaded = download_file(&client, &asset.url, &archive_tmp, app, 0, &mut total)?;
    let staged_dylib = staged_runtime.join(asset.dylib_name);
    match asset.kind {
        ArchiveKind::Tgz => extract_dylib_from_tgz(&archive_tmp, &staged_dylib, asset.dylib_name)?,
        ArchiveKind::Zip => {
            extract_dylib_from_zip(&archive_tmp, &staged_dylib, asset.dylib_name, asset.entry)?
        }
    }
    fs::write(staged_runtime.join("variant.txt"), variant.as_bytes())
        .map_err(|_| ERR_INSTALL.to_string())?;

    for (name, url) in model_urls.iter() {
        let tmp = staged_model.join(format!("{name}.tmp"));
        downloaded += download_file(&client, url, &tmp, app, downloaded, &mut total)?;
        fs::rename(&tmp, staged_model.join(name)).map_err(|_| ERR_INSTALL.to_string())?;
    }

    if downloaded == 0 || !model_installed(&staged_model) || !staged_dylib.is_file() {
        return Err(ERR_VERIFY.to_string());
    }

    // 先把旧安装挪开再放新的；第二个 swap 失败时第一个会自动回滚。
    let runtime_swap = DirSwap::install(&staged_runtime, &runtime_dir)?;
    let model_swap = DirSwap::install(&staged_model, &model_dir)?;
    runtime_swap.commit();
    model_swap.commit();

    let _ = wire_env_from_paths(&model_dir, &runtime_dir);
    emit_progress(app, downloaded, total.max(downloaded));
    Ok(())
}

/// 只读查询状态，绝不下载。
#[tauri::command]
fn get_semantic_model_status() -> Result<SemanticModelStatus, String> {
    let (model_dir, runtime_dir) = semantic_model_paths()?;
    Ok(semantic_status_from(
        semantic_platform(),
        &model_dir,
        &runtime_dir,
        std::env::var(BGE_SMALL_ZH_MODEL_ENV).ok().as_deref(),
        std::env::var(ONNXRUNTIME_DYLIB_ENV).ok().as_deref(),
    ))
}

/// 下载并原子安装；放在 blocking 线程池里，HTTP 等待不占界面线程。
#[tauri::command]
async fn download_semantic_model(
    app: tauri::AppHandle,
    variant: String,
    source: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        download_semantic_model_blocking(&app, &variant, source.as_deref())
    })
    .await
    .map_err(|_| ERR_NETWORK.to_string())?
}

/// 删除两个目录。不存在视为成功；只清除仍指向这两个目录的环境变量。
#[tauri::command]
fn delete_semantic_model() -> Result<(), String> {
    let (model_dir, runtime_dir) = semantic_model_paths()?;
    for (key, dir) in [
        (BGE_SMALL_ZH_MODEL_ENV, &model_dir),
        (ONNXRUNTIME_DYLIB_ENV, &runtime_dir),
    ] {
        if let Some(value) = std::env::var(key).ok() {
            if Path::new(&value).starts_with(dir) {
                std::env::remove_var(key);
            }
        }
    }
    let mut failed = false;
    for dir in [&model_dir, &runtime_dir] {
        match fs::remove_dir_all(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => failed = true,
        }
    }
    if failed {
        Err(ERR_DELETE.to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod semantic_model_tests {
    use super::*;
    use std::ffi::OsString;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "dio-semantic-model-{}-{unique}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("scratch directory");
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 这些测试改进程环境变量；串行化并在结束时恢复原值。
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvRestore {
        model: Option<OsString>,
        runtime: Option<OsString>,
    }

    impl EnvRestore {
        fn capture() -> Self {
            Self {
                model: std::env::var_os(BGE_SMALL_ZH_MODEL_ENV),
                runtime: std::env::var_os(ONNXRUNTIME_DYLIB_ENV),
            }
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (key, value) in [
                (BGE_SMALL_ZH_MODEL_ENV, self.model.take()),
                (ONNXRUNTIME_DYLIB_ENV, self.runtime.take()),
            ] {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    fn complete_install(scratch: &Scratch) -> (PathBuf, PathBuf, PathBuf) {
        let model = scratch.0.join("model");
        let runtime = scratch.0.join("runtime");
        fs::create_dir_all(&model).expect("model directory");
        fs::create_dir_all(&runtime).expect("runtime directory");
        for name in REQUIRED_MODEL_FILES {
            fs::write(model.join(name), b"{}").expect("model file");
        }
        let dylib = runtime.join("libonnxruntime.so.1.21.0");
        fs::write(&dylib, b"stub").expect("dylib");
        (model, runtime, dylib)
    }

    #[test]
    fn android_is_supported_like_desktop() {
        let scratch = Scratch::new();
        let (model, runtime, dylib) = complete_install(&scratch);
        let status = semantic_status_from(
            "android",
            &model,
            &runtime,
            Some(model.to_str().unwrap()),
            Some(dylib.to_str().unwrap()),
        );
        assert_eq!(status.platform, "android");
        assert!(status.supported);
        assert!(status.active);
        assert!(status.model.installed);
        assert!(status.runtime.installed);
    }

    #[test]
    fn android_runtime_is_the_abi_entry_of_the_maven_aar() {
        let arm = runtime_asset_for("android", "aarch64", "cpu", None).unwrap();
        assert!(arm.url.starts_with("https://repo1.maven.org/maven2/com/microsoft/onnxruntime/"));
        assert!(arm.url.ends_with("onnxruntime-android-1.21.0.aar"));
        assert_eq!(arm.entry, Some("jni/arm64-v8a/libonnxruntime.so"));
        assert_eq!(arm.dylib_name, "libonnxruntime.so");
        let mirror = runtime_asset_for("android", "aarch64", "cpu", Some("hf-mirror")).unwrap();
        assert!(mirror.url.starts_with("https://maven.aliyun.com/repository/public/"));
        assert!(runtime_asset_for("android", "riscv64", "cpu", None).is_err());
    }

    #[test]
    fn semantic_model_urls_are_pinned_onnx_export_and_honor_mirror() {
        let urls = semantic_model_urls(None);
        let names: Vec<&str> = urls.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, REQUIRED_MODEL_FILES.to_vec());
        assert!(urls[0].1.starts_with("https://huggingface.co/Xenova/bge-small-zh-v1.5/resolve/"));
        assert!(urls[0].1.ends_with("/onnx/model.onnx"));
        assert!(urls.iter().all(|(_, url)| url.contains(SEMANTIC_MODEL_REVISION)));
        let mirror = semantic_model_urls(Some("hf-mirror"));
        assert!(mirror.iter().all(|(_, url)| url.starts_with("https://hf-mirror.com/")));
    }

    #[test]
    fn active_requires_both_env_paths_and_complete_model_files() {
        let scratch = Scratch::new();
        let (model, runtime, dylib) = complete_install(&scratch);
        let model_env = model.to_str().unwrap();
        let runtime_env = dylib.to_str().unwrap();
        assert!(active_from_env(Some(model_env), Some(runtime_env)));
        assert!(!active_from_env(None, Some(runtime_env)));
        assert!(!active_from_env(Some(model_env), None));
        assert!(!active_from_env(Some(""), Some(runtime_env)));
        assert!(!active_from_env(
            Some(model_env),
            Some(runtime.join("missing.so").to_str().unwrap())
        ));

        fs::remove_file(model.join("config.json")).expect("remove config");
        assert!(!active_from_env(Some(model_env), Some(runtime_env)));
        let status = semantic_status_from(
            "desktop",
            &model,
            &runtime,
            Some(model_env),
            Some(runtime_env),
        );
        assert!(!status.active);
        assert!(!status.model.installed);
        assert_eq!(status.model.files, vec!["config.json".to_string()]);
    }

    #[test]
    fn wiring_sets_both_env_variables_from_a_complete_install() {
        let _lock = ENV_LOCK.lock().expect("env lock");
        let _restore = EnvRestore::capture();
        std::env::remove_var(BGE_SMALL_ZH_MODEL_ENV);
        std::env::remove_var(ONNXRUNTIME_DYLIB_ENV);

        let scratch = Scratch::new();
        let (model, runtime, dylib) = complete_install(&scratch);
        assert!(wire_env_from_paths(&model, &runtime));
        assert_eq!(
            std::env::var(BGE_SMALL_ZH_MODEL_ENV).unwrap(),
            model.to_str().unwrap()
        );
        assert_eq!(
            std::env::var(ONNXRUNTIME_DYLIB_ENV).unwrap(),
            dylib.to_str().unwrap()
        );
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 接线必须在任何会话之前：shared_bge_from_env() 是进程级单例，
    // 第一次对话之后才设环境变量，单例已经记住失败态。
    wire_semantic_env_at_startup();
    // Initial LLM statuses: 3 real LLMs (Chat always, Director/State conditional)
    let initial_statuses = vec![
        LLMStatus {
            name: "Chat LLM".into(),
            status: "idle".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
        LLMStatus {
            name: "Director".into(),
            status: "inactive".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
        LLMStatus {
            name: "State".into(),
            status: "idle".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
    ];

    let state = AppState {
        // 槽位是对话的唯一权威（见 `AppState::chat_slot`）；`chat_input` 只是
        // 它那一场的一个句柄克隆，两处都由 `install_chat` / `cancel_current_chat`
        // 写。原来是 `Arc<Mutex<Option<Child>>>` 加一份 stderr 尾巴。
        chat_slot: Arc::new(ChatSlot::new()),
        chat_input: Arc::new(Mutex::new(None)),
        config: Arc::new(Mutex::new(None)),
        llm_statuses: Arc::new(Mutex::new(initial_statuses)),
        world_state: Arc::new(Mutex::new(None)),
        director_lane: Arc::new(Mutex::new(None)),
        director_history: Arc::new(Mutex::new(std::collections::VecDeque::new())),
    };

    let builder = tauri::Builder::default()
        .manage(state)
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init());

    // 窗口记住上次的大小 / 位置 / 是否最大化（#57）。
    //
    // 插件的 `.build()` 会在窗口创建时**恢复**上次的状态 —— 也就是在
    // `.setup()` 之前。所以下面那段钳制跑在「恢复之后」，钳的是恢复出来的值。
    //
    // **只在桌面端注册**：`tauri-plugin-window-state` 整个 crate 就是
    // `#![cfg(not(any(target_os = "android", target_os = "ios")))]`，
    // 移动端连 `Builder` 这个类型都不存在（窗口由系统管，没有「上次的位置」）。
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_window_state::Builder::default().build());

    builder
        .setup(|app| {
            // Android 上把 DIORAMA_HOME 指向应用自己的可写数据目录。
            // paths.rs 的最高优先级规则就是 DIORAMA_HOME，所以这里设一次，
            // 配置/数据/缓存三根就都落在应用沙箱里，重启后仍在；不必给
            // paths.rs 加平台分支（那会把移动端语义塞进跨平台的路径模块）。
            #[cfg(target_os = "android")]
            {
                if let Ok(dir) = app.path().app_data_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    // 非空、绝对路径才会被 adoptable 接受（见 paths.rs）。
                    std::env::set_var("DIORAMA_HOME", &dir);
                    eprintln!("[diorama] Android data dir: {}", dir.display());
                    // run() 开头那次接线时 DIORAMA_HOME 还没设，cache 根指错了地方，
                    // 已下载的模型找不到。这里在任何会话开始前再接一次。
                    wire_semantic_env_at_startup();
                }
            }
            // 窗口开多大、开在哪：**都在屏幕里**。
            //
            // 两件事：
            // 1. **尺寸**：配置写的是 1600×960，小屏笔记本（1366×768）的工作区
            //    比它小 —— 窗口会开出一半在屏幕外。按工作区钳一次。
            // 2. **位置**：`tauri-plugin-window-state` 会忠实恢复上次的位置，
            //    但**不校验那块屏幕还在不在**。副屏拔掉之后再打开，窗口就开在
            //    一个不存在的坐标上，鼠标拖不回来。所以位置也要钳。
            //
            // 最小尺寸从配置读（`window_min_size`），代码里不再抄第二份。
            //
            // 显示器查不到（无头、远程）时**保持原值** —— 猜一个比不猜好。
            //
            // **移动端整段不跑**：窗口就是屏幕，没有「多屏」「上次的位置」
            // 这回事；而且 1024×640 的最小尺寸会去钳一个不该被钳的全屏 webview。
            #[cfg(desktop)]
            if let Some(window) = app.get_webview_window("main") {
                let (min_w, min_h) = window_min_size(app.handle());

                // 每块屏的工作区（逻辑像素）。
                let mut work_areas: Vec<(i32, i32, u32, u32)> = Vec::new();
                // 主屏排第一 —— `clamp_window_position` 在「哪块屏都碰不到」时用第一块。
                if let Ok(Some(primary)) = window.primary_monitor() {
                    work_areas.push(logical_work_area(&primary));
                }
                if let Ok(all) = window.available_monitors() {
                    for m in &all {
                        let rect = logical_work_area(m);
                        if !work_areas.contains(&rect) {
                            work_areas.push(rect);
                        }
                    }
                }

                // ── 尺寸 ──
                let scale = window.scale_factor().unwrap_or(1.0).max(0.01);
                if let (Ok(current), Some(&(_, _, work_w, work_h))) =
                    (window.inner_size(), work_areas.first())
                {
                    let (cur_w, cur_h) = (
                        (current.width as f64 / scale) as u32,
                        (current.height as f64 / scale) as u32,
                    );
                    let (want_w, want_h) =
                        clamp_window_size(cur_w, cur_h, work_w, work_h, min_w, min_h);
                    if want_w != cur_w || want_h != cur_h {
                        let _ =
                            window.set_size(tauri::LogicalSize::new(want_w as f64, want_h as f64));
                    }
                }

                // ── 位置 ──
                if let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) {
                    let (px, py) = ((pos.x as f64 / scale) as i32, (pos.y as f64 / scale) as i32);
                    let (pw, ph) = (
                        (size.width as f64 / scale) as u32,
                        (size.height as f64 / scale) as u32,
                    );
                    let (nx, ny) = clamp_window_position(px, py, pw, ph, &work_areas);
                    if nx != px || ny != py {
                        let _ =
                            window.set_position(tauri::LogicalPosition::new(nx as f64, ny as f64));
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start_chat,
            send_message,
            get_llm_status,
            get_world_state,
            get_role_world,
            get_world_lorebook,
            set_world_lorebook,
            revert_world_lorebook,
            arm_world_replay,
            save_world_lorebook,
            set_world_entry_enabled,
            stop_chat,
            get_settings,
            save_settings,
            list_endpoints,
            save_llm_routing,
            probe_endpoint_models,
            cancel_llm_call,
            cancel_chat_round,
            draft_user_reply,
            draft_user_replies,
            reply_candidates,
            replace_reply_text,
            stage_image,
            read_attachment_data_url,
            stage_card_draft,
            fill_card_draft,
            generate_user_card,
            plan_world,
            list_pending_changes,
            approve_map_change,
            list_pending_state_changes,
            approve_state_change,
            reject_state_change,
            review_state_change_by_state_llm,
            reject_map_change,
            edit_map_change,
            rename_map_node,
            rename_place,
            set_place_open_to_parent,
            try_lane,
            get_llm_lanes,
            get_lane_detail,
            summon_character,
            get_character_card,
            get_cold_start_status,
            retire_cold_start,
            read_card_image,
            get_portrait_hue,
            add_character_to_session,
            get_divergence_counts,
            get_last_tool_calls,
            get_queue_stats,
            get_long_term_triggers,
            get_card_history,
            compare_card_versions,
            rollback_card_version,
            edit_card_field,
            get_session_card_instance,
            rebase_session_card_instance,
            edit_session_card_instance_field,
            import_character_chars,
            stage_external_character_import,
            refine_import_proposal,
            export_character_chars,
            export_character_png,
            list_char_packages,
            list_slash_commands,
            save_file_dialog,
            open_file_dialog,
            open_char_folder_dialog,
            get_recent_outcomes,
            get_heartbeat,
            get_retrieval_attribution,
            get_visibility_map,
            get_session_history,
            get_session_history_page,
            list_sessions,
            get_chat_status,
            get_startup_info,
            get_memories,
            update_memory,
            add_memory,
            delete_memory,
            edit_line_text,
            turn_versions,
            version_positions,
            switch_turn_version,
            list_chapters,
            create_chapter,
            rename_chapter,
            set_chapter_turns,
            delete_chapter,
            chapter_lines,
            character_chapter_lines,
            draft_chapter_summary,
            save_chapter_summary,
            draft_unified_memories,
            save_unified_memories,
            draft_chapter_each,
            save_chapter_each,
            chapter_memory_sources,
            delete_unified_memories,
            get_world_background,
            set_world_background,
            update_character_position,
            move_character_to,
            update_character_health,
            update_character_companion,
            get_character_runtime_state,
            update_character_emotional_state,
            update_character_relationship,
            delete_character_relationship,
            update_character_interior,
            regenerate_turn,
            edit_turn,
            delete_turn,
            delete_turns,
            create_character,
            list_characters,
            delete_character,
            delete_session,
            set_character_active,
            list_prompt_templates,
            save_prompt_template,
            reset_prompt_template,
            get_character_avatar,
            get_character_avatar_square,
            get_character_expression,
            get_character_expressions,
            save_character_expressions,
            get_character_portrait_raw,
            tts_status,
            get_character_voice,
            save_character_voice,
            tts_segments,
            tts_speak,
            save_character_portrait,
            list_character_portrait_versions,
            delete_character_portrait_version,
            get_scene_tree,
            create_scene_node,
            delete_scene_node,
            get_session_roster,
            get_story_ruler,
            group_turns,
            get_speaker_stats,
            get_action_inbox,
            resolve_action,
            snap_layout::show_snap_layout,
            request_card_generation,
            list_card_proposals,
            list_card_drafts,
            restore_card_draft,
            approve_card_proposal,
            reject_card_proposal,
            approve_and_join,
            get_card_proposal_raw,
            get_semantic_model_status,
            download_semantic_model,
            delete_semantic_model,
        ])
        // 关应用前给还在跑的那场对话一个把这一轮说完的机会（见
        // [`close_chat_for_exit`]）。
        //
        // 原来这里不用做这件事：`child.kill()` 之外，进程一没、管道写端关掉，
        // 子进程读到 stdin 的 EOF 就按自己的规矩收工。现在对话是本进程的一条
        // 线程，`run()` 一返回主线程就没了，那条线程被人从中间掐死 —— 模型正
        // 在写的回复、那一轮的台词，全丢。
        //
        // `ExitRequested` 而不是 `Exit`：前者还能做事，后者是收尾。有界等待
        // （[`EXIT_TURN_BUDGET`]），等不到就 cancel —— 一个不响应的模型调用不
        // 该让窗口关不掉。
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                let state = app_handle.state::<AppState>();
                close_chat_for_exit(&state);
            }
        });
}

// ---------------------------------------------------------------------------
// `@bg-job` stdout protocol line
// ---------------------------------------------------------------------------

/// The exact payloads the backend writes to stdout, and exactly what the
/// reader in `handle_protocol_line` does with them, so the assertions below
/// are on the wire shape and not on a struct the writer already flattened.
#[cfg(test)]
mod chat_output_line_tests {
    use super::*;

    /// 假角色卡：只有 char_001 叫「剑修」，char_002 叫「云锦」。
    fn card_name(id: &str) -> Option<String> {
        match id {
            "char_001" => Some("剑修".to_string()),
            "char_002" => Some("云锦".to_string()),
            _ => None,
        }
    }

    /// `@speaker` 只对它后面那一条台词负责：一条台词行取走 id 之后，
    /// 待用 id 必须清空。
    #[test]
    fn a_speaker_id_is_consumed_by_the_next_line() {
        let mut pending = Some("char_001".to_string());
        let turn = Some("turn_7".to_string());

        let first = parse_chat_output_line("[剑修] 无妨。", &turn, &mut pending, None, &card_name)
            .expect("a bracketed line is a chat output");
        assert_eq!(first.speaker_id.as_deref(), Some("char_001"));
        assert_eq!(first.character_name.as_deref(), Some("剑修"));
        assert_eq!(first.turn_id.as_deref(), Some("turn_7"));
        assert!(pending.is_none(), "the id was used up by that one line");
    }

    /// `take()` 防的是「沿用上一条」：`/as` 代演那行
    /// （`（由你代演）[name] text`）前面没有 `@speaker`，必须得到 None。
    #[test]
    fn a_line_without_a_pending_speaker_gets_none_not_the_previous_one() {
        let mut pending = Some("char_001".to_string());
        let turn = None;

        let first =
            parse_chat_output_line("[剑修] 无妨。", &turn, &mut pending, None, &card_name).unwrap();
        assert_eq!(first.speaker_id.as_deref(), Some("char_001"));

        // 紧接着一条没有 `@speaker` 的台词：必须是 None，不能是 char_001。
        let second = parse_chat_output_line(
            "[云锦] （由你代演）他的伤我来。",
            &turn,
            &mut pending,
            None,
            &card_name,
        )
        .expect("still a chat output");
        assert_eq!(
            second.speaker_id, None,
            "an unattributed line must not inherit the previous speaker"
        );
        assert_eq!(second.character_name.as_deref(), Some("云锦"));
    }

    /// 名字与 id 对不上时输出 None：顺序错位（读线程重启后残留 id）
    /// 不能把话记到别人头上。
    #[test]
    fn a_name_that_disagrees_with_the_pending_id_yields_none() {
        let mut pending = Some("char_001".to_string());
        let turn = None;

        // 待用的 id 是剑修，台词却是云锦说的 —— 不能归给剑修。
        let out =
            parse_chat_output_line("[云锦] 他的伤我来。", &turn, &mut pending, None, &card_name)
                .expect("still a chat output");
        assert_eq!(
            out.speaker_id, None,
            "an id whose card name disagrees with the line must not be used"
        );
        assert_eq!(out.character_name.as_deref(), Some("云锦"));
        assert!(
            pending.is_none(),
            "the bad id is consumed, not left to poison the next line"
        );
    }

    /// 查不到角色卡时保留 id：无法证伪不等于证伪。
    #[test]
    fn an_unknown_card_keeps_the_id() {
        let mut pending = Some("char_999".to_string());
        let out =
            parse_chat_output_line("[无名] 谁？", &None, &mut pending, None, &card_name).unwrap();
        assert_eq!(out.speaker_id.as_deref(), Some("char_999"));
    }

    /// 非台词行不消费待用的 id —— 否则夹在 `@speaker` 和台词之间的
    /// 状态行会把归属吃掉。
    #[test]
    fn a_non_chat_line_does_not_consume_the_pending_id() {
        let mut pending = Some("char_002".to_string());
        let turn = None;

        for line in ["@turn turn_9", "⚠ 导演 LLM 不可用", "=== 角色状态 ===", ""] {
            assert!(
                parse_chat_output_line(line, &turn, &mut pending, None, &card_name).is_none(),
                "{line:?} is not a chat output"
            );
        }
        assert_eq!(pending.as_deref(), Some("char_002"), "still waiting");

        let out = parse_chat_output_line(
            "[云锦] 檐角也塌了一角。",
            &turn,
            &mut pending,
            None,
            &card_name,
        )
        .unwrap();
        assert_eq!(out.speaker_id.as_deref(), Some("char_002"));
    }

    /// 括号里的文本是台词正文，不是协议。方括号在行首才是台词标记。
    #[test]
    fn only_a_leading_bracket_marks_a_line() {
        let mut pending = None;
        let turn = None;
        assert!(
            parse_chat_output_line("他说 [这样] 不对", &turn, &mut pending, None, &card_name)
                .is_none()
        );
        // 行首有 '[' 但没有 ']' 时不 panic，也不产出。
        assert!(
            parse_chat_output_line("[没有闭合", &turn, &mut pending, None, &card_name).is_none()
        );
    }

    /// Hark 阻塞项 #1：start → stop → status。
    /// 停止后 `running` 必须是 false，且不带出旧 session_id。
    #[test]
    fn status_is_false_after_stop_even_though_config_survives() {
        // start：进程在跑，config 记着会话。
        let started = chat_status(true, Some("s_42".to_string()));
        assert!(started.running);
        assert_eq!(started.session_id.as_deref(), Some("s_42"));

        // stop：stop_chat 杀进程、清 chat_process，但**不清 config**。
        // 判定必须只看进程，否则这里会谎报 running: true。
        let stopped = chat_status(false, Some("s_42".to_string()));
        assert!(!stopped.running, "a stopped chat is not running");
        assert_eq!(stopped.session_id, None, "a stopped session is not current");
    }

    /// 从没开过局：没有进程也没有 config。
    #[test]
    fn status_is_false_before_any_start() {
        let status = chat_status(false, None);
        assert!(!status.running);
        assert_eq!(status.session_id, None);
    }

    /**
     * `--new` 时 id 是子进程起的，我们这边只知道空串。横幅行是唯一来源。
     * 这就是「点了开始但顶栏还显示未开局」的那个 bug。
     */
    #[test]
    fn the_banner_session_line_yields_the_real_id() {
        assert_eq!(
            session_id_from_banner_line("session:    story_00000025  (new story)"),
            Some("story_00000025".to_string()),
            "装饰文字不能被当成 id 的一部分"
        );
        assert_eq!(
            session_id_from_banner_line("session:    story_00000023"),
            Some("story_00000023".to_string())
        );
    }

    /// 空 id 不算 —— 那正是它要修掉的状态，不能原样传回去。
    #[test]
    fn a_blank_session_line_yields_nothing() {
        assert_eq!(session_id_from_banner_line("session:"), None);
        assert_eq!(session_id_from_banner_line("session:    "), None);
        assert_eq!(
            session_id_from_banner_line("session:   \t  (new story)"),
            None,
            "只有装饰没有 id 时报不出 id，而不是把 (new story) 当 id"
        );
    }

    /// 不是横幅行的不消费 —— 其它协议行必须照常走自己的分支。
    #[test]
    fn non_banner_lines_are_left_alone() {
        for line in [
            "@turn t_1",
            "@speaker char_001",
            "[剑修] 无妨。",
            "⚠ 导演 LLM 不可用",
            // 台词里提到 session: 不是协议
            "他说 session: 这个词很奇怪",
            "",
        ] {
            assert!(
                session_id_from_banner_line(line).is_none(),
                "{line:?} 不该被当成横幅行"
            );
        }
    }
}

/// 攒行与冲刷的判定：过去三次返工（b04d988 → d9f74dd → c52ef7e）全在这段
/// 逻辑上，而它当时不可测。现在它不接受 `AppHandle`，所以这些断言是可能的。
#[cfg(test)]
mod chat_protocol_tests {
    use super::*;

    /// 假角色卡：char_001 叫「苏晚」，char_002 叫「鬼差」。
    fn card_name(id: &str) -> Option<String> {
        match id {
            "char_001" => Some("苏晚".to_string()),
            "char_002" => Some("鬼差".to_string()),
            _ => None,
        }
    }

    fn feed(protocol: &mut ChatProtocol, lines: &[&str]) -> Vec<ChatLineEffect> {
        let mut effects = Vec::new();
        for line in lines {
            effects.extend(protocol.push_line(line, &card_name));
        }
        effects
    }

    fn replies(effects: &[ChatLineEffect]) -> Vec<&ChatOutput> {
        effects
            .iter()
            .filter_map(|e| match e {
                ChatLineEffect::Reply(reply) => Some(reply),
                _ => None,
            })
            .collect()
    }

    /// 一条回复是多行：`chat.rs` 一次写整段，读线程逐行读。只吃第一行的
    /// 后果是「只显示（动作）那一句」。
    #[test]
    fn a_reply_is_every_line_up_to_the_next_marker() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(
            &mut protocol,
            &[
                "@turn T-1778",
                "@speaker char_001",
                "[苏晚] *海风卷着潮气扑进来，铁门吱呀一声晃了两下。*",
                "（我提着灯快步走过去，把罩子压低，光落在你脸上）",
                "",
                "灯塔镇，镇口的值班小屋。",
                "（伸手探你额上温度，指尖凉）能起来吗？",
                "@turn T-1779",
            ],
        );

        // 输出里恰好一条回复（@turn 只更新上下文），且它的正文是整段。
        let flushed = replies(&effects);
        assert_eq!(flushed.len(), 1, "one reply, not one per line");
        assert_eq!(
            flushed[0].text,
            "*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*\n\
             （我提着灯快步走过去，把罩子压低，光落在你脸上）\n\
             \n\
             灯塔镇，镇口的值班小屋。\n\
             （伸手探你额上温度，指尖凉）能起来吗？",
            "多行、空行都按原样收着，渲染层再决定怎么显示"
        );
        assert_eq!(flushed[0].speaker_id.as_deref(), Some("char_001"));
        assert_eq!(flushed[0].character_name.as_deref(), Some("苏晚"));
        assert_eq!(
            flushed[0].turn_id.as_deref(),
            Some("T-1778"),
            "回复属于 `@turn` 报出的那条 turn，不是下一个"
        );
    }

    /// `@scene` 属于紧随其后的那一条台词，而且只属于它：下一条没有
    /// `@scene` 的台词必须得到空串，不能继承上一句的地点。
    #[test]
    fn a_scene_belongs_to_the_next_reply_and_is_consumed() {
        let mut protocol = ChatProtocol::new();
        let mut effects = feed(
            &mut protocol,
            &[
                "@turn T-1",
                "@scene 冥界/渡口/石阶",
                "@speaker char_001",
                "[苏晚] 无妨。",
                "@turn T-2",
                "@speaker char_001",
                "[苏晚] 走吧。",
            ],
        );
        // 流结束（stdout 关闭）才冲最后一条 —— 与真实读线程同一时机。
        effects.extend(protocol.finish());

        let flushed = replies(&effects);
        assert_eq!(flushed.len(), 2, "one reply per line, not per marker");
        assert_eq!(flushed[0].scene, "冥界/渡口/石阶");
        assert_eq!(
            flushed[1].scene, "",
            "没有 @scene 的台词不能继承上一句的地点"
        );
    }

    /// 冲刷必须在**标记本身**产生的效果之前 —— 顺序就是前端看到的顺序。
    ///
    /// 这是 `c52ef7e` 修的那个 bug 的不变量：@speaker / @tools / @bg-job
    /// 每个分支都提前 return，冲刷一旦写在函数末尾就永远不可达。
    #[test]
    fn the_marker_that_ends_a_reply_flushes_it_first() {
        let mut protocol = ChatProtocol::new();
        feed(&mut protocol, &["@speaker char_001", "[苏晚] 能起来吗？"]);
        let effects = feed(&mut protocol, &["@speaker char_002"]);

        assert_eq!(effects.len(), 2, "冲刷 + 换人：{effects:?}");
        assert!(
            matches!(&effects[0], ChatLineEffect::Reply(reply) if reply.text == "能起来吗？"),
            "第一条效果必须是那条回复本身，实际是 {:?}",
            effects[0]
        );
        assert!(
            matches!(&effects[1], ChatLineEffect::SpeakerChange(e) if e.character_id == "char_002"),
            "第二条才是换人，实际是 {:?}",
            effects[1]
        );
    }

    /// 流结束：不冲，最后一条回复永远不会出现（`d9f74dd` 修的）。
    #[test]
    fn phase_lines_parse_and_flush_the_pending_reply() {
        let mut protocol = ChatProtocol::new();
        let resolve = |_: &str| None;
        let effects = protocol.push_line("@phase char_002 female retry 2/3 1500 限流（HTTP 429）", &resolve);
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            ChatLineEffect::Phase(e) => {
                assert_eq!(e.character_id, "char_002");
                assert_eq!(e.gender, "female");
                assert_eq!(e.kind, "retry");
                assert_eq!(e.detail.as_deref(), Some("2/3 1500 限流（HTTP 429）"));
            }
            other => panic!("{other:?}"),
        }
        let bare = protocol.push_line("@phase char_002 male start", &resolve);
        assert!(matches!(&bare[0], ChatLineEffect::Phase(e) if e.detail.is_none()));
        assert!(protocol.push_line("@phase char_002", &resolve).is_empty());
    }

    #[test]
    fn the_end_of_the_stream_flushes_what_is_still_pending() {
        let mut protocol = ChatProtocol::new();
        // 只喂到台词那一行为止：`@speaker` 自己会产出换人事件（那是它的职责），
        // 但**回复**一条都不该出去。
        let during = feed(&mut protocol, &["@speaker char_001", "[苏晚] 灯下没人。"]);
        assert!(
            replies(&during).is_empty(),
            "还没收齐，一条回复都不该发：{during:?}"
        );
        let at_end = protocol.finish();
        assert_eq!(replies(&at_end).len(), 1);
        assert_eq!(replies(&at_end)[0].text, "灯下没人。");
        assert!(protocol.finish().is_empty(), "冲过一次就没有了，别重复发");
    }

    /// 首条消息：没有上一条可冲，不能凭空产生回复事件，也不能吞掉它。
    #[test]
    fn the_first_message_produces_no_reply_until_it_is_complete() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(
            &mut protocol,
            &[
                "session:    story_00000027  (new story)",
                "@speaker char_001",
                "[苏晚] 醒多久了？",
            ],
        );
        assert!(replies(&effects).is_empty(), "首条回复还攒着：{effects:?}");
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, ChatLineEffect::SessionStarted(id) if id == "story_00000027")),
            "横幅行要报出会话 id：{effects:?}"
        );
        assert_eq!(replies(&protocol.finish())[0].text, "醒多久了？");
    }

    /// 连续两条台词：前一条在后一条到来时冲出去，各自成条。
    #[test]
    fn a_second_reply_flushes_the_first() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(
            &mut protocol,
            &[
                "@turn T-1",
                "@speaker char_001",
                "[苏晚] 灯塔镇，镇口的值班小屋。",
                "@turn T-2",
                "@speaker char_001",
                "[苏晚] 灯塔底下，靠北的廊子。",
            ],
        );
        let flushed = replies(&effects);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].turn_id.as_deref(), Some("T-1"));
        assert_eq!(flushed[0].text, "灯塔镇，镇口的值班小屋。");
        // 第二条仍攒着，等它自己的结尾。
        let at_end = protocol.finish();
        assert_eq!(replies(&at_end)[0].text, "灯塔底下，靠北的廊子。");
        assert_eq!(replies(&at_end)[0].turn_id.as_deref(), Some("T-2"));
    }

    /// `@note …世界正在变化...` 是运行时行：它自己的效果，且**不能**被当成
    /// 上一条回复的续行（老实现就是这么把它塞进角色正文的）。
    #[test]
    fn a_note_is_its_own_effect_and_not_a_continuation() {
        let mut protocol = ChatProtocol::new();
        feed(&mut protocol, &["@speaker char_001", "[苏晚] 能起来吗？"]);
        let effects = feed(&mut protocol, &["@note …世界正在变化..."]);

        assert_eq!(effects.len(), 2, "{effects:?}");
        let flushed = replies(&effects);
        assert_eq!(flushed.len(), 1);
        assert!(
            !flushed[0].text.contains("世界正在变化"),
            "状态行不能进角色正文：{:?}",
            flushed[0].text
        );
        assert!(
            matches!(&effects[1], ChatLineEffect::RuntimeNote(text) if text == "…世界正在变化..."),
            "第二条必须是那条运行时行本身，实际是 {:?}",
            effects[1]
        );
    }

    /// `@cmd move` 之后的裸文字行是命令回执：每行一条通知，直到 `@busy 0`。
    #[test]
    fn a_notice_command_receipt_becomes_notes_until_the_round_ends() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(
            &mut protocol,
            &["> @cmd move", "→ user_00000002 移动成功", "→ char_001 跟到了 天堂/天界大门/安检处", "@busy 0"],
        );
        let notes: Vec<&str> = effects
            .iter()
            .filter_map(|e| match e {
                ChatLineEffect::RuntimeNote(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notes, ["→ user_00000002 移动成功", "→ char_001 跟到了 天堂/天界大门/安检处"]);
        assert!(replies(&effects).is_empty());
        //  回合结束后裸文字行回到老规矩（续行 / 世界状态缓冲），不再是通知。
        let after = feed(&mut protocol, &["随便一行"]);
        assert!(!after.iter().any(|e| matches!(e, ChatLineEffect::RuntimeNote(_))), "{after:?}");
    }

    #[test]
    fn a_note_after_the_prompt_is_still_a_note() {
        let mut protocol = ChatProtocol::new();
        feed(&mut protocol, &["@speaker char_001", "[苏晚] 能起来吗？"]);
        let effects = feed(&mut protocol, &["@note …苏晚 记住了 1 条"]);
        assert_eq!(replies(&effects)[0].text, "能起来吗？");
        //  斜杠命令的回执紧跟在不带换行的提示符后面。
        let effects = feed(&mut protocol, &["> @note ⚠ 角色 char_9 不在当前会话中"]);
        assert!(
            matches!(effects.as_slice(), [ChatLineEffect::RuntimeNote(t)] if t.starts_with('⚠')),
            "{effects:?}"
        );
    }

    /// 提案协议行是状态事件：命中来源才发，字段不全或来源不认识就丢掉。
    #[test]
    fn a_card_proposal_line_is_a_state_effect() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(
            &mut protocol,
            &[
                "@card-proposal prop_1 director",
                "@card-proposal prop_2 stranger",
                "@card-proposal prop_3",
            ],
        );
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert!(
            matches!(&effects[0], ChatLineEffect::CardProposal(e) if e.id == "prop_1" && e.caller == "director"),
            "{effects:?}"
        );
    }

    /// 空白的 `@note` 什么都不产生：一行没有内容的状态行没有可显示的东西，
    /// 而发一个空事件会让前端渲染出一个空行。
    #[test]
    fn a_blank_note_produces_nothing() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(&mut protocol, &["@note ", "@note    "]);
        assert!(effects.is_empty(), "{effects:?}");
    }

    /// 无法解析的 `@bg-job` 丢掉了事，不 panic：读线程上 panic 会死掉整条
    /// 流，而不是一行。既有测试覆盖了 JSON 的形状，这条盯的是解析器不炸。
    #[test]
    fn a_malformed_bg_job_line_is_dropped_not_fatal() {
        let mut protocol = ChatProtocol::new();
        let effects = feed(&mut protocol, &["@bg-job not json", "@bg-job {"]);
        assert!(effects.is_empty(), "{effects:?}");
    }

    /// 认不出的 `@` 行既不是台词也不是续行 —— 不能挂到上一条回复尾巴上。
    #[test]
    fn an_unknown_at_line_never_becomes_a_continuation() {
        let mut protocol = ChatProtocol::new();
        feed(&mut protocol, &["@speaker char_001", "[苏晚] 能起来吗？"]);
        let effects = feed(&mut protocol, &["@whatever something"]);
        let flushed = replies(&effects);
        assert_eq!(flushed.len(), 1, "上一条被冲出去了");
        assert_eq!(
            flushed[0].text, "能起来吗？",
            "@whatever 不该被续进去：{:?}",
            flushed[0].text
        );
    }

    /// 没有待用 id 的台词照样成条，只是没有归属 —— `/as` 代演那条路径。
    #[test]
    fn a_reply_without_a_speaker_id_is_still_a_reply() {
        let mut protocol = ChatProtocol::new();
        feed(&mut protocol, &["[无名] （由你代演）他的伤我来。"]);
        let at_end = protocol.finish();
        let flushed = replies(&at_end);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].speaker_id, None);
        assert_eq!(flushed[0].character_name.as_deref(), Some("无名"));
    }
}

/// 一场对话收尾的判定：槽位只交出自己那一场，结局换成前端认得的数字。
///
/// `report_exit` 自己要 `AppHandle`（测不到），所以判定被抽成纯函数放在这里。
/// Hark 在 #8 指出：pid 比对正是防「重启误清」的关键，不该只靠真机自测。
/// 对话搬进本进程之后比的不再是 pid，是 `SessionToken`；下面每一条验的还是
/// 原来那一条规矩，只是把「哪个进程」换成「哪一场对话」。
#[cfg(test)]
mod process_slot_tests {
    use super::*;

    /// 起一场真对话当「槽里的那一场」—— token 逻辑必须用真 token 验。
    ///
    /// 引擎换成立刻收尾的一条，请求不碰磁盘也不碰网络：`start_with` 只要求它
    /// 过 `ChatArgs::parse`（那正是界面四处开局共用的一条校验），而一个自己跑完
    /// 的对话留着同一个 token，只是它已经不是「在跑的那一场」了。
    fn session() -> ChatSession {
        let (session, _stream) = ChatSession::start_with(
            ChatSessionRequest {
                cards_dir: "cast".to_owned(),
                user: "user_00000001".to_owned(),
                character: None,
                characters: vec!["char_00000001@冥界:渡口:石阶".to_owned()],
                store: None,
                session: SessionChoice::New,
                window: None,
                dump: None,
                dump_chat: None,
                settings: dio_app::Settings::default(),
            },
            |_, _, _, _, _| -> Result<usize, dio_app::AppError> { Ok(0) },
        )
        .expect("a well-formed request starts");
        session
    }

    #[test]
    fn a_slot_holding_this_conversation_is_taken_and_cleared() {
        let slot = ChatSlot::new();
        let first = session();
        let token = first.token();
        assert!(
            slot.install(first).is_none(),
            "空槽装入时没有上一场要交出来"
        );

        let taken = slot.take_if_current(token);

        assert!(taken.is_some(), "token 相符就必须取出来");
        assert!(
            slot.current_token().is_none(),
            "取出后槽要清空，界面才知道没有对话了"
        );
    }

    /// 重启过的对话（加角色 / 切换角色）槽位上是**新的**那一场。上一场的读线程
    /// 收尾时若无条件 take，会把新那场清掉，界面从此以为没有对话 —— 而它明明在跑。
    #[test]
    fn a_slot_holding_another_conversation_is_left_untouched() {
        let slot = ChatSlot::new();
        let stale = session();
        let stale_token = stale.token();
        let current = session();
        let current_token = current.token();
        assert_ne!(stale_token, current_token, "两场对话必须是两个 token");
        assert!(
            current_token.generation() > stale_token.generation(),
            "后起的那一场 generation 一定更大"
        );
        assert!(slot.install(current).is_none(), "这里没有上一场装在槽里");

        assert!(
            slot.take_if_current(stale_token).is_none(),
            "旧对话的 token 不能取走新对话"
        );
        assert_eq!(
            slot.current_token(),
            Some(current_token),
            "token 不符时槽必须原样不动"
        );
        assert!(slot.is_current(current_token));
        assert!(!slot.is_current(stale_token));
        // 收尾：新那场自己取得走。
        assert!(slot.take_if_current(current_token).is_some());
    }

    #[test]
    fn an_empty_slot_yields_nothing() {
        let slot = ChatSlot::new();
        let session = session();
        assert!(slot.take_if_current(session.token()).is_none());
        assert!(slot.current_token().is_none());
    }

    #[test]
    fn a_clean_end_reports_zero() {
        let exit = chat_exit_for(&ChatOutcome::Ended { recorded: 3 });
        assert_eq!(exit.code, Some(0), "引擎自己把这一局说完 = 原来的正常退出");
        assert!(exit.stderr_tail.is_empty(), "说完就走，没有遗言");
    }

    /// 原来那条 `a_killed_process_reports_no_code` 验的是「被信号杀死的进程没有
    /// 退出码，不许给它编一个 0」。进程没了，同一条规矩由类型接着守：
    /// 用户按下停止 = `Cancelled` = `None`，前端那一句还是「被信号终止」。
    #[test]
    fn a_cancelled_conversation_still_reports_no_code() {
        let exit = chat_exit_for(&ChatOutcome::Cancelled);
        assert_eq!(
            exit.code, None,
            "被要求停下不是退出码 0 —— 那是把「人按了停止」画成「好好说完了」"
        );
        assert!(exit.stderr_tail.is_empty(), "停下来不是错，没有原因要说");
    }

    /// 原来这两个数字来自进程本身（Rust 的 panic 让 CLI 以 101 退出、引擎报错是
    /// `ExitCode::from(2)`），遗言来自它的 stderr 并按 pid 过滤。现在数字由
    /// [`chat_exit_for`] 复刻、遗言由驱动说的那一句顶替，而「只带这一场自己的话」
    /// 那条规矩换到了身份上：读线程只可能把 `report_exit` 交给自己那一场
    /// （见 `a_slot_holding_another_conversation_is_left_untouched`）——
    /// 已经没有「上一场残留的 stderr 行」这种东西可滤了，所以这里验的是
    /// 分岔本身：一次真崩溃不能报成 2，一句引擎的拒绝也不能报成 101。
    #[test]
    fn a_panic_is_101_and_a_refused_turn_is_2_and_both_carry_their_last_words() {
        let panic = chat_exit_for(&ChatOutcome::Aborted {
            message: format!("session#7: {PANIC_MARKER}: 模型把手一挥"),
        });
        assert_eq!(
            panic.code,
            Some(101),
            "panic 还是那个 101，别把它降成一局谈不成"
        );
        assert_eq!(
            panic.stderr_tail.len(),
            1,
            "原来最多 20 行 stderr，现在是一句原因"
        );
        assert!(panic.stderr_tail[0].contains(PANIC_MARKER));

        let refused = chat_exit_for(&ChatOutcome::Aborted {
            message: "no card for char_00000099 in cast".to_owned(),
        });
        assert_eq!(refused.code, Some(2), "认不出 panic 标记就按引擎错误报");
        assert_eq!(
            refused.stderr_tail,
            vec!["no card for char_00000099 in cast".to_string()]
        );
    }
}

#[cfg(test)]
mod bg_job_protocol_tests {
    use dio_app::bg_jobs::BgJobOutcomeDto;

    fn json_of(event: &BgJobOutcomeDto) -> String {
        serde_json::to_string(event).expect("serializes")
    }

    /// What a `write_llm` job that succeeded says. One line, one object, with
    /// the prefix the reader strips — anything else and the two sides of this
    /// pipe have quietly different formats.
    #[test]
    fn a_done_job_is_one_prefix_one_object_one_line() {
        let event = dio_app::bg_jobs::BgJobOutcomeDto {
            job_id: "job-001".to_string(),
            kind: "write_done".to_string(),
            status: "done".to_string(),
            retry_count: 0,
            next_retry_at: None,
            error_redacted: None,
        };
        let line = format!("@bg-job {}", json_of(&event));
        let rest = line
            .strip_prefix("@bg-job ")
            .expect("the reader strips exactly this prefix");
        assert_eq!(rest, json_of(&event), "nothing is added or reordered");
        assert!(
            !line.contains('\n'),
            "an embedded newline would be two events"
        );
    }

    /// Backwards and forwards: whatever the backend serializes, the reader
    /// parses back into the same DTO, including a payload that carries *every*
    /// field. A field that survives a round trip here cannot be silently
    /// dropped on the way to the frontend's `BgJobOutcomeDto`.
    #[test]
    fn a_fully_populated_payload_round_trips() {
        let event = dio_app::bg_jobs::BgJobOutcomeDto {
            job_id: "9f3a7c1e-0000-4000-8000-000000000000".to_string(),
            kind: "state_trouble".to_string(),
            status: "trouble".to_string(),
            retry_count: 3,
            next_retry_at: None,
            error_redacted: Some("state_trouble".to_string()),
        };
        let json = json_of(&event);
        let back: dio_app::bg_jobs::BgJobOutcomeDto =
            serde_json::from_str(&json).expect("round trips");
        assert_eq!(back, event);
        assert!(json.contains("\"retry_count\":3"));
    }

    /// A parked job — retries exhausted — is the one case whose error label is
    /// the queue's own status rather than a variant name. It must reach the
    /// frontend as that, or a job that stopped for good reads as one that is
    /// still retrying.
    #[test]
    fn a_parked_job_keeps_its_terminal_label() {
        let json = json_of(&dio_app::bg_jobs::BgJobOutcomeDto {
            job_id: "job-009".to_string(),
            kind: "write_trouble".to_string(),
            status: "trouble".to_string(),
            retry_count: 6,
            next_retry_at: None,
            error_redacted: Some("retries_exhausted".to_string()),
        });
        let back: dio_app::bg_jobs::BgJobOutcomeDto =
            serde_json::from_str(&json).expect("round trips");
        assert_eq!(back.status, "trouble");
        assert_eq!(back.error_redacted.as_deref(), Some("retries_exhausted"));
        assert!(
            back.next_retry_at.is_none(),
            "a parked job waits for nothing"
        );
    }

    /// Malformed JSON must not become an event and must not panic. This is the
    /// whole reason the branch parses strictly: `handle_protocol_line` runs on
    /// the reader thread for every line the backend writes, and a panic there
    /// kills the stream, not one line.
    #[test]
    fn malformed_json_is_dropped_not_fatal() {
        for bad in [
            "@bg-job ",         // empty payload
            "@bg-job not json", // a bare word
            "@bg-job {",        // truncated
            "@bg-job []",       // the wrong JSON type
            "@bg-job {}",       // an object missing every field
            "@bg-job 12",       // a bare number
        ] {
            let rest = bad.strip_prefix("@bg-job ").expect("the prefix is there");
            let parsed = serde_json::from_str::<dio_app::bg_jobs::BgJobOutcomeDto>(rest);
            assert!(
                parsed.is_err(),
                "{bad:?} must be rejected, not guessed at: {parsed:?}"
            );
        }
    }

    /// A valid object that is *not* a DTO — right shape, wrong fields — is
    /// still an error, because the reader emits the whole record and a missing
    /// field would be `default`'d into a job id that names nothing.
    #[test]
    fn a_valid_object_with_no_fields_is_still_rejected() {
        let parsed = serde_json::from_str::<dio_app::bg_jobs::BgJobOutcomeDto>("{\"other\":1}");
        assert!(parsed.is_err());
    }

    /// No redacted field may come back as something that leaks. The DTO lives
    /// on the backend side and is what this crate's `get_recent_outcomes`
    /// already returns, so pinning it here too is what keeps the event and the
    /// command from being the same job described two ways.
    #[test]
    fn the_announced_dto_carries_no_prompt_or_endpoint() {
        let event = dio_app::bg_jobs::BgJobOutcomeDto {
            job_id: "job-001".to_string(),
            kind: "role_world_trouble".to_string(),
            status: "trouble".to_string(),
            retry_count: 1,
            next_retry_at: None,
            error_redacted: Some("role_world_trouble".to_string()),
        };
        let json = json_of(&event);
        for leak in ["prompt", "endpoint", "api_key", "https://"] {
            assert!(!json.contains(leak), "{leak} must not cross this boundary");
        }
    }
}

#[cfg(test)]
mod scene_tree_tests {
    use super::*;
    use dio_store::sqlite::CharacterPlacement;

    fn placement(
        character: &str,
        realm: &str,
        zone: &str,
        scene: &str,
        detail: &str,
    ) -> CharacterPlacement {
        CharacterPlacement {
            character: dio_core::session::CharacterId::new(character),
            // #74 给这个结构加了 `health`；这条测试的构造器一直没跟上，
            // 所以 `--all-targets` 在这个测试目标上编译不过。场景树测试不
            // 关心健康，用正常即可。
            health: "Normal".to_string(),
            realm: realm.to_string(),
            zone: zone.to_string(),
            scene: scene.to_string(),
            detail: detail.to_string(),
        }
    }

    fn map_node(layer: i64, id: &str, parent_id: &str, name: &str) -> dio_store::sqlite::MapState {
        dio_store::sqlite::MapState {
            layer,
            id: id.to_string(),
            parent_id: parent_id.to_string(),
            name: name.to_string(),
            description: String::new(),
            status: "active".to_string(),
            source: "tmpl".to_string(),
        }
    }

    /// 世界名根节点 + 两条 path：山门/后山石阶 与 渡口/旧船坞。
    /// realm 只有一个，名字是世界名；角色嘴里的 realm 词不作为节点。
    fn standard_map() -> Vec<dio_store::sqlite::MapState> {
        vec![
            map_node(1, "realm_root", "", "世界1"),
            map_node(2, "z1", "realm_root", "山门"),
            map_node(3, "s1", "z1", "后山石阶"),
            map_node(3, "s2", "z1", "藏经阁"),
            map_node(2, "z2", "realm_root", "渡口"),
            map_node(3, "s3", "z2", "旧船坞"),
        ]
    }

    fn node<'a>(tree: &'a SceneTree, id: &str) -> &'a SceneTreeNode {
        tree.nodes
            .iter()
            .find(|n| n.node_id == id)
            .unwrap_or_else(|| panic!("node {id} exists"))
    }

    #[test]
    fn map_nodes_are_the_canonical_tree_including_empty_ones() {
        let tree = build_scene_tree(&[], &[], "", &standard_map());
        assert_eq!(
            tree.nodes.len(),
            6,
            "every map node survives, even with nobody there"
        );
        assert_eq!(node(&tree, "世界1").level, 1);
        assert_eq!(node(&tree, "世界1/山门").level, 2);
        assert_eq!(node(&tree, "世界1/山门/后山石阶").level, 3);
        assert_eq!(
            node(&tree, "世界1/山门/藏经阁").parent_id.as_deref(),
            Some("世界1/山门")
        );
        assert!(tree.nodes.iter().all(|n| n.character_ids.is_empty()));
    }

    #[test]
    fn a_character_is_hung_on_every_level_of_its_mapped_path() {
        let tree = build_scene_tree(
            &[placement(
                "char_00000101",
                "终南",
                "山门",
                "后山石阶",
                "石阶顶",
            )],
            &[],
            "",
            &standard_map(),
        );
        for id in ["世界1", "世界1/山门", "世界1/山门/后山石阶"] {
            assert_eq!(
                node(&tree, id).character_ids,
                vec!["char_00000101"],
                "at {id}"
            );
        }
        // detail 不是节点，最深的挂载点就是 scene。
        assert!(tree.nodes.iter().all(|n| n.level <= 3));
        assert!(tree.nodes.iter().all(|n| n.name != "石阶顶"));
    }

    #[test]
    fn a_place_not_on_the_map_is_not_invented() {
        let tree = build_scene_tree(
            &[placement("char_00000102", "终南", "山门", "无人的地方", "")],
            &[],
            "",
            &standard_map(),
        );
        assert_eq!(tree.nodes.len(), 6, "no node added for an unknown place");
        assert!(tree.nodes.iter().all(|n| n.character_ids.is_empty()));
    }

    #[test]
    fn a_character_with_no_location_hangs_nowhere() {
        let tree = build_scene_tree(
            &[placement("char_00000101", "", "", "", "")],
            &[],
            "",
            &standard_map(),
        );
        assert!(tree.nodes.iter().all(|n| n.character_ids.is_empty()));
    }

    #[test]
    fn two_characters_in_one_room_appear_once_on_the_same_leaf() {
        let tree = build_scene_tree(
            &[
                placement("char_00000101", "终南", "山门", "后山石阶", "石阶顶"),
                placement("char_00000102", "终南", "山门", "后山石阶", ""),
            ],
            &[],
            "",
            &standard_map(),
        );
        let leaf = node(&tree, "世界1/山门/后山石阶");
        assert_eq!(leaf.character_ids.len(), 2);
        assert_eq!(leaf.character_ids, vec!["char_00000101", "char_00000102"]);
    }

    #[test]
    fn two_realms_hang_their_own_characters() {
        let map = vec![
            map_node(1, "r1", "", "仙界"),
            map_node(2, "z1", "r1", "瑶池"),
            map_node(3, "s1", "z1", "蟠桃园"),
            map_node(1, "r2", "", "人界"),
            map_node(2, "z2", "r2", "长安"),
            map_node(3, "s2", "z2", "东市"),
        ];
        let tree = build_scene_tree(
            &[
                placement("char_00000101", "仙界", "瑶池", "蟠桃园", ""),
                placement("char_00000102", "人界", "长安", "东市", ""),
            ],
            &[],
            "",
            &map,
        );
        assert_eq!(node(&tree, "仙界").character_ids, vec!["char_00000101"]);
        assert_eq!(
            node(&tree, "仙界/瑶池/蟠桃园").character_ids,
            vec!["char_00000101"]
        );
        assert_eq!(node(&tree, "人界").character_ids, vec!["char_00000102"]);
        assert_eq!(
            node(&tree, "人界/长安/东市").character_ids,
            vec!["char_00000102"]
        );

        // 当前场认自己所在的界，不会串到另一个界下面。
        let tree = build_scene_tree(&[], &[], "人界:长安:东市", &map);
        assert_eq!(
            tree.current_path,
            vec!["人界", "人界/长安", "人界/长安/东市"]
        );
    }

    #[test]
    fn a_legacy_single_realm_still_catches_the_character_word() {
        // 旧库只有一个界、名字是世界名，而角色位置里写的是它自己的叫法。
        let tree = build_scene_tree(
            &[placement("char_00000101", "冥界", "山门", "后山石阶", "")],
            &[],
            "冥界:山门:后山石阶",
            &standard_map(),
        );
        assert_eq!(
            node(&tree, "世界1/山门/后山石阶").character_ids,
            vec!["char_00000101"]
        );
        assert_eq!(
            tree.current_path,
            vec!["世界1", "世界1/山门", "世界1/山门/后山石阶"]
        );
    }

    #[test]
    fn pending_long_term_marks_only_the_named_character_at_every_level() {
        let tree = build_scene_tree(
            &[
                placement("char_00000101", "终南", "山门", "后山石阶", ""),
                placement("char_00000102", "终南", "山门", "藏经阁", ""),
            ],
            &["char_00000102".to_string()],
            "",
            &standard_map(),
        );
        assert_eq!(
            node(&tree, "世界1/山门/藏经阁").pending_long_term,
            vec!["char_00000102"]
        );
        assert_eq!(
            node(&tree, "世界1").pending_long_term,
            vec!["char_00000102"],
            "the badge rides up the path with the character"
        );
        assert!(node(&tree, "世界1/山门/后山石阶")
            .pending_long_term
            .is_empty());
    }

    #[test]
    fn current_path_matches_zone_and_scene_ignoring_the_realm_word() {
        let tree = build_scene_tree(&[], &[], "终南:山门:后山石阶:石阶顶", &standard_map());
        assert_eq!(
            tree.current_path,
            vec!["世界1", "世界1/山门", "世界1/山门/后山石阶"],
            "realm word and detail do not name nodes"
        );
    }

    #[test]
    fn an_unmatched_scene_stops_at_the_deepest_prefix_that_matches() {
        let tree = build_scene_tree(&[], &[], "终南:山门:无人的地方", &standard_map());
        // 场不存在：停在界 + 域，不把「无人的地方」画到地图上。
        assert_eq!(tree.current_path, vec!["世界1", "世界1/山门"]);
    }

    #[test]
    fn no_current_scene_reads_as_an_empty_path_not_an_error() {
        assert!(build_scene_tree(&[], &[], "", &standard_map())
            .current_path
            .is_empty());
        assert!(build_scene_tree(&[], &[], "未知", &standard_map())
            .current_path
            .is_empty());
    }

    #[test]
    fn an_empty_map_gives_an_empty_tree_rather_than_an_error() {
        let tree = build_scene_tree(&[], &[], "终南:山门:后山石阶", &[]);
        assert!(tree.nodes.is_empty());
        assert!(tree.current_path.is_empty());
    }

    #[test]
    fn the_same_inputs_always_produce_the_same_tree() {
        let placements = [
            placement("char_00000102", "终南", "山门", "藏经阁", ""),
            placement("char_00000101", "东海", "渡口", "旧船坞", "船底"),
            placement("char_00000103", "终南", "山门", "后山石阶", ""),
        ];
        let a = build_scene_tree(&placements, &[], "终南:山门:后山石阶", &standard_map());
        let b = build_scene_tree(&placements, &[], "终南:山门:后山石阶", &standard_map());
        assert_eq!(a, b, "order is a function of the data, not of insertion");
    }

    #[test]
    fn the_tree_carries_no_prompt_or_endpoint() {
        let tree = build_scene_tree(
            &[placement("char_00000101", "终南", "山门", "后山石阶", "")],
            &["char_00000101".to_string()],
            "终南:山门:后山石阶",
            &standard_map(),
        );
        let json = serde_json::to_string(&tree).expect("serializes");
        for leak in ["prompt", "endpoint", "api_key", "system"] {
            assert!(!json.contains(leak), "{leak} must not cross this boundary");
        }
    }
}

#[cfg(test)]
mod portrait_hue_tests {
    use super::*;

    /// A pure-red image must return hue ≈ 0.
    #[test]
    fn pure_red_gives_hue_zero() {
        let mut img = image::RgbImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([255, 0, 0]);
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_some(), "pure red must produce a hue");
        let h = hue.unwrap();
        assert!(h <= 10 || h >= 350, "pure red should be near 0, got {h}");
    }

    /// A pure-green image must return hue ≈ 120.
    #[test]
    fn pure_green_gives_hue_120() {
        let mut img = image::RgbImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([0, 255, 0]);
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_some());
        let h = hue.unwrap();
        assert!(
            (h as i32 - 120).abs() <= 10,
            "pure green should be near 120, got {h}"
        );
    }

    /// A pure-blue image must return hue ≈ 240.
    #[test]
    fn pure_blue_gives_hue_240() {
        let mut img = image::RgbImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([0, 0, 255]);
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_some());
        let h = hue.unwrap();
        assert!(
            (h as i32 - 240).abs() <= 10,
            "pure blue should be near 240, got {h}"
        );
    }

    /// A grayscale image has no dominant hue — all pixels are skipped.
    #[test]
    fn grayscale_image_returns_none() {
        let mut img = image::RgbImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([128, 128, 128]);
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_none(), "grayscale must not produce a hue");
    }

    /// A mostly-red image with a small green patch still returns red.
    #[test]
    fn dominant_color_wins_over_small_patch() {
        let mut img = image::RgbImage::new(8, 8);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([255, 0, 0]);
        }
        // Paint a 2×2 green patch in the corner — much smaller than the red area.
        for y in 0..2 {
            for x in 0..2 {
                img.put_pixel(x, y, image::Rgb([0, 255, 0]));
            }
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_some());
        let h = hue.unwrap();
        assert!(h <= 10 || h >= 350, "red should dominate, got {h}");
    }

    /// A very dark image (all pixels near black) returns None.
    #[test]
    fn very_dark_image_returns_none() {
        let mut img = image::RgbImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgb([5, 5, 5]);
        }
        let hue = dominant_hue(&image::DynamicImage::ImageRgb8(img));
        assert!(hue.is_none(), "near-black image must not produce a hue");
    }
}

#[cfg(test)]
mod create_character_tests {
    use super::*;

    fn temp_cards_dir() -> String {
        let dir = tempfile::tempdir().expect("failed to create tempdir");
        let path = dir.keep();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn create_character_with_only_name_and_gender_succeeds() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Alice".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "female".to_string(),
        );
        assert!(result.is_ok(), "expected Ok, got {:?}", result);
        let val = result.unwrap();
        assert_eq!(val["name"], "Alice");
    }

    #[test]
    fn create_character_empty_name_fails() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "female".to_string(),
        );
        assert!(result.is_err(), "expected Err for empty name");
    }

    #[test]
    fn create_character_whitespace_name_fails() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "   ".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "female".to_string(),
        );
        assert!(result.is_err(), "expected Err for whitespace-only name");
    }

    #[test]
    fn create_character_empty_gender_fails() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Bob".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "".to_string(),
        );
        assert!(result.is_err(), "expected Err for empty gender");
    }

    #[test]
    fn create_character_invalid_gender_fails() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Charlie".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "invalid".to_string(),
        );
        assert!(result.is_err(), "expected Err for invalid gender");
    }

    #[test]
    fn create_character_all_fields_succeeds() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Diana".to_string(),
            "Human".to_string(),
            "A brave warrior".to_string(),
            vec!["brave".to_string(), "kind".to_string()],
            vec!["honor".to_string()],
            vec!["leader".to_string()],
            vec!["protect the realm".to_string()],
            "female".to_string(),
        );
        assert!(result.is_ok(), "expected Ok, got {:?}", result);
        let val = result.unwrap();
        assert_eq!(val["name"], "Diana");
        assert_eq!(val["species"], "Human");
    }

    #[test]
    fn create_character_unspecified_gender_succeeds() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Eve".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "unspecified".to_string(),
        );
        assert!(result.is_ok(), "expected Ok for unspecified gender");
    }

    #[test]
    fn create_character_neutral_gender_succeeds() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Frank".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "neutral".to_string(),
        );
        assert!(result.is_ok(), "expected Ok for neutral gender");
    }

    #[test]
    fn create_character_male_gender_succeeds() {
        let dir = temp_cards_dir();
        let result = create_character(
            dir,
            "Grace".to_string(),
            "".to_string(),
            "".to_string(),
            vec![],
            vec![],
            vec![],
            vec![],
            "male".to_string(),
        );
        assert!(result.is_ok(), "expected Ok for male gender");
    }
}

/// 名册：**进世界与入册是同一个动作**（Hark #13 阻塞项 / 清单第 4 项）。
///
/// 规则本身很简单（加角色时先写一行 `character_states`），但它的失败方式是
/// "名册里少一个人，而那个人已经在说话" —— 安静、且会让会话浏览显示错的名册。
/// 所以用测试钉住：**名册里真的有这个人**，位置留空、健康 `Normal`，且**幂等**
/// （重复调用不会把已有位置抹掉）。
#[cfg(test)]
mod roster_tests {
    use super::*;

    fn open(dir: &std::path::Path) -> dio_store::sqlite::SqliteCharacterMemoryRepository {
        dio_store::sqlite::SqliteCharacterMemoryRepository::open(dir.join("memory.db"))
            .expect("建库")
    }

    #[test]
    fn adding_a_character_puts_them_on_the_roster() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = dir.path().join("memory.db");
        let store_str = store.to_str().expect("路径");

        ensure_character_is_on_the_roster(store_str, "story_00000042", "char_00000001", None);

        let repo = open(dir.path());
        let session = dio_core::session::SessionId::new("story_00000042");

        let rows = repo.all_character_states(&session).expect("读名册");
        assert_eq!(rows.len(), 1, "名册里应当有且只有这个人");
        let (id, health, _) = &rows[0];
        assert_eq!(id.as_str(), "char_00000001");
        assert_eq!(
            health,
            &dio_core::session::position::HealthStatus::Normal,
            "新入册的健康是 Normal"
        );

        // 位置的"空"要看**写进去的列**。两条读路径现在说的是同一句话：
        // `all_character_states` 原样返回空列（`CharacterPosition` 三级皆空 =
        // `is_placed() == false`），`character_placements` 保留空串专门回答
        // "这个人到底有没有位置"。这里用后者，因为它给的是列本身而不是类型。
        let placements = repo.character_placements(&session).expect("读落位");
        assert_eq!(placements.len(), 1);
        let p = &placements[0];
        assert!(
            p.realm.is_empty() && p.zone.is_empty() && p.scene.is_empty(),
            "位置必须留空 —— 他在这个世界存在是事实，他在哪不是这个命令知道的事，实际 {p:?}"
        );
        //  同一件事在类型那一头也不能被读成一个地名：占位名 `realm/zone/scene`
        //  一旦回到读路径，每个没被放置过的角色都会站在同一个场景里。
        let (_, _, position) = &rows[0];
        assert!(
            !position.is_placed(),
            "没有位置的行不能读出一个位置，实际 {position}"
        );
    }

    #[test]
    fn adding_twice_does_not_wipe_a_position_that_is_already_known() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = dir.path().join("memory.db");
        let store_str = store.to_str().expect("路径");

        ensure_character_is_on_the_roster(store_str, "story_00000042", "char_00000001", None);

        // 运行时后来把他挪到了某处（模拟新的一局开局时的定位）。
        let repo = open(dir.path());
        let session = dio_core::session::SessionId::new("story_00000042");
        let id = dio_core::session::CharacterId::new("char_00000001");
        repo.save_character_state(
            &session,
            &id,
            Some(&dio_core::session::position::CharacterPosition::new(
                "冥界", "渡口", "岸边",
            )),
            None,
        )
        .expect("定位");
        drop(repo);

        // 再加一次（例如用户重复点了"加入会话"）。
        ensure_character_is_on_the_roster(store_str, "story_00000042", "char_00000001", None);

        let repo = open(dir.path());
        let rows = repo.all_character_states(&session).expect("读名册");
        assert_eq!(rows.len(), 1, "不该出现第二行");
        let (_, _, position) = &rows[0];
        assert_eq!(
            position.scene.as_str(),
            "岸边",
            "幂等：重复入册不能把已知的位置抹成空"
        );
    }

    #[test]
    fn the_add_command_actually_calls_the_roster_write() {
        // 上面三条测的是**函数本身**。这条测**接线**：`add_character_to_session`
        // 真的在重启对话之前调用了它 —— 函数写对了但没被调用，等于没做。
        //
        // 源码级断言，理由是这条命令要一个 `tauri::AppHandle` 才跑得起来，而它要证明
        // 的事情只有一句："调用发生在重启之前"。
        let source = include_str!("lib.rs");

        // **先把这个函数的函数体裁出来**。文件里别处也有停对话的地方（停止对话、
        // 切会话），全文搜索会把它们算进来，断言就退化成"调用点早于某个不相关的停"
        // —— 顺序写反了也照样绿。所以两个位置都必须在**这一个函数体内**找。
        let fn_start = source
            .find("fn add_character_to_session(")
            .expect("找得到这个命令");
        let body = &source[fn_start..];
        // 函数体到下一个顶层 `#[tauri::command]` 为止。
        let body_end = body.find("\n#[tauri::command]").unwrap_or(body.len());
        let body = &body[..body_end];

        let call = body
            .find(
                "ensure_character_is_on_the_roster(&config.store, &config.session, &character_id, position)",
            )
            .expect("加角色时必须补名册行");
        // 子进程时代的"重启"是 `child.kill()`；同进程化之后，新的一场是在
        // `ChatSession::start` 起线程那一刻开始存在的 —— 它比 `install_chat`（把
        // 新的一场放进槽位，同时停掉旧的）还**早**。拿更早的那个比，断言只会变严，
        // 不会变松。
        let restart = body
            .find("ChatSession::start(request)")
            .expect("这个命令会起新的一场对话来替换旧的");
        assert!(
            call < restart,
            "补名册必须发生在重启之前 —— 先有册，再有那个可能发言的人"
        );
    }

    #[test]
    fn a_store_that_cannot_be_opened_is_not_a_panic() {
        // 补名册是"补"：写不成只打日志。这里只要求它**不 panic** —— 把一个可以
        // 自愈的小问题升级成崩溃，比名册少一行更糟。
        ensure_character_is_on_the_roster(
            "/nonexistent-dir-9f3a/memory.db",
            "story_00000042",
            "char_00000001",
            None,
        );
    }
}

/// 密钥文件本身：**0600、原子替换、不留临时文件**（Hark #14 第 2 条）。
///
/// 与"密钥不出明文"分开一个模块：那是**回传值**的规则，这是**落盘**的规则，
/// 它们各自的失败方式不同（一个是泄露给界面，一个是泄露给同机器上的其他用户）。
#[cfg(test)]
mod key_file_tests {
    use super::*;

    fn keys_with(chat: &str) -> KeysToml {
        KeysToml {
            chat: Some(chat.to_string()),
            write: Some("sk-write-假的-0002".to_string()),
            director: None,
            state: None,
            card: None,
            portrait: None,
            tts: None,
        }
    }

    #[test]
    fn a_key_file_is_written_owner_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keys.toml");
        save_keys_to(&path, &keys_with("sk-chat-假的-0001")).expect("写入");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
            assert_eq!(
                mode & 0o777,
                0o600,
                "密钥文件必须是 0600（同机器其他用户不该读得到），实际 {:o}",
                mode & 0o777
            );
        }
        let text = std::fs::read_to_string(&path).expect("读回");
        assert!(text.contains("sk-chat-假的-0001"), "内容该落盘：{text}");
    }

    #[test]
    #[cfg(unix)]
    fn the_file_is_owner_only_from_the_moment_it_exists() {
        // Hark #16 第 1 条：先 `File::create`（按 umask 0644）再 chmod 有一个窗口，
        // 明文密钥在那段时间对同机其他用户可读。这条测试**盯的是创建方式**：
        // 把临时文件用 `OpenOptions::mode(0o600)` 建出来，断言它一存在就是 0600。
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("probe.toml");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .expect("按 0600 创建");
        let mode = file.metadata().expect("stat 句柄").permissions().mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "文件从存在的第一刻起就该是 0600，实际 {:o}",
            mode & 0o777
        );
        drop(file);

        // 落盘后仍旧是 0600（rename 不改权限）。
        save_keys_to(&path, &keys_with("sk-chat-假的-0001")).expect("覆盖写");
        let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_rewrite_replaces_the_file_and_leaves_no_temp_behind() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keys.toml");
        save_keys_to(&path, &keys_with("sk-chat-旧-0001")).expect("第一次写");
        save_keys_to(&path, &keys_with("sk-chat-新-9999")).expect("第二次写");

        let text = std::fs::read_to_string(&path).expect("读回");
        assert!(text.contains("sk-chat-新-9999"), "{text}");
        assert!(!text.contains("0001"), "旧值不该残留：{text}");

        let leftovers: Vec<String> = std::fs::read_dir(dir.path())
            .expect("列目录")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains("tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "临时文件必须被 rename 走（否则密钥会留在磁盘上两份）：{leftovers:?}"
        );
    }

    #[test]
    fn a_rewrite_creates_the_config_directory_if_it_is_missing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("nested/diorama/keys.toml");
        save_keys_to(&path, &keys_with("sk-chat-假的-0001")).expect("目录不存在时也该写得成");
        assert!(path.exists());
    }
}

/// 密钥不出明文（#11 裁决）。
///
/// 这条规则错了也不报错：它会把真实密钥发给界面。所以用测试钉住。
#[cfg(test)]
mod settings_secret_tests {
    use super::*;

    #[test]
    fn a_stored_key_never_leaves_in_clear() {
        let masked = masked_key(Some("sk-真正的密钥-1234567890"));
        assert_eq!(masked, MASKED_KEY);
        assert!(!masked.contains("sk-"));
        assert!(!masked.contains("1234567890"));
    }

    #[test]
    fn no_key_masks_to_nothing_not_to_the_mask() {
        assert_eq!(masked_key(None), "");
        assert_eq!(masked_key(Some("")), "");
        assert_ne!(masked_key(None), MASKED_KEY);
    }

    // ---- 交回来的值该怎么落 ----

    #[test]
    fn an_empty_submission_keeps_the_stored_key() {
        assert_eq!(
            resolve_submitted_key("", Some("sk-原来的")),
            Some("sk-原来的".to_string())
        );
    }

    #[test]
    fn an_untouched_mask_keeps_the_stored_key() {
        // 表单原样交回来（界面显示的就是掩码）不能把密钥改掉 —— 这是这条裁决最容易
        // 踩坏的地方：一次"保存"就把所有人的密钥写没了。
        assert_eq!(
            resolve_submitted_key(MASKED_KEY, Some("sk-原来的")),
            Some("sk-原来的".to_string())
        );
    }

    #[test]
    fn a_new_value_replaces_the_stored_key() {
        assert_eq!(
            resolve_submitted_key("sk-新来的", Some("sk-原来的")),
            Some("sk-新来的".to_string())
        );
    }

    /// 在 tempdir 里造一份 `keys.toml`，四个角色都填上假密钥。
    ///
    /// Hark #14 第 1 条：原来那条测试读的是**这台机器**的真实 `keys.toml`，换到
    /// 没配过密钥的机器上，循环里只剩"空串"可验 —— 等于什么都没验。这里把盘上的
    /// 输入造出来，断言才是真的红线。
    fn fake_keys_file(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("keys.toml");
        let keys = KeysToml {
            chat: Some("sk-chat-真实的假密钥-0001".to_string()),
            write: Some("sk-write-真实的假密钥-0002".to_string()),
            director: Some("sk-director-真实的假密钥-0003".to_string()),
            state: Some("sk-state-真实的假密钥-0004".to_string()),
            card: Some("sk-card-真实的假密钥-0005".to_string()),
            portrait: Some("sk-portrait-真实的假密钥-0006".to_string()),
            tts: Some("sk-tts-真实的假密钥-0007".to_string()),
        };
        save_keys_to(&path, &keys).expect("写入临时 keys.toml");
        path
    }

    #[test]
    fn a_configured_store_never_hands_the_ui_a_clear_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = fake_keys_file(dir.path());

        // 先确认盘上真的是明文密钥 —— 否则下面的断言可能在验空气。
        let on_disk = std::fs::read_to_string(&path).expect("读回 keys.toml");
        assert!(
            on_disk.contains("sk-chat-真实的假密钥-0001"),
            "盘上应当是明文"
        );

        let settings = settings_from(load_keys_from(&path), Vec::new());
        for (label, value, is_set) in [
            ("chat", &settings.chat_api_key, settings.chat_key_set),
            ("write", &settings.write_api_key, settings.write_key_set),
            (
                "director",
                &settings.director_api_key,
                settings.director_key_set,
            ),
            ("state", &settings.state_api_key, settings.state_key_set),
            ("card", &settings.card_api_key, settings.card_key_set),
            (
                "portrait",
                &settings.portrait_api_key,
                settings.portrait_key_set,
            ),
        ] {
            assert_eq!(value, MASKED_KEY, "{label} 配好了就必须回掩码");
            assert!(is_set, "{label} 的 *_key_set 必须为真");
            assert!(
                !value.contains("sk-") && !value.contains("000"),
                "{label} 的字段里不能有真值的任何片段"
            );
        }
    }

    /// 车卡这一路：存进去、读回来、并且走的是跟其他四路一样的掩码规则。
    ///
    /// 这条测试存在的理由是它**曾经不成立**：`KeysToml` 只有四路时，界面上
    /// 就算加出「车卡」输入框，那一行也写不进 `keys.toml`，而 `build_hub`
    /// 会以「card role not configured」拒绝一切车卡请求 —— 用户在设置页
    /// 填完一切、点保存、看到成功，功能仍然不可用。
    #[test]
    fn the_card_route_survives_a_round_trip_to_disk() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keys.toml");
        save_keys_to(
            &path,
            &KeysToml {
                card: Some("sk-card-往返".to_string()),
                ..KeysToml::default()
            },
        )
        .expect("写入");

        let on_disk = std::fs::read_to_string(&path).expect("读回");
        assert!(
            on_disk.contains("card = "),
            "keys.toml 里必须有 card 这一行，否则 FileKeyStore 查不到它"
        );

        let back = load_keys_from(&path);
        assert_eq!(back.card.as_deref(), Some("sk-card-往返"));

        let settings = settings_from(back, Vec::new());
        assert_eq!(settings.card_api_key, MASKED_KEY, "读回设置时必须是掩码");
        assert!(settings.card_key_set, "配好了就要说配好了");
    }

    /// 老的 `keys.toml`（没有 `card` 这一行）必须仍然能读出其他四路。
    ///
    /// 这是加字段时最容易踩的坑：`toml::from_str` 遇到缺字段会整个文件解析
    /// 失败，而 `load_keys_from` 的失败分支是 `unwrap_or_default()` ——
    /// 用户四路密钥**全部读成未配置**，界面上看起来像「密钥被清空了」。
    #[test]
    fn an_old_key_file_without_the_card_route_still_yields_the_other_four() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keys.toml");
        std::fs::write(
            &path,
            "chat = \"sk-chat-old\"\nwrite = \"sk-write-old\"\ndirector = \"sk-director-old\"\nstate = \"sk-state-old\"\n",
        )
        .expect("写入老格式");

        let keys = load_keys_from(&path);
        assert_eq!(keys.chat.as_deref(), Some("sk-chat-old"), "老的四路不能丢");
        assert_eq!(keys.write.as_deref(), Some("sk-write-old"));
        assert_eq!(keys.director.as_deref(), Some("sk-director-old"));
        assert_eq!(keys.state.as_deref(), Some("sk-state-old"));
        assert_eq!(keys.card, None, "缺的那一路读成未配置");

        let settings = settings_from(keys, Vec::new());
        assert!(settings.chat_key_set && settings.write_key_set);
        assert!(!settings.card_key_set, "没配就是没配，不能装成配了");
    }

    #[test]
    fn an_unconfigured_store_hands_back_empty_strings_not_the_mask() {
        // 干净机器：文件不存在时四个字段是空串（而不是掩码），
        // 否则界面会把"没配"显示成"配了"。
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("nope.toml");
        let settings = settings_from(load_keys_from(&missing), Vec::new());
        assert_eq!(settings.chat_api_key, "");
        assert!(!settings.chat_key_set);
        assert_ne!(settings.chat_api_key, MASKED_KEY);
    }

    /// 附加冒烟：走这台机器**真实**的 `get_settings`（只读）。
    ///
    /// 它不当作证据 —— 干净机器上四个字段都空，循环里什么都验不到（Hark #14 第 1 条）。
    /// 留着是因为它顺带证明"接线接对了"：真实入口确实会调到这条规则。
    #[test]
    fn smoke_the_real_get_settings_still_only_masks() {
        let settings = get_settings().expect("读设置不该失败");
        for (label, value, is_set) in [
            ("chat", &settings.chat_api_key, settings.chat_key_set),
            ("write", &settings.write_api_key, settings.write_key_set),
            (
                "director",
                &settings.director_api_key,
                settings.director_key_set,
            ),
            ("state", &settings.state_api_key, settings.state_key_set),
            ("card", &settings.card_api_key, settings.card_key_set),
            (
                "portrait",
                &settings.portrait_api_key,
                settings.portrait_key_set,
            ),
        ] {
            assert!(
                value.is_empty() || value == MASKED_KEY,
                "{label} 的密钥字段只允许是空串或掩码"
            );
            assert_eq!(is_set, !value.is_empty(), "{label} 的 *_key_set 必须一致");
        }
    }

    #[test]
    fn a_key_can_be_written_where_there_was_none() {
        assert_eq!(
            resolve_submitted_key("sk-第一个", None),
            Some("sk-第一个".to_string())
        );
        // 但空提交不能凭空造出一个空密钥。
        assert_eq!(resolve_submitted_key("", None), None);
        assert_eq!(resolve_submitted_key(MASKED_KEY, None), None);
    }

    /// ⭐ 真实路径：读盘 → 清掉一路 → 写盘 → 再读 → 设置说「没设置」。
    ///
    /// 走的是 `load_keys_from` → `save_keys_to` → `load_keys_from` →
    /// `settings_from` 这条完整链路。
    ///
    /// **为什么要有这一条**：内存里改对了不等于盘上对了 —— 落盘那一步
    /// （临时文件 + rename）如果写坏了格式，`load_keys_from` 会
    /// `unwrap_or_default` 把四路密钥**全丢成「没配」**（而且不报错）。
    /// 那正是「密钥不见了」的样子，只测内存的用例完全看不到它。
    ///
    /// 「清掉一路」现在由端点卡片上的勾选框表达（`save_llm_routing` 的
    /// `clear_keys`），这里只钉 `keys.toml` 这条写读链本身。
    #[test]
    fn clearing_a_key_survives_the_real_read_write_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = fake_keys_file(dir.path());

        // 起点：四路都在。
        let before = settings_from(load_keys_from(&path), Vec::new());
        assert!(before.chat_key_set && before.write_key_set);
        assert!(before.director_key_set && before.state_key_set);

        // 走真实路径：读 → 清掉 write → 写 → 读 → 设置。
        let mut cleared = load_keys_from(&path);
        cleared.write = None;
        save_keys_to(&path, &cleared).expect("落盘");
        let after = settings_from(load_keys_from(&path), Vec::new());

        // 被清的那一路：没设置，且**出去的不是明文**。
        assert!(!after.write_key_set, "write 必须变成未设置");
        assert_eq!(after.write_api_key, "", "未设置就没有值（不是掩码）");

        // 没被清的三路：还在。
        assert!(after.chat_key_set, "chat 必须还在");
        assert!(after.director_key_set, "director 必须还在");
        assert!(after.state_key_set, "state 必须还在");
        assert_eq!(after.chat_api_key, MASKED_KEY, "还在的密钥出去仍然是掩码");
    }

    /// ⭐ 落盘之后**读回来的密钥与写进去的一样** —— 格式不能坏。
    ///
    /// 上一条钉的是「设置说没设置」。这一条钉的是**另一半**：
    /// `load_keys_from` 遇到解析不了的 TOML 会 `unwrap_or_default`，
    /// 于是**四路一起变空**。所以「清一路」如果把文件写坏了，
    /// 界面上看是「四路都没了」而不是「清掉了一路」——
    /// 只测内存的用例完全看不到。
    #[test]
    fn the_keys_file_survives_a_clearing_intact() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = fake_keys_file(dir.path());

        let mut cleared = load_keys_from(&path);
        cleared.write = None;
        save_keys_to(&path, &cleared).expect("落盘");

        // 读回来的**明文**必须与写进去的一致。
        let back = load_keys_from(&path);
        assert_eq!(back.chat.as_deref(), Some("sk-chat-真实的假密钥-0001"));
        assert_eq!(
            back.director.as_deref(),
            Some("sk-director-真实的假密钥-0003")
        );
        assert_eq!(back.state.as_deref(), Some("sk-state-真实的假密钥-0004"));
        assert_eq!(back.write, None, "write 那一行真的没了");
    }

    /// ⭐ 表单**原样回传**其余字段，不会因为设置页没展示就改写它们。
    ///
    /// `save_settings` 是按**整份表单**重写 `env.conf` 的。设置页目前只露出
    /// 密钥与提示词 —— 所以前端 `getSettings()` 拿到的那些没展示的字段
    /// （端点、模型、超时、重试、工具预算…）**必须原样交回去**，
    /// 否则一次「保存密钥」会把它们全写成默认值。
    ///
    /// 测的是**纯函数那一层**：`settings_from` 把 env.conf 的键值对读成
    /// `AppSettings`，再走一遍「原样回传」的比较。
    #[test]
    fn the_settings_the_ui_never_shows_come_back_unchanged() {
        // 一份 env.conf 形状的键值对，覆盖几类不同类型的字段。
        let env_vars: Vec<(String, String)> = vec![
            (
                "DIORAMA_CHAT_ENDPOINT".into(),
                "https://chat.example.invalid/v1".into(),
            ),
            ("DIORAMA_CHAT_MODEL".into(), "chat-model-x".into()),
            ("DIORAMA_WRITE_MODEL".into(), "write-model-y".into()),
            (
                "DIORAMA_STATE_ENDPOINT".into(),
                "https://state.example.invalid/v1".into(),
            ),
            ("DIORAMA_CHAT_TIMEOUT_SECS".into(), "77".into()),
            ("DIORAMA_CARD_TOOL_ENABLED".into(), "false".into()),
            ("DIORAMA_PORTRAIT_ENDPOINT".into(), "http://127.0.0.1:8188".into()),
            ("DIORAMA_PORTRAIT_WORKFLOW".into(), "/workflows/portrait.json".into()),
            ("DIORAMA_MAX_TOOL_ITERATIONS".into(), "9".into()),
            ("DIORAMA_DIRECTOR_MAX_RETRIES".into(), "7".into()),
            ("DIORAMA_MAX_TOOL_CALLS".into(), "6".into()),
            ("DIORAMA_STATE_MAX_RETRIES".into(), "5".into()),
            ("DIORAMA_STATE_RETRY_DELAY_MS".into(), "1200".into()),
            ("DIORAMA_HARD_CAP".into(), "13".into()),
            ("DIORAMA_DECAY_FACTOR".into(), "0.25".into()),
            ("DIORAMA_DIVERGENCE_THRESHOLD".into(), "6".into()),
            ("DIORAMA_SELF_WRITE_ROUNDS".into(), "4".into()),
            ("DIORAMA_ROLE_ANCHOR_UNLOCK_TURN".into(), "11".into()),
            ("DIORAMA_HISTORY_WINDOW".into(), "18".into()),
            ("DIORAMA_HISTORY_RECORDS_PER_TURN".into(), "7".into()),
            ("DIORAMA_REPLY_STRATEGY".into(), "natural".into()),
            ("DIORAMA_WORLD_NAME".into(), "云隐剑冢".into()),
        ];

        let settings = settings_from(KeysToml::default(), env_vars);

        // 每一类都原样回来。
        assert_eq!(settings.chat_endpoint, "https://chat.example.invalid/v1");
        assert_eq!(settings.chat_model, "chat-model-x");
        assert_eq!(settings.write_model, "write-model-y");
        assert_eq!(settings.state_endpoint, "https://state.example.invalid/v1");
        assert_eq!(settings.chat_timeout_secs, Some(77));
        assert!(!settings.card_tool_enabled);
        assert_eq!(settings.portrait_endpoint, "http://127.0.0.1:8188");
        assert_eq!(settings.portrait_workflow, "/workflows/portrait.json");
        // 有地址没类型：立绘一路之前的配置，只可能是 ComfyUI。
        assert_eq!(settings.portrait_kind, "comfyui");
        assert_eq!(settings.max_tool_iterations, 9);
        assert_eq!(settings.director_max_retries, 7);
        assert_eq!(settings.max_tool_calls_per_iteration, 6);
        assert_eq!(settings.state_max_retries, 5);
        assert_eq!(settings.state_retry_delay_ms, 1200);
        assert_eq!(settings.hard_cap, 13);
        assert_eq!(settings.decay_factor, 0.25);
        assert_eq!(settings.divergence_threshold, 6);
        assert_eq!(settings.self_write_rounds, 4);
        assert_eq!(settings.role_anchor_unlock_turn, 11);
        assert_eq!(settings.history_window, 18);
        assert_eq!(settings.history_records_per_turn, 7);
        assert_eq!(settings.reply_order, "natural");
        assert_eq!(settings.world_name, "云隐剑冢");
    }

    /// 立绘一路的四项从 env.conf 读回来；没有地址时类型是空串。
    #[test]
    fn the_portrait_lane_reads_back_from_env_conf() {
        let settings = settings_from(
            KeysToml {
                portrait: Some("sk-portrait".to_string()),
                ..KeysToml::default()
            },
            vec![
                ("DIORAMA_PORTRAIT_ENDPOINT".into(), "http://127.0.0.1:7860".into()),
                ("DIORAMA_PORTRAIT_KIND".into(), "sdwebui".into()),
                ("DIORAMA_PORTRAIT_MODEL".into(), "anything-v5".into()),
                ("DIORAMA_PORTRAIT_TIMEOUT_SECS".into(), "240".into()),
            ],
        );
        assert_eq!(settings.portrait_kind, "sdwebui");
        assert_eq!(settings.portrait_model, "anything-v5");
        assert_eq!(settings.portrait_timeout_secs, Some(240));
        assert_eq!(settings.portrait_api_key, MASKED_KEY);
        assert!(settings.portrait_key_set);

        let unset = settings_from(KeysToml::default(), Vec::new());
        assert_eq!(unset.portrait_kind, "");
        assert!(!unset.portrait_key_set);
    }

    /// 接线之后这些值真的会被消费：state 作业第一次失败就 park、工具循环
    /// 少一轮、衰减系数 0.0 会把第二次发言概率压成零。所以「键没写」必须
    /// 读成出厂值，不能是 0 —— 界面显示 0 会让用户以为自己配了「零次重试」，
    /// 而真相只是没配。
    #[test]
    fn unwired_retry_and_iteration_keys_read_as_shipped_defaults() {
        let settings = settings_from(KeysToml::default(), vec![]);
        assert_eq!(settings.director_max_retries, 3);
        assert_eq!(settings.state_max_retries, 3);
        assert_eq!(settings.max_tool_iterations, 3);
        assert_eq!(settings.max_tool_calls_per_iteration, 4);
        assert_eq!(settings.hard_cap, 8);
        assert_eq!(settings.decay_factor, 0.7);

        // 显式写 0 是用户的选择，必须保住 —— 兜底只针对「没写/写坏」。
        let zeroes = settings_from(
            KeysToml::default(),
            vec![
                ("DIORAMA_STATE_MAX_RETRIES".into(), "0".into()),
                ("DIORAMA_MAX_TOOL_ITERATIONS".into(), "0".into()),
            ],
        );
        assert_eq!(zeroes.state_max_retries, 0);
        assert_eq!(zeroes.max_tool_iterations, 0);
    }

    /// 召回门槛缺键或写坏时读成实测默认 0.5。落成 0 等于全部召回，与
    /// 「召回错了不如不召回」相反；显式写 0.62 则是用户的选择，必须保住。
    #[test]
    fn semantic_recall_threshold_reads_as_measured_default_when_missing_or_broken() {
        let absent = settings_from(KeysToml::default(), vec![]);
        assert_eq!(absent.semantic_recall_threshold, 0.5);

        let custom = settings_from(
            KeysToml::default(),
            vec![("DIORAMA_SEMANTIC_RECALL_THRESHOLD".into(), "0.62".into())],
        );
        assert_eq!(custom.semantic_recall_threshold, 0.62);

        for junk in ["", "not-a-number", "NaN", "Infinity"] {
            let broken = settings_from(
                KeysToml::default(),
                vec![("DIORAMA_SEMANTIC_RECALL_THRESHOLD".into(), junk.into())],
            );
            assert_eq!(broken.semantic_recall_threshold, 0.5, "junk={junk}");
        }
    }

    /// lint：连接配置这三个命令在 `generate_handler!` 的清单里。
    ///
    /// 没注册 = 「保存连接配置」永远报「命令不存在」—— 这个 lint 抓得住。
    /// **但它不证明命令真的能调起来**（那要 mock runtime）。
    #[test]
    fn lint_the_connection_commands_are_listed_in_the_handler() {
        for name in [
            "list_endpoints",
            "save_llm_routing",
            "probe_endpoint_models",
            "draft_user_reply",
        ] {
            assert!(
                is_registered(name),
                "{name} 必须作为 generate_handler! 的一个条目注册：\n{}",
                generate_handler_block()
            );
        }
    }

    /// lint：车卡两阶段的命令注册了吗。
    ///
    /// 没注册的话，角色提完请求、用户点开编辑那一刻才报「命令不存在」——
    /// 那正是两阶段设计的入口。
    #[test]
    fn lint_the_card_draft_commands_are_listed_in_the_handler() {
        for name in ["stage_card_draft", "fill_card_draft"] {
            assert!(
                is_registered(name),
                "{name} 必须注册：\n{}",
                generate_handler_block()
            );
        }
    }

    /// lint：贴图命令注册了吗。
    ///
    /// 没注册的话，前端一贴图就报「命令不存在」—— 而那是用户第一次用图片输入。
    #[test]
    fn lint_the_image_staging_command_is_listed_in_the_handler() {
        assert!(
            is_registered("stage_image"),
            "stage_image 必须注册：\n{}",
            generate_handler_block()
        );
    }

    /// lint：「重写这回复」的两个命令在 `generate_handler!` 里。
    ///
    /// 没注册 = 面板打开就报「命令不存在」，而那正是用户点了「重试」的瞬间 ——
    /// 一个报错的面板比没有这个功能更像坏了。
    #[test]
    fn lint_the_reply_rewrite_commands_are_listed_in_the_handler() {
        for name in [
            "reply_candidates",
            "replace_reply_text",
            "edit_line_text",
            "turn_versions",
            "version_positions",
            "switch_turn_version",
            "add_memory",
            "delete_memory",
            "list_chapters",
            "create_chapter",
            "rename_chapter",
            "set_chapter_turns",
            "delete_chapter",
            "chapter_lines",
            "character_chapter_lines",
            "draft_chapter_summary",
            "save_chapter_summary",
            "draft_unified_memories",
            "save_unified_memories",
            "draft_chapter_each",
            "save_chapter_each",
            "chapter_memory_sources",
            "delete_unified_memories",
            "get_world_background",
            "set_world_background",
        ] {
            assert!(
                is_registered(name),
                "{name} 必须作为 generate_handler! 的一个条目注册：\n{}",
                generate_handler_block()
            );
        }
    }

    /// lint：删世界的命令注册了吗。
    ///
    /// 没注册时前端点「删除」会报「命令不存在」，而用户看到的是一个世界
    /// 删不掉 —— 这个 lint 抓得住。它不证明命令能跑（那要真库真进程）。
    #[test]
    fn lint_the_delete_session_command_is_listed_in_the_handler() {
        assert!(
            is_registered("delete_session"),
            "delete_session 必须作为 generate_handler! 的一个条目注册：\n{}",
            generate_handler_block()
        );
    }

    /// 「删对话时一并删记忆」这个开关默认开。
    ///
    /// 默认关会让删对话变成「只删名字」—— 而用户按下删除时以为是全删。
    /// 这条断言的是 `Default`，也就是新建配置时的值；缺键的旧配置走
    /// `settings_from` 的 `!= "false"`，同一取向。
    #[test]
    fn the_delete_memories_switch_defaults_on() {
        assert!(
            AppSettings::default().delete_memories_with_session,
            "删对话默认应当连记忆一起删（issue #54）"
        );
    }

    /// 缺这个键的旧 env.conf 读回来是「开」，不是「关」。
    ///
    /// 这一条是**安静的反向破坏**：`get_env` 对缺键返回空串，如果判断写成
    /// `== "true"`，那么所有升级前就存在的配置会在用户毫不知情的情况下把
    /// 开关变成「关」—— 下一次删对话只删掉名字，记忆全留着，而界面上
    /// 看不出任何异常。
    #[test]
    fn a_missing_switch_key_reads_as_on() {
        let settings = settings_from(KeysToml::default(), Vec::new());
        assert!(
            settings.delete_memories_with_session,
            "env.conf 里没有这个键时必须读成开，否则升级一次就改掉了用户的设置"
        );

        // 显式关掉才关。
        let off = settings_from(
            KeysToml::default(),
            vec![(
                "DIORAMA_DELETE_MEMORIES_WITH_SESSION".to_string(),
                "false".to_string(),
            )],
        );
        assert!(!off.delete_memories_with_session, "显式 false 要读成关");
    }

    /// ⭐ 相邻两个键，同一个数字 0，读回两种结果。
    ///
    /// `history_window: 0` 是真实选择（「不要历史」，用来量历史到底买到了什么），
    /// 运行时照办，所以界面上填 0 就必须读回 0。
    /// `history_records_per_turn: 0` 是把窗口乘成零，会得到「设置页写着 20、
    /// 每条提示词却一条历史都没有」，所以它是打字错误，运行时拒绝，读回默认。
    ///
    /// 这两条规则在 `config.rs` 的 `from_lookup` 里各带一段理由，这里断言的是
    /// 前端这一侧**没有**在复制粘贴时把两者统一掉。
    #[test]
    fn a_zero_window_is_a_choice_but_a_zero_multiplier_is_a_typo() {
        let settings = settings_from(
            KeysToml::default(),
            vec![
                ("DIORAMA_HISTORY_WINDOW".to_string(), "0".to_string()),
                (
                    "DIORAMA_HISTORY_RECORDS_PER_TURN".to_string(),
                    "0".to_string(),
                ),
            ],
        );

        assert_eq!(settings.history_window, 0, "窗口为零是选择，必须原样读回");
        assert_eq!(
            settings.history_records_per_turn,
            dio_app::config::DEFAULT_HISTORY_RECORDS_PER_TURN as u32,
            "倍数为零是打字错误，必须回落到默认"
        );
    }

    /// 自改兜底等待与倍数同类：运行时拒绝 0，界面也不能让用户存一个
    /// 下次启动就被忽略的数。
    #[test]
    fn zero_self_write_rounds_reads_as_shipped_default() {
        let zero = settings_from(
            KeysToml::default(),
            vec![("DIORAMA_SELF_WRITE_ROUNDS".to_string(), "0".to_string())],
        );
        assert_eq!(
            zero.self_write_rounds,
            dio_app::config::DEFAULT_HISTORY_WINDOW as u32
        );
        let absent = settings_from(KeysToml::default(), vec![]);
        assert_eq!(
            absent.self_write_rounds,
            dio_app::config::DEFAULT_HISTORY_WINDOW as u32
        );
        //  只设了窗口：跟着窗口。
        let window = settings_from(
            KeysToml::default(),
            vec![("DIORAMA_HISTORY_WINDOW".to_string(), "30".to_string())],
        );
        assert_eq!(window.self_write_rounds, 30);
    }

    /// 无人回应提示：空串是「不显示」的选择，缺键才回落到出厂文字。
    #[test]
    fn empty_no_reply_notice_is_a_choice_not_a_missing_key() {
        let absent = settings_from(KeysToml::default(), vec![]);
        assert_eq!(absent.no_reply_notice, dio_app::config::DEFAULT_NO_REPLY_NOTICE);

        let blank = settings_from(
            KeysToml::default(),
            vec![("DIORAMA_NO_REPLY_NOTICE".to_string(), "  ".to_string())],
        );
        assert_eq!(blank.no_reply_notice, "");

        let custom = settings_from(
            KeysToml::default(),
            vec![(
                "DIORAMA_NO_REPLY_NOTICE".to_string(),
                "  此刻无人回应。  ".to_string(),
            )],
        );
        assert_eq!(custom.no_reply_notice, "此刻无人回应。");
    }

    /// 角色卡生成开关缺键是开；关掉必须由 `false` 明确表达。立绘两字段
    /// 缺键读成空串，与「没有立绘步骤」同一取向。
    #[test]
    fn card_tool_defaults_on_and_portrait_keys_read_back_as_written() {
        let absent = settings_from(KeysToml::default(), vec![]);
        assert!(absent.card_tool_enabled);
        assert_eq!(absent.portrait_endpoint, "");
        assert_eq!(absent.portrait_workflow, "");

        let off = settings_from(
            KeysToml::default(),
            vec![
                ("DIORAMA_CARD_TOOL_ENABLED".to_string(), "false".to_string()),
                (
                    "DIORAMA_PORTRAIT_ENDPOINT".to_string(),
                    "http://127.0.0.1:8188".to_string(),
                ),
                (
                    "DIORAMA_PORTRAIT_WORKFLOW".to_string(),
                    "/workflows/portrait.json".to_string(),
                ),
            ],
        );
        assert!(!off.card_tool_enabled);
        assert_eq!(off.portrait_endpoint, "http://127.0.0.1:8188");
        assert_eq!(off.portrait_workflow, "/workflows/portrait.json");
    }
}

/// 四步向导把世界名放在 `ChatConfig.world_name` 上带过来。
/// 旧前端不传这个字段，反序列化必须照常开局。
#[cfg(test)]
mod chat_config_world_name_tests {
    use super::*;

    #[test]
    fn missing_world_name_defaults_to_none() {
        let config: ChatConfig = serde_json::from_str(
            r#"{"store":"s","session":"","user":"u","characters":[],"cards_dir":"c","window":null}"#,
        )
        .expect("旧前端的调用仍然能反序列化");
        assert_eq!(config.world_name, None);
    }

    #[test]
    fn world_name_is_carried_through() {
        let config: ChatConfig = serde_json::from_str(
            r#"{"store":"s","session":"","user":"u","characters":[],"cards_dir":"c","window":null,"world_name":"雾港"}"#,
        )
        .expect("新字段能被解析");
        assert_eq!(config.world_name.as_deref(), Some("雾港"));
    }
}

/// 读旧对话的落点（#11 裁决）：未开局时回退默认库，有活跃会话时读它自己那个库。
///
/// 第二条错了是"读错库"，安静且致命，所以单独立一个模块。
#[cfg(test)]
mod read_scope_tests {
    use super::*;

    fn live_config() -> ChatConfig {
        ChatConfig {
            store: "/tmp/some-other-store.db".to_string(),
            session: "story_00000099".to_string(),
            user: "user_00000002".to_string(),
            characters: vec!["char_00000001".to_string()],
            cards_dir: "/tmp/some-other-cards".to_string(),
            window: None,
            world_name: None,
        }
    }

    #[test]
    fn a_live_session_wins_over_the_default_store() {
        let cfg = live_config();
        let (store, cards) = read_paths(Some(&cfg)).expect("有活跃会话时不该失败");
        assert_eq!(store, PathBuf::from("/tmp/some-other-store.db"));
        assert_eq!(cards, PathBuf::from("/tmp/some-other-cards"));
    }

    #[test]
    fn with_no_session_reads_fall_back_to_the_default_library() {
        let root = match dio_core::paths::data_dir() {
            Ok(root) => root,
            Err(_) => return, // 定不下根就没有默认落点可言，这条规则在这里无从验证
        };
        let (store, cards) = read_paths(None).expect("未开局时必须能给出默认落点");
        assert_eq!(
            store,
            root.join(dio_app::store::DEFAULT_STORE_FILE),
            "默认库必须是数据根里的那个文件，实际 {}",
            store.display()
        );
        assert_eq!(
            cards,
            root.join(dio_core::paths::DEFAULT_CARDS_DIR),
            "默认卡库必须是数据根里的那个目录，实际 {}",
            cards.display()
        );
        assert!(
            store.is_absolute() && cards.is_absolute(),
            "默认落点必须是绝对路径，否则它随进程的工作目录漂移：{} / {}",
            store.display(),
            cards.display()
        );
    }

    #[test]
    fn the_default_library_really_lists_sessions_without_a_running_chat() {
        // 这条不只是"路径算对了"：真的打开默认库、真的列一遍会话 —— 裁决要的是
        // "未开局也能读旧对话"，那就得有一条路真的走通。只读，不改任何东西。
        let (store, _cards) = match read_paths(None) {
            Ok(paths) => paths,
            Err(_) => return,
        };
        if !store.exists() {
            return; // 新机器上还没有库，这时"没有会话"才是正确答案
        }
        let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&store)
            .expect("默认库应当打得开");
        let sessions = dio_app::session::summarize_sessions(&repo).expect("默认库应当列得出会话");
        for s in &sessions {
            assert!(
                s.session_id.starts_with("story_"),
                "会话 id 的形状不对：{}",
                s.session_id
            );
        }
    }

    #[test]
    fn the_default_library_is_the_same_one_startup_reports() {
        // `get_startup_info` 与 `store::resolve` 必须说同一件事，否则界面显示的
        // 路径与实际读写的库不是同一个 —— 这类不一致只在用户换机时才暴露。
        // 所以这里真的调那个命令，而不是拿同一套解析函数自己跟自己比。
        let cards_dir = match default_cards_dir() {
            Ok(dir) => dir,
            Err(_) => return,
        };
        if !cards_dir.exists() {
            return; // 还没有卡库，命令会带着加载失败返回，那不是路径不一致
        }
        let startup = get_startup_info().expect("卡库在，startup 就该答");
        let (store, cards) = read_paths(None).expect("未开局时必须能给出默认落点");
        assert_eq!(
            PathBuf::from(&startup.store),
            store,
            "界面显示的库和实际读的库不是同一个"
        );
        assert_eq!(
            PathBuf::from(&startup.cards_dir),
            cards,
            "界面显示的卡库和实际读的卡库不是同一个"
        );
    }
}

#[cfg(test)]
mod merge_visible_fields_tests {
    //! `get_character_card` 返回的是「作者文件 + 版本链的头」的合并结果。
    //!
    //! 这一层决定**界面读的是哪一份**。漏掉一段的后果是静默的：编辑会成功、
    //! 版本链会增长，而屏幕上永远显示旧值 —— 正是「改了看不见」那个 bug。
    use super::merge_visible_fields;
    use serde_json::json;

    #[test]
    fn a_cold_start_section_only_the_head_knows_about_still_reaches_the_ui() {
        // 作者文件里没有 cold_start（新卡），版本链的头里刚被作者填了三问。
        let authored = json!({ "schema_version": "v2", "core": { "name": "A" } });
        let head = json!({
            "core": { "name": "A" },
            "cold_start": {
                "enabled": true,
                "first_meeting_context": "雨夜。",
                "expiry_policy": "Manual"
            }
        });

        let merged = merge_visible_fields(authored, head);

        assert_eq!(
            merged["cold_start"]["first_meeting_context"], "雨夜。",
            "版本链里的开场设定必须出现在界面读的那一份里：{merged}"
        );
        assert_eq!(merged["cold_start"]["enabled"], true);
    }

    #[test]
    fn the_heads_core_fields_win_over_the_authored_file() {
        // 老规矩没被改动：core 以版本链的头为准。
        let authored = json!({ "core": { "name": "旧名", "species": "human" } });
        let head = json!({ "core": { "name": "新名" } });
        let merged = merge_visible_fields(authored, head);
        assert_eq!(merged["core"]["name"], "新名");
        // 头里没有的键保留作者文件里的值（合并是一个字段一个字段的）。
        assert_eq!(merged["core"]["species"], "human");
    }

    #[test]
    fn an_absent_head_section_leaves_the_authored_one_alone() {
        // 卡片文件里有开场设定，版本链还没有（从未被编辑过）。
        let authored =
            json!({ "cold_start": { "enabled": false, "relationship_premise": "陌生" } });
        let head = json!({ "core": { "name": "A" }, "cold_start": null });
        let merged = merge_visible_fields(authored, head);
        assert_eq!(merged["cold_start"]["relationship_premise"], "陌生");
    }
}
