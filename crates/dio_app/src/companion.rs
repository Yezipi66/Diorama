//! 追随 / 寄宿 / 现身的**副作用**：命令落库、跟着玩家移动、提示词里的那一段、
//! 角色自己的工具。
//!
//! 状态模型与规矩在 `dio_core::session::companion`（现身从属于寄宿、两个「可自行」
//! 开关）。这里是它在应用层的四个出口，三条入口（斜杠命令、设置页、角色工具）
//! 都走这里，所以它们不会对「追随」是什么意思各执一词：
//!
//! 1. [`apply_command`] —— 斜杠命令与设置页的落库。
//! 2. [`reconcile`] —— 让锚在玩家身上的角色和玩家站在同一处。
//! 3. [`bond_lines`] —— 当事人自己提示词里的那一段；第三人那里**什么都没有**。
//! 4. [`self_decide`] —— 角色自己的 `set_own_companion` 工具，受两个开关约束。
//!
//! # 存储是唯一真相
//!
//! 随身关系不进 kernel：设置页（Tauri）直接写库，聊天进程每轮从库里读一次。
//! kernel 里再存一份，就是一份会和设置页不一致的缓存。位置不同 —— 位置已经在
//! kernel 里，[`reconcile`] 移动之后由调用方同步 kernel。
//!
//! # 为什么跟随在「每轮开头」对齐，而不是挂在每一条移动路径上
//!
//! 玩家能被移动的路径很多：`/move`、地图审批、设置页的「保存位置」、状态提议的
//! 批准……挂在每一条上，漏掉一条就是一次「玩家走了、追随者留在原地」。所以
//! 对齐是一个**幂等的函数**：每轮开头、以及聊天进程自己移动玩家之后各调一次，
//! 不论玩家是被谁挪的，下一轮开口之前追随者都已经到了。

use dio_core::memory::{has_inner_voice, strip_inner_voice, PrivacyRow};
use dio_core::scope::StateField;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, CompanionBook, CompanionError, CompanionState, SessionId};
use dio_store::sqlite::SqliteCharacterMemoryRepository;
use dio_store::StoreError;

use crate::perspective::Perspective;

/// `state_history` 里随行移动的理由。
///
/// 刻意中性：`state_history` 会被状态模型读到，写「追随某某」就是把当事双方的
/// 标签递给了第三方。位置变了是物理事实，为什么变了不是。
pub const FOLLOW_MOVE_REASON: &str = "移动";

/// 「可自行……」开关里的哪一个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfSwitch {
    /// 可自行离开（结束追随）。
    Leave,
    /// 可自行现身 / 隐去。
    Manifest,
}

/// 一条随身关系命令（斜杠命令与设置页共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanionCommand {
    /// 追随；`target = None` = 玩家当前场景里的所有角色。
    Follow {
        /// 玩家（人格）id。
        user: CharacterId,
        /// 角色 id。
        target: Option<CharacterId>,
    },
    /// 取消追随；`target = None` = 所有追随这个玩家的角色。
    Unfollow {
        /// 玩家（人格）id。
        user: CharacterId,
        /// 角色 id。
        target: Option<CharacterId>,
    },
    /// 寄宿到玩家身上。
    Reside {
        /// 玩家（人格）id。
        user: CharacterId,
        /// 角色 id。
        target: CharacterId,
    },
    /// 结束寄宿（连带结束现身）；`target = None` = 这个玩家身上的所有寄宿者。
    Unreside {
        /// 玩家（人格）id。
        user: CharacterId,
        /// 角色 id。
        target: Option<CharacterId>,
    },
    /// 现身（`true`）/ 隐去（`false`）。要求已寄宿。
    Manifest {
        /// 角色 id。
        target: CharacterId,
        /// 现身为真，隐去为假。
        on: bool,
    },
    /// 设一个「可自行……」开关。
    Allow {
        /// 角色 id。
        target: CharacterId,
        /// 哪个开关。
        switch: SelfSwitch,
        /// 开还是关。
        on: bool,
    },
}

fn is_player(id: &CharacterId) -> bool {
    id.as_str().starts_with("user_")
}

/// 执行一条命令，返回给人看的回执（每个受影响的角色一行）。
///
/// `roster` 是这个世界的名册（`all_character_states` 那三列），用来判「这个角色
/// 在不在这个世界」与「玩家当前场景里有谁」。玩家自己的行也在名册里，按 `user_`
/// 前缀排除 —— 玩家不追随自己。
///
/// 失败（角色不在名册、没寄宿却现身）返回 `Err(人读文案)`，什么都不写。
pub fn apply_command(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    command: &CompanionCommand,
    roster: &[(CharacterId, HealthStatus, CharacterPosition)],
) -> Result<Vec<String>, String> {
    let on_roster = |id: &CharacterId| roster.iter().any(|(r, ..)| r == id);
    let require = |id: &CharacterId| -> Result<(), String> {
        if is_player(id) {
            return Err(format!("{id} 是玩家，不是角色"));
        }
        if on_roster(id) {
            Ok(())
        } else {
            Err(format!("角色 {id} 不在当前世界中"))
        }
    };
    let require_user = |user: &CharacterId| -> Result<(), String> {
        if is_player(user) {
            Ok(())
        } else {
            Err(format!("{user} 不是玩家 ID（格式: user_00000001）"))
        }
    };
    let load = |id: &CharacterId| {
        repo.load_companion_state(session, id)
            .map_err(|e| format!("读取 {id} 的状态失败：{e}"))
    };
    let save = |id: &CharacterId, state: &CompanionState| {
        repo.save_companion_state(session, id, state)
            .map_err(|e| format!("保存 {id} 的状态失败：{e}"))
    };
    let book = repo
        .all_companion_states(session)
        .map_err(|e| format!("读取随身关系失败：{e}"))?;
    let mut report = Vec::new();
    match command {
        CompanionCommand::Follow { user, target } => {
            require_user(user)?;
            let targets: Vec<CharacterId> = match target {
                Some(t) => {
                    require(t)?;
                    vec![t.clone()]
                }
                //  一屋（地图完全为空，见 `dio_core::session::scene_map`）：
                //  名册上的人都和玩家在一起 —— 站位列不算数。
                None if repo.scene_map_is_empty(session.as_str()).unwrap_or(false) => roster
                    .iter()
                    .filter(|(id, ..)| !is_player(id))
                    .map(|(id, ..)| id.clone())
                    .collect(),
                None => {
                    let here = roster
                        .iter()
                        .find(|(id, ..)| id == user)
                        .map(|(_, _, p)| p.clone())
                        .ok_or_else(|| format!("玩家 {user} 在这个世界里还没有位置"))?;
                    roster
                        .iter()
                        .filter(|(id, _, p)| !is_player(id) && p.shares_scene(&here))
                        .map(|(id, ..)| id.clone())
                        .collect()
                }
            };
            if targets.is_empty() {
                return Err(format!("{user} 所在的场景里没有角色"));
            }
            for t in targets {
                let mut s = load(&t)?;
                s.set_follow(user.clone());
                save(&t, &s)?;
                report.push(format!("→ {t} 开始追随 {user}"));
            }
        }
        CompanionCommand::Unfollow { user, target } => {
            require_user(user)?;
            let targets: Vec<CharacterId> = match target {
                Some(t) => {
                    require(t)?;
                    vec![t.clone()]
                }
                None => book
                    .iter()
                    .filter(|(_, s)| s.follow.as_ref() == Some(user))
                    .map(|(id, _)| id.clone())
                    .collect(),
            };
            for t in targets {
                let mut s = load(&t)?;
                if s.follow.as_ref() != Some(user) {
                    report.push(format!("（{t} 并没有在追随 {user}）"));
                    continue;
                }
                s.clear_follow();
                save(&t, &s)?;
                report.push(format!("→ {t} 不再追随 {user}"));
            }
        }
        CompanionCommand::Reside { user, target } => {
            require_user(user)?;
            require(target)?;
            let mut s = load(target)?;
            s.set_residence(user.clone());
            save(target, &s)?;
            report.push(format!("→ {target} 寄宿于 {user}（未现身）"));
        }
        CompanionCommand::Unreside { user, target } => {
            require_user(user)?;
            let targets: Vec<CharacterId> = match target {
                Some(t) => {
                    require(t)?;
                    vec![t.clone()]
                }
                None => book.residents_of(user),
            };
            for t in targets {
                let mut s = load(&t)?;
                if !s.resides_in(user) {
                    report.push(format!("（{t} 并没有寄宿于 {user}）"));
                    continue;
                }
                s.clear_residence();
                save(&t, &s)?;
                report.push(format!("→ {t} 不再寄宿于 {user}"));
            }
        }
        CompanionCommand::Manifest { target, on } => {
            require(target)?;
            let mut s = load(target)?;
            s.set_manifested(*on)
                .map_err(|e| format!("{target}：{e}"))?;
            save(target, &s)?;
            report.push(if *on {
                format!("→ {target} 已现身")
            } else {
                format!("→ {target} 已隐去")
            });
        }
        CompanionCommand::Allow { target, switch, on } => {
            require(target)?;
            let mut s = load(target)?;
            let label = match switch {
                SelfSwitch::Leave => {
                    s.may_leave = *on;
                    "可自行离开"
                }
                SelfSwitch::Manifest => {
                    s.may_manifest = *on;
                    "可自行现身"
                }
            };
            save(target, &s)?;
            report.push(format!(
                "→ {target} {label}：{}",
                if *on { "开" } else { "关" }
            ));
        }
    }
    Ok(report)
}

/// 让每个锚在玩家身上的角色（追随者、寄宿者）站到玩家所在的位置。
///
/// `current` 给出角色此刻的位置（聊天进程传 kernel 的，设置页传库里的）。玩家的
/// 位置永远从库里读 —— 玩家不进 kernel。已经同处一个场景的不动：追随说的是
/// 「同一个场景」，不是「同一块地砖」；寄宿者则连「处」也对齐（它住在宿主身上）。
///
/// 死者不跟：一具尸体跟着玩家走是另一种故事，主人要的话可以 `/move`。
/// 玩家没有位置时什么都不做（没有一个地方可以跟去）。
///
/// 返回移动过的 `(角色, 新位置)`，调用方据此同步 kernel。每次移动都落库并记一条
/// 中性的历史（[`FOLLOW_MOVE_REASON`]），所以可见性判定按「那一刻在哪」照常成立：
/// 跟着玩家进门的人，从进门那一刻起听得见屋里的话，之前的听不见。
pub fn reconcile(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    current: &dyn Fn(&CharacterId) -> Option<(CharacterPosition, HealthStatus)>,
) -> Result<Vec<(CharacterId, CharacterPosition)>, StoreError> {
    let book = repo.all_companion_states(session)?;
    let mut moved = Vec::new();
    let mut players: std::collections::BTreeMap<CharacterId, Option<CharacterPosition>> =
        Default::default();
    for (id, state) in book.iter() {
        let Some(user) = state.anchor() else { continue };
        let target = players
            .entry(user.clone())
            .or_insert_with(|| {
                repo.load_character_state(session, user)
                    .ok()
                    .flatten()
                    .map(|(_, p)| p)
                    .filter(CharacterPosition::is_placed)
            })
            .clone();
        let Some(target) = target else { continue };
        let Some((here, health)) = current(id) else {
            continue;
        };
        if health == HealthStatus::Dead {
            continue;
        }
        let aligned = if state.reside.is_some() {
            here == target
        } else {
            //  四级都比：玩家进了处（殿侧），追随者跟进处（所有者 2026-12-26）。
            here.same_spot(&target)
        };
        if aligned {
            continue;
        }
        //  位置由玩家推导，不记流水（契约 §5.3.1）。
        repo.save_derived_position(session, id, &target)?;
        let at_seq = repo.latest_turn_seq(session).unwrap_or(0);
        repo.append_state_history_at(session, id, health, &target, FOLLOW_MOVE_REASON, at_seq)?;
        moved.push((id.clone(), target));
    }
    if !moved.is_empty() {
        let _ = repo.note_state_change(session);
    }
    Ok(moved)
}

/// `observer` 的提示词里关于 `subject` 随身关系的那一段，或 `None`。
///
/// 走 [`Perspective::can_read_with_counterpart`]：追随 / 寄宿 / 现身只有当事双方
/// 读得到，所以第三个角色拿到的永远是 `None` —— 不是一段「无可奉告」，是什么都
/// 没有，连「这里有一个你不能知道的状态」都不说。
///
/// `user_label` 是另一方（玩家）在提示词里的写法（占位符 `{{user_…:名字}}`）。
#[must_use]
pub fn bond_lines(
    observer: &CharacterId,
    subject: &CharacterId,
    state: &CompanionState,
    user_label: &dyn Fn(&CharacterId) -> String,
) -> Option<String> {
    let view = Perspective::character(observer.clone());
    let mut lines: Vec<String> = Vec::new();
    let me = observer == subject;
    if let Some(host) = state.reside.as_ref() {
        if view.can_read_with_counterpart(subject, StateField::Residence, Some(host)) && me {
            let host = user_label(host);
            lines.push(format!(
                "你寄宿在{host}身上（内在世界）：TA看见、听见的，你都看得见、听得见；TA走到哪里，你就在哪里。"
            ));
            lines.push(format!(
                "当前输入与历史里用 #…# 包住的文字是{host}的心声 —— 是TA心里的话，没有说出口，只有你读得到。别的角色不知道这些心声，你也不要替TA把心声说出来。"
            ));
            if view.can_read_with_counterpart(subject, StateField::Manifest, state.reside.as_ref())
            {
                if state.manifested {
                    lines.push("你现在已经现身：在场的人看得见你、听得见你说话。".to_string());
                } else {
                    lines.push(format!(
                        "你现在没有现身：除了{host}，谁也看不见你、听不见你 —— 你说的话只传进TA心里，像传音。别的角色不会回应你，也不知道你在。"
                    ));
                }
                if state.may_manifest {
                    lines.push(
                        "你可以自己决定现身或隐去：用 set_own_companion（action=manifest 现身，action=hide 隐去）。"
                            .to_string(),
                    );
                }
            }
        }
    } else if let Some(user) = state.follow.as_ref() {
        if view.can_read_with_counterpart(subject, StateField::Following, Some(user)) && me {
            let user = user_label(user);
            lines.push(format!(
                "你正在追随{user}：你始终和TA待在同一个场景，TA走到哪里，你就跟到哪里。"
            ));
            if state.may_leave {
                lines.push(
                    "如果你决定不再跟随，可以用 set_own_companion（action=leave）离开。"
                        .to_string(),
                );
            } else {
                lines.push("你不会自行离开TA身边。".to_string());
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// 这个角色此刻能不能用 `set_own_companion` 做任何事 —— 能才给它看这个工具。
///
/// 不能做事的工具不广告：一个没在追随、也没寄宿的角色看见「结束追随 / 现身」，
/// 本身就是在告诉它世上有这回事。
#[must_use]
pub fn self_tool_available(state: &CompanionState) -> bool {
    (state.follow.is_some() && state.may_leave) || (state.reside.is_some() && state.may_manifest)
}

/// `set_own_companion` 工具的名字。
pub const SELF_TOOL_NAME: &str = "set_own_companion";

/// 角色自己的决定：`leave`（结束追随）、`manifest`（现身）、`hide`（隐去）。
///
/// 直接写库，不走标记 —— 随身关系没有 kernel 副本，写进库就是生效（下一条发言
/// 是否公开按写入那一刻的状态判）。只能改自己：`self_id` 来自上下文，模型给不
/// 出别人的 id。受主人开关约束，被拒时返回能照着做的理由。
pub fn self_decide(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    self_id: &CharacterId,
    action: &str,
) -> (bool, String) {
    let mut state = match repo.load_companion_state(session, self_id) {
        Ok(s) => s,
        Err(e) => return (false, format!("读不到你自己的状态：{e}")),
    };
    let result: Result<&str, CompanionError> = match action.trim().to_lowercase().as_str() {
        "leave" | "离开" => state.leave_by_self().map(|()| "你不再跟随了。"),
        "manifest" | "现身" => state
            .manifest_by_self(true)
            .map(|()| "你现身了：在场的人从现在起看得见你、听得见你。"),
        "hide" | "隐去" | "隐身" => state
            .manifest_by_self(false)
            .map(|()| "你隐去了：从现在起，除了宿主谁也看不见你、听不见你。"),
        other => {
            return (
                false,
                format!("action 只能是 leave / manifest / hide（收到：{other}）"),
            )
        }
    };
    match result {
        Ok(ack) => match repo.save_companion_state_by(
            session,
            self_id,
            &state,
            &dio_store::StateSource::new(dio_store::StateActor::SelfWrite, Vec::<String>::new()),
        ) {
            Ok(()) => {
                let _ = repo.note_state_change(session);
                (true, ack.to_string())
            }
            Err(e) => (false, format!("没能记下：{e}")),
        },
        Err(e) => (false, e.to_string()),
    }
}

/// 一条玩家发言的私密记录：心声读者 = 此刻寄宿在这个玩家身上的角色；整句只有
/// 心声时，名单之外的人连这句话都听不见。
#[must_use]
pub fn user_line_privacy(book: &CompanionBook, user: &CharacterId, said: &str) -> PrivacyRow {
    if !has_inner_voice(said) {
        return PrivacyRow::default();
    }
    let readers = book.residents_of(user);
    let audience = strip_inner_voice(said).is_empty().then(|| readers.clone());
    PrivacyRow {
        audience,
        inner_readers: readers,
    }
}

/// 一条角色发言的私密记录：隐身寄宿者的话只有宿主（与同住的寄宿者）听得见。
#[must_use]
pub fn speaker_privacy(book: &CompanionBook, speaker: &CharacterId) -> PrivacyRow {
    PrivacyRow {
        audience: book.private_audience(speaker),
        inner_readers: Vec::new(),
    }
}

/// [`reconcile`]，角色此刻的位置从库里读（设置页的视角：没有 kernel）。
pub fn reconcile_from_store(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Result<Vec<(CharacterId, CharacterPosition)>, StoreError> {
    let current = |id: &CharacterId| {
        repo.load_character_state(session, id)
            .ok()
            .flatten()
            .map(|(h, p)| (p, h))
    };
    reconcile(repo, session, &current)
}

/// 设置页「角色状态」的一个动作，转成命令执行，再对齐一次位置。
///
/// `action`：`follow` / `unfollow` / `reside` / `unreside` / `manifest` / `hide` /
/// `allow_leave` / `allow_manifest`（后两者用 `on`）。玩家是当前世界的玩家
/// （`--user`）—— 设置页上没有第二个玩家可选。
///
/// 放在这里而不是 Tauri 那一侧：桌面端那个 crate 在没有图形库的环境里编不
/// 起来，规矩写在那里就测不到。
pub fn apply_ui_action(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    user: &CharacterId,
    character: &CharacterId,
    action: &str,
    on: bool,
) -> Result<Vec<String>, String> {
    let command = match action {
        "follow" => CompanionCommand::Follow {
            user: user.clone(),
            target: Some(character.clone()),
        },
        "unfollow" => CompanionCommand::Unfollow {
            user: user.clone(),
            target: Some(character.clone()),
        },
        "reside" => CompanionCommand::Reside {
            user: user.clone(),
            target: character.clone(),
        },
        "unreside" => CompanionCommand::Unreside {
            user: user.clone(),
            target: Some(character.clone()),
        },
        "manifest" => CompanionCommand::Manifest {
            target: character.clone(),
            on: true,
        },
        "hide" => CompanionCommand::Manifest {
            target: character.clone(),
            on: false,
        },
        "allow_leave" => CompanionCommand::Allow {
            target: character.clone(),
            switch: SelfSwitch::Leave,
            on,
        },
        "allow_manifest" => CompanionCommand::Allow {
            target: character.clone(),
            switch: SelfSwitch::Manifest,
            on,
        },
        other => return Err(format!("不认识的动作：{other}")),
    };
    let roster = repo
        .all_character_states(session)
        .map_err(|e| format!("读名册失败：{e}"))?;
    let report = apply_command(repo, session, &command, &roster)?;
    let _ = repo.note_state_change(session);
    reconcile_from_store(repo, session).map_err(|e| format!("对齐位置失败：{e}"))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "user_00000001";
    const A: &str = "char_00000001";
    const B: &str = "char_00000002";
    const C: &str = "char_00000003";

    fn c(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    fn setup() -> (
        tempfile::TempDir,
        SqliteCharacterMemoryRepository,
        SessionId,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        let session = SessionId::new("story_00000001");
        let hall = CharacterPosition::new("长安", "酒馆", "大厅");
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        for (id, pos) in [(USER, &hall), (A, &hall), (B, &hall), (C, &yard)] {
            repo.save_character_state(&session, &c(id), Some(pos), Some(HealthStatus::Normal))
                .unwrap();
        }
        //  地图上有这两个地方；地图完全为空是一屋，另有测试。
        {
            use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};
            let mut store = repo.clone();
            dio_core::transcript::TranscriptStore::ensure_session(&mut store, &session, "世界1")
                .unwrap();
            let s = session.as_str();
            repo.insert_map_state(s, LAYER_REALM, "r", None, "长安", None, "test")
                .unwrap();
            repo.insert_map_state(s, LAYER_ZONE, "z", Some("r"), "酒馆", None, "test")
                .unwrap();
            repo.insert_map_state(s, LAYER_SCENE, "h", Some("z"), "大厅", None, "test")
                .unwrap();
            repo.insert_map_state(s, LAYER_SCENE, "y", Some("z"), "后院", None, "test")
                .unwrap();
        }
        (dir, repo, session)
    }

    /// 地图完全为空 = 一屋：「全场追随」带上名册上的每个角色，站位列不算数
    /// （后院不在地图上，就不是「别处」）。
    #[test]
    fn follow_without_a_target_takes_everyone_when_the_map_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        let session = SessionId::new("story_00000001");
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        let nowhere = CharacterPosition::new("", "", "");
        for (id, pos) in [(USER, &nowhere), (A, &nowhere), (C, &yard)] {
            repo.save_character_state(&session, &c(id), Some(pos), Some(HealthStatus::Normal))
                .unwrap();
        }
        let r = roster(&repo, &session);
        let out = apply_command(
            &repo,
            &session,
            &CompanionCommand::Follow {
                user: c(USER),
                target: None,
            },
            &r,
        )
        .unwrap();
        assert_eq!(out.len(), 2, "{out:?}");
        let book = repo.all_companion_states(&session).unwrap();
        assert_eq!(book.anchored_to(&c(USER)), vec![c(A), c(C)]);
    }

    fn roster(
        repo: &SqliteCharacterMemoryRepository,
        session: &SessionId,
    ) -> Vec<(CharacterId, HealthStatus, CharacterPosition)> {
        repo.all_character_states(session).unwrap()
    }

    fn db_position<'a>(
        repo: &'a SqliteCharacterMemoryRepository,
        session: &SessionId,
    ) -> impl Fn(&CharacterId) -> Option<(CharacterPosition, HealthStatus)> + 'a {
        let session = session.clone();
        move |id| {
            repo.load_character_state(&session, id)
                .ok()
                .flatten()
                .map(|(h, p)| (p, h))
        }
    }

    #[test]
    fn follow_without_a_target_takes_everyone_in_the_players_scene() {
        let (_d, repo, session) = setup();
        let r = roster(&repo, &session);
        let out = apply_command(
            &repo,
            &session,
            &CompanionCommand::Follow {
                user: c(USER),
                target: None,
            },
            &r,
        )
        .unwrap();
        assert_eq!(out.len(), 2, "{out:?}");
        let book = repo.all_companion_states(&session).unwrap();
        assert_eq!(book.anchored_to(&c(USER)), vec![c(A), c(B)]);
        assert!(book.get(&c(C)).follow.is_none(), "后院的人不在场，不跟");
    }

    #[test]
    fn followers_move_when_the_player_moves() {
        let (_d, repo, session) = setup();
        let r = roster(&repo, &session);
        apply_command(
            &repo,
            &session,
            &CompanionCommand::Follow {
                user: c(USER),
                target: Some(c(A)),
            },
            &r,
        )
        .unwrap();
        // 玩家走到后院。
        let yard = CharacterPosition::new("长安", "酒馆", "后院");
        repo.save_character_state(&session, &c(USER), Some(&yard), None)
            .unwrap();
        let moved = reconcile(&repo, &session, &db_position(&repo, &session)).unwrap();
        assert_eq!(moved, vec![(c(A), yard.clone())]);
        let (_, a_pos) = repo.load_character_state(&session, &c(A)).unwrap().unwrap();
        assert!(a_pos.shares_scene(&yard));
        let (_, b_pos) = repo.load_character_state(&session, &c(B)).unwrap().unwrap();
        assert_eq!(b_pos.scene.as_str(), "大厅", "没追随的人留在原地");
        // 幂等：再对齐一次什么都不动。
        assert!(reconcile(&repo, &session, &db_position(&repo, &session))
            .unwrap()
            .is_empty());
        // 历史里记的是中性的「移动」，不是「追随」这个标签。
        let history = repo.state_history_for(&session, &c(A), 5).unwrap();
        assert!(history.iter().all(|h| !format!("{h:?}").contains("追随")));
    }

    #[test]
    fn a_resident_is_carried_along_without_a_follow() {
        let (_d, repo, session) = setup();
        let r = roster(&repo, &session);
        apply_command(
            &repo,
            &session,
            &CompanionCommand::Reside {
                user: c(USER),
                target: c(C),
            },
            &r,
        )
        .unwrap();
        let moved = reconcile(&repo, &session, &db_position(&repo, &session)).unwrap();
        assert_eq!(moved.len(), 1, "寄宿者被带到宿主身边");
        assert_eq!(moved[0].1.scene.as_str(), "大厅");
    }

    #[test]
    fn manifest_without_residence_is_refused_and_unreside_clears_it() {
        let (_d, repo, session) = setup();
        let r = roster(&repo, &session);
        let err = apply_command(
            &repo,
            &session,
            &CompanionCommand::Manifest {
                target: c(A),
                on: true,
            },
            &r,
        )
        .unwrap_err();
        assert!(err.contains("寄宿"), "{err}");
        apply_command(
            &repo,
            &session,
            &CompanionCommand::Reside {
                user: c(USER),
                target: c(A),
            },
            &r,
        )
        .unwrap();
        apply_command(
            &repo,
            &session,
            &CompanionCommand::Manifest {
                target: c(A),
                on: true,
            },
            &r,
        )
        .unwrap();
        assert!(
            repo.load_companion_state(&session, &c(A))
                .unwrap()
                .manifested
        );
        apply_command(
            &repo,
            &session,
            &CompanionCommand::Unreside {
                user: c(USER),
                target: None,
            },
            &r,
        )
        .unwrap();
        let s = repo.load_companion_state(&session, &c(A)).unwrap();
        assert!(s.reside.is_none() && !s.manifested);
    }

    #[test]
    fn the_bond_line_reaches_its_owner_and_nobody_else() {
        let mut state = CompanionState::default();
        state.set_residence(c(USER));
        let label = |id: &CharacterId| format!("{{{{{id}:萧炎}}}}");
        let own = bond_lines(&c(A), &c(A), &state, &label).expect("owner reads it");
        assert!(own.contains("寄宿") && own.contains("没有现身"), "{own}");
        assert!(
            bond_lines(&c(B), &c(A), &state, &label).is_none(),
            "第三个角色读不到寄宿这个标签"
        );
        let mut follow = CompanionState::default();
        follow.set_follow(c(USER));
        assert!(bond_lines(&c(A), &c(A), &follow, &label)
            .unwrap()
            .contains("追随"));
        assert!(bond_lines(&c(B), &c(A), &follow, &label).is_none());
    }

    #[test]
    fn the_self_tool_respects_the_owner_switches() {
        let (_d, repo, session) = setup();
        let mut s = CompanionState::default();
        s.set_follow(c(USER));
        repo.save_companion_state(&session, &c(A), &s).unwrap();
        assert!(!self_tool_available(&s));
        let (ok, why) = self_decide(&repo, &session, &c(A), "leave");
        assert!(!ok, "{why}");
        s.may_leave = true;
        repo.save_companion_state(&session, &c(A), &s).unwrap();
        assert!(self_tool_available(&s));
        let (ok, _) = self_decide(&repo, &session, &c(A), "leave");
        assert!(ok);
        assert!(repo
            .load_companion_state(&session, &c(A))
            .unwrap()
            .follow
            .is_none());

        let mut r = CompanionState::default();
        r.set_residence(c(USER));
        repo.save_companion_state(&session, &c(B), &r).unwrap();
        assert!(!self_decide(&repo, &session, &c(B), "manifest").0);
        r.may_manifest = true;
        repo.save_companion_state(&session, &c(B), &r).unwrap();
        assert!(self_decide(&repo, &session, &c(B), "manifest").0);
        assert!(
            repo.load_companion_state(&session, &c(B))
                .unwrap()
                .manifested
        );
        // 没寄宿的人想现身：被拒。
        assert!(!self_decide(&repo, &session, &c(C), "manifest").0);
    }

    #[test]
    fn privacy_rows_follow_the_book() {
        let mut hidden = CompanionState::default();
        hidden.set_residence(c(USER));
        let book = CompanionBook::new([(c(A), hidden)]);
        let row = user_line_privacy(&book, &c(USER), "请坐。#这人不对劲#");
        assert_eq!(row.audience, None);
        assert_eq!(row.inner_readers, vec![c(A)]);
        let only = user_line_privacy(&book, &c(USER), "#药老，你在吗#");
        assert_eq!(only.audience, Some(vec![c(A)]));
        assert_eq!(
            user_line_privacy(&book, &c(USER), "普通的话"),
            PrivacyRow::default()
        );
        assert_eq!(speaker_privacy(&book, &c(A)).audience, Some(vec![c(USER)]));
        assert_eq!(speaker_privacy(&book, &c(B)).audience, None);
    }

    #[test]
    fn the_state_page_actions_route_to_the_same_rules() {
        let (_d, repo, session) = setup();
        let user = c(USER);
        assert!(apply_ui_action(&repo, &session, &user, &c(A), "manifest", true).is_err());
        apply_ui_action(&repo, &session, &user, &c(C), "follow", true).unwrap();
        // 后院的 C 被拉到玩家所在的大厅。
        let (_, pos) = repo.load_character_state(&session, &c(C)).unwrap().unwrap();
        assert_eq!(pos.scene.as_str(), "大厅");
        apply_ui_action(&repo, &session, &user, &c(C), "allow_leave", true).unwrap();
        assert!(
            repo.load_companion_state(&session, &c(C))
                .unwrap()
                .may_leave
        );
        apply_ui_action(&repo, &session, &user, &c(A), "reside", true).unwrap();
        apply_ui_action(&repo, &session, &user, &c(A), "manifest", true).unwrap();
        apply_ui_action(&repo, &session, &user, &c(A), "unreside", true).unwrap();
        let s = repo.load_companion_state(&session, &c(A)).unwrap();
        assert!(s.reside.is_none() && !s.manifested);
        assert!(apply_ui_action(&repo, &session, &user, &c(A), "fly", true).is_err());
    }
}
