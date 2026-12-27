//! 设置页每一路旁边的「试一下」：用这一路**已保存**的设置发一次最短的请求，
//! 当场说清通不通、错在哪。
//!
//! 所有者 2026-12-26：语音和决策模型以前只在测试机上用环境变量验过，从没从设置
//! 页走通过；「能不能走通」不该靠猜。所以这里不另起一套连接逻辑，走的是对话循环
//! 自己用的那几条路（`Settings::build_hub`、`TtsLane`、`HttpDecisionBackend`），
//! 试通了就是真的通了。
//!
//! 只读已保存的设置：页面上改了没保存的，试的仍是旧的，界面会先提示保存。

use crate::config::Settings;

/// 一次试探的结果，给界面直接显示。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LaneProbe {
    /// 一句给人看的结论（「通了：……」）。
    pub summary: String,
    /// 用了多少毫秒。
    pub millis: u64,
    /// 语音一路合成出来的音频（data URL），界面拿去播放；其他路为空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
}

/// 试探用的那句话。短，任何模型都答得上。
pub const PROBE_PROMPT: &str = "这是一次连接测试，只回复一个字：好";

/// 语音一路试读的句子。
pub const PROBE_SPEECH: &str = "你好，这是一次语音测试。";

/// 试语音时没给声音名就用它：OpenAI 兼容接口最常见的默认声音。
pub const PROBE_DEFAULT_VOICE: &str = "alloy";

/// 试一路。`lane` 是界面上的路名 id（chat / write / director / state / card / tts）。
///
/// # Errors
///
/// 这一路没接、请求失败、回复为空：都是一句可读的原因。
pub fn try_lane(settings: &Settings, lane: &str, voice: Option<&str>) -> Result<LaneProbe, String> {
    let started = std::time::Instant::now();
    let (summary, audio) = match lane {
        "tts" => try_tts(settings, voice)?,
        "director" if settings.director_api_kind == crate::config::DirectorApiKind::Decision => {
            (try_decision(settings)?, None)
        }
        "chat" | "write" | "director" | "state" | "card" => (try_text(settings, lane)?, None),
        other => return Err(format!("这一路不支持试一下：{other}")),
    };
    Ok(LaneProbe {
        summary,
        millis: started.elapsed().as_millis() as u64,
        audio,
    })
}

#[cfg(feature = "llm-http")]
fn try_text(settings: &Settings, lane: &str) -> Result<String, String> {
    use dio_llm::{ChatModel, ChatRequest, Role, ThinkingPolicy};
    let role = match lane {
        "chat" => Role::chat(),
        "write" => Role::write(),
        "director" => Role::director(),
        "state" => Role::state(),
        _ => Role::card(),
    };
    let hub = settings
        .build_hub()
        .map_err(|e| format!("这一路的设置读不出来：{e}"))?;
    let model = hub
        .http_chat_model_with(&role, ThinkingPolicy::Off, None)
        .map_err(|_| "这一路还没有接：先绑一个端点和模型并保存。".to_owned())?;
    let rendered = dio_core::render::RenderedInput {
        segments: vec![dio_core::render::RenderedSegment {
            label: dio_llm::chat::CURRENT_USER_INPUT_LABEL.into(),
            text: PROBE_PROMPT.into(),
            speaker: None,
        }],
    };
    let reply = model
        .reply(&ChatRequest::new(&rendered))
        .map_err(|e| format!("请求失败：{}", crate::chat::chat_error_label(&e)))?;
    let text: String = reply.text.trim().chars().take(40).collect();
    if text.is_empty() {
        return Err("通了，但模型回了空内容。".to_owned());
    }
    Ok(format!("通了：「{text}」"))
}

#[cfg(feature = "llm-http")]
fn try_decision(settings: &Settings) -> Result<String, String> {
    use dio_llm::hub::KeyStore;
    let key = dio_llm::hub::ChainKeyStore::standard()
        .lookup(&dio_llm::Role::director())
        .ok()
        .flatten();
    let endpoint = settings
        .director_endpoint
        .as_deref()
        .filter(|e| !e.trim().is_empty())
        .ok_or_else(|| "导演一路还没有接：先绑一个端点和决策模型并保存。".to_owned())?;
    let model = settings.director_model.as_deref().unwrap_or_default();
    let timeout = settings
        .director_timeout
        .unwrap_or(std::time::Duration::from_secs(30));
    let backend =
        crate::director_decider::HttpDecisionBackend::new(endpoint, model, key.as_ref(), timeout)?;
    let question = serde_json::json!({
        "probe": {"type": "noul", "instructions": "下面这句话是不是一句问候：你好"}
    });
    use crate::director_decider::DecisionBackend as _;
    let answers = backend.ask("连接测试", &question)?;
    let shown: String = serde_json::Value::Object(answers)
        .to_string()
        .chars()
        .take(80)
        .collect();
    Ok(format!("通了：决策接口回答 {shown}"))
}

#[cfg(feature = "llm-http")]
fn try_tts(settings: &Settings, voice: Option<&str>) -> Result<(String, Option<String>), String> {
    let lane = crate::tts_lane::TtsLane::from_settings(settings)
        .ok_or_else(|| "语音一路还没有接：先绑一个端点并保存。".to_owned())?
        .with_standard_key();
    let profile = dio_tts::VoiceProfile {
        voice: voice
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(PROBE_DEFAULT_VOICE)
            .to_owned(),
        ..Default::default()
    };
    let req = lane.request_for(&profile, PROBE_SPEECH, "", None);
    let bytes = lane.post(&req.body)?;
    if bytes.is_empty() {
        return Err("通了，但语音接口回了空音频。".to_owned());
    }
    let audio = crate::tts_lane::Audio {
        bytes,
        mime: crate::tts_lane::mime_for(&lane.format).to_string(),
        cached: false,
        tone: None,
        emotion: None,
        fallback: None,
    };
    Ok((
        format!(
            "通了：合成了 {} KB 音频，声音 {}",
            audio.bytes.len() / 1024,
            profile.voice
        ),
        Some(audio.data_url()),
    ))
}

#[cfg(not(feature = "llm-http"))]
fn try_text(_settings: &Settings, _lane: &str) -> Result<String, String> {
    Err("这个版本没有联网模块，试不了。".to_owned())
}

#[cfg(not(feature = "llm-http"))]
fn try_decision(_settings: &Settings) -> Result<String, String> {
    Err("这个版本没有联网模块，试不了。".to_owned())
}

#[cfg(not(feature = "llm-http"))]
fn try_tts(_settings: &Settings, _voice: Option<&str>) -> Result<(String, Option<String>), String> {
    Err("这个版本没有联网模块，试不了。".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_lane_is_refused_by_name() {
        let err = try_lane(&Settings::default(), "portrait", None).unwrap_err();
        assert!(err.contains("portrait"), "{err}");
    }
}
