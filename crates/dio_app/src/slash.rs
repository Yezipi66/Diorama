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
        }
    }
}

/// 一条命令的元数据 + 解析器归属。前端提示 / help / 报错文案全读这里。
pub struct SlashMeta {
    /// 命令身份。
    pub name: SlashName,
    /// 一句话说明（补全菜单与帮助都显示它）。
    pub summary: &'static str,
    /// 用法模板（补全菜单占位、报错回显都用它）。
    pub usage: &'static str,
}

/// 全部命令的注册表：补全菜单 / 帮助 / 报错文案的单一事实源。
pub fn all() -> Vec<SlashMeta> {
    vec![
        SlashMeta { name: SlashName::Status, summary: "查看当前会话所有角色的位置与健康", usage: "/status" },
        SlashMeta { name: SlashName::Move, summary: "把角色手动移到指定位置", usage: "/move <角色ID> <realm:zone:scene:detail>" },
        SlashMeta { name: SlashName::Heal, summary: "修改角色的健康状态", usage: "/heal <角色ID> <正常/受伤/昏迷/死亡/沉睡>" },
        SlashMeta { name: SlashName::Set, summary: "手动改状态，可附带注入对话", usage: "/set <角色ID> <状态>（可选括号对话）" },
        SlashMeta { name: SlashName::Map, summary: "地图变更的查看/编辑/批准/驳回", usage: "/map | /map pending | /map edit <id> <界/域/场> | /map approve <id> | /map reject <id>" },
        SlashMeta { name: SlashName::Pending, summary: "列出待审批的地图变更", usage: "/pending" },
        SlashMeta { name: SlashName::Approve, summary: "批准一个待审批的地图变更", usage: "/approve <id>" },
        SlashMeta { name: SlashName::Reject, summary: "驳回一个待审批的地图变更", usage: "/reject <id>" },
        SlashMeta { name: SlashName::Edit, summary: "改写最近一轮（你那句 + 角色回答）", usage: "/edit <改写后的内容>" },
        SlashMeta { name: SlashName::Retry, summary: "原样重发最近一轮", usage: "/retry" },
        SlashMeta { name: SlashName::Continue, summary: "不新增发言，让角色接着往下说", usage: "/continue" },
        SlashMeta { name: SlashName::Lore, summary: "让某角色下一轮重新读设定/注入内容", usage: "/lore <角色ID> [@文件 | 文本]" },
        SlashMeta { name: SlashName::As, summary: "替某角色写一句台词（不经模型）", usage: "/as <角色ID> <台词>" },
    ]
}

/// 前端补全菜单要的数据：`(完整命令, 说明, 用法模板)`。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SlashCommandDto {
    /// 带斜杠的完整命令（如 `/move`）。
    pub command: String,
    /// 一句话说明。
    pub summary: String,
    /// 用法模板。
    pub usage: String,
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn all_lists_thirteen() {
        assert_eq!(all().len(), 13);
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
}
