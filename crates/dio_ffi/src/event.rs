//! 解析结果 → 协议事件 JSON。每个事件都有 `type`，其余字段见
//! `docs/design/ENGINE_PROTOCOL.md`。这里是事件形状的唯一出处。

use dio_app::chat_session::ChatOutcome;
use dio_app::host_protocol::ChatLineEffect;
use serde_json::{json, Value};

/// 一个解析效果对应的事件；不对外的效果回 `None`。
pub fn effect_to_json(effect: ChatLineEffect) -> Option<Value> {
    let v = match effect {
        ChatLineEffect::Reply(out) => json!({
            "type": "reply",
            "text": out.text,
            "speaker_id": out.speaker_id,
            "speaker_name": out.character_name,
            "turn_id": out.turn_id,
            "scene": out.scene,
        }),
        ChatLineEffect::Stream(s) => {
            if s.reset {
                json!({ "type": "stream_reset" })
            } else {
                json!({
                    "type": "stream",
                    "speaker_id": s.character_id,
                    "speaker_name": s.character_name,
                    "text": s.text,
                })
            }
        }
        ChatLineEffect::SpeakerChange(s) => json!({
            "type": "speaker",
            "speaker_id": s.character_id,
            "reason": s.thought,
        }),
        ChatLineEffect::Phase(p) => json!({
            "type": "phase",
            "speaker_id": p.character_id,
            "gender": p.gender,
            "kind": p.kind,
            "detail": p.detail,
        }),
        ChatLineEffect::SessionStarted(id) => json!({ "type": "session", "session_id": id }),
        ChatLineEffect::ToolCallsRequested(turn_id) => {
            json!({ "type": "tool_calls", "turn_id": turn_id })
        }
        ChatLineEffect::BgJob(job) => json!({
            "type": "background_job",
            "job": serde_json::to_value(&job).unwrap_or(Value::Null),
        }),
        ChatLineEffect::RuntimeNote(text) => json!({ "type": "note", "text": text }),
        ChatLineEffect::Lane {
            lane,
            state,
            detail,
        } => json!({ "type": "lane", "lane": lane, "state": state, "detail": detail }),
        ChatLineEffect::Busy(busy) => json!({ "type": "busy", "busy": busy }),
        ChatLineEffect::CardProposal(p) => json!({
            "type": "card_proposal",
            "proposal_id": p.id,
            "caller": p.caller,
        }),
        // 终端界面用的两种文本块（LLM 状态行、角色状态表）是给人看的排版，
        // 不是契约：宿主要状态请走以后的查询命令，不靠刮屏。
        ChatLineEffect::LlmStatus(_) | ChatLineEffect::WorldState(_) => return None,
    };
    Some(v)
}

/// 终止事件。之后不会再有任何事件。
pub fn ended_json(outcome: &ChatOutcome) -> Value {
    match outcome {
        ChatOutcome::Cancelled => json!({ "type": "ended", "reason": "cancelled" }),
        ChatOutcome::Ended { recorded } => {
            json!({ "type": "ended", "reason": "finished", "recorded_turns": recorded })
        }
        ChatOutcome::Aborted { message } => {
            json!({ "type": "ended", "reason": "aborted", "message": message })
        }
    }
}
