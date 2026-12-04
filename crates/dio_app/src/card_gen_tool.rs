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

/// Enqueue a card-generation job. Shared by the chat tool and the director.
///
/// Callers validate the ask first; this refuses only what the lane cannot
/// honour (no configured card role) and hands the job to the queue. The caller
/// supplies the source turn ids — the chat tool names the turn it answers; the
/// director has none.
pub fn submit(
    settings: &crate::config::Settings,
    cards_dir: &str,
    session: &dio_core::session::SessionId,
    queue: &mut dio_bg_queue::Queue,
    intent: String,
    importance: Importance,
    source_turn_ids: Vec<String>,
) -> Result<(), String> {
    #[cfg(feature = "llm-http")]
    {
        // Refuse before the queue is touched: a job submitted with no card role
        // configured can only ever fail on the lane, and a character told it is
        // queued would wait for a proposal that will never be staged.
        if settings.card_endpoint.is_none() || settings.card_model.is_none() {
            return Err("车卡生成未配置：请先在设置里填好车卡模型的 endpoint 与 model".into());
        }
        let payload = serde_json::json!({
            "intent": intent,
            "importance": importance,
            "session_id": session.as_str(),
            "source_turn_ids": source_turn_ids,
            "cards_dir": cards_dir,
        });
        queue
            .submit(dio_bg_queue::JobKind::CardGen, payload, None)
            .map(|_| ())
            .map_err(|why| format!("车卡请求没能提交：{why}"))
    }
    #[cfg(not(feature = "llm-http"))]
    {
        let _ = (
            settings,
            cards_dir,
            session,
            queue,
            intent,
            importance,
            source_turn_ids,
        );
        Err("车卡生成需要 llm-http 构建".into())
    }
}

/// Handle one call: validate, then submit to the card lane (llm-http only).
///
/// No model work happens here. The job carries the ask, the tier, the session
/// and the cards dir; the turn continues — a character that has to wait for a
/// model loop to finish its sentence is a reply held hostage by a background task.
pub fn execute(ctx: &mut ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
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

    //  只登记草稿，不调模型、不花钱。
    //
    //  这里**不检查车卡 role 是否配置**：登记一张草稿不需要模型。没配模型时角色
    //  仍可以提请求，用户在编辑界面点了「生成」才会失败 —— 那时报错离原因最近，
    //  而且用户可能只是先攒着草稿。
    #[cfg(feature = "llm-http")]
    {
        let pending = crate::card_pending::PendingStore::new(ctx.cards_dir);
        let request = crate::card_gen_handler::CardGenRequest {
            intent,
            importance,
            caller: crate::card_gen::ProposalCaller::Chat,
            session_id: Some(ctx.session.clone()),
            source_turn_ids: Vec::new(),
            created_at: chrono::Utc::now().timestamp_millis(),
            name_hint: None,
            species_hint: None,
        };
        match crate::card_gen::stage_draft(&pending, &request) {
            Ok(_) => (
                true,
                "已登记一张新角色草稿，等用户在「车卡提案」里查看并决定是否生成。你可以继续对话。"
                    .into(),
            ),
            Err(why) => (false, format!("登记草稿失败：{why}")),
        }
    }
    #[cfg(not(feature = "llm-http"))]
    {
        let _ = (ctx, intent, importance);
        (false, "车卡生成需要 llm-http 构建".into())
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

    /// Without `llm-http` the tool says so instead of pretending to have queued.
    #[cfg(not(feature = "llm-http"))]
    #[test]
    fn offline_the_tool_refuses_gracefully() {
        let (repo, kernel, session, self_id, settings) = fixture();
        let mut c = ctx(&repo, &kernel, &session, &self_id, &settings);
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(!ok);
        assert!(text.contains("llm-http"), "{text}");
    }

    /// 没有后台队列也能登记：草稿只是几行 JSON，不需要队列。
    ///
    /// 旧行为是「没有队列就拒绝」——那是「入队生成」时代的规则，现在角色只登记，
    /// 队列在批准那一步才用得上。
    #[cfg(feature = "llm-http")]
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
    #[cfg(feature = "llm-http")]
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

    /// 没配车卡模型也能登记草稿：登记不花模型的钱。
    ///
    /// 旧行为是「未配置就拒绝」。现在角色的请求可以先攒着，用户点开草稿点了
    /// 「生成」时才需要模型 —— 那时报错离原因最近。
    #[cfg(feature = "llm-http")]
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
        };
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(ok, "{text}");
    }
}
