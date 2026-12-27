//! 引擎输出的行协议解析：`ChatSession` 吐出的每一行（`@stream` `@speaker`
//! `@phase` `[名字] 台词` …）在这里变成带类型的事件。
//!
//! 原先住在 Tauri 壳里（`frontend/src-tauri/src/lib.rs`），挪到核心是为了让
//! 桌面前端和 C ABI（`dio_ffi`）读同一份解析：两份解析迟早会分叉，而对外的
//! 契约只能有一份。纯数据、不碰 IO，`ChatProtocol::push_line` 喂一行回一串
//! `ChatLineEffect`。

use serde::{Deserialize, Serialize};

/// 后端打印的一行模型通道状态（`● 名字 状态`）。
#[derive(Debug, Clone, Serialize)]
pub struct LLMStatus {
    /// 通道名。
    pub name: String,
    /// `idle` / `working` / `error` / `degraded` / `inactive`。
    pub status: String,
    /// 排队数；行里不带，恒为 0。
    pub queue_depth: u32,
    /// 最近一次调用；行里不带，恒为 `None`。
    pub last_call: Option<String>,
    /// 错误次数；行里不带，恒为 0。
    pub error_count: u32,
}

/// `=== 角色状态 ===` 块解析出的世界快照。
#[derive(Debug, Clone, Serialize)]
pub struct WorldState {
    /// 当前场景。
    pub scene: String,
    /// 当前章节。
    pub chapter: String,
    /// 在场角色。
    pub characters: Vec<WorldCharacter>,
}

/// 世界快照里的一个角色。
#[derive(Debug, Clone, Serialize)]
pub struct WorldCharacter {
    /// 角色名。
    pub name: String,
    /// 所在地点。
    pub location: String,
    /// 状态描述。
    pub health: String,
}

/// 一条收齐的发言（`chat-output` 事件）。
#[derive(Debug, Clone, Serialize)]
pub struct ChatOutput {
    /// 正文，含续行。
    pub text: String,
    /// 说话人名字；用户发言或旁白为 `None`。
    pub character_name: Option<String>,
    /// 落库的 turn id（来自紧挨着的 `@turn`）。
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
    /// MIME 类型，如 `image/png`。
    pub media_type: String,
    /// 像素宽；未知为 0（前端据此决定占位比例）。
    pub width: u32,
    /// 像素高。
    pub height: u32,
}

/// `@speaker` 行：导演选出了下一位说话人（`speaker-change` 事件）。
#[derive(Debug, Clone, Serialize)]
pub struct SpeakerChangeEvent {
    /// 说话角色的 id。
    pub character_id: String,
    /// The director's reason for picking this speaker, when there is one.
    ///
    /// `None` for every selection the current pipeline makes: the director's
    /// decision surface (`crate::director::DirectorLlm::decide`) returns a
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
    /// 说话角色的 id。
    pub character_id: String,
    /// `female` / `male` / `neutral` / `unspecified`。
    pub gender: String,
    /// `start` / `recall` / `tool` / `compose` / `retry` / `error`。
    pub kind: String,
    /// kind 之后整行剩下的部分；没有就是 `None`。
    pub detail: Option<String>,
}

/// 解析 `@phase` 之后的部分。少于三段（id、性别、kind）就不是这条协议。
pub fn parse_phase(rest: &str) -> Option<SpeakerPhaseEvent> {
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
    /// 状态行原文。
    pub text: String,
}

/// `chat-busy` 事件：模型正在回答这一回合，还是回到了等输入（#47）。
///
/// 这个形状只有一个字段，是故意的：前端需要的只是"现在能不能显示转圈"，
/// 多给一个字段就是多一个会过期的状态。
#[derive(Debug, Clone, Serialize)]
pub struct ChatBusyEvent {
    /// `true` = 模型正在回答。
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
    /// 说话角色的 id。
    #[serde(default)]
    pub character_id: String,
    /// 说话角色的名字。
    #[serde(default)]
    pub character_name: String,
    /// 新增的文本。
    #[serde(default)]
    pub text: String,
    /// `true` = 丢弃已收到的半句。
    #[serde(default)]
    pub reset: bool,
}

// --- Output Parser ---

/// 解析一行模型通道状态；不是 `●`/`○` 开头的行回 `None`。
pub fn parse_llm_status(line: &str) -> Option<LLMStatus> {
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

/// 从输出里找最后一个 `=== 角色状态 ===` 块并解析；没有就是 `None`。
pub fn parse_world_state(output: &str) -> Option<WorldState> {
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
pub enum ChatLineEffect {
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
    BgJob(crate::bg_jobs::BgJobOutcomeDto),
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
        /// 见 宿主那边 lane 状态的五个值（idle/working/ok/retrying/parked）。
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
pub struct ChatProtocol {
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
    /// 空解析器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂一行，返回要发出去的东西（顺序就是前端看到的顺序）。
    pub fn push_line(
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
            let mut parts = rest.split_whitespace();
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
            if let Ok(event) = serde_json::from_str::<crate::bg_jobs::BgJobOutcomeDto>(rest.trim())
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
    pub fn finish(&mut self) -> Vec<ChatLineEffect> {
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
pub fn parse_chat_output_line(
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
pub fn session_id_from_banner_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("session:")?;
    let id = rest.split_whitespace().next()?;
    // `(new story)` 之类的装饰不是 id。一行没有 id 就是「报不出 id」，
    // 不是「把装饰当 id」—— 存错了比存不下更难查。
    if id.is_empty() || id.starts_with('(') {
        return None;
    }
    Some(id.to_string())
}
