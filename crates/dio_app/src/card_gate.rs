//! 一张车卡提案占住的那个用户回合。
//!
//! 提案出现时，这一回合停在半空：用户行已经在库里，角色行还没有。状态住在
//! `<cards>/.pending/{id}/meta.json` 里 —— 那是提案唯一的正本，重启后仍在，
//! 不必再建一张表。这里只回答两个问题：**这一回合有没有被提案占住**，以及
//! **宿主发来的恢复行说了什么**。
//!
//! 软件用户从角色管理页按出来的提案 `caller == User`，不占对话回合；只有
//! 角色与导演通过工具提的会占住。

use dio_core::session::SessionId;

use crate::card_gen::ProposalCaller;
use crate::card_pending::{PendingError, PendingStore};

/// 占住这一回合的提案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnProposal {
    /// `.pending/{id}` 的 id，也是界面与恢复行共同指认的那一张。
    pub id: String,
    /// 谁提的。决定恢复时走哪条路（导演被拒要二次选人）。
    pub caller: ProposalCaller,
    created_at: i64,
}

/// 这一世界当前占住回合的提案，最新的那一张。
///
/// `None` 表示没有提案占着：对话照常走。软件用户手按的提案不算，因为它从
/// 角色管理页来，没有正在等回答的回合。
pub fn active(
    pending: &PendingStore,
    session: &SessionId,
) -> Result<Option<TurnProposal>, PendingError> {
    let mut found: Vec<TurnProposal> = pending
        .list()?
        .into_iter()
        .filter(|p| p.caller != ProposalCaller::User)
        .filter(|p| p.session_id.as_deref() == Some(session.as_str()))
        .map(|p| TurnProposal {
            id: p.proposal_id,
            caller: p.caller,
            created_at: p.created_at,
        })
        .collect();
    found.sort_by_key(|p| p.created_at);
    Ok(found.pop())
}

/// 审批面板要显示的提案：属于这一世界，或者根本没有世界。
///
/// 没有世界的那一些是软件用户在角色管理页按出来的 —— 那时没有对话可占，
/// 但它们仍然是待审批的资产，藏起来等于让用户以为没提过。
///
/// `None` 表示调用方没有世界上下文（例如从标题入口进来的角色管理页），
/// 那时不过滤，全部列出。
pub fn list_for_session(
    pending: &PendingStore,
    session: Option<&SessionId>,
) -> Result<Vec<crate::card_gen::CardProposal>, PendingError> {
    Ok(filter_for_session(pending.list()?, session))
}

/// 草稿箱里的卡，按同一个世界规则过滤。
pub fn list_drafts_for_session(
    pending: &PendingStore,
    session: Option<&SessionId>,
) -> Result<Vec<crate::card_gen::CardProposal>, PendingError> {
    Ok(filter_for_session(pending.list_drafts()?, session))
}

fn filter_for_session(
    all: Vec<crate::card_gen::CardProposal>,
    session: Option<&SessionId>,
) -> Vec<crate::card_gen::CardProposal> {
    let Some(session) = session else {
        return all;
    };
    let mine = session.as_str();
    all.into_iter()
        .filter(|p| match p.session_id.as_deref() {
            Some(id) => id == mine,
            None => true,
        })
        .collect()
}

/// 引擎通知宿主「这一回合被这张提案占住了」的协议行。
pub const PROPOSAL_PREFIX: &str = "@card-proposal ";

/// 宿主恢复这一回合的命令前缀。它不是用户发言，不写用户行。
pub const RESOLVE_PREFIX: &str = "@card-resolve ";

/// 写成协议行。
#[must_use]
pub fn proposal_line(proposal: &TurnProposal) -> String {
    format!(
        "{PROPOSAL_PREFIX}{} {}",
        proposal.id,
        proposal.caller.as_str()
    )
}

/// 宿主发给引擎的恢复命令：保存（同意）或拒绝。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolve {
    /// 被回答的提案 id。
    pub id: String,
    /// 谁提的。导演提案保存后要由新角色回答这一回合。
    pub caller: ProposalCaller,
    /// `true` = 保存落盘，`false` = 拒绝。
    pub saved: bool,
    /// 保存后落盘的新角色 id；拒绝时为 `None`。
    pub new_character_id: Option<String>,
}

impl Resolve {
    /// 这条提案有没有占住对话回合。
    ///
    /// 软件用户在角色管理页按出来的提案没有：它不占回合，发恢复行只会把一条
    /// 早已回答过的用户行再答一遍。宿主据此决定要不要发。
    #[must_use]
    pub fn resumes_turn(&self) -> bool {
        self.caller != ProposalCaller::User
    }

    /// 写成恢复行。id 里不会有空格，所以按空格切是稳的。
    #[must_use]
    pub fn to_line(&self) -> String {
        let action = if self.saved { "save" } else { "reject" };
        match &self.new_character_id {
            Some(id) => format!(
                "{RESOLVE_PREFIX}{} {} {action} {id}",
                self.id,
                self.caller.as_str()
            ),
            None => format!(
                "{RESOLVE_PREFIX}{} {} {action}",
                self.id,
                self.caller.as_str()
            ),
        }
    }

    /// 从恢复行读回来。字段不全或取值不认识时返回 `None`，不猜。
    pub fn from_line(line: &str) -> Option<Self> {
        let rest = line.strip_prefix(RESOLVE_PREFIX)?.trim();
        let mut parts = rest.split_whitespace();
        let id = parts.next()?.to_owned();
        let caller = match parts.next()? {
            "user" => ProposalCaller::User,
            "chat" => ProposalCaller::Chat,
            "director" => ProposalCaller::Director,
            _ => return None,
        };
        let saved = match parts.next()? {
            "save" => true,
            "reject" => false,
            _ => return None,
        };
        let new_character_id = if saved {
            Some(parts.next()?.to_owned())
        } else {
            None
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            id,
            caller,
            saved,
            new_character_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_gen::CardProposal;
    use crate::card_gen_handler::CardGenRequest;
    use crate::card_pending::PendingStore;
    use dio_core::card_gen::Importance;
    use tempfile::TempDir;

    fn request(caller: ProposalCaller, session: Option<&str>, created_at: i64) -> CardGenRequest {
        CardGenRequest {
            intent: "一个在渡口等人的人".to_owned(),
            importance: Importance::Minor,
            caller,
            session_id: session.map(SessionId::new),
            source_turn_ids: Vec::new(),
            created_at,
            name_hint: None,
            species_hint: None,
            position: None,
        }
    }

    fn stage(
        pending: &PendingStore,
        caller: ProposalCaller,
        session: Option<&str>,
        at: i64,
    ) -> CardProposal {
        crate::card_gen::stage_draft(pending, &request(caller, session, at)).expect("stage")
    }

    #[test]
    fn only_a_chat_or_director_proposal_from_this_world_holds_the_turn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pending = PendingStore::new(dir.path().join("cards"));
        let session = SessionId::new("story_1");
        let other = SessionId::new("story_2");

        // 软件用户手按的提案不占回合；别的世界也不占。
        stage(&pending, ProposalCaller::User, Some(session.as_str()), 1);
        stage(&pending, ProposalCaller::Chat, Some(other.as_str()), 2);
        assert_eq!(active(&pending, &session).expect("active"), None);

        stage(
            &pending,
            ProposalCaller::Director,
            Some(session.as_str()),
            3,
        );
        let held = active(&pending, &session).expect("active").expect("held");
        assert_eq!(held.caller, ProposalCaller::Director);
        assert!(!held.id.is_empty());
    }

    #[test]
    fn the_newest_proposal_wins_when_more_than_one_is_staged() {
        let dir: TempDir = tempfile::tempdir().expect("tempdir");
        let pending = PendingStore::new(dir.path().join("cards"));
        let session = SessionId::new("story_1");
        let older = stage(&pending, ProposalCaller::Chat, Some(session.as_str()), 1);
        let newer = stage(
            &pending,
            ProposalCaller::Director,
            Some(session.as_str()),
            9,
        );

        let held = active(&pending, &session).expect("active").expect("held");
        assert_eq!(held.id, newer.proposal_id);
        assert_ne!(held.id, older.proposal_id);
    }

    /// 审批面板按世界过滤：别的世界的提案不能串进来，没有世界的要留着。
    #[test]
    fn the_panel_lists_this_worlds_proposals_and_the_ones_without_a_world() {
        let dir: TempDir = tempfile::tempdir().expect("tempdir");
        let pending = PendingStore::new(dir.path().join("cards"));
        let mine = SessionId::new("story_1");
        let other = SessionId::new("story_2");

        let mine_id = stage(&pending, ProposalCaller::Chat, Some(mine.as_str()), 1).proposal_id;
        let other_id = stage(&pending, ProposalCaller::Chat, Some(other.as_str()), 2).proposal_id;
        let loose_id = stage(&pending, ProposalCaller::User, None, 3).proposal_id;

        let listed: Vec<String> = list_for_session(&pending, Some(&mine))
            .expect("list")
            .into_iter()
            .map(|p| p.proposal_id)
            .collect();
        assert!(listed.contains(&mine_id), "本世界的提案要在");
        assert!(listed.contains(&loose_id), "没有世界的提案也要在");
        assert!(!listed.contains(&other_id), "别的世界不能串进来");

        // 没有世界上下文时不过滤。
        assert_eq!(list_for_session(&pending, None).expect("list").len(), 3);
    }

    /// 草稿箱用同一套世界规则：别的世界拒绝过的卡也不能串进来。
    #[test]
    fn the_draft_box_lists_the_same_worlds_cards() {
        let dir: TempDir = tempfile::tempdir().expect("tempdir");
        let pending = PendingStore::new(dir.path().join("cards"));
        let mine = SessionId::new("story_1");
        let other = SessionId::new("story_2");

        for (id, session) in [("prop_mine", mine.as_str()), ("prop_other", other.as_str())] {
            pending
                .stage(&CardProposal {
                    status: crate::card_gen::ProposalStatus::Generated,
                    proposal_id: id.to_owned(),
                    session_id: Some(session.to_owned()),
                    caller: ProposalCaller::Chat,
                    importance: Importance::Minor,
                    intent: "一个在渡口等人的人".to_owned(),
                    name_hint: None,
                    species_hint: None,
                    created_at: 1,
                    source_turn_ids: Vec::new(),
                    card: serde_json::json!({}),
                    portrait_prompt: None,
                    portrait_crop: None,
                    avatar_crop: None,
                    raw: None,
                    position: None,
                })
                .expect("stage generated");
            crate::card_pending::withdraw_proposal(&pending, id).expect("park");
        }

        let listed: Vec<String> = list_drafts_for_session(&pending, Some(&mine))
            .expect("drafts")
            .into_iter()
            .map(|p| p.proposal_id)
            .collect();
        assert_eq!(listed, vec!["prop_mine".to_owned()]);
    }

    /// 只有角色与导演的提案占回合；用户手按的提案不恢复任何东西。
    #[test]
    fn only_a_chat_or_director_resolve_resumes_a_turn() {
        let resolve = |caller| Resolve {
            id: "prop_1".to_owned(),
            caller,
            saved: true,
            new_character_id: None,
        };
        assert!(!resolve(ProposalCaller::User).resumes_turn());
        assert!(resolve(ProposalCaller::Chat).resumes_turn());
        assert!(resolve(ProposalCaller::Director).resumes_turn());
    }

    #[test]
    fn proposal_and_resolve_lines_round_trip() {
        let held = TurnProposal {
            id: "prop_1".to_owned(),
            caller: ProposalCaller::Director,
            created_at: 7,
        };
        assert_eq!(
            proposal_line(&held),
            "@card-proposal prop_1 director".to_owned()
        );

        let save = Resolve {
            id: "prop_1".to_owned(),
            caller: ProposalCaller::Director,
            saved: true,
            new_character_id: Some("char_00000009".to_owned()),
        };
        let line = save.to_line();
        assert_eq!(line, "@card-resolve prop_1 director save char_00000009");
        assert_eq!(Resolve::from_line(&line), Some(save));

        let reject = Resolve {
            id: "prop_1".to_owned(),
            caller: ProposalCaller::Chat,
            saved: false,
            new_character_id: None,
        };
        let line = reject.to_line();
        assert_eq!(line, "@card-resolve prop_1 chat reject");
        assert_eq!(Resolve::from_line(&line), Some(reject));
    }

    #[test]
    fn an_incomplete_or_unknown_resolve_line_is_not_guessed() {
        for line in [
            "@card-resolve prop_1 director save",
            "@card-resolve prop_1 stranger reject",
            "@card-resolve prop_1 director maybe",
            "@card-resolve prop_1 chat reject extra",
            "@card-proposal prop_1 chat",
        ] {
            assert_eq!(Resolve::from_line(line), None, "{line}");
        }
    }
}
