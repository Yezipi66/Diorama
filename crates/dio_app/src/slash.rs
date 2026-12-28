//! 聊天 slash 命令的**解析与元数据**单一事实源。
//!
//! 各命令的**副作用**仍留在 `chat.rs` 的聊天主循环里（它耦合 kernel/repo/
//! director 等局部状态机），但"一行输入如何拆成命令 + 结构化参数"统一收
//! 拢到这里：
//!
//! - 每条命令一个 `parse(rest) -> Result<Args, CmdError>`，纯函数、可单测；
//! - 参数缺失/格式错走统一的 `CmdError`，文案由 `usage()` 模板生成；
//! - `SUMMARY`/`USAGE` 是元数据，Tauri `list_slash_commands` 与前端补全菜单
//!   都读这里 —— 加新命令只动这张表，不三处同步。
//!
//! 这样"零散的手搓 strip_prefix + splitn"被替换成"查表取解析器"，报错文案
//! 也不再各写各的。

use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;

/// 解析错误。`message()` 直接可打印（模板化中文文案）。
#[derive(Debug)]
pub enum CmdError {
    /// 参数缺失 / 数量不对。
    Usage(&'static str),
    /// 某个参数值非法（角色 ID 解不出、ID 非数字、状态词不认识、路径段数不对）。
    BadValue(String),
}

impl CmdError {
    /// 人读文案。⭐ Bilingual-ready：当前中文为主。
    pub fn message(&self) -> String {
        match self {
            CmdError::Usage(u) => format!("⚠ 用法: {u}"),
            CmdError::BadValue(v) => format!("⚠ {v}"),
        }
    }
}

// ── 各命令的结构化参数 ────────────────────────────────────────────────

/// `/move` 的解析结果：把某个角色挪到指定位置。
#[derive(Debug, Clone, PartialEq)]
pub struct MoveArgs {
    /// 要移动的角色 id。
    pub target: CharacterId,
    /// 目标位置（界/域/场[/详情]，缺的层留空）。
    pub position: CharacterPosition,
}

/// `/heal` 的解析结果：改一个角色的健康档。
#[derive(Debug, Clone, PartialEq)]
pub struct HealArgs {
    /// 要改健康档的角色 id。
    pub target: CharacterId,
    /// 目标健康档（正常/受伤/昏迷/死亡/沉睡）。
    pub health: HealthStatus,
}

/// /set 的解析结果。`inject` 是括号里的可选对话文本。
#[derive(Debug, Clone, PartialEq)]
pub struct SetArgs {
    /// 目标角色 id（原文照收，校验在调用方）。
    pub target_id: String,
    /// 目标健康档。
    pub health: HealthStatus,
    /// 括号里的可选对话文本：有的话随状态一起注入下一轮。
    pub inject: Option<String>,
}

/// `/map` 的子命令：列待审批 / 编辑路径 / 批准 / 驳回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapSub {
    /// /map 或 /map pending —— 列待审批。
    List,
    /// /map edit <id> <界/域/场>[/<详情>]
    Edit,
    /// /map approve <id>
    Approve,
    /// /map reject <id>
    Reject,
}

/// `/map` 的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct MapArgs {
    /// 子命令。
    pub sub: MapSub,
    /// Edit 才用：完整路径段（界/域/场[/详情]）。
    pub path_segments: Vec<String>,
    /// Edit/Approve/Reject 才用：待审批项数字 id。
    pub id: Option<i64>,
}

/// `/approve` 的子形态：裸命令给用法，带 id 执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApproveSub {
    /// /approve —— 用法提示。
    Help,
    /// /approve <id>
    Run,
}

/// `/approve` 的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ApproveArgs {
    /// 子形态。
    pub sub: ApproveSub,
    /// 待审批项的数字 id；Help 时为 None。
    pub id: Option<i64>,
}

/// /reject 与 /approve 同构。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectSub {
    /// /reject —— 缺参数，提示用法。
    Help,
    /// /reject <id> —— 驳回该待审批项。
    Run,
}

/// `/reject` 的解析结果（与 /approve 同构）。
#[derive(Debug, Clone, PartialEq)]
pub struct RejectArgs {
    /// 子形态。
    pub sub: RejectSub,
    /// 待审批项的数字 id；Help 时为 None。
    pub id: Option<i64>,
}

/// `/edit` 的子形态：裸命令给用法，带文本执行改写。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditSub {
    /// /edit —— 缺参数，提示用法。
    Help,
    /// /edit <text> —— 改写最近一轮。
    Run,
}

/// `/edit` 的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct EditArgs {
    /// 子形态。
    pub sub: EditSub,
    /// 改写后的内容。
    pub text: String,
}

/// `/retry` 的子形态：重发；带参数属于误用，指去 /edit。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrySub {
    /// /retry —— 重发最近一轮。
    Run,
    /// /retry <text> —— 误用（重发不是改写），提示去 /edit。
    Misused,
}

/// `/retry` 的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct RetryArgs {
    /// 子形态。
    pub sub: RetrySub,
}

/// /lore <角色ID> [@文件 | 文本]。
#[derive(Debug, Clone, PartialEq)]
pub struct LoreArgs {
    /// 要重读设定 / 接受注入的角色 id。
    pub actor_id: String,
    /// `@` 前缀读文件；否则是注入文本本身。None = 用角色设定集。
    pub payload_kind: PayloadKind,
    /// payload_kind 是 Text 时的内容。
    pub text: String,
}

/// 第二参数的形态：没有 / 普通文本 / @文件。
#[derive(Debug, Clone, PartialEq)]
pub enum PayloadKind {
    /// 无第二参数：用角色设定集。
    Default,
    /// 第二参数是普通文本。
    Text,
    /// 第二参数以 @ 开头：读文件。文件路径。
    File(String),
}

/// /as <角色ID> <台词>。
#[derive(Debug, Clone, PartialEq)]
pub struct AsArgs {
    /// 台词归属的角色 id。
    pub actor_id: String,
    /// 代演的台词正文（不经模型，按原文进对话）。
    pub line: String,
}

/// `/follow`、`/unfollow`、`/unreside` 的解析结果：玩家必填，角色可省。
#[derive(Debug, Clone, PartialEq)]
pub struct BondArgs {
    /// 玩家（人格）id，`user_…`。
    pub user: CharacterId,
    /// 角色 id；省略 = 「玩家当前场景里所有角色」（/follow）或「所有相关角色」
    /// （/unfollow、/unreside）。
    pub target: Option<CharacterId>,
}

/// `/reside <玩家ID> <角色ID>`：两个都必填 —— 寄宿是一对一的决定。
#[derive(Debug, Clone, PartialEq)]
pub struct ResideArgs {
    /// 宿主（玩家）id。
    pub user: CharacterId,
    /// 寄宿者（角色）id。
    pub target: CharacterId,
}

/// `/manifest <角色ID>`、`/hide <角色ID>`。
#[derive(Debug, Clone, PartialEq)]
pub struct TargetArgs {
    /// 角色 id。
    pub target: CharacterId,
}

/// `/allow <角色ID> <离开|现身> <开|关>`：「可自行离开 / 可自行现身」开关。
#[derive(Debug, Clone, PartialEq)]
pub struct AllowArgs {
    /// 角色 id。
    pub target: CharacterId,
    /// 哪一个开关。
    pub switch: crate::companion::SelfSwitch,
    /// 开还是关。
    pub on: bool,
}

/// /status、/pending、/quit 无参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoArgs;

// ── 公共解析辅助 ──────────────────────────────────────────────────────

/// 把"正常/受伤/昏迷/死亡/沉睡"中英词认成 HealthStatus。认不出返 None。
pub fn parse_health_word(w: &str) -> Option<HealthStatus> {
    match w.to_lowercase().as_str() {
        "正常" | "normal" => Some(HealthStatus::Normal),
        "受伤" | "injured" => Some(HealthStatus::Injured),
        "昏迷" | "unconscious" => Some(HealthStatus::Unconscious),
        "死亡" | "dead" => Some(HealthStatus::Dead),
        "睡眠" | "沉睡" | "sleeping" => Some(HealthStatus::Sleeping),
        _ => None,
    }
}

/// 角色 ID 解析失败的标准文案。
pub fn bad_id(id: &str) -> CmdError {
    CmdError::BadValue(format!("无效的角色 ID：{id}（格式: char_00000001）"))
}

/// 数字 id 解析（map/pending/approve/reject 的待审批项）。
pub fn parse_id(rest: &str) -> Result<i64, CmdError> {
    rest.trim()
        .parse::<i64>()
        .map_err(|_| CmdError::BadValue("无效的 ID（需要数字）".into()))
}

/// 把 `<id> <realm:zone:scene:detail>` 拆成 target + position（/move 专用）。
pub fn parse_move(rest: &str) -> Result<MoveArgs, CmdError> {
    let parts: Vec<&str> = rest.splitn(2, ' ').collect();
    if parts.len() != 2 {
        return Err(CmdError::Usage("/move <角色ID> <realm:zone:scene:detail>"));
    }
    let target = CharacterId::try_new(parts[0]).map_err(|_| bad_id(parts[0]))?;
    let pos_parts: Vec<&str> = parts[1].splitn(5, ':').collect();
    let mut pos = CharacterPosition::new(
        pos_parts.first().copied().unwrap_or(""),
        pos_parts.get(1).copied().unwrap_or(""),
        pos_parts.get(2).copied().unwrap_or(""),
    );
    if let Some(d) = pos_parts.get(3) {
        pos = pos.with_detail(*d);
    }
    Ok(MoveArgs {
        target,
        position: pos,
    })
}

impl HealArgs {
    /// `/heal <角色ID> <状态>`。
    pub fn parse(rest: &str) -> Result<Self, CmdError> {
        let parts: Vec<&str> = rest.splitn(2, ' ').collect();
        if parts.len() != 2 {
            return Err(CmdError::Usage(
                "/heal <角色ID> <状态（正常/受伤/昏迷/死亡/沉睡）>",
            ));
        }
        let target = CharacterId::try_new(parts[0]).map_err(|_| bad_id(parts[0]))?;
        let health = parse_health_word(parts[1])
            .ok_or_else(|| CmdError::BadValue("无效的状态（正常/受伤/昏迷/死亡/沉睡）".into()))?;
        Ok(Self { target, health })
    }
}

impl SetArgs {
    /// `/set <角色ID> <状态>（可选括号对话）`。
    ///
    /// 括号对话的抽取规则与原实现一致：先找全角 `（…）`，再找半角 `(…)`，
    /// 取括号内非空内容作为注入文本。
    pub fn parse(rest: &str) -> Result<Self, CmdError> {
        let text = rest.trim();
        // 抽取括号内容（全角优先）
        let (main_part, inject) = if let Some(idx) = text.find('（') {
            let (main, paren) = text.split_at(idx);
            let content = paren
                .trim_start_matches('（')
                .trim_end_matches('）')
                .trim()
                .to_string();
            (
                main.trim(),
                if content.is_empty() {
                    None
                } else {
                    Some(content)
                },
            )
        } else if let Some(idx) = text.find('(') {
            let (main, paren) = text.split_at(idx);
            let content = paren
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim()
                .to_string();
            (
                main.trim(),
                if content.is_empty() {
                    None
                } else {
                    Some(content)
                },
            )
        } else {
            (text, None)
        };

        let parts: Vec<&str> = main_part.splitn(3, ' ').collect();
        if parts.len() < 2 {
            return Err(CmdError::Usage(
                "/set <角色ID> <状态（正常/受伤/昏迷/死亡/沉睡）>（可选括号对话）",
            ));
        }
        let target_id = parts[0].to_string();
        let health = parse_health_word(parts[1])
            .ok_or_else(|| CmdError::BadValue("无效的状态（正常/受伤/昏迷/死亡/沉睡）".into()))?;
        Ok(Self {
            target_id,
            health,
            inject,
        })
    }
}

impl MapArgs {
    /// 识别 `/map`、`/map pending`、`/map edit …`、`/map approve <id>`、
    /// `/map reject <id>`。
    ///
    /// 传入的是整行 `said`（已 trim），不是 strip 后的 rest。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        // 去掉 /map 前缀（含可能的空格），看子命令
        let after = said
            .strip_prefix("/map")
            .map(|r| r.trim())
            .unwrap_or_default();
        let sub = match after {
            "" => MapSub::List,
            "pending" => MapSub::List,
            rest => {
                let mut it = rest.splitn(2, ' ');
                let verb = it.next().unwrap_or("").trim();
                let arg = it.next().unwrap_or("").trim();
                match verb {
                    "edit" => MapSub::Edit,
                    "approve" => {
                        let id = parse_id(arg).ok();
                        if arg.is_empty() {
                            return Err(CmdError::Usage("/map approve <id>"));
                        }
                        if id.is_none() {
                            return Err(CmdError::BadValue("无效的 ID（需要数字）".into()));
                        }
                        MapSub::Approve
                    }
                    "reject" => {
                        let id = parse_id(arg).ok();
                        if arg.is_empty() {
                            return Err(CmdError::Usage("/map reject <id>"));
                        }
                        if id.is_none() {
                            return Err(CmdError::BadValue("无效的 ID（需要数字）".into()));
                        }
                        MapSub::Reject
                    }
                    _ => {
                        return Err(CmdError::Usage(
                            "/map | /map pending | /map edit <id> <界/域/场> | /map approve <id> | /map reject <id>",
                        ))
                    }
                }
            }
        };
        Ok(Self {
            sub,
            path_segments: Vec::new(),
            id: None,
        })
    }
}

impl ApproveArgs {
    /// 整行 `/approve` 或 `/approve <id>`。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/approve")
            .map(|r| r.trim())
            .unwrap_or_default();
        if after.is_empty() {
            Ok(Self {
                sub: ApproveSub::Help,
                id: None,
            })
        } else {
            let id = parse_id(after)?;
            Ok(Self {
                sub: ApproveSub::Run,
                id: Some(id),
            })
        }
    }
}

impl RejectArgs {
    /// 解析整句 `/reject …`。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/reject")
            .map(|r| r.trim())
            .unwrap_or_default();
        if after.is_empty() {
            Ok(Self {
                sub: RejectSub::Help,
                id: None,
            })
        } else {
            let id = parse_id(after)?;
            Ok(Self {
                sub: RejectSub::Run,
                id: Some(id),
            })
        }
    }
}

impl EditArgs {
    /// 解析整句 `/edit …`。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/edit")
            .map(|r| r.trim())
            .unwrap_or_default();
        if after.is_empty() {
            Ok(Self {
                sub: EditSub::Help,
                text: String::new(),
            })
        } else {
            Ok(Self {
                sub: EditSub::Run,
                text: after.to_string(),
            })
        }
    }
}

impl RetryArgs {
    /// 解析整句 `/retry …`。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/retry")
            .map(|r| r.trim())
            .unwrap_or_default();
        if after.is_empty() {
            Ok(Self { sub: RetrySub::Run })
        } else {
            // /retry <text> 是误用：重发不是改写，引导去 /edit。
            Ok(Self {
                sub: RetrySub::Misused,
            })
        }
    }
}

impl LoreArgs {
    /// `/lore <角色ID> [@文件 | 文本]`。`actor` 必填（无"默认唯一角色"形式）。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/lore")
            .map(|r| r.trim())
            .unwrap_or_default();
        let mut parts = after.splitn(2, char::is_whitespace);
        let actor_id = parts.next().unwrap_or_default().trim().to_string();
        let given = parts.next().unwrap_or_default().trim().to_string();
        if actor_id.is_empty() {
            return Err(CmdError::Usage("/lore <角色ID> [@文件 | 文本]"));
        }
        let payload_kind = if given.is_empty() {
            PayloadKind::Default
        } else if let Some(path) = given.strip_prefix('@') {
            PayloadKind::File(path.trim().to_string())
        } else {
            PayloadKind::Text
        };
        Ok(Self {
            actor_id,
            payload_kind,
            text: given,
        })
    }
}

impl AsArgs {
    /// `/as <角色ID> <台词>`。trim 后再 splitn（原实现的关键修复点）。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        let after = said
            .strip_prefix("/as")
            .map(|r| r.trim())
            .unwrap_or_default();
        let mut parts = after.splitn(2, char::is_whitespace);
        let actor_id = parts.next().unwrap_or_default().trim().to_string();
        let line = parts.next().unwrap_or_default().trim().to_string();
        if actor_id.is_empty() || line.is_empty() {
            return Err(CmdError::Usage("/as <角色ID> <台词>"));
        }
        Ok(Self { actor_id, line })
    }
}

// ── 追随 / 寄宿 / 现身 ───────────────────────────────────────────────

/// 玩家 id 解析失败的标准文案。
pub fn bad_user(id: &str) -> CmdError {
    CmdError::BadValue(format!("无效的玩家 ID：{id}（格式: user_00000001）"))
}

fn parse_user(raw: &str) -> Result<CharacterId, CmdError> {
    match CharacterId::try_new(raw) {
        Ok(id) if id.as_str().starts_with("user_") => Ok(id),
        _ => Err(bad_user(raw)),
    }
}

fn after_keyword<'a>(said: &'a str, keyword: &str) -> &'a str {
    said.strip_prefix(keyword)
        .map(str::trim)
        .unwrap_or_default()
}

impl BondArgs {
    /// `/follow <玩家ID> [角色ID]`（`/unfollow`、`/unreside` 同形）。
    ///
    /// `keyword` 是带斜杠的命令字面，`usage` 是报错回显的用法模板。
    pub fn parse(said: &str, keyword: &str, usage: &'static str) -> Result<Self, CmdError> {
        let mut parts = after_keyword(said, keyword).split_whitespace();
        let Some(user) = parts.next() else {
            return Err(CmdError::Usage(usage));
        };
        let user = parse_user(user)?;
        let target = match parts.next() {
            Some(raw) => Some(CharacterId::try_new(raw).map_err(|_| bad_id(raw))?),
            None => None,
        };
        if parts.next().is_some() {
            return Err(CmdError::Usage(usage));
        }
        Ok(Self { user, target })
    }
}

impl ResideArgs {
    /// `/reside <玩家ID> <角色ID>`。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        const USAGE: &str = "/reside <玩家ID> <角色ID>";
        let parts: Vec<&str> = after_keyword(said, "/reside").split_whitespace().collect();
        if parts.len() != 2 {
            return Err(CmdError::Usage(USAGE));
        }
        Ok(Self {
            user: parse_user(parts[0])?,
            target: CharacterId::try_new(parts[1]).map_err(|_| bad_id(parts[1]))?,
        })
    }
}

impl TargetArgs {
    /// `/manifest <角色ID>`、`/hide <角色ID>`。
    pub fn parse(said: &str, keyword: &str, usage: &'static str) -> Result<Self, CmdError> {
        let parts: Vec<&str> = after_keyword(said, keyword).split_whitespace().collect();
        if parts.len() != 1 {
            return Err(CmdError::Usage(usage));
        }
        Ok(Self {
            target: CharacterId::try_new(parts[0]).map_err(|_| bad_id(parts[0]))?,
        })
    }
}

impl AllowArgs {
    /// `/allow <角色ID> <离开|现身> <开|关>`（也认 leave/manifest、on/off）。
    pub fn parse(said: &str) -> Result<Self, CmdError> {
        const USAGE: &str = "/allow <角色ID> <离开|现身> <开|关>";
        let parts: Vec<&str> = after_keyword(said, "/allow").split_whitespace().collect();
        if parts.len() != 3 {
            return Err(CmdError::Usage(USAGE));
        }
        let target = CharacterId::try_new(parts[0]).map_err(|_| bad_id(parts[0]))?;
        let switch = match parts[1].to_lowercase().as_str() {
            "离开" | "leave" => crate::companion::SelfSwitch::Leave,
            "现身" | "manifest" => crate::companion::SelfSwitch::Manifest,
            _ => return Err(CmdError::BadValue("开关只能是「离开」或「现身」".into())),
        };
        let on = match parts[2].to_lowercase().as_str() {
            "开" | "on" | "是" | "true" => true,
            "关" | "off" | "否" | "false" => false,
            _ => return Err(CmdError::BadValue("只能是「开」或「关」".into())),
        };
        Ok(Self { target, switch, on })
    }
}

/// 把一行斜杠输入认成随身关系命令；不是这几条命令时 `None`。
///
/// 一个入口认全部七条，聊天主循环里只占一个分支：命令字面只在这里写一遍，
/// 与下面的注册表一起，补全菜单与解析不会认两套写法。
pub fn parse_companion(said: &str) -> Option<Result<crate::companion::CompanionCommand, CmdError>> {
    use crate::companion::CompanionCommand as C;
    let head = said.split_whitespace().next().unwrap_or_default();
    Some(match head {
        "/follow" => {
            BondArgs::parse(said, "/follow", "/follow <玩家ID> [角色ID]").map(|a| C::Follow {
                user: a.user,
                target: a.target,
            })
        }
        "/unfollow" => {
            BondArgs::parse(said, "/unfollow", "/unfollow <玩家ID> [角色ID]").map(|a| C::Unfollow {
                user: a.user,
                target: a.target,
            })
        }
        "/reside" => ResideArgs::parse(said).map(|a| C::Reside {
            user: a.user,
            target: a.target,
        }),
        "/unreside" => {
            BondArgs::parse(said, "/unreside", "/unreside <玩家ID> [角色ID]").map(|a| C::Unreside {
                user: a.user,
                target: a.target,
            })
        }
        "/manifest" => {
            TargetArgs::parse(said, "/manifest", "/manifest <角色ID>").map(|a| C::Manifest {
                target: a.target,
                on: true,
            })
        }
        "/hide" => TargetArgs::parse(said, "/hide", "/hide <角色ID>").map(|a| C::Manifest {
            target: a.target,
            on: false,
        }),
        "/allow" => AllowArgs::parse(said).map(|a| C::Allow {
            target: a.target,
            switch: a.switch,
            on: a.on,
        }),
        _ => return None,
    })
}

// ── 注册表：单一事实源 ────────────────────────────────────────────────

/// 注册表里的命令身份 —— 关键字、帮助、补全都从这里派生。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashName {
    /// /status —— 查看所有角色的位置与健康。
    Status,
    /// /move —— 把角色手动移到指定位置。
    Move,
    /// /heal —— 修改角色的健康状态。
    Heal,
    /// /set —— 手动改状态，可附带注入对话。
    Set,
    /// /map —— 地图变更的查看 / 编辑 / 批准 / 驳回。
    Map,
    /// /pending —— 列出待审批的地图变更。
    Pending,
    /// /approve —— 批准一个待审批的地图变更。
    Approve,
    /// /reject —— 驳回一个待审批的地图变更。
    Reject,
    /// /edit —— 改写最近一轮。
    Edit,
    /// /retry —— 原样重发最近一轮。
    Retry,
    /// /continue —— 不新增一句用户话，让角色接着说。
    Continue,
    /// /lore —— 让某角色下一轮重读设定 / 注入内容。
    Lore,
    /// /as —— 替某角色写一句台词（不经模型）。
    As,
    /// /follow —— 让角色追随玩家。
    Follow,
    /// /unfollow —— 取消追随。
    Unfollow,
    /// /reside —— 让角色寄宿在玩家身上。
    Reside,
    /// /unreside —— 结束寄宿。
    Unreside,
    /// /manifest —— 寄宿者现身。
    Manifest,
    /// /hide —— 寄宿者隐去。
    Hide,
    /// /allow —— 「可自行离开 / 可自行现身」开关。
    Allow,
}

impl SlashName {
    /// 命令字面（不含前导斜杠）。
    pub fn keyword(&self) -> &'static str {
        match self {
            SlashName::Status => "status",
            SlashName::Move => "move",
            SlashName::Heal => "heal",
            SlashName::Set => "set",
            SlashName::Map => "map",
            SlashName::Pending => "pending",
            SlashName::Approve => "approve",
            SlashName::Reject => "reject",
            SlashName::Edit => "edit",
            SlashName::Retry => "retry",
            SlashName::Continue => "continue",
            SlashName::Lore => "lore",
            SlashName::As => "as",
            SlashName::Follow => "follow",
            SlashName::Unfollow => "unfollow",
            SlashName::Reside => "reside",
            SlashName::Unreside => "unreside",
            SlashName::Manifest => "manifest",
            SlashName::Hide => "hide",
            SlashName::Allow => "allow",
        }
    }
}

/// 命令所属的模块。补全菜单按它分段，顺序即 [`SlashGroup::ALL`] 的顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashGroup {
    /// 对话：改写、重发、续写、代演。
    Dialogue,
    /// 角色：位置、健康、状态、开关。
    Character,
    /// 玩家与羁绊：追随、寄宿、现身。
    Bond,
    /// 地图：地图变更的审批。
    Map,
    /// 设定集：设定重读与注入。
    Lore,
}

impl SlashGroup {
    /// 菜单里的分段顺序。
    pub const ALL: [SlashGroup; 5] = [
        SlashGroup::Dialogue,
        SlashGroup::Character,
        SlashGroup::Bond,
        SlashGroup::Map,
        SlashGroup::Lore,
    ];

    /// 段名（菜单标签上显示）。
    pub fn label(self) -> &'static str {
        match self {
            SlashGroup::Dialogue => "对话",
            SlashGroup::Character => "角色",
            SlashGroup::Bond => "羁绊",
            SlashGroup::Map => "地图",
            SlashGroup::Lore => "设定集",
        }
    }
}

/// 参数位的类型：前端据此决定弹哪种候选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgKind {
    /// 任一角色（含玩家）：候选按名字、别名、id 搜，选中写入 id。
    Character,
    /// 玩家（`user_…`）。
    Player,
    /// 位置：界 › 域 › 场逐级选，写成 `界:域:场`。
    Location,
    /// 健康档。
    Health,
    /// 待审批的地图变更（数字 id）。
    MapChange,
    /// 固定选项之一（见 `choices`）。
    Choice,
    /// 自由文本，不弹候选；`rest` 为真时吃掉余下整行。
    Text,
}

/// 一个参数位。
#[derive(Debug, Clone, Copy)]
pub struct ArgSpec {
    /// 显示名（用法里的占位，如「角色」）。
    pub name: &'static str,
    /// 类型。
    pub kind: ArgKind,
    /// 可省略。
    pub optional: bool,
    /// `Choice` / `Health` 的选项。
    pub choices: &'static [&'static str],
    /// 吃掉余下整行（台词、改写内容）。
    pub rest: bool,
}

const fn arg(name: &'static str, kind: ArgKind) -> ArgSpec {
    ArgSpec {
        name,
        kind,
        optional: false,
        choices: &[],
        rest: false,
    }
}
const fn opt(name: &'static str, kind: ArgKind) -> ArgSpec {
    ArgSpec {
        name,
        kind,
        optional: true,
        choices: &[],
        rest: false,
    }
}
const fn choice(name: &'static str, choices: &'static [&'static str], optional: bool) -> ArgSpec {
    ArgSpec {
        name,
        kind: ArgKind::Choice,
        optional,
        choices,
        rest: false,
    }
}
const fn rest(name: &'static str, optional: bool) -> ArgSpec {
    ArgSpec {
        name,
        kind: ArgKind::Text,
        optional,
        choices: &[],
        rest: true,
    }
}

/// 健康档的中文词，与 [`parse_health_word`] 认的一致。
pub const HEALTH_WORDS: &[&str] = &["正常", "受伤", "昏迷", "沉睡", "死亡"];

const HEALTH: ArgSpec = ArgSpec {
    name: "健康",
    kind: ArgKind::Health,
    optional: false,
    choices: HEALTH_WORDS,
    rest: false,
};

/// 一条命令的元数据 + 解析器归属。前端提示 / help / 报错文案全读这里。
pub struct SlashMeta {
    /// 命令身份。
    pub name: SlashName,
    /// 所属模块（菜单分段）。
    pub group: SlashGroup,
    /// 一句话说明（补全菜单与帮助都显示它）。
    pub summary: &'static str,
    /// 用法模板（补全菜单占位、报错回显都用它）。
    pub usage: &'static str,
    /// 参数位，按顺序。
    pub args: &'static [ArgSpec],
}

/// 只改世界状态、不产生台词的命令：它们的回执是**通知**，不是谁说的话。
///
/// 宿主据此不画玩家气泡，后端在处理前写一行 `@cmd <名字>`，宿主把这一回合
/// 里其余的裸文字行（「→ 某某 移动成功」、用法提示、待审批列表）画成通知小字。
/// 不在名单里的：`/retry` `/continue` `/edit` `/as`（会产生台词，有自己的回显）、
/// `/status`（输出是世界状态块，宿主另有解析，喂给侧栏）。
pub const NOTICE_COMMANDS: &[&str] = &[
    "move", "heal", "set", "allow", "follow", "unfollow", "reside", "unreside", "manifest", "hide",
    "map", "pending", "approve", "reject", "state", "lore",
];

/// 这一行是不是通知类命令；是就返回命令名（不带斜杠）。
#[must_use]
pub fn notice_command(said: &str) -> Option<&'static str> {
    let rest = said.trim().strip_prefix('/')?;
    let name = rest.split_whitespace().next()?;
    NOTICE_COMMANDS.iter().copied().find(|c| *c == name)
}

/// 全部命令的注册表：补全菜单 / 帮助 / 报错文案的单一事实源。
/// 按 [`SlashGroup::ALL`] 的顺序排，菜单直接按表序分段。
pub fn all() -> Vec<SlashMeta> {
    use ArgKind::*;
    use SlashGroup as G;
    vec![
        SlashMeta { name: SlashName::Retry, group: G::Dialogue, summary: "原样重发最近一轮", usage: "/retry", args: &[] },
        SlashMeta { name: SlashName::Continue, group: G::Dialogue, summary: "不新增发言，让角色接着往下说", usage: "/continue", args: &[] },
        SlashMeta { name: SlashName::Edit, group: G::Dialogue, summary: "改写最近一轮（你那句 + 角色回答）", usage: "/edit <改写后的内容>", args: const { &[rest("改写后的内容", false)] } },
        SlashMeta { name: SlashName::As, group: G::Dialogue, summary: "替某角色写一句台词（不经模型）", usage: "/as <角色> <台词>", args: const { &[arg("角色", Character), rest("台词", false)] } },
        SlashMeta { name: SlashName::Status, group: G::Character, summary: "查看当前会话所有角色的位置与健康", usage: "/status", args: &[] },
        SlashMeta { name: SlashName::Move, group: G::Character, summary: "把角色手动移到指定位置", usage: "/move <角色> <界:域:场[:处]>", args: const { &[arg("角色", Character), arg("位置", Location)] } },
        SlashMeta { name: SlashName::Heal, group: G::Character, summary: "修改角色的健康状态", usage: "/heal <角色> <正常/受伤/昏迷/死亡/沉睡>", args: const { &[arg("角色", Character), HEALTH] } },
        SlashMeta { name: SlashName::Set, group: G::Character, summary: "手动改状态，可附带注入对话", usage: "/set <角色> <状态>（可选括号对话）", args: const { &[arg("角色", Character), HEALTH, rest("（括号对话）", true)] } },
        SlashMeta { name: SlashName::Allow, group: G::Character, summary: "设置角色可否自行离开、可否自行现身", usage: "/allow <角色> <离开|现身> <开|关>", args: const { &[arg("角色", Character), choice("离开|现身", &["离开", "现身"], false), choice("开|关", &["开", "关"], false)] } },
        SlashMeta { name: SlashName::Follow, group: G::Bond, summary: "让角色追随玩家，玩家走到哪跟到哪；不写角色则当前场景里的角色都追随", usage: "/follow <玩家> [角色]", args: const { &[arg("玩家", Player), opt("角色", Character)] } },
        SlashMeta { name: SlashName::Unfollow, group: G::Bond, summary: "取消追随；不写角色则所有追随者都停下", usage: "/unfollow <玩家> [角色]", args: const { &[arg("玩家", Player), opt("角色", Character)] } },
        SlashMeta { name: SlashName::Reside, group: G::Bond, summary: "让角色寄宿在玩家身上（内在世界），未现身时旁人看不见也听不见", usage: "/reside <玩家> <角色>", args: const { &[arg("玩家", Player), arg("角色", Character)] } },
        SlashMeta { name: SlashName::Unreside, group: G::Bond, summary: "结束寄宿（同时结束现身）；不写角色则全部寄宿者离开", usage: "/unreside <玩家> [角色]", args: const { &[arg("玩家", Player), opt("角色", Character)] } },
        SlashMeta { name: SlashName::Manifest, group: G::Bond, summary: "让寄宿者现身，在场的人看得见、听得见", usage: "/manifest <角色>", args: const { &[arg("角色", Character)] } },
        SlashMeta { name: SlashName::Hide, group: G::Bond, summary: "让寄宿者隐去，只有宿主看得见、听得见", usage: "/hide <角色>", args: const { &[arg("角色", Character)] } },
        SlashMeta { name: SlashName::Map, group: G::Map, summary: "地图变更的查看/编辑/批准/驳回", usage: "/map | /map pending | /map edit <id> <界/域/场> | /map approve <id> | /map reject <id>", args: const { &[choice("pending|edit|approve|reject", &["pending", "edit", "approve", "reject"], true), opt("变更", MapChange), rest("界/域/场", true)] } },
        SlashMeta { name: SlashName::Pending, group: G::Map, summary: "列出待审批的地图变更", usage: "/pending", args: &[] },
        SlashMeta { name: SlashName::Approve, group: G::Map, summary: "批准一个待审批的地图变更", usage: "/approve <变更>", args: const { &[arg("变更", MapChange)] } },
        SlashMeta { name: SlashName::Reject, group: G::Map, summary: "驳回一个待审批的地图变更", usage: "/reject <变更>", args: const { &[arg("变更", MapChange)] } },
        SlashMeta { name: SlashName::Lore, group: G::Lore, summary: "让某角色下一轮重新读设定/注入内容", usage: "/lore <角色> [@文件 | 文本]", args: const { &[arg("角色", Character), rest("@文件 | 文本", true)] } },
    ]
}

/// 一个参数位的前端形状。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SlashArgDto {
    /// 显示名。
    pub name: String,
    /// 类型。
    pub kind: ArgKind,
    /// 可省略。
    pub optional: bool,
    /// 固定选项（Choice / Health）。
    pub choices: Vec<String>,
    /// 吃掉余下整行。
    pub rest: bool,
}

/// 前端补全菜单要的数据。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SlashCommandDto {
    /// 带斜杠的完整命令（如 `/move`）。
    pub command: String,
    /// 一句话说明。
    pub summary: String,
    /// 用法模板。
    pub usage: String,
    /// 所属模块的段名（「对话」「角色」…）。
    pub group: String,
    /// 参数位。
    pub args: Vec<SlashArgDto>,
}

impl SlashMeta {
    /// 带斜杠的完整命令字面（如 `/move`）。
    pub fn full(&self) -> String {
        format!("/{}", self.name.keyword())
    }

    /// 前端 DTO。
    pub fn to_dto(&self) -> SlashCommandDto {
        SlashCommandDto {
            command: self.full(),
            summary: self.summary.to_string(),
            usage: self.usage.to_string(),
            group: self.group.label().to_string(),
            args: self
                .args
                .iter()
                .map(|a| SlashArgDto {
                    name: a.name.to_string(),
                    kind: a.kind,
                    optional: a.optional,
                    choices: a.choices.iter().map(|c| c.to_string()).collect(),
                    rest: a.rest,
                })
                .collect(),
        }
    }
}

// ── 名字 → id ────────────────────────────────────────────────────────

/// 名字索引的一格：一个角色的 id 和它能被叫出的名字（名字 + 别名）。
#[derive(Debug, Clone)]
pub struct NameEntry {
    /// 角色 id（`char_…` / `user_…`）。
    pub id: String,
    /// 显示名 + 别名。
    pub names: Vec<String>,
}

/// 把命令行里角色位 / 玩家位上的**名字**换成 id。
///
/// 前端候选选中时已经写入 id；这里兜底手打名字的情形：
/// - 已是某个角色的 id → 原样；
/// - 名字或别名（不分大小写）唯一命中 → 换成 id；
/// - 命中多个 → `Err`，列出候选让人改用 id；
/// - 一个都不中 → 原样，交给原解析器报错。
///
/// 不是 slash 命令、或命令没有角色位，原样返回。只动角色 / 玩家位，
/// 余下整行的文本位（台词等）原文不动。
pub fn resolve_names(line: &str, index: &[NameEntry]) -> Result<String, String> {
    let Some(body) = line.strip_prefix('/') else {
        return Ok(line.to_string());
    };
    let keyword = body.split_whitespace().next().unwrap_or("");
    let Some(meta) = all().into_iter().find(|m| m.name.keyword() == keyword) else {
        return Ok(line.to_string());
    };
    if !meta
        .args
        .iter()
        .any(|a| matches!(a.kind, ArgKind::Character | ArgKind::Player))
    {
        return Ok(line.to_string());
    }

    // 按空白切出 (起, 止) 区间，跳过命令词本身。
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(s) = start.take() {
                spans.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        spans.push((s, line.len()));
    }

    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    for (spec, &(s, e)) in meta.args.iter().zip(spans.iter().skip(1)) {
        if spec.rest {
            break;
        }
        let want_player = match spec.kind {
            ArgKind::Character => false,
            ArgKind::Player => true,
            _ => continue,
        };
        let token = &line[s..e];
        if index.iter().any(|n| n.id == token) {
            continue;
        }
        let lower = token.to_lowercase();
        let hits: Vec<&NameEntry> = index
            .iter()
            .filter(|n| !want_player || n.id.starts_with("user_"))
            .filter(|n| n.names.iter().any(|name| name.to_lowercase() == lower))
            .collect();
        match hits.len() {
            0 => {}
            1 => {
                out.push_str(&line[cursor..s]);
                out.push_str(&hits[0].id);
                cursor = e;
            }
            _ => {
                let list: Vec<String> = hits
                    .iter()
                    .map(|n| {
                        format!(
                            "{}（{}）",
                            n.names.first().cloned().unwrap_or_default(),
                            n.id
                        )
                    })
                    .collect();
                return Err(format!(
                    "⚠ 「{token}」对应多个角色：{}，改用 id",
                    list.join("、")
                ));
            }
        }
    }
    out.push_str(&line[cursor..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_commands_are_notices_and_dialogue_commands_are_not() {
        assert_eq!(
            notice_command("/move user_00000002 天堂:天界大门:安检处"),
            Some("move")
        );
        assert_eq!(notice_command("/heal char_1 正常"), Some("heal"));
        assert_eq!(notice_command("/map"), Some("map"));
        assert_eq!(notice_command("/as char_1 你好"), None);
        assert_eq!(notice_command("/retry"), None);
        assert_eq!(notice_command("/status"), None);
        assert_eq!(notice_command("/mover 不是命令"), None);
        assert_eq!(notice_command("move 没有斜杠"), None);
    }

    #[test]
    fn parse_move_splits_target_and_position() {
        let a = parse_move("char_00000001 灯塔:镇:码头:夜").unwrap();
        assert_eq!(a.position.realm.as_str(), "灯塔");
        assert_eq!(a.position.zone.as_str(), "镇");
        assert!(a.position.detail.is_some());
    }

    #[test]
    fn parse_move_missing_args_is_usage() {
        assert!(matches!(
            parse_move("char_00000001"),
            Err(CmdError::Usage(_))
        ));
    }

    #[test]
    fn heal_recognizes_chinese_state() {
        let a = HealArgs::parse("char_00000001 受伤").unwrap();
        assert_eq!(a.health, HealthStatus::Injured);
    }

    #[test]
    fn heal_bad_state_is_bad_value() {
        assert!(matches!(
            HealArgs::parse("char_00000001 飞天"),
            Err(CmdError::BadValue(_))
        ));
    }

    #[test]
    fn set_extracts_paren_inject() {
        let a = SetArgs::parse("char_00000001 injured（一刀捅向他）").unwrap();
        assert_eq!(a.health, HealthStatus::Injured);
        assert_eq!(a.inject.as_deref(), Some("一刀捅向他"));
    }

    #[test]
    fn map_subcommands_route() {
        assert_eq!(MapArgs::parse("/map pending").unwrap().sub, MapSub::List);
        assert_eq!(
            MapArgs::parse("/map approve 3").unwrap().sub,
            MapSub::Approve
        );
        assert_eq!(MapArgs::parse("/map reject 3").unwrap().sub, MapSub::Reject);
        assert!(matches!(
            MapArgs::parse("/map nonsense"),
            Err(CmdError::Usage(_))
        ));
    }

    #[test]
    fn as_requires_both_args() {
        assert!(matches!(
            AsArgs::parse("/as char_00000001"),
            Err(CmdError::Usage(_))
        ));
        let a = AsArgs::parse("/as char_00000001 你好").unwrap();
        assert_eq!(a.actor_id, "char_00000001");
        assert_eq!(a.line, "你好");
    }

    #[test]
    fn lore_routes_at_prefix_to_file() {
        let a = LoreArgs::parse("/lore char_00000001 @story.md").unwrap();
        assert!(matches!(a.payload_kind, PayloadKind::File(_)));
        let b = LoreArgs::parse("/lore char_00000001 直接文本").unwrap();
        assert!(matches!(b.payload_kind, PayloadKind::Text));
    }

    #[test]
    fn retry_with_arg_is_misused() {
        assert!(matches!(
            RetryArgs::parse("/retry").unwrap().sub,
            RetrySub::Run
        ));
        assert!(matches!(
            RetryArgs::parse("/retry 改点别的").unwrap().sub,
            RetrySub::Misused
        ));
    }

    #[test]
    fn all_lists_twenty() {
        assert_eq!(all().len(), 20);
    }

    #[test]
    fn follow_needs_a_user_and_takes_an_optional_character() {
        use crate::companion::CompanionCommand as C;
        let all_in_scene = parse_companion("/follow user_00000001").unwrap().unwrap();
        assert_eq!(
            all_in_scene,
            C::Follow {
                user: CharacterId::new("user_00000001"),
                target: None
            }
        );
        let one = parse_companion("/follow user_00000001 char_00000002")
            .unwrap()
            .unwrap();
        assert!(matches!(
            one,
            C::Follow {
                target: Some(_),
                ..
            }
        ));
        assert!(matches!(
            parse_companion("/follow"),
            Some(Err(CmdError::Usage(_)))
        ));
        assert!(
            matches!(
                parse_companion("/follow char_00000002"),
                Some(Err(CmdError::BadValue(_)))
            ),
            "第一个参数必须是玩家"
        );
        assert!(matches!(
            parse_companion("/unfollow user_00000001").unwrap().unwrap(),
            C::Unfollow { target: None, .. }
        ));
    }

    #[test]
    fn reside_manifest_hide_and_allow_parse() {
        use crate::companion::{CompanionCommand as C, SelfSwitch};
        assert!(matches!(
            parse_companion("/reside user_00000001 char_00000002")
                .unwrap()
                .unwrap(),
            C::Reside { .. }
        ));
        assert!(matches!(
            parse_companion("/reside user_00000001"),
            Some(Err(CmdError::Usage(_)))
        ));
        assert!(matches!(
            parse_companion("/unreside user_00000001").unwrap().unwrap(),
            C::Unreside { target: None, .. }
        ));
        assert_eq!(
            parse_companion("/manifest char_00000002").unwrap().unwrap(),
            C::Manifest {
                target: CharacterId::new("char_00000002"),
                on: true
            }
        );
        assert_eq!(
            parse_companion("/hide char_00000002").unwrap().unwrap(),
            C::Manifest {
                target: CharacterId::new("char_00000002"),
                on: false
            }
        );
        assert_eq!(
            parse_companion("/allow char_00000002 离开 开")
                .unwrap()
                .unwrap(),
            C::Allow {
                target: CharacterId::new("char_00000002"),
                switch: SelfSwitch::Leave,
                on: true
            }
        );
        assert!(matches!(
            parse_companion("/allow char_00000002 manifest off")
                .unwrap()
                .unwrap(),
            C::Allow {
                switch: SelfSwitch::Manifest,
                on: false,
                ..
            }
        ));
        assert!(matches!(
            parse_companion("/allow char_00000002 飞 开"),
            Some(Err(CmdError::BadValue(_)))
        ));
        // 不是这几条命令的输入不归这里管。
        assert!(parse_companion("/move char_00000002 a:b:c").is_none());
        assert!(parse_companion("/followme").is_none());
    }

    /// `/continue` 有自己的关键字，且不会被 `/retry` 那种「带参数就是误用」的
    /// 规则吃掉 —— 两个命令在补全菜单里必须是两条，用户才不会以为「继续」是
    /// 「重发」的别名。
    #[test]
    fn continue_is_its_own_command() {
        let names: Vec<String> = all().iter().map(|m| m.full()).collect();
        assert!(names.contains(&"/continue".to_string()));
        assert!(names.contains(&"/retry".to_string()));
        assert_eq!(SlashName::Continue.keyword(), "continue");
    }

    fn idx() -> Vec<NameEntry> {
        vec![
            NameEntry {
                id: "char_00000001".into(),
                names: vec!["林雪".into(), "小雪".into()],
            },
            NameEntry {
                id: "char_00000002".into(),
                names: vec!["林老板".into()],
            },
            NameEntry {
                id: "char_00000003".into(),
                names: vec!["乐师".into()],
            },
            NameEntry {
                id: "char_00000004".into(),
                names: vec!["乐师".into()],
            },
            NameEntry {
                id: "user_00000001".into(),
                names: vec!["阿周".into()],
            },
        ]
    }

    #[test]
    fn names_in_character_slots_become_ids() {
        assert_eq!(
            resolve_names("/move 小雪 人间:青石镇:酒馆", &idx()).unwrap(),
            "/move char_00000001 人间:青石镇:酒馆"
        );
        assert_eq!(
            resolve_names("/reside 阿周 林老板", &idx()).unwrap(),
            "/reside user_00000001 char_00000002"
        );
    }

    #[test]
    fn ids_and_unknown_words_pass_through() {
        assert_eq!(
            resolve_names("/heal char_00000002 受伤", &idx()).unwrap(),
            "/heal char_00000002 受伤"
        );
        assert_eq!(
            resolve_names("/heal 无名 受伤", &idx()).unwrap(),
            "/heal 无名 受伤"
        );
        assert_eq!(resolve_names("你好", &idx()).unwrap(), "你好");
    }

    #[test]
    fn the_line_text_of_as_is_left_alone() {
        assert_eq!(
            resolve_names("/as 林雪 林老板 再来一壶", &idx()).unwrap(),
            "/as char_00000001 林老板 再来一壶"
        );
    }

    #[test]
    fn a_player_slot_only_matches_players() {
        assert_eq!(
            resolve_names("/follow 林雪", &idx()).unwrap(),
            "/follow 林雪"
        );
    }

    #[test]
    fn a_shared_name_asks_for_the_id() {
        let err = resolve_names("/manifest 乐师", &idx()).unwrap_err();
        assert!(
            err.contains("char_00000003") && err.contains("char_00000004"),
            "{err}"
        );
    }

    #[test]
    fn the_table_is_ordered_by_group_and_every_command_has_one() {
        let order: Vec<usize> = all()
            .iter()
            .map(|m| SlashGroup::ALL.iter().position(|g| *g == m.group).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
        let dto = all()
            .iter()
            .find(|m| m.name == SlashName::Move)
            .unwrap()
            .to_dto();
        assert_eq!(dto.group, "角色");
        assert_eq!(dto.args[0].kind, ArgKind::Character);
        assert_eq!(dto.args[1].kind, ArgKind::Location);
    }
}
