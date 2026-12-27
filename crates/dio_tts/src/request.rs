//! 发给 `POST {base}/audio/speech` 的请求体，以及它的缓存键。

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::profile::VoiceProfile;

/// 一次合成请求。
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechRequest {
    /// 完整的 JSON 请求体。
    pub body: Value,
    /// 命中的语气变体名（界面显示用，不发出去）。
    pub tone: Option<String>,
    /// 用上的情绪标签（界面显示用，不发出去）。
    pub emotion: Option<String>,
}

/// 用 `profile` 读 `text`，语气提示是 `cue`。
///
/// `lane_model` 是语音一路设置里的模型名，音色自己写了模型时以音色为准；两边
/// 都没有就不发 `model`（Aurivox 这类服务按 `voice` 选声音，不需要它）。
/// `format` 是 `response_format`。
///
/// 透传参数先并进去，标准字段后写：透传里误写的 `input`、`voice` 不会盖掉
/// 这一句真正要读的字和选好的声音。
#[must_use]
pub fn build(
    profile: &VoiceProfile,
    text: &str,
    cue: &str,
    lane_model: Option<&str>,
    format: &str,
) -> SpeechRequest {
    build_for(profile, text, cue, None, lane_model, format)
}

/// 同 [`build`]，再按情绪标签 `emotion` 选读法（见 [`VoiceProfile::reading_for`]）。
#[must_use]
pub fn build_for(
    profile: &VoiceProfile,
    text: &str,
    cue: &str,
    emotion: Option<&str>,
    lane_model: Option<&str>,
    format: &str,
) -> SpeechRequest {
    let reading = profile.reading_for(cue, emotion);
    let mut body: Map<String, Value> = reading.extra.clone();
    let model = reading.model.or_else(|| {
        lane_model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
    });
    match model {
        Some(m) => {
            body.insert("model".into(), Value::String(m));
        }
        None => {
            body.remove("model");
        }
    }
    body.insert("voice".into(), Value::String(reading.voice));
    body.insert("input".into(), Value::String(text.to_owned()));
    body.insert("response_format".into(), Value::String(format.to_owned()));
    if let Some(speed) = reading.speed {
        body.insert("speed".into(), Value::from(speed));
    }
    if let Some(i) = reading.instructions {
        body.insert("instructions".into(), Value::String(i));
    }
    SpeechRequest {
        body: Value::Object(body),
        tone: reading.tone,
        emotion: reading.emotion,
    }
}

/// 缓存键：接口地址加请求体的 sha256（十六进制）。
///
/// 请求体里键的顺序不影响结果（serde_json 的 Map 默认按键排序）。同一句话
/// 换了声音、语速或任何透传参数都会换一个键，所以改了音色之后旧音频自然作废，
/// 不需要单独清理。
#[must_use]
pub fn cache_key(endpoint: &str, body: &Value) -> String {
    let mut h = Sha256::new();
    h.update(endpoint.trim_end_matches('/').as_bytes());
    h.update([0u8]);
    h.update(body.to_string().as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn standard_fields_win_over_passthrough() {
        let p: VoiceProfile = serde_json::from_value(json!({
            "voice": "nova",
            "extra": {"input": "错的", "voice": "错的", "language": "zh"}
        }))
        .unwrap();
        let r = build(&p, "你好。", "", Some("tts-1"), "mp3");
        assert_eq!(
            r.body,
            json!({"model": "tts-1", "voice": "nova", "input": "你好。", "response_format": "mp3", "language": "zh"})
        );
    }

    #[test]
    fn no_model_anywhere_sends_no_model() {
        let p = VoiceProfile {
            voice: "米迦勒".into(),
            ..Default::default()
        };
        let r = build(&p, "是。", "", None, "wav");
        assert!(r.body.get("model").is_none());
    }

    #[test]
    fn profile_model_overrides_the_lane() {
        let p = VoiceProfile {
            voice: "alloy".into(),
            model: Some("gpt-4o-mini-tts".into()),
            ..Default::default()
        };
        let r = build(&p, "嗯。", "", Some("tts-1"), "mp3");
        assert_eq!(r.body["model"], json!("gpt-4o-mini-tts"));
    }

    #[test]
    fn cache_key_changes_with_the_voice() {
        let a = json!({"voice": "a", "input": "x"});
        let b = json!({"voice": "b", "input": "x"});
        assert_ne!(cache_key("http://h/v1", &a), cache_key("http://h/v1", &b));
        assert_eq!(cache_key("http://h/v1/", &a), cache_key("http://h/v1", &a));
    }
}
