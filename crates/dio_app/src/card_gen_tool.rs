//! Stage 1d: the chat LLM's card-generation tool.
//!
//! A character may ask for somebody new. The request is submitted to the
//! `card_gen` lane of the SQLite job queue and the turn continues immediately:
//! generation is never part of the narrative path, and the proposal lands in
//! the approval panel when it is ready. The tool itself does no model work —
//! it validates the ask, checks the role is configured, and enqueues.

use dio_core::card_gen::Importance;

use crate::chat_tools::ChatToolContext;
use crate::tool_call::{ParamKind, ParamSpec, ToolCall, ToolSpec};

/// The tool name the chat model spells.
pub const TOOL_NAME: &str = "request_card_generation";

/// The spec as the prompt and the wire both carry it.
pub fn spec() -> ToolSpec {
    ToolSpec::with_params(
        TOOL_NAME,
        "请求生成一张新角色卡；提交后台生成，完成后在「车卡提案」面板等待用户审批，不阻塞对话",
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

    #[cfg(feature = "llm-http")]
    {
        // Same order as before the split: an unconfigured role reports itself
        // ahead of a missing queue, so the model hears the real blocker.
        if ctx.settings.card_endpoint.is_none() || ctx.settings.card_model.is_none() {
            return (
                false,
                "车卡生成未配置：请先在设置里填好车卡模型的 endpoint 与 model".into(),
            );
        }
        let Some(queue) = ctx.queue.as_deref_mut() else {
            // A refusal, not a silent success — the same rule the role-world
            // tool follows. Reporting a queue ticket that does not exist would
            // leave the character waiting on nothing.
            return (false, "车卡生成暂不可提交（后台队列不可用）".into());
        };
        match submit(
            ctx.settings,
            ctx.cards_dir,
            ctx.session,
            queue,
            intent,
            importance,
            vec![ctx.current_seq.to_string()],
        ) {
            Ok(()) => (
                true,
                "已提交车卡请求，生成完成后会在「车卡提案」里等你审批。你可以继续对话。".into(),
            ),
            Err(why) => (false, why),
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

    /// An unconfigured card role is refused before the queue is touched, so a
    /// character is never told a request is queued when the lane could only fail.
    #[cfg(feature = "llm-http")]
    #[test]
    fn an_unconfigured_card_role_refuses_before_the_queue() {
        let (repo, kernel, session, self_id, settings) = fixture();
        let mut c = ctx(&repo, &kernel, &session, &self_id, &settings);
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(!ok);
        assert!(text.contains("未配置"), "{text}");
    }

    /// A configured request with no queue refuses in-character, exactly like
    /// the role-world submit tool, rather than reporting a ticket that does not
    /// exist.
    #[cfg(feature = "llm-http")]
    #[test]
    fn a_configured_request_without_a_queue_refuses() {
        let (repo, kernel, session, self_id, mut settings) = fixture();
        settings.card_endpoint = Some("http://127.0.0.1:1/v1".into());
        settings.card_model = Some("card-model".into());
        let mut c = ctx(&repo, &kernel, &session, &self_id, &settings);
        let (ok, text) = execute(
            &mut c,
            &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
        );
        assert!(!ok);
        assert!(text.contains("后台队列"), "{text}");
    }

    /// A configured request is submitted as a `card_gen` job whose payload
    /// carries everything the lane needs — the tool does no model work itself.
    #[cfg(feature = "llm-http")]
    #[test]
    fn a_configured_request_is_submitted_with_a_well_formed_payload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, kernel, session, self_id, mut settings) = fixture();
        settings.card_endpoint = Some("http://127.0.0.1:1/v1".into());
        settings.card_model = Some("card-model".into());
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let cards_dir = cards.to_str().expect("utf8").to_owned();

        let mut queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
            db_path: dir.path().join("q.db"),
            ..Default::default()
        })
        .expect("queue opens");
        let (ok, text) = {
            let mut c = ChatToolContext {
                session: &session,
                self_id: &self_id,
                roster: &[],
                kernel: &kernel,
                repo: &repo,
                current_seq: 7,
                queue: Some(&mut queue),
                cards_dir: &cards_dir,
                settings: &settings,
            };
            execute(
                &mut c,
                &call(serde_json::json!({"intent": "一个信使", "importance": "minor"})),
            )
        };
        assert!(ok, "{text}");
        assert!(text.contains("车卡提案"), "{text}");

        let job = queue
            .fetch_next_of(dio_bg_queue::JobKind::CardGen, false)
            .expect("fetch")
            .expect("the job is queued");
        assert_eq!(job.kind, dio_bg_queue::JobKind::CardGen);
        assert_eq!(job.payload["intent"], "一个信使");
        assert_eq!(job.payload["importance"], "minor");
        assert_eq!(job.payload["session_id"], "s1");
        assert_eq!(job.payload["cards_dir"], cards_dir);
        // The chat tool names the turn it answers (current_seq = 7 here); the
        // director passes none.
        assert_eq!(job.payload["source_turn_ids"], serde_json::json!(["7"]));
    }
}
