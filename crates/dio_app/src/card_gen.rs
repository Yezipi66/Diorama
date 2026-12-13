//! Stage 0 of the auto character-card generation system: the proposal type.
//!
//! # What a proposal is
//!
//! A [`CardProposal`] is the *staged* result of one card-generation call: the
//! card the model wrote, the prompt that would produce its portrait, the crop
//! boxes the user picked, and the metadata that says where it came from. It is
//! deliberately not a file layout — the on-disk `.pending/{proposal_id}/`
//! directory (design §3) is a later stage's concern. This type is the in-memory
//! shape that layout serializes to and deserializes from, so the two cannot
//! drift: `meta.json` holds every field except the card and the bytes, and
//! `card.json` / `raw.png` hold those.
//!
//! # Why the card body carries no id
//!
//! The design's `card.json` describes the staged card as having a placeholder
//! `character_id`. The placeholder cannot be the empty string:
//! [`CharacterId`]'s deserializer rejects it, and that rejection is the gate
//! that keeps a malformed id out of a real card. So the body omits the field
//! entirely — which [`CharacterCard`]'s `#[serde(default)]` admits — and the
//! id is minted and stamped in exactly once, at approval, by
//! [`CardProposal::to_card`]. A proposal is not a library card, and the type
//! says so.
//!
//! # What this module deliberately does not do
//!
//! It defines no generation, no staging, no approval, and no persistence. The
//! hard boundary from design §1 — only create, never edit; only cards, never
//! state — is why a proposal is a separate type from a library card at all.

use dio_core::card_gen::Importance;
use dio_core::character_card::CharacterCard;
use dio_core::session::CharacterId;
use serde::{Deserialize, Serialize};

/// Who asked for a card to be generated.
///
/// The three entry points from design §2. They share one generation path but
/// not one standing: a `User` proposal is the author's own request, a `Chat`
/// proposal is a character asking for somebody new, and a `Director` proposal
/// is the world engine filling a cast. The distinction is recorded because the
/// audit question "who wanted this character" is the first thing a reviewer asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalCaller {
    /// The character manager's "generate character" button.
    User,
    /// A character in the conversation, through the `request_card_generation`
    /// tool.
    Chat,
    /// The director, filling a cast.
    Director,
}

impl ProposalCaller {
    /// The stable, lower-case, ASCII identifier this caller is stored under.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Chat => "chat",
            Self::Director => "director",
        }
    }
}

impl std::fmt::Display for ProposalCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One staged card-generation result, awaiting user approval.
///
/// Field order matches the design's `meta.json` block so the two read the same
/// way. `card` and `raw` are the heavy payloads and are stored as separate
/// files on disk; they are part of the same proposal, not metadata.
///
/// # Why `card` is a [`serde_json::Value`] and not a `CharacterCard`
///
/// A staged card has no identity. The design's `card.json` carries a
/// placeholder id, and [`CharacterId`]'s deserializer rejects the empty string
/// on purpose — the same gate that keeps a malformed id out of a real card
/// would keep a *proposal* from being read back at all. So the proposal holds
/// the authored card **body** as JSON, exactly as it will be written to
/// `card.json`, and [`CardProposal::to_card`] is the one place that mints an id,
/// stamps it in, and parses the result into a typed [`CharacterCard`]. The
/// boundary is where the type begins.
///
/// [`CharacterId`]: dio_core::session::CharacterId
/// 提案处在哪一阶段。
///
/// 只有两态，因为中间没有第三种事实：要么还没花钱（草稿），要么已经生成（成品）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// 一张填好的表单，还没提交。没有 `card.json`。
    Draft,
    /// 已经生成过：`card.json` 在，等着保存或拒绝。
    Generated,
}

/// 一张提案能接的动作。
///
/// # 状态机（2026-12-05 owner 定稿）
///
/// 提案只有两个结局：**落盘 = 同意且完成**，**拒绝 = 拒绝**。中间发生的一切
/// ——生成、看、改、把这张卡收进草稿箱——**都不改变提案的状态**：提案一直是「待决」，
/// 对话也一直停着，等这两个结局之一。
///
/// 所以这里只有三个动作、两条出边：
///
/// ```text
///               生成（不迁移：只是「有没有卡」这个事实变了）
///   待决(草稿) ────────────────────────> 待决(有卡)
///      │                                    │
///      │ 拒绝                               │ 拒绝 / 保存
///      └──────────> 拒绝（离开）            └──> 落盘（离开）
/// ```
///
/// 删除卡体**不是动作**。以前有一条删文件的边，等于把已经生成的卡扔掉；owner 的模型里
/// 这种卡只是「不落盘」，它该进草稿箱等以后再用，而提案要不要结束是另一个问题
/// （拒绝）—— 搬走卡体不回答提案的问题，所以提案的状态不能因为它而变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalAction {
    /// 待决 → 待决，但从此有卡体。**不是状态迁移**，只是「有没有卡」变了。
    Generate,
    /// 待决 → 离开。没卡就删掉意图，有卡就把卡收进草稿箱（不销毁资产）。
    Reject,
    /// 待决（有卡）→ 离开，写出角色卡。这是「同意」唯一的形式。
    Save,
}

impl ProposalAction {
    /// 存进日志与错误信息里的名字。
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Reject => "reject",
            Self::Save => "save",
        }
    }
}

/// 一个在某个状态上不存在的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IllegalTransition {
    /// 提案当时所在的状态。
    pub status: ProposalStatus,
    /// 被要求执行、但在这个状态上不存在的动作。
    pub action: ProposalAction,
}

impl std::fmt::Display for IllegalTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a proposal in state `{}` has no `{}` transition",
            self.status.name(),
            self.action.name()
        )
    }
}

impl ProposalStatus {
    /// 状态名。
    ///
    /// `Draft` = 待决且还没有卡；`Generated` = 待决但已经有卡。两个都是**待决**：
    /// 名字里的 difference 是「有没有卡」，不是「提案走到哪一步了」。
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Generated => "generated",
        }
    }

    /// 走一步。
    ///
    /// `Ok(Some(next))` = 留在提案区并换了「有没有卡」；`Ok(None)` = 离开提案区；
    /// `Err` = 这个动作在这个状态上不存在。
    pub fn then(self, action: ProposalAction) -> Result<Option<Self>, IllegalTransition> {
        use ProposalAction::{Generate, Reject, Save};
        match (self, action) {
            (Self::Draft, Generate) => Ok(Some(Self::Generated)),
            // 拒绝两条都合法：没卡就删意图，有卡就把卡收进草稿箱。
            (Self::Draft, Reject) | (Self::Generated, Reject) => Ok(None),
            (Self::Generated, Save) => Ok(None),
            // 成品上再「生成」是同一笔钱花第二次；草稿上「保存」是没有卡体可存。
            (Self::Generated, Generate) | (Self::Draft, Save) => Err(IllegalTransition {
                status: self,
                action,
            }),
        }
    }
}

impl Default for ProposalStatus {
    /// 旧提案没有这个字段，它们都是**已生成**的 —— 缺省成 `Draft` 会让旧卡片
    /// 变成一张空表单，那等于把用户已有的提案内容抹掉。
    fn default() -> Self {
        Self::Generated
    }
}

/// 一张待处理的角色卡：草稿阶段是**填好的表单**，生成之后是**卡体**。
///
/// 两态由 [`ProposalStatus`] 表达，`card` 只在成品阶段有内容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardProposal {
    /// 草稿还是成品。缺省（旧数据）为成品。
    #[serde(default)]
    pub status: ProposalStatus,
    /// Stable id of this proposal; names the `.pending/{proposal_id}/` dir.
    pub proposal_id: String,
    /// The session the request came from. `None` for a manual request with no
    /// session open.
    pub session_id: Option<String>,
    /// Who asked for the card.
    pub caller: ProposalCaller,
    /// How important the character is meant to be; decided the field manifest.
    pub importance: Importance,
    /// The one-line idea the caller wrote, verbatim.
    pub intent: String,
    /// 名字提示（可选）。草稿阶段就要带着它 —— 用户点进编辑时表单是预填的。
    #[serde(default)]
    pub name_hint: Option<String>,
    /// 物种提示（可选）。同上。
    #[serde(default)]
    pub species_hint: Option<String>,
    /// When the proposal was created, as Unix milliseconds.
    pub created_at: i64,
    /// Turn ids the generation was based on. Empty for a manual request.
    pub source_turn_ids: Vec<String>,
    /// The card body the model wrote, as it will be written to `card.json`.
    ///
    /// No `character_id` key: the field is absent rather than empty, which is
    /// what [`CharacterCard`]'s `#[serde(default)]` admits and what keeps a
    /// staged body distinguishable from a card the library has accepted.
    pub card: serde_json::Value,
    /// The prompt that would produce this character's portrait. `None` when the
    /// tier does not call for one or the model did not write one.
    pub portrait_prompt: Option<String>,
    /// The crop box the user picked for the 立绘, verbatim JSON (`{x,y,w,h}`,
    /// normalized 0..1). `None` means "full frame".
    pub portrait_crop: Option<serde_json::Value>,
    /// The 1:1 crop box the user picked for the avatar, verbatim JSON
    /// (`{x,y,size}`, normalized 0..1). `None` means "centered square".
    pub avatar_crop: Option<serde_json::Value>,
    /// The untouched generated image, when an image service produced one. Not a
    /// card field: it is the source the frontend crops from, never inlined into
    /// the card.
    pub raw: Option<Vec<u8>>,
    /// 提案者提交时所在的位置：新角色应出现在这里。
    ///
    /// `None` = 不知道。旧提案没有这一项，按 `None` 读。
    #[serde(default)]
    pub position: Option<dio_core::session::position::CharacterPosition>,
}

/// 只登记一张**草稿**：记下意图与参数，不调模型、不花一分钱。
///
/// 这是两阶段的第一阶段。角色与用户都能落草稿；角色那条多一道「用户点生成」
/// 的门，但那道门由界面把守（见 `docs/design/CARD-GEN-DESIGN.md` §4），暂存层
/// 不区分 —— 它只负责把表单安全地放好。
pub fn stage_draft(
    store: &crate::card_pending::PendingStore,
    request: &crate::card_gen_handler::CardGenRequest,
) -> Result<CardProposal, crate::card_pending::PendingError> {
    let proposal = CardProposal {
        status: ProposalStatus::Draft,
        proposal_id: format!("prop_{:016x}", rand::random::<u64>()),
        session_id: request.session_id.as_ref().map(|s| s.as_str().to_owned()),
        caller: request.caller,
        importance: request.importance,
        intent: request.intent.clone(),
        name_hint: request.name_hint.clone(),
        species_hint: request.species_hint.clone(),
        created_at: request.created_at,
        source_turn_ids: request.source_turn_ids.clone(),
        // 草稿没有卡体：`card.json` 不写，`{}` 只是这个类型要求一个值。
        card: serde_json::json!({}),
        portrait_prompt: None,
        portrait_crop: None,
        avatar_crop: None,
        raw: None,
        position: request.position.clone(),
    };
    store.stage(&proposal)?;
    Ok(proposal)
}

/// 用户在「生成」之前改过的草稿输入。
///
/// 每一个字段都是 `Option`：`None` 表示「这一行没改」，不是「清空」。草稿的五项
/// 输入里，`intent` 与 `importance` 是必填，`name_hint` / `species_hint` 可以没有；
/// 用 `None` 表达「没改」，就不必为「清空一个可选项」再造一个维度。
#[derive(Debug, Clone, Default)]
pub struct DraftEdits {
    /// 改过的设想。`None` = 沿用草稿里那一句。
    pub intent: Option<String>,
    /// 改过的重要等级。`None` = 沿用草稿里的等级。
    pub importance: Option<dio_core::card_gen::Importance>,
    /// 改过的名字提示。`None` = 沿用；有值就覆盖。
    pub name_hint: Option<String>,
    /// 改过的物种提示。`None` = 沿用；有值就覆盖。
    pub species_hint: Option<String>,
}

/// 只有草稿能生成。已经是成品再点一次 = 再花一次钱，而界面看起来什么都不会变。
///
/// 单独一个函数是为了能被直接测：`fill_draft` 的其余部分都要真实模型。
pub fn ensure_draft(proposal: &CardProposal) -> Result<(), String> {
    proposal
        .status
        .then(ProposalAction::Generate)
        .map(|_| ())
        .map_err(|_| "这张提案已经生成过；直接预览或编辑即可".to_string())
}

/// 把一张草稿变成成品：**这是唯一花钱的动作**。
///
/// 成功后草稿被消耗（删掉），返回新提案。id 会变 —— 列表按 `created_at` 排序，
/// 视觉上仍是同一条；调用方拿到返回值后按新 id 处理，不要缓存旧的。
///
/// 失败时草稿**原样保留**：用户可以再点一次生成，或者改完意图再点。删草稿放在
/// 生成成功之后，就是为了让一次模型失败不吞掉用户填好的表单。
#[cfg(feature = "llm-http")]
pub fn fill_draft<T: crate::card_gen_tools::CardGenTool>(
    settings: &crate::config::Settings,
    tool: &T,
    pending: &crate::card_pending::PendingStore,
    proposal_id: &str,
    // 用户在批准之前改过的那几行输入。`None` = 原样按草稿生成。
    edits: Option<DraftEdits>,
) -> Result<CardProposal, String> {
    let mut draft = pending
        .read(proposal_id)
        .map_err(|e| format!("cannot read the draft: {e}"))?;
    ensure_draft(&draft)?;
    if let Some(edits) = edits {
        // 先把改动**存回草稿**再生成：生成失败时草稿原样留着，用户改的那几行
        // 不该跟着一次模型失败一起消失。
        draft.intent = edits.intent.unwrap_or(draft.intent);
        draft.importance = edits.importance.unwrap_or(draft.importance);
        draft.name_hint = edits.name_hint.or(draft.name_hint);
        draft.species_hint = edits.species_hint.or(draft.species_hint);
        pending
            .rewrite_draft(&draft)
            .map_err(|e| format!("cannot save the draft: {e}"))?;
    }

    let request = crate::card_gen_handler::CardGenRequest {
        intent: draft.intent.clone(),
        importance: draft.importance,
        caller: draft.caller,
        session_id: draft
            .session_id
            .as_deref()
            .map(dio_core::session::SessionId::new),
        source_turn_ids: draft.source_turn_ids.clone(),
        created_at: draft.created_at,
        name_hint: draft.name_hint.clone(),
        species_hint: draft.species_hint.clone(),
        // 位置随草稿走：生成成品时不能把它丢掉，否则提案的「谁在哪」在花钱那一步断掉。
        position: draft.position.clone(),
    };
    let generated =
        crate::card_gen_handler::generate_card_with_settings(settings, tool, pending, request)
            .map_err(|e| e.to_string())?;

    pending
        .remove(proposal_id)
        .map_err(|e| format!("cannot retire the draft after generating: {e}"))?;
    Ok(generated)
}

impl CardProposal {
    /// Stamp `id` into the card body and parse it into a library card.
    ///
    /// The single conversion from "authored body" to "card". The id is written
    /// over whatever the body carried, so a proposal staged by an older build
    /// cannot smuggle an id into the library under a name the caller did not
    /// mint. Returns the parse error verbatim: a body the model wrote that is
    /// not a [`CharacterCard`] is a generation bug, and approval is the right
    /// place to refuse it.
    ///
    /// `extensions.*_ref` fields are **not** rewritten here. They name assets by
    /// the same id, and design §4 assigns that rewrite to the approval step
    /// that also moves the portrait files — keeping both in one place means the
    /// card and its assets cannot disagree about the id.
    pub fn to_card(&self, id: &CharacterId) -> Result<CharacterCard, serde_json::Error> {
        let mut body = self.card.clone();
        if let Some(object) = body.as_object_mut() {
            object.insert(
                "character_id".to_owned(),
                serde_json::Value::String(id.as_str().to_owned()),
            );
        }
        serde_json::from_value(body)
    }
}

#[cfg(test)]
mod tests {
    use dio_core::character_card::{CharacterCore, Gender, CARD_SCHEMA_VERSION};

    use super::*;

    /// 状态机：三条合法边。
    #[test]
    fn the_legal_transitions_are_allowed() {
        use ProposalAction::{Generate, Reject, Save};
        assert_eq!(
            ProposalStatus::Draft.then(Generate),
            Ok(Some(ProposalStatus::Generated))
        );
        // 拒绝两条都合法：没卡就删意图，有卡就把卡收进草稿箱。
        assert_eq!(ProposalStatus::Draft.then(Reject), Ok(None));
        assert_eq!(ProposalStatus::Generated.then(Reject), Ok(None));
        assert_eq!(ProposalStatus::Generated.then(Save), Ok(None));
    }

    /// 状态机：另外两条边**不存在**。
    ///
    /// 成品上再「生成」是同一笔钱花第二次；草稿上「保存」是没有卡体可存。
    #[test]
    fn the_impossible_transitions_are_refused() {
        use ProposalAction::{Generate, Save};
        for (status, action) in [
            (ProposalStatus::Generated, Generate),
            (ProposalStatus::Draft, Save),
        ] {
            let err = status.then(action).expect_err("这条边不该存在");
            assert_eq!(err.status, status);
            assert_eq!(err.action, action);
            // 错误信息说的是状态与动作，不是「少了一个字段」。
            let text = err.to_string();
            assert!(text.contains(status.name()), "{text}");
            assert!(text.contains(action.name()), "{text}");
        }
    }

    /// 「生成」不是状态迁移：提案仍然是**待决**，只是从此有卡。
    ///
    /// owner 的模型：生成、看、改、把卡收进草稿箱都不改变提案的状态；提案只有两个
    /// 结局 —— 落盘（同意且完成）与拒绝。
    #[test]
    fn generating_does_not_resolve_the_proposal() {
        let after = ProposalStatus::Draft
            .then(ProposalAction::Generate)
            .expect("草稿能生成")
            .expect("生成后仍在提案区");
        assert_eq!(after, ProposalStatus::Generated);
        // 它还没结束：还能拒绝，也还能保存。
        assert_eq!(after.then(ProposalAction::Reject), Ok(None));
        assert_eq!(
            ProposalStatus::Generated.then(ProposalAction::Save),
            Ok(None)
        );
    }

    /// A card body the way the model would write it: complete, but with no
    /// `character_id` key. Built by serializing a typed card and dropping the
    /// id, which is exactly what the staging writer will do.
    fn sample_body() -> serde_json::Value {
        let card = CharacterCard {
            schema_version: CARD_SCHEMA_VERSION.to_string(),
            character_id: Default::default(),
            core: CharacterCore {
                name: "林晚".to_string(),
                species: "人类".to_string(),
                core_identity: "驿站的女驿丞".to_string(),
                core_personality: vec!["沉静".to_string(), "记性极好".to_string()],
                core_principles: vec![],
                role_anchors: vec!["驿丞".to_string()],
                long_term_goals: vec![],
                gender: Gender::Female,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };
        let mut value = serde_json::to_value(&card).expect("card json");
        value
            .as_object_mut()
            .expect("card object")
            .remove("character_id");
        value
    }

    /// 已经生成过的提案不能再生成一次：那会重复花钱，而界面看起来没变。
    #[test]
    fn a_generated_proposal_refuses_to_generate_again() {
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            proposal_id: "prop-1".to_string(),
            session_id: None,
            caller: ProposalCaller::Chat,
            importance: Importance::Minor,
            intent: "一个在驿站帮忙的沉默女人".to_string(),
            name_hint: None,
            species_hint: None,
            created_at: 1,
            source_turn_ids: Vec::new(),
            card: sample_body(),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        let err = ensure_draft(&proposal).expect_err("成品不能再生成");
        assert!(err.contains("已经生成过"), "{err}");
    }

    #[test]
    fn a_draft_is_allowed_to_generate() {
        let mut proposal = CardProposal {
            status: ProposalStatus::Draft,
            proposal_id: "prop-2".to_string(),
            session_id: None,
            caller: ProposalCaller::User,
            importance: Importance::Minor,
            intent: "一个在渡口等人的人".to_string(),
            name_hint: None,
            species_hint: None,
            created_at: 2,
            source_turn_ids: Vec::new(),
            card: serde_json::json!({}),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        assert!(ensure_draft(&proposal).is_ok());
        // 草稿不能有卡体，否则「有没有生成过」就有两个答案了。
        proposal.card = sample_body();
        // 这里只钉判断的输入是 status，不看 card —— 记录这个取舍。
        assert!(ensure_draft(&proposal).is_ok());
    }

    #[test]
    fn proposal_serde_round_trips() {
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-1".to_string(),
            session_id: Some("sess-1".to_string()),
            caller: ProposalCaller::Chat,
            importance: Importance::Minor,
            intent: "一个在驿站帮忙的沉默女人".to_string(),
            created_at: 1_700_000_000_000,
            source_turn_ids: vec!["t-1".to_string(), "t-2".to_string()],
            card: sample_body(),
            portrait_prompt: Some("a quiet woman at a relay station".to_string()),
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.0, "w": 0.8, "h": 1.0})),
            avatar_crop: Some(serde_json::json!({"x": 0.25, "y": 0.0, "size": 0.5})),
            raw: Some(vec![0x89, b'P', b'N', b'G']),
            position: None,
        };

        let json = serde_json::to_string(&proposal).expect("serializes");
        let back: CardProposal = serde_json::from_str(&json).expect("deserializes");
        assert_eq!(back, proposal);
    }

    /// 旧提案的 `meta.json` 里没有 `position`：按 `None` 读，不能整条读不出来。
    #[test]
    fn an_old_proposal_without_a_position_reads_as_none() {
        let mut raw = serde_json::to_value(CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-old".to_string(),
            session_id: None,
            caller: ProposalCaller::Chat,
            importance: Importance::Minor,
            intent: "旧提案".to_string(),
            created_at: 1,
            source_turn_ids: Vec::new(),
            card: sample_body(),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        })
        .expect("serializes");
        raw.as_object_mut().expect("object").remove("position");

        let back: CardProposal = serde_json::from_value(raw).expect("old meta reads");
        assert!(back.position.is_none());
    }

    #[test]
    fn a_body_with_no_id_becomes_a_typed_card_once_stamped() {
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-1".to_string(),
            session_id: None,
            caller: ProposalCaller::User,
            importance: Importance::Minor,
            intent: "一个在驿站帮忙的沉默女人".to_string(),
            created_at: 0,
            source_turn_ids: Vec::new(),
            card: sample_body(),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };

        assert!(proposal.card.get("character_id").is_none());
        let id = CharacterId::new("char_00000001");
        let card = proposal.to_card(&id).expect("typed card");
        assert_eq!(card.character_id, id);
        assert_eq!(card.core.name, "林晚");
    }

    #[test]
    fn a_stale_id_in_the_body_is_overwritten() {
        // A proposal staged by an older build, or hand-edited, must not be
        // able to choose its own identity.
        let mut body = sample_body();
        body.as_object_mut().expect("object").insert(
            "character_id".to_owned(),
            serde_json::json!("char_99999999"),
        );
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-1".to_string(),
            session_id: None,
            caller: ProposalCaller::User,
            importance: Importance::Minor,
            intent: String::new(),
            created_at: 0,
            source_turn_ids: Vec::new(),
            card: body,
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        let id = CharacterId::new("char_00000001");
        let card = proposal.to_card(&id).expect("typed card");
        assert_eq!(card.character_id, id);
    }

    #[test]
    fn a_body_that_is_not_a_card_is_refused_at_approval() {
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-1".to_string(),
            session_id: None,
            caller: ProposalCaller::User,
            importance: Importance::Minor,
            intent: String::new(),
            created_at: 0,
            source_turn_ids: Vec::new(),
            card: serde_json::json!({"core": {"name": "没有物种"}}),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        let id = CharacterId::new("char_00000001");
        assert!(proposal.to_card(&id).is_err());
    }

    #[test]
    fn caller_wire_forms_are_snake_case() {
        for (caller, wire) in [
            (ProposalCaller::User, "user"),
            (ProposalCaller::Chat, "chat"),
            (ProposalCaller::Director, "director"),
        ] {
            let json = serde_json::to_string(&caller).expect("serializes");
            assert_eq!(json, format!("\"{wire}\""));
            let back: ProposalCaller = serde_json::from_str(&json).expect("deserializes");
            assert_eq!(back, caller);
        }
    }

    #[test]
    fn a_manual_proposal_may_omit_session_and_source_turns() {
        let proposal = CardProposal {
            status: ProposalStatus::Generated,
            name_hint: None,
            species_hint: None,
            proposal_id: "prop-2".to_string(),
            session_id: None,
            caller: ProposalCaller::User,
            importance: Importance::OneShot,
            intent: "一个只出现一次的信使".to_string(),
            created_at: 0,
            source_turn_ids: Vec::new(),
            card: sample_body(),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        let json = serde_json::to_string(&proposal).expect("serializes");
        let back: CardProposal = serde_json::from_str(&json).expect("deserializes");
        assert_eq!(back.session_id, None);
        assert!(back.source_turn_ids.is_empty());
        assert_eq!(back.raw, None);
    }
}
