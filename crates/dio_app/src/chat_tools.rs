//! The chat LLM's tools (feat/llm-tools Phase 4).
//!
//! The chat LLM plays one character. Until now it could only answer from what
//! the composer put in its prompt; if it needed a fact the prompt did not
//! carry — who else is in the room, what someone's card says, what it
//! remembers — it guessed. These six tools are the "raise a hand" channel:
//! read tools answer questions about the world *as this character can perceive
//! it*, write tools express intent that other LLMs (state, memory) arbitrate.
//!
//! # Perspective is enforced here, not promised to the model
//!
//! `perceive_nearby` only lists characters the observer could see (same scene
//! → full public card; same zone → name only; farther → nothing).
//! `get_character_public` renders through `core_summary_with_health`, the same
//! visibility-depth projection the composer uses. `recall_memories` only ever
//! searches the *observer's own* scope. A model cannot ask its way out of its
//! character's skin.
//!
//! # Writes are proposals, never direct writes
//!
//! `mark_for_memory` drops a hint the write LLM weighs on its next pass; it
//! cannot insert a memory. `propose_state_change` enqueues a state-LLM job
//! with the proposal attached; the state LLM scans the transcript for evidence
//! before anything moves. The chat LLM is a witness proposing, not a judge
//! applying — the same two-layer filter that keeps a hallucination out of the
//! permanent store.

use dio_core::memory::ActiveMemoryHeadSource;
use dio_core::projection::core_summary_with_health;
use dio_core::session::binding::relation_depth_to_visibility_depth;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, SessionId, SessionKernel};
use dio_core::CharacterCard;
use dio_retrieval::lexical::{prepare_query, score_document};
use dio_store::SqliteCharacterMemoryRepository;

use crate::tool_call::{ParamKind, ParamSpec, ToolCall, ToolSpec};

/// How many memories `recall_memories` returns at most.
pub const RECALL_LIMIT: usize = 3;
/// The hard ceiling on the `limit` argument a model may pass.
pub const RECALL_LIMIT_MAX: usize = 5;

/// Everything a chat tool may touch. Borrowed for the duration of one
/// dispatch — tools are synchronous and side-effect-light by design.
pub struct ChatToolContext<'a> {
    /// The story this conversation belongs to.
    pub session: &'a SessionId,
    /// The character whose reply is being generated (the observer).
    pub self_id: &'a CharacterId,
    /// The full roster with current positions and health.
    pub roster: &'a [(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    /// Live session kernel: positions, health, bindings.
    pub kernel: &'a SessionKernel,
    /// The store memories are read from / marks are filed into.
    pub repo: &'a SqliteCharacterMemoryRepository,
    /// The background queue; `None` means no state lane is running (the
    /// single-character path), and `propose_state_change` must say so rather
    /// than pretend the proposal was filed.
    pub queue: Option<&'a mut dio_bg_queue::Queue>,
    /// The seq of the user turn this reply answers — marks anchor to it.
    pub current_seq: u64,
}

/// The six tools, as the prompt renders them.
pub fn chat_tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::no_params(
            "perceive_nearby",
            "观察周围：列出你能感知到的其他角色（同场景可见身份，同区域仅见身影）",
        ),
        ToolSpec::with_params(
            "get_character_public",
            "查看某个角色的公开信息（姓名、种族、身份；熟悉后可见更多）",
            vec![ParamSpec {
                name: "target_id",
                description: "角色 ID（如 char_00000101）".into(),
                required: true,
                kind: ParamKind::String,
            }],
        ),
        ToolSpec::with_params(
            "get_character_state",
            "查看某个角色的当前状态（健康状态任何人可见；位置只有同场景才具体）",
            vec![ParamSpec {
                name: "target_id",
                description: "角色 ID".into(),
                required: true,
                kind: ParamKind::String,
            }],
        ),
        ToolSpec::with_params(
            "recall_memories",
            "搜索你自己的记忆（角色经历过的往事）",
            vec![
                ParamSpec {
                    name: "query",
                    description: "关键词".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "limit",
                    description: "最多返回几条（1-5，默认 3）".into(),
                    required: false,
                    kind: ParamKind::Number,
                },
            ],
        ),
        ToolSpec::with_params(
            "mark_for_memory",
            "标记当前对话中值得记住的内容（是否真正入记忆由记忆系统判断）",
            vec![
                ParamSpec {
                    name: "text",
                    description: "要记住的原文片段".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "为什么值得记".into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
        ToolSpec::with_params(
            "propose_state_change",
            "提议修改某角色的健康状态（由世界系统核实对话证据后决定是否生效）",
            vec![
                ParamSpec {
                    name: "target_id",
                    description: "角色 ID".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "proposed_status",
                    description: "提议的状态：normal/injured/unconscious/dead/sleeping/absent"
                        .into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "reason",
                    description: "提议依据（对话中发生了什么）".into(),
                    required: true,
                    kind: ParamKind::String,
                },
            ],
        ),
    ]
}

/// Dispatch one tool call. Returns `(ok, result_text)`; errors are messages
/// the model can act on ("no such character: X"), never panics.
pub fn execute_chat_tool(ctx: &mut ChatToolContext<'_>, call: &ToolCall) -> (bool, String) {
    match call.name.as_str() {
        "perceive_nearby" => perceive_nearby(ctx),
        "get_character_public" => match call.arg_str("target_id") {
            Some(id) => get_character_public(ctx, id),
            None => (false, "缺少 target_id 参数".into()),
        },
        "get_character_state" => match call.arg_str("target_id") {
            Some(id) => get_character_state(ctx, id),
            None => (false, "缺少 target_id 参数".into()),
        },
        "recall_memories" => match call.arg_str("query") {
            Some(q) => recall_memories(ctx, q, call.arg_usize("limit")),
            None => (false, "缺少 query 参数".into()),
        },
        "mark_for_memory" => match (call.arg_str("text"), call.arg_str("reason")) {
            (Some(text), Some(reason)) => mark_for_memory(ctx, text, reason),
            _ => (false, "缺少 text 或 reason 参数".into()),
        },
        "propose_state_change" => match (
            call.arg_str("target_id"),
            call.arg_str("proposed_status"),
            call.arg_str("reason"),
        ) {
            (Some(t), Some(s), Some(r)) => propose_state_change(ctx, t, s, r),
            _ => (
                false,
                "缺少 target_id / proposed_status / reason 参数".into(),
            ),
        },
        other => (false, format!("未知工具：{other}")),
    }
}

/// Who is in the observer's scene / zone, as the observer could tell.
fn perceive_nearby(ctx: &ChatToolContext<'_>) -> (bool, String) {
    let self_pos = ctx.kernel.position(ctx.self_id).ok();
    let mut lines = Vec::new();
    for (id, card, pos, health) in ctx.roster {
        if id == ctx.self_id {
            continue;
        }
        let Some(sp) = self_pos.as_ref() else {
            break; // no observer position → nobody is perceived
        };
        if sp.shares_scene(pos) {
            // Same scene: the public card at depth 0 + health (D0) + position.
            lines.push(format!(
                "{}: {} | 位置 {}",
                id,
                core_summary_with_health(&card.core, 0, Some(health)),
                pos
            ));
        } else if sp.shares_zone(pos) {
            // Same zone, different scene: a figure, not an identity.
            lines.push(format!("{id}: 一个身影（在{}，看不清）", pos.scene));
        }
        // Different zone or unknown position: not perceived at all.
    }
    if lines.is_empty() {
        (true, "周围没有你能感知到的人。".into())
    } else {
        (true, lines.join("\n"))
    }
}

/// One character's public card, through the observer's relation depth.
fn get_character_public(ctx: &ChatToolContext<'_>, target: &str) -> (bool, String) {
    let Some((id, card, _, health)) = ctx.roster.iter().find(|(id, ..)| id.as_str() == target)
    else {
        return (false, format!("没有这个角色：{target}"));
    };
    // The observer's relation depth decides visibility — the same projection
    // the composer applies, so a tool cannot leak what the prompt withholds.
    let depth = ctx
        .kernel
        .binding(ctx.self_id)
        .map(|b| relation_depth_to_visibility_depth(b.relation_depth))
        .unwrap_or(0);
    (
        true,
        format!(
            "{}（状态：{health}）",
            core_summary_with_health(&card.core, depth, None)
        ),
    )
        .pipe(|r| {
            let _ = id;
            r
        })
}

/// One character's health (D0, always visible) and position (same scene only).
fn get_character_state(ctx: &ChatToolContext<'_>, target: &str) -> (bool, String) {
    let Some((_, _, pos, health)) = ctx.roster.iter().find(|(id, ..)| id.as_str() == target) else {
        return (false, format!("没有这个角色：{target}"));
    };
    let self_pos = ctx.kernel.position(ctx.self_id).ok();
    let position_line = match self_pos {
        Some(sp) if sp.shares_scene(pos) => format!("位置：{pos}"),
        Some(sp) if sp.shares_zone(pos) => format!("位置：{}（同区域，不同场景）", pos.zone),
        _ => "位置：未知（不在你的感知范围内）".to_string(),
    };
    (true, format!("状态：{health}\n{position_line}"))
}

/// Lexical search over the observer's own memories.
fn recall_memories(ctx: &ChatToolContext<'_>, query: &str, limit: Option<usize>) -> (bool, String) {
    let limit = limit.unwrap_or(RECALL_LIMIT).clamp(1, RECALL_LIMIT_MAX);
    let scope =
        dio_core::memory::CharacterMemoryScope::new(ctx.session.clone(), ctx.self_id.clone());
    let heads = match ctx.repo.active_memory_heads_for(&scope) {
        Ok(h) => h,
        Err(e) => return (false, format!("记忆读取失败：{e}")),
    };
    if heads.is_empty() {
        return (true, "你还没有任何记忆。".into());
    }
    let grams = match prepare_query(query) {
        Ok(g) => g,
        Err(_) => return (false, "查询词无法解析".into()),
    };
    let mut scored: Vec<(f64, String)> = heads
        .into_iter()
        .filter_map(|head| {
            // Ok(None) = no overlap; Err = unmatchable query. Both mean "not
            // this memory" for our purposes. Score = containment ratio.
            let evidence = score_document(&grams, &head.content.body).ok()??;
            let score = evidence.inter as f64 / evidence.q_total.max(1) as f64;
            Some((score, head.content.body))
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    if scored.is_empty() {
        return (true, "没有相关记忆。".into());
    }
    let lines: Vec<String> = scored
        .into_iter()
        .take(limit)
        .map(|(_, body)| format!("- {body}"))
        .collect();
    (true, lines.join("\n"))
}

/// Drop a hint for the write LLM. Never writes a memory directly.
fn mark_for_memory(ctx: &ChatToolContext<'_>, text: &str, reason: &str) -> (bool, String) {
    match ctx
        .repo
        .save_marked_memory(ctx.session, ctx.self_id, text, reason, ctx.current_seq)
    {
        Ok(()) => (true, "已标记（记忆系统会在下次回想时评估）".into()),
        Err(e) => (false, format!("标记失败：{e}")),
    }
}

/// Enqueue a state-LLM job carrying the proposal. The state LLM, not the
/// chat LLM, decides whether the evidence supports the change.
fn propose_state_change(
    ctx: &mut ChatToolContext<'_>,
    target: &str,
    status: &str,
    reason: &str,
) -> (bool, String) {
    // ⭐ BUG-12 lesson: strict enum, no silent mapping. An invalid status is
    // rejected with the legal values spelled out so the model can fix itself.
    let status = match status.trim().to_lowercase().as_str() {
        "normal" => "Normal",
        "injured" => "Injured",
        "unconscious" => "Unconscious",
        "dead" => "Dead",
        "sleeping" => "Sleeping",
        "absent" => "Absent",
        other => {
            return (
                false,
                format!(
                    "无效状态 '{other}'，合法值：normal/injured/unconscious/dead/sleeping/absent"
                ),
            )
        }
    };
    if !ctx.roster.iter().any(|(id, ..)| id.as_str() == target) {
        return (false, format!("没有这个角色：{target}"));
    }
    let Some(queue) = ctx.queue.as_mut() else {
        return (false, "当前没有世界系统在运行，无法提交提议".into());
    };
    let state_characters: Vec<_> = ctx
        .roster
        .iter()
        .map(|(id, card, pos, health)| {
            let pos_str = format!("{}:{}:{}", pos.realm, pos.zone, pos.scene);
            (id.clone(), card.clone(), *health, pos_str)
        })
        .collect();
    let payload = serde_json::json!({
        "session_id": ctx.session.as_str(),
        "characters": state_characters,
        "proposal": {
            "target": target,
            "status": status,
            "reason": reason,
        },
    });
    // max_retries = None: no dead letter — same rule as the keyword path.
    match queue.submit(dio_bg_queue::JobKind::StateLlm, payload, None) {
        Ok(_) => (true, "提议已提交，世界系统正在核实".into()),
        Err(e) => (false, format!("提交失败：{e}")),
    }
}

/// Small internal helper so the `get_character_public` body can stay linear.
trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::LifecycleMode;
    use dio_core::transcript::InMemoryTranscript;
    use serde_json::json;

    fn card(name: &str) -> CharacterCard {
        serde_json::from_value(serde_json::json!({
            "schema_version": "v0",
            "character_id": "char_00000101",
            "core": {
                "name": name,
                "species": "人类",
                "core_identity": "游方画师",
                "core_personality": ["沉静"],
                "core_principles": ["不伤人"],
                "role_anchors": ["画师"]
            }
        }))
        .unwrap()
    }

    type Setup = (
        SqliteCharacterMemoryRepository,
        SessionKernel,
        Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
    );

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        // The tempdir must outlive the repo's pool; leak it for the test.
        std::mem::forget(dir);

        let mut ids = dio_core::session::SequentialIds::new();
        let mut kernel = SessionKernel::new("s1", &mut ids);
        kernel.start().unwrap();

        let painter = CharacterId::new("char_00000101");
        let healer = CharacterId::new("char_00000102");
        let same_scene = CharacterPosition::new("长安", "酒馆", "大厅");
        let other_scene = CharacterPosition::new("长安", "酒馆", "后院");

        for (id, pos) in [
            (painter.clone(), same_scene.clone()),
            (healer.clone(), other_scene.clone()),
        ] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, pos)
                .unwrap();
        }

        let roster = vec![
            (
                painter.clone(),
                card("画师"),
                same_scene,
                HealthStatus::Normal,
            ),
            (
                healer.clone(),
                card("药师"),
                other_scene,
                HealthStatus::Injured,
            ),
        ];
        (repo, kernel, roster)
    }

    fn ctx<'a>(
        repo: &'a SqliteCharacterMemoryRepository,
        kernel: &'a SessionKernel,
        roster: &'a [(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
        session: &'a SessionId,
        self_id: &'a CharacterId,
    ) -> ChatToolContext<'a> {
        ChatToolContext {
            session,
            self_id,
            roster,
            kernel,
            repo,
            queue: None,
            current_seq: 7,
        }
    }

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            args: args.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn perceive_nearby_shows_same_scene_and_hides_far() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // The healer is in the same zone but a different scene: a figure only.
        let (ok, text) = execute_chat_tool(&mut c, &call("perceive_nearby", json!({})));
        assert!(ok);
        assert!(
            text.contains("身影"),
            "same-zone different-scene shows a figure: {text}"
        );
        assert!(!text.contains("药师"), "no identity across scenes: {text}");
    }

    #[test]
    fn get_character_public_rejects_unknown_id() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("get_character_public", json!({"target_id": "char_999"})),
        );
        assert!(!ok);
        assert!(text.contains("没有这个角色"));
    }

    #[test]
    fn get_character_public_shows_depth_zero_for_strangers() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "get_character_public",
                json!({"target_id": "char_00000102"}),
            ),
        );
        assert!(ok);
        assert!(text.contains("药师"));
        assert!(text.contains("Name"));
        // A stranger sees no personality/principles (depth 0).
        assert!(
            !text.contains("Personality"),
            "depth 0 hides personality: {text}"
        );
    }

    #[test]
    fn get_character_state_health_always_visible() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        // Different scene, but health is D0 — always visible.
        let (ok, text) = execute_chat_tool(
            &mut c,
            &call("get_character_state", json!({"target_id": "char_00000102"})),
        );
        assert!(ok);
        assert!(text.contains("受伤"), "health is D0: {text}");
        assert!(
            text.contains("同区域"),
            "position is coarse, across scenes: {text}"
        );
    }

    #[test]
    fn recall_memories_reports_empty_for_a_fresh_character() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) =
            execute_chat_tool(&mut c, &call("recall_memories", json!({"query": "刀"})));
        assert!(ok);
        assert!(text.contains("还没有任何记忆"));
    }

    #[test]
    fn mark_for_memory_lands_in_the_table() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "mark_for_memory",
                json!({"text": "刀是遗物", "reason": "亲口说的"}),
            ),
        );
        assert!(ok, "{text}");
        let pending = repo.pending_marks_for(&session, &painter, 8).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].body, "刀是遗物");
        assert_eq!(pending[0].turn_seq, 7, "anchored to the current turn");
    }

    #[test]
    fn propose_state_change_rejects_bad_status_strictly() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "propose_state_change",
                json!({"target_id": "char_00000102", "proposed_status": "Healed", "reason": "x"}),
            ),
        );
        assert!(
            !ok,
            "BUG-12 rule: unknown status must be rejected, got {text}"
        );
        assert!(text.contains("合法值"));
    }

    #[test]
    fn propose_state_change_says_so_without_a_queue() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(
            &mut c,
            &call(
                "propose_state_change",
                json!({"target_id": "char_00000102", "proposed_status": "injured", "reason": "被刺"}),
            ),
        );
        assert!(!ok);
        assert!(text.contains("没有世界系统"), "{text}");
    }

    #[test]
    fn unknown_tool_is_reported_not_panicked() {
        let (repo, kernel, roster) = setup();
        let session = SessionId::new("s1");
        let painter = CharacterId::new("char_00000101");
        let mut c = ctx(&repo, &kernel, &roster, &session, &painter);

        let (ok, text) = execute_chat_tool(&mut c, &call("explode", json!({})));
        assert!(!ok);
        assert!(text.contains("未知工具"));
    }

    #[test]
    fn specs_render_all_six_tools() {
        let specs = chat_tool_specs();
        assert_eq!(specs.len(), 6);
        for name in [
            "perceive_nearby",
            "get_character_public",
            "get_character_state",
            "recall_memories",
            "mark_for_memory",
            "propose_state_change",
        ] {
            assert!(specs.iter().any(|s| s.name == name), "missing spec {name}");
        }
    }

    // Silence unused warnings for fixtures the kernel requires.
    #[allow(dead_code)]
    fn _transcript_type_check(t: &InMemoryTranscript) -> usize {
        use dio_core::transcript::TranscriptStore;
        t.recent_turns(&SessionId::new("s1"), 1)
            .map(|v| v.len())
            .unwrap_or(0)
    }
}
