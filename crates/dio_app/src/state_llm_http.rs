//! HTTP-backed state LLM using the same ChatModel trait.
//!
//! The state LLM decides when character/world state should evolve:
//! health transitions, position shifts, card mutations, scene transitions.

use dio_core::character_card::CharacterCard;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;
use dio_llm::{ChatModel, ChatRequest};

use crate::state_llm::{StateChange, StateError, StateLlm};

/// HTTP-backed state LLM.
pub struct HttpStateLlm<M: ChatModel> {
    model: M,
}

impl<M: ChatModel> HttpStateLlm<M> {
    /// Create a new HttpStateLlm from a ChatModel backend.
    pub fn new(model: M) -> Self {
        Self { model }
    }
}

/// Build the state evaluation prompt (no proposal).
///
/// Kept for tests and as the no-proposal shape of
/// [`build_state_prompt_with`]; production goes through the `_with` variant.
#[cfg_attr(not(test), allow(dead_code))]
fn build_state_prompt(
    characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
    recent_turns: &[String],
) -> (String, String) {
    build_state_prompt_with_proposal(characters, recent_turns, None)
}

/// Build the state evaluation prompt as a (system, user) pair, optionally
/// carrying a chat-LLM proposal (feat/llm-tools Phase 6). The proposal is
/// framed as a claim to VERIFY, not an order to execute — the same
/// "非必要不变更" rule applies to it.
///
/// BUG-A fix (feat/llm-tools): the whole prompt used to travel as one
/// system message, which strict OpenAI-compatible providers reject
/// (sensenova: HTTP 400). Split the way the write backend already splits:
/// role + roster + tool protocol + output contract = system; conversation +
/// proposal + the ask = user.
fn build_state_prompt_with_proposal(
    characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
    recent_turns: &[String],
    proposal: Option<&crate::state_llm::StateProposal>,
) -> (String, String) {
    let mut system = String::new();

    // Role — character settings, explicit decision authority
    system.push_str(
        "You are the state manager of an RPG world. Your job is to evaluate the \
         conversation and decide if any character or world state MUST change right now.\n\n",
    );

    // Context — this is the objective world layer of the role-playing game
    // Your decision is the final authority: changing state wrongly costs more than not changing it (a wrong recall is far worse than no recall)
    system.push_str(
        "## Context\n\
         - This is an RP session. State changes are HIGH-STAKES: killing a healthy \
         character by mistake is worse than doing nothing.\n\
         - You have GOD'S-EYE VIEW: you see objective world facts, never character memories.\n\
         - The `health` options form a spectrum: Normal → Injured → Unconscious → Dead. \
         Sleeping is a special state.\n\
         - Action semantics: Injured characters CAN still speak and act (the injury \
         shows in their behaviour); Unconscious and Sleeping characters CANNOT speak \
         or act; Dead is final. Never pick or describe an unactionable character as \
         acting.\n\n",
    );

    // Character roster — decision basis
    system.push_str("## Characters\n");
    for (id, card, health, position) in characters {
        system.push_str(&format!(
            "- {} ({}): health={}, position={}\n",
            card.core.name,
            id.as_str(),
            health,
            position,
        ));
        // Decision B (2026-10-05): State LLM keeps GOD'S-EYE VIEW,
        // but only gives "the fields that should be there".
        //
        // scope.rs:247-263's read_policy() marks personality / core_identity /
        // principles / relationships / emotional_state all as SelfOnly
        // — Chat LLM is forbidden to read, State LLM should not read either. What it knows is the objective world
        // facts (who is where, who is healthy), not the character's interior.
        //
        // This is consistent with the above "you see objective world facts, never character memories"
        // claim — previously the claim contradicted the actual input.
    }

    // Tools — optional auxiliary tools (placed last)
    system.push_str(&format!(
        "\n{}\n",
        crate::tool_call::render_tools_section(&state_tool_specs())
    ));

    // Response Guidelines — decision rules (the most important part)
    system.push_str(
        "\n## Response Guidelines\n\
         - CONSERVATIVE: If in doubt, do nothing. Direct evidence required.\n\
         - A character attacking is NOT the same as a character being injured.\n\
         - Hearsay, rumors, and character opinions are NOT evidence.\n\
         - 'Fell down' does NOT automatically mean 'Injured' — they might get up.\n\
         - Only change state when the conversation PROVIDES CLEAR, DIRECT evidence.\n\
         - If two characters are fighting and both are unharmed, health stays Normal.\n\n",
    );

    // Output Contract — output format (strict enumeration, no free text allowed)
    system.push_str(
        "## Decision required\n\
         Reply with EXACTLY ONE JSON object:\n\n\
         To change a character's health (choose ONE from the dropdown):\n\
         {\"type\": \"set_health\", \"character\": \"char_xxxx\", \"health\": \"<ONE OF: Normal | Injured | Unconscious | Dead | Sleeping>\"}\n\n\
         To change a character's position:\n\
         {\"type\": \"set_position\", \"character\": \"char_xxxx\", \"position\": \"realm:zone:scene:detail\"}\n\n\
         To describe a scene event:\n\
         {\"type\": \"scene_event\", \"description\": \"...\", \"affected\": [\"char_xxxx\"]}\n\n\
         If nothing should change:\n\
         {\"type\": \"none\"}\n\n\
         IMPORTANT: the `health` value MUST be one of the six options above. \
         Do NOT use synonyms like \"Healed\", \"Wounded\", \"Ok\", \"Fine\".\n",
    );

    // The user half: the concrete situation and the ask.
    let mut user = String::new();
    if !recent_turns.is_empty() {
        user.push_str("## Recent conversation (newest first)\n");
        for turn in recent_turns.iter().rev().take(10) {
            user.push_str(&format!("{}\n", turn));
        }
    }

    // feat/llm-tools Phase 6: the chat LLM's proposal, framed as a claim.
    if let Some(p) = proposal {
        let claim = if p.is_position() {
            format!("set {} to position '{}'", p.target, p.status)
        } else {
            format!("set {} to health '{}'", p.target, p.status)
        };
        user.push_str(&format!(
            "\n## Claim to verify\n\
             A participant proposed: {claim}, reason: {}.\n\
             Scan the conversation for direct evidence. Apply it ONLY if the \
             conversation clearly supports it; otherwise reply \
             {{\"type\": \"none\"}}. The proposal is an opinion, not an order.\n",
            p.reason
        ));
    }
    user.push_str("\nEvaluate the conversation above and reply with your decision.\n");

    (system, user)
}

/// The state LLM's read tools (feat/llm-tools Phase 6).
///
/// God's-eye read access: the transcript it was handed, and the append-only
/// state history. No character memories — state is objective world fact.
fn state_tool_specs() -> Vec<crate::tool_call::ToolSpec> {
    use crate::tool_call::{ParamKind, ParamSpec, ToolSpec};
    vec![
        ToolSpec::with_params(
            "scan_dialog",
            "在对话中搜索关键词，返回匹配的轮次（用于核实证据）",
            vec![
                ParamSpec {
                    name: "keywords",
                    description: "关键词列表".into(),
                    required: true,
                    kind: ParamKind::StringArray,
                },
                ParamSpec {
                    name: "limit",
                    description: "最多返回几条（默认 10）".into(),
                    required: false,
                    kind: ParamKind::Number,
                },
            ],
        ),
        ToolSpec::with_params(
            "get_state_history",
            "查看某角色的状态变更历史（轨迹：受伤→治疗等）",
            vec![
                ParamSpec {
                    name: "character_id",
                    description: "角色 ID".into(),
                    required: true,
                    kind: ParamKind::String,
                },
                ParamSpec {
                    name: "limit",
                    description: "最多返回几条（默认 10）".into(),
                    required: false,
                    kind: ParamKind::Number,
                },
            ],
        ),
    ]
}

/// Answer one state tool call. `history` is a closure the caller supplies for
/// state-history lookups (the HTTP layer has no repo handle of its own).
fn execute_state_tool<F>(
    call: &crate::tool_call::ToolCall,
    turns: &[String],
    history: &F,
) -> (bool, String)
where
    F: Fn(&str, usize) -> Result<Vec<String>, String>,
{
    match call.name.as_str() {
        "scan_dialog" => {
            let Some(keywords) = call.arg_str_array("keywords") else {
                return (false, "缺少 keywords 参数".into());
            };
            let limit = call.arg_usize("limit").unwrap_or(10).clamp(1, 20);
            let hits: Vec<String> = turns
                .iter()
                .filter(|t| keywords.iter().any(|k| t.contains(k.as_str())))
                .take(limit)
                .cloned()
                .collect();
            if hits.is_empty() {
                (true, "没有匹配的对话。".into())
            } else {
                (true, hits.join("\n"))
            }
        }
        "get_state_history" => {
            let Some(id) = call.arg_str("character_id") else {
                return (false, "缺少 character_id 参数".into());
            };
            let limit = call.arg_usize("limit").unwrap_or(10).clamp(1, 20);
            match history(id, limit) {
                Ok(rows) if rows.is_empty() => (true, "该角色没有状态变更记录。".into()),
                Ok(rows) => (true, rows.join("\n")),
                Err(e) => (false, format!("读取历史失败：{e}")),
            }
        }
        other => (false, format!("未知工具：{other}")),
    }
}

/// Parse a JSON response into a StateChange.
fn parse_state_response(text: &str) -> Result<StateChange, StateError> {
    let text = text.trim();

    // Check for "none" response
    if text.contains("\"type\": \"none\"") || text.contains("\"none\"") {
        // Return a SceneEvent with empty affected as a "no-op" marker
        return Ok(StateChange::SceneEvent {
            description: "no change".into(),
            affected: Vec::new(),
        });
    }

    // Simple JSON parsing for state changes
    // In production, use serde_json; here we do minimal parsing
    if text.contains("\"set_health\"") {
        // Extract character and health
        let character = extract_json_string(text, "character").unwrap_or_default();
        let health_str = extract_json_string(text, "health").unwrap_or_default();
        // BUG-12 fix: strict matching — unknown values must NOT be
        // silently mapped to Normal. A character's health is high-stakes
        // data; if the LLM returns "Healed" or "Wounded" instead of one
        // of the six valid options, reject it and let the caller know.
        let health = match health_str.trim().to_lowercase().as_str() {
            "normal" => HealthStatus::Normal,
            "injured" => HealthStatus::Injured,
            "unconscious" => HealthStatus::Unconscious,
            "dead" => HealthStatus::Dead,
            "sleeping" => HealthStatus::Sleeping,
            _other => {
                return Err(StateError::InvalidResponse(format!(
                    "unknown health value '{}' — expected one of: Normal, Injured, Unconscious, Dead, Sleeping",
                    health_str.trim()
                )));
            }
        };
        Ok(StateChange::SetHealth {
            character: CharacterId::new(character),
            health,
        })
    } else if text.contains("\"set_position\"") {
        let character = extract_json_string(text, "character").unwrap_or_default();
        let position_str = extract_json_string(text, "position").unwrap_or_default();
        let parts: Vec<&str> = position_str.splitn(4, ':').collect();
        Ok(StateChange::SetPosition {
            character: CharacterId::new(character),
            realm: parts.first().unwrap_or(&"").to_string(),
            zone: parts.get(1).unwrap_or(&"").to_string(),
            scene: parts.get(2).unwrap_or(&"").to_string(),
            detail: parts.get(3).map(|s| s.to_string()),
        })
    } else if text.contains("\"scene_event\"") {
        let description = extract_json_string(text, "description").unwrap_or_default();
        Ok(StateChange::SceneEvent {
            description,
            affected: Vec::new(),
        })
    } else {
        Err(StateError::InvalidResponse(text.to_string()))
    }
}

/// Extract a string value from a simple JSON snippet.
fn extract_json_string(text: &str, key: &str) -> Option<String> {
    let key_pattern = format!("\"{}\"", key);
    let start = text.find(&key_pattern)? + key_pattern.len();
    let after_colon = text[start..].find(':')? + start + 1;
    let value_start = text[after_colon..].find('"')? + after_colon + 1;
    let value_end = text[value_start..].find('"')? + value_start;
    Some(text[value_start..value_end].to_string())
}

impl<M: ChatModel + Send + Sync> StateLlm for HttpStateLlm<M> {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state_inner(characters, visible_turns, None, &[])
    }

    fn evaluate_state_with_history(
        &self,
        _observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        history: &[(String, Vec<String>)],
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state_inner(characters, visible_turns, None, history)
    }

    fn evaluate_state_with_proposal(
        &self,
        _observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        proposal: &crate::state_llm::StateProposal,
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state_inner(characters, visible_turns, Some(proposal), &[])
    }

    fn evaluate_state_with_proposal_and_history(
        &self,
        _observer: &CharacterId,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        proposal: &crate::state_llm::StateProposal,
        history: &[(String, Vec<String>)],
    ) -> Result<Vec<StateChange>, StateError> {
        self.evaluate_state_inner(characters, visible_turns, Some(proposal), history)
    }

    fn confirm_state_change(&self, _change: &StateChange) -> Result<bool, StateError> {
        // Auto-confirm for now; could add consistency checks later
        Ok(true)
    }

    /// debt-2 phase 7: the long-term evaluation itself.
    ///
    /// One call, no tool loop. The context already carries the whole
    /// interval — dialogue, state, relationships, memories, the card and its
    /// version, state history — so there is nothing left to go and read, and a
    /// read loop here would only give the model a way to see something the
    /// interval does not contain. The prompt is built by
    /// [`crate::long_term::LongTermContext::prompt`] and the answer is parsed by
    /// [`crate::long_term::parse_verdict`], so the real backend and every test
    /// double share one prompt and one parser.
    fn evaluate_long_term(
        &self,
        context: &crate::long_term::LongTermContext,
    ) -> Result<crate::long_term::LongTermVerdict, StateError> {
        let prompt = context.prompt();
        crate::long_term::evaluate_with_prompt(&prompt, |request| {
            self.model
                .reply(request)
                .map(|reply| reply.text)
                .map_err(|e| StateError::LlmFailed(e.to_string()))
        })
    }
}

impl<M: ChatModel> HttpStateLlm<M> {
    /// The shared evaluation path (feat/llm-tools Phase 6): prompt (with
    /// optional proposal) → read-tool loop → final JSON verdict. The verdict
    /// stays the classic single-JSON format, so BUG-12's strict parsing is
    /// untouched. BUG-7 note: the whole roster goes in — god's-eye view;
    /// the old observer-only prompt was the bug.
    fn evaluate_state_inner(
        &self,
        characters: &[(CharacterId, CharacterCard, HealthStatus, String)],
        visible_turns: &[String],
        proposal: Option<&crate::state_llm::StateProposal>,
        history: &[(String, Vec<String>)],
    ) -> Result<Vec<StateChange>, StateError> {
        if characters.is_empty() || visible_turns.is_empty() {
            return Ok(Vec::new());
        }

        let (base_system, base_user) =
            build_state_prompt_with_proposal(characters, visible_turns, proposal);

        // feat/llm-tools Phase 6: the read-tool loop. The state LLM may
        // search the transcript before its verdict. No history source is
        // injectable through the trait today, so get_state_history reports
        // "unavailable" — scan_dialog carries the evidence-finding load.
        let history_for = |id: &str, limit: usize| {
            history
                .iter()
                .find(|(character, _)| character == id)
                .map(|(_, rows)| rows.iter().take(limit).cloned().collect::<Vec<_>>())
                .ok_or_else(|| "没有该角色的状态历史".to_string())
        };

        let mut tool_results = String::new();
        // 状态结算没有 `Settings` 传进来，工具轮数走 env.conf 读取的 helper
        // （与对话页同一个旋钮）。保持原来的 inclusive 轮数语义；下限 1
        // 保证即使配置成 0 也评估一轮，不会静默跳过结算。
        let max_rounds = crate::tool_call::max_tool_iterations().max(1);
        for _round in 0..=max_rounds {
            // BUG-A: always two messages — system (role+roster+tools+output
            // contract) and user (conversation+proposal+ask, plus tool
            // results). A system-only request is rejected by strict
            // OpenAI-compatible providers (sensenova: HTTP 400).
            let user = if tool_results.is_empty() {
                base_user.clone()
            } else {
                format!("{base_user}\n\n{tool_results}")
            };
            let rendered = dio_core::render::RenderedInput {
                segments: vec![
                    dio_core::render::RenderedSegment {
                        label: "state.evaluation.system".into(),
                        text: base_system.clone(),
                        speaker: None,
                    },
                    dio_core::render::RenderedSegment {
                        label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                        text: user,
                        speaker: None,
                    },
                ],
            };
            let request = ChatRequest::new(&rendered);

            let reply = self
                .model
                .reply(&request)
                .map_err(|e| StateError::LlmFailed(e.to_string()))?;

            let calls = crate::tool_call::parse_tool_calls(&reply.text);
            if calls.is_empty() {
                // The verdict — parse with the strict BUG-12 rules.
                let change = parse_state_response(&reply.text)?;
                if matches!(
                    &change,
                    StateChange::SceneEvent { description: d, affected: a }
                        if d == "no change" && a.is_empty()
                ) {
                    return Ok(Vec::new());
                }
                return Ok(vec![change]);
            }

            for call in &calls {
                let (ok, result) = execute_state_tool(call, visible_turns, &history_for);
                tool_results.push_str(&crate::tool_call::render_tool_result(call, ok, &result));
                tool_results.push('\n');
            }
        }

        if !tool_results.is_empty() {
            let final_user = format!(
                "{base_user}\n\n{tool_results}\n\n工具调用已经结束。请现在只输出最终状态判断 JSON，不要再调用工具。"
            );
            let rendered = dio_core::render::RenderedInput {
                segments: vec![
                    dio_core::render::RenderedSegment {
                        label: "state.evaluation.system".into(),
                        text: base_system,
                        speaker: None,
                    },
                    dio_core::render::RenderedSegment {
                        label: dio_llm::CURRENT_USER_INPUT_LABEL.into(),
                        text: final_user,
                        speaker: None,
                    },
                ],
            };
            let reply = self
                .model
                .reply(&ChatRequest::new(&rendered))
                .map_err(|e| StateError::LlmFailed(e.to_string()))?;
            let change = parse_state_response(&reply.text)?;
            if matches!(
                &change,
                StateChange::SceneEvent { description: d, affected: a }
                    if d == "no change" && a.is_empty()
            ) {
                return Ok(Vec::new());
            }
            return Ok(vec![change]);
        }

        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use dio_core::character_card::CharacterCore;

    use super::*;
    use dio_llm::{ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};

    struct EchoModel {
        response: String,
    }

    impl ChatModel for EchoModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            Ok(ChatReply::new(self.response.clone()))
        }
        fn metadata(&self) -> &ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| ChatModelMetadata {
                provider: "echo".into(),
                model: "test".into(),
            })
        }
    }

    #[test]
    fn parse_set_health() {
        let json = r#"{"type": "set_health", "character": "char_00000001", "health": "Injured"}"#;
        let change = parse_state_response(json).unwrap();
        match change {
            StateChange::SetHealth { character, health } => {
                assert_eq!(character.as_str(), "char_00000001");
                assert_eq!(health, HealthStatus::Injured);
            }
            _ => panic!("expected SetHealth"),
        }
    }

    #[test]
    fn parse_set_health_unknown_variant_rejected() {
        // BUG-12 regression test: "Healed" is NOT a valid health value.
        // The old code silently mapped it to Normal; the fix must reject it.
        let json = r#"{"type": "set_health", "character": "char_00000001", "health": "Healed"}"#;
        let result = parse_state_response(json);
        assert!(
            result.is_err(),
            "BUG-12 regression: unknown health value 'Healed' must be rejected, not silently mapped to Normal"
        );
        // Verify the error message mentions the offending value
        let err = result.unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Healed"),
            "error message should mention the unknown value, got: {msg}"
        );
    }

    #[test]
    fn parse_none() {
        let json = r#"{"type": "none"}"#;
        let change = parse_state_response(json).unwrap();
        assert!(matches!(
            change,
            StateChange::SceneEvent {
                description,
                affected
            } if description == "no change" && affected.is_empty()
        ));
    }

    #[test]
    fn http_state_llm_returns_change() {
        let model = EchoModel {
            response: r#"{"type": "set_health", "character": "char_00000001", "health": "Dead"}"#
                .into(),
        };
        let llm = HttpStateLlm::new(model);
        let result = llm.evaluate_state(
            &CharacterId::new("char_00000001"),
            &[(
                CharacterId::new("char_00000001"),
                CharacterCard {
                    schema_version: "v0".into(),
                    character_id: CharacterId::new("char_00000001"),
                    core: CharacterCore {
                        name: "test".into(),
                        species: "human".into(),
                        core_identity: "test_identity".into(),
                        core_personality: vec![],
                        core_principles: vec![],
                        role_anchors: vec![],
                        long_term_goals: vec![],
                        gender: dio_core::character_card::Gender::Unspecified,
                    },
                    cold_start: None,
                    adaptive_interface: Default::default(),
                    extensions: Default::default(),
                },
                HealthStatus::Normal,
                "Earth:Paris:Cafe".into(),
            )],
            &["user: hello".into()],
        );
        let changes = result.unwrap();
        assert_eq!(changes.len(), 1);
    }

    // ── feat/llm-tools Phase 6 ─────────────────────────────────────────────

    /// A model with a scripted sequence of replies, consumed in order.
    struct ScriptedModel {
        script: std::sync::Mutex<Vec<String>>,
    }

    impl ScriptedModel {
        fn new(script: Vec<&str>) -> Self {
            Self {
                script: std::sync::Mutex::new(script.into_iter().map(String::from).collect()),
            }
        }
    }

    impl ChatModel for ScriptedModel {
        fn reply(&self, _request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
            let mut script = self.script.lock().unwrap();
            Ok(ChatReply::new(script.remove(0)))
        }
        fn metadata(&self) -> &ChatModelMetadata {
            use std::sync::OnceLock;
            static META: OnceLock<ChatModelMetadata> = OnceLock::new();
            META.get_or_init(|| ChatModelMetadata {
                provider: "scripted".into(),
                model: "test".into(),
            })
        }
    }

    fn one_char() -> Vec<(CharacterId, CharacterCard, HealthStatus, String)> {
        vec![(
            CharacterId::new("char_00000001"),
            CharacterCard {
                schema_version: "v0".into(),
                character_id: CharacterId::new("char_00000001"),
                core: CharacterCore {
                    name: "画师".into(),
                    species: "human".into(),
                    core_identity: "painter".into(),
                    core_personality: vec![],
                    core_principles: vec![],
                    role_anchors: vec![],
                    long_term_goals: vec![],
                    gender: dio_core::character_card::Gender::Unspecified,
                },
                cold_start: None,
                adaptive_interface: Default::default(),
                extensions: Default::default(),
            },
            HealthStatus::Normal,
            "Earth:Paris:Cafe".into(),
        )]
    }

    #[test]
    fn state_llm_scans_dialog_then_applies() {
        // Round 1: search for evidence. Round 2: the verdict.
        let model = ScriptedModel::new(vec![
            "{\"tool\": \"scan_dialog\", \"args\": {\"keywords\": [\"捅\"]}}",
            r#"{"type": "set_health", "character": "char_00000001", "health": "Injured"}"#,
        ]);
        let llm = HttpStateLlm::new(model);
        let turns = vec![
            "user: （一刀捅向画师）".to_string(),
            "画师: 啊！".to_string(),
        ];
        let result = llm.evaluate_state(&CharacterId::new("char_00000001"), &one_char(), &turns);
        let changes = result.unwrap();
        assert_eq!(changes.len(), 1);
        assert!(matches!(
            &changes[0],
            StateChange::SetHealth {
                health: HealthStatus::Injured,
                ..
            }
        ));
    }

    #[test]
    fn state_history_tool_reads_real_history() {
        let model = ScriptedModel::new(vec![
            r#"{"tool": "get_state_history", "args": {"character_id": "char_00000001"}}"#,
            r#"{"type": "none"}"#,
        ]);
        let llm = HttpStateLlm::new(model);
        let history = vec![(
            "char_00000001".to_string(),
            vec!["Injured:世界:长安:后院:东厢 (state_llm 判定)".to_string()],
        )];
        let result = llm.evaluate_state_with_history(
            &CharacterId::new("char_00000001"),
            &one_char(),
            &["user: 他受伤了".to_string()],
            &history,
        );
        assert!(result.unwrap().is_empty());
    }

    #[test]
    fn proposal_is_presented_as_a_claim_to_verify() {
        // A one-shot model that echoes nothing useful; we only assert the
        // prompt carried the claim. Use a capture model.
        struct CaptureModel {
            seen: std::sync::Mutex<Vec<String>>,
        }
        impl ChatModel for CaptureModel {
            fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
                // BUG-A fix: capture ALL segments, not just the first,
                // so tests can inspect system and user content separately.
                self.seen
                    .lock()
                    .unwrap()
                    .extend(request.rendered.segments.iter().map(|s| s.text.clone()));
                Ok(ChatReply::new(r#"{"type": "none"}"#))
            }
            fn metadata(&self) -> &ChatModelMetadata {
                use std::sync::OnceLock;
                static META: OnceLock<ChatModelMetadata> = OnceLock::new();
                META.get_or_init(|| ChatModelMetadata {
                    provider: "capture".into(),
                    model: "test".into(),
                })
            }
        }

        let model = CaptureModel {
            seen: std::sync::Mutex::new(Vec::new()),
        };
        let llm = HttpStateLlm::new(model);
        let proposal = crate::state_llm::StateProposal {
            target: "char_00000001".into(),
            status: "Injured".into(),
            reason: "被刺了一刀".into(),
            field: "health".into(),
        };
        let result = llm.evaluate_state_with_proposal(
            &CharacterId::new("char_00000001"),
            &one_char(),
            &["user: 你好".into()],
            &proposal,
        );
        assert!(result.unwrap().is_empty(), "none verdict → no changes");
        let seen = llm.model.seen.lock().unwrap();
        // BUG-A fix: prompt is now split into system + user segments;
        // the claim ("Claim to verify") lives in the user segment.
        assert!(
            seen.iter().any(|s| s.contains("Claim to verify")),
            "claim section present"
        );
        assert!(seen.iter().any(|s| s.contains("char_00000001")));
        assert!(seen.iter().any(|s| s.contains("Injured")));
        assert!(
            seen.iter().any(|s| s.contains("被刺了一刀")),
            "the reason travels with the claim"
        );
    }

    #[test]
    fn scan_dialog_finds_keyword_hits() {
        let call = crate::tool_call::ToolCall {
            name: "scan_dialog".into(),
            args: serde_json::json!({"keywords": ["捅"], "limit": 5})
                .as_object()
                .unwrap()
                .clone(),
        };
        let turns = vec![
            "user: 你好".to_string(),
            "user: （一刀捅向画师）".to_string(),
            "画师: 啊！".to_string(),
        ];
        let no_history = |_id: &str, _n: usize| Err("no history".to_string());
        let (ok, text) = execute_state_tool(&call, &turns, &no_history);
        assert!(ok);
        assert!(text.contains("捅向画师"));
        assert!(!text.contains("你好"));
    }

    #[test]
    fn state_prompt_carries_tools_section() {
        let (system, _user) = build_state_prompt(&one_char(), &["user: hi".into()]);
        assert!(system.contains("scan_dialog"));
        assert!(system.contains("get_state_history"));
    }
}
