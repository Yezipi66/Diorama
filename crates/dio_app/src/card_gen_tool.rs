//! Stage 1d: the chat LLM's card-generation tool.
//!
//! A character may ask for somebody new. What it leaves behind is a **draft** ——
//! an intention recorded in `.pending/`, not a generated card. Generation costs
//! money and is irreversible, so it waits for the user to open the draft and ask
//! for it; the tool itself never touches a model.
//!
//! 这一条是从「角色一提就入队生成」改过来的：那样钱在用户批准之前就花了，
//! 而界面上用户看到的还是「待审批」。现在角色能做的只有登记，批准由点「生成」
//! 那个动作表达。

use dio_core::card_gen::Importance;

use crate::chat_tools::ChatToolContext;
use crate::tool_call::{ParamKind, ParamSpec, ToolCall, ToolSpec};

/// The tool name the chat model spells.
pub const TOOL_NAME: &str = "request_card_generation";

/// The spec as the prompt and the wire both carry it.
pub fn spec() -> ToolSpec {
    ToolSpec::with_params(
        TOOL_NAME,
        "请求生成一张新角色卡；只登记为草稿，用户批准后才会真正生成，不阻塞对话",
        vec![
            ParamSpec {
                name: "intent",
                description: "一句设想：你想让什么样的人来到这个故事".into(),
                required: true,
                kind: ParamKind::String,
            },
            ParamSpec {
                name: "importance",
                description: "重要程度：one_shot/minor/major/protagonist".into(),
                required: true,
                kind: ParamKind::String,
            },
        ],
    )
}

/// Stage a **draft** on the director's behalf. Shared by the chat tool and the
/// director, and deliberately the same door for both.
///
/// # Why this is not a submit
///
/// The director used to hand the ask straight to the queue, which meant the
/// card was generated — and paid for — before the user had seen a proposal.
/// That is the one thing the two-phase rule forbids, and it was the third
/// entry point that could spend money without approval (the other two are the
/// character tool and the manager's generate button, both of which already
/// stop at a draft).
///
/// So the director registers an intention exactly as a character does. It does
/// **not** check whether a card model is configured: staging a draft needs no
/// model, and a refusal here would tell the user about a setting at the moment
/// it matters least. The bill is rung when the user opens the draft and asks
/// for it.
///
/// Returns the proposal id, because the caller has to be able to say which
/// draft it just registered.
pub fn stage(
    cards_dir: &str,
    session: &dio_core::session::SessionId,
    intent: String,
    importance: Importance,
    caller: crate::card_gen::ProposalCaller,
    position: Option<&dio_core::session::position::CharacterPosition>,
) -> Result<String, String> {
    stage_with_hints(
        cards_dir, session, intent, importance, caller, position, None, None,
    )
}

/// 同 [`stage`]，带名字与种族提示（选角层给的）。
#[allow(clippy::too_many_arguments)]
pub fn stage_with_hints(
    cards_dir: &str,
    session: &dio_core::session::SessionId,
    intent: String,
    importance: Importance,
    caller: crate::card_gen::ProposalCaller,
    position: Option<&dio_core::session::position::CharacterPosition>,
    name_hint: Option<String>,
    species_hint: Option<String>,
) -> Result<String, String> {
    let pending = crate::card_pending::PendingStore::new(cards_dir);
    let request = crate::card_gen_handler::CardGenRequest {
        intent,
        importance,
        caller,
        session_id: Some(session.clone()),
        source_turn_ids: Vec::new(),
        created_at: chrono::Utc::now().timestamp_millis(),
        name_hint,
        species_hint,
        position: position.cloned(),
    };
    crate::card_gen::stage_draft(&pending, &request)
        .map(|p| p.proposal_id)
        .map_err(|why| format!("登记草稿失败：{why}"))
}

/// Handle one call: validate, then stage a draft.
///
/// No model work happens here, and no build gate either: staging a draft needs
/// neither a model nor a queue, so a build without `llm-http` can register the
/// same intention. The turn does **not** continue: the chat loop sees the new
/// proposal and stops the round half-open until the user saves or rejects it.
pub fn execute(ctx: &mut ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
    //  一个用户回合只有一次。广告也会把它收起来，但工具不依赖模型守规矩。
    if !*ctx.card_request_available {
        return (false, "本回合已经提过一张角色卡提案，不能再提。".into());
    }
    let Some(intent) = call
        .arg_str("intent")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (false, "缺少 intent 参数".into());
    };
    let Some(raw) = call.arg_str("importance") else {
        return (false, "缺少 importance 参数".into());
    };
    let importance =
        match serde_json::from_value::<Importance>(serde_json::Value::String(raw.to_owned())) {
            Ok(importance) => importance,
            Err(_) => {
                return (
                    false,
                    "importance 可选 one_shot/minor/major/protagonist".into(),
                )
            }
        };
    let intent = intent.to_owned();
    //  新角色出现在提案者所在的地方 —— 这是结构上的事实，不让模型在参数里另说
    //  一个地点。提案者自己没有位置时就是 `None`：空位置不等于一个地点。
    let position = ctx
        .roster
        .iter()
        .find(|(id, _, _, _)| id == ctx.self_id)
        .map(|(_, _, position, _)| position.clone());

    //  只登记草稿，不调模型、不花钱。
    //
    //  这里**不检查车卡 role 是否配置**：登记一张草稿不需要模型。没配模型时角色
    //  仍可以提请求，用户在编辑界面点了「生成」才会失败 —— 那时报错离原因最近，
    //  而且用户可能只是先攒着草稿。
    match stage(
        ctx.cards_dir,
        ctx.session,
        intent,
        importance,
        crate::card_gen::ProposalCaller::Chat,
        position.as_ref(),
    ) {
        Ok(_) => (
            true,
            "已登记一张新角色草稿，对话已暂停，等用户保存或拒绝提案。".into(),
        ),
        Err(why) => (false, why),
    }
}

#[cfg(test)]
mod tests {
    use dio_core::session::{CharacterId, SessionId, SessionKernel};

    use super::*;
    use crate::config::Settings;
    use crate::tool_call::ToolCall;

    /// A live kernel and repo, leaked so the returned values borrow them.
    fn fixture() -> (
        dio_store::SqliteCharacterMemoryRepository,
        SessionKernel,
        SessionId,
        CharacterId,
        Settings,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dio_store::SqliteCharacterMemoryRepository::open(dir.path().join("m.db"))
            .expect("repo opens");
        std::mem::forget(dir);
        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().expect("kernel starts");
        (
            repo,
            kernel,
            SessionId::new("s1"),
            CharacterId::new("char_00000101"),
            Settings::default(),
        )
    }

    /// A context over the fixture with no queue and no cards dir, for the
    /// refusal paths that are decided before either is touched.
    fn ctx<'a>(
        repo: &'a dio_store::SqliteCharacterMemoryRepository,
        kernel: &'a SessionKernel,
        session: &'a SessionId,
        self_id: &'a CharacterId,
        settings: &'a Settings,
    ) -> ChatToolContext<'a> {
        ChatToolContext {
            session,
            self_id,
            roster: &[],
            kernel,
            repo,
            current_seq: 7,
            queue: None,
            cards_dir: "",
            settings,
            card_request_available: &true,
            player: None,
        }
    }

    fn call(args: serde_json::Value) -> ToolCall {
        ToolCall {
            name: TOOL_NAME.into(),
            args: args.as_object().expect("object").clone(),
        }
    }

    #[test]
    fn the_spec_names_the_tool_and_its_two_required_parameters() {
        let spec = spec();
        assert_eq!(spec.name, TOOL_NAME);
        assert_eq!(spec.name, "request_card_generation");
        let names: Vec<&str> = spec.params.iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["intent", "importance"]);
        assert!(spec.params.iter().all(|p| p.required));
    }

    /// The switch removes the tool from both surfaces, or neither.
    #[test]
    fn the_switch_gates_both_the_text_specs_and_the_wire_definitions() {
        assert!(crate::chat_tools::chat_tool_specs_gated(0, 0, true)
            .iter()
            .any(|s| s.name == TOOL_NAME));
        assert!(!crate::chat_tools::chat_tool_specs_gated(0, 0, false)
            .iter()
            .any(|s| s.name == TOOL_NAME));
        assert!(crate::chat_tools::chat_tool_definitions_gated(true)
            .iter()
            .any(|d| d.name == TOOL_NAME));
        assert!(!crate::chat_tools::chat_tool_definitions_gated(false)
            .iter()
            .any(|d| d.name == TOOL_NAME));
    }

    /// A bad tier is refused with the legal values, before any generation.
    #[test]
    fn a_bad_importance_is_refused_with_the_legal_values() {
        let (repo, kernel, session, self_id, settings) = fixture();
        let mut c = ctx(&repo, &kernel, &session, &self_id, &settings);
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "legendary"})),
        );
        assert!(!ok);
        assert!(text.contains("one_shot"), "{text}");
        assert!(text.contains("protagonist"), "{text}");
    }

    /// A blank intent is refused, not sent to the model as an empty ask.
    #[test]
    fn a_blank_intent_is_refused() {
        let (repo, kernel, session, self_id, settings) = fixture();
        let mut c = ctx(&repo, &kernel, &session, &self_id, &settings);
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "   ", "importance": "minor"})),
        );
        assert!(!ok);
        assert!(text.contains("intent"), "{text}");
    }

    /// 没有后台队列也能登记：草稿只是几行 JSON，不需要队列。
    ///
    /// 旧行为是「没有队列就拒绝」——那是「入队生成」时代的规则，现在角色只登记，
    /// 队列在批准那一步才用得上。
    ///
    /// 这条**不设构建门**：登记不需要模型，所以没有 `llm-http` 的构建也一样能登记。
    /// 旧版本在这里断言「说一句 llm-http」，那条门已经跟着「入队」一起删了。
    #[test]
    fn a_draft_needs_no_queue() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, kernel, session, self_id, settings) = fixture();
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();
        let mut c = ChatToolContext {
            session: &session,
            self_id: &self_id,
            roster: &[],
            kernel: &kernel,
            repo: &repo,
            current_seq: 7,
            queue: None,
            cards_dir: &cards_dir,
            settings: &settings,
            card_request_available: &true,
            player: None,
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(ok, "{text}");
    }

    /// 登记的结果是**草稿**：`.pending/` 里有 `meta.json`，没有 `card.json`。
    ///
    /// 这一条是两阶段的地基：`card.json` 的缺席就是「还没花钱」这个事实。旧的
    /// 断言看的是「队列里有没有 job」——那个动作已经不在这里了。
    #[test]
    fn a_request_lands_as_a_draft_without_a_card_body() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, kernel, session, self_id, settings) = fixture();
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();
        let mut c = ChatToolContext {
            session: &session,
            self_id: &self_id,
            roster: &[],
            kernel: &kernel,
            repo: &repo,
            current_seq: 7,
            queue: None,
            cards_dir: &cards_dir,
            settings: &settings,
            card_request_available: &true,
            player: None,
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(ok, "{text}");
        assert!(text.contains("草稿"), "{text}");

        let store = crate::card_pending::PendingStore::new(&cards_dir);
        let listed = store.list().expect("list").len();
        assert_eq!(listed, 1, "登记了一张");
        let proposal = &store.list().expect("list")[0];
        assert_eq!(
            proposal.status,
            crate::card_gen::ProposalStatus::Draft,
            "角色提出的只能是草稿"
        );
        assert_eq!(proposal.intent, "一个信使");
        assert_eq!(proposal.caller, crate::card_gen::ProposalCaller::Chat);
        assert!(
            !cards
                .join(".pending")
                .join(&proposal.proposal_id)
                .join("card.json")
                .exists(),
            "还没有生成，就不该有卡体"
        );
    }

    /// 提案带位置：新角色出现在提案者所在的地方，不是模型另说的一个地点。
    #[test]
    fn the_draft_records_where_the_proposer_stands() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, kernel, session, self_id, settings) = fixture();
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();
        let card: dio_core::character_card::CharacterCard =
            serde_json::from_value(serde_json::json!({
                "schema_version": dio_core::character_card::CARD_SCHEMA_VERSION,
                "core": {
                    "name": "苏晚",
                    "species": "人类",
                    "core_identity": "渡口等人的人"
                }
            }))
            .expect("card");
        let roster = vec![(
            self_id.clone(),
            card,
            dio_core::session::position::CharacterPosition::new("冥界", "渡口", "石阶"),
            dio_core::session::position::HealthStatus::Normal,
        )];
        let mut c = ChatToolContext {
            session: &session,
            self_id: &self_id,
            roster: &roster,
            kernel: &kernel,
            repo: &repo,
            current_seq: 7,
            queue: None,
            cards_dir: &cards_dir,
            settings: &settings,
            card_request_available: &true,
            player: None,
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(ok, "{text}");

        let proposal = &crate::card_pending::PendingStore::new(&cards_dir)
            .list()
            .expect("list")[0];
        assert_eq!(
            proposal.position.as_ref().map(|p| p.scene_path()),
            Some("冥界/渡口/石阶".to_owned()),
            "提案要记住它在哪"
        );
    }

    /// 一个用户回合只有一次：本回合已经提过，工具即使被调用也拒绝。
    #[test]
    fn a_second_request_in_the_same_turn_is_refused() {
        let (repo, kernel, session, self_id, settings) = fixture();
        let mut c = ChatToolContext {
            session: &session,
            self_id: &self_id,
            roster: &[],
            kernel: &kernel,
            repo: &repo,
            current_seq: 7,
            queue: None,
            cards_dir: "",
            settings: &settings,
            card_request_available: &false,
            player: None,
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(!ok);
        assert!(text.contains("本回合"), "{text}");
    }

    /// 没配车卡模型也能登记草稿：登记不花模型的钱。
    ///
    /// 旧行为是「未配置就拒绝」。现在角色的请求可以先攒着，用户点开草稿点了
    /// 「生成」时才需要模型 —— 那时报错离原因最近。
    #[test]
    fn an_unconfigured_card_role_still_accepts_a_draft() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, kernel, session, self_id, mut settings) = fixture();
        settings.card_endpoint = None;
        settings.card_model = None;
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();
        let mut c = ChatToolContext {
            session: &session,
            self_id: &self_id,
            roster: &[],
            kernel: &kernel,
            repo: &repo,
            current_seq: 7,
            queue: None,
            cards_dir: &cards_dir,
            settings: &settings,
            card_request_available: &true,
            player: None,
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(ok, "{text}");
    }
}
