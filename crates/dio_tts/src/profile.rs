//! 一个角色的音色：默认怎么读，以及不同语气下换成哪种读法。
//!
//! # 为什么是「语气变体」而不是固定的情绪表
//!
//! 一句台词的语气写在它前面的括号里（「（声音很轻）」「（冷笑）」）。变体按
//! 关键词认这段括号：命中就把变体里写了的字段盖到默认读法上，没写的字段沿用
//! 默认。零样本引擎换情绪靠换参考音频，在 OpenAI 兼容接口上就是换 `voice`
//! （Aurivox 的「音色/配方」）；支持指令的模型靠 `instructions`。两种都只是
//! 字段，这一层不分家。
//!
//! # 情绪表
//!
//! 角色自己报的情绪（`set_own_emotional_state` 的标签，28 个之一）是第二个
//! 来源，逐轮而不是逐句。每个标签可以对应一份读法：零样本引擎上就是一份
//! 参考音频（Aurivox 的一份配方，`voice` 写「角色/配方名」）。表里没有的
//! 标签用默认读法，所以默认读法就是 neutral，一行不填也照常读。
//!
//! 叠的顺序：默认 → 情绪 → 括号语气。括号是逐句写在台词前的，比逐轮的情绪
//! 更贴这一句，所以最后盖。
//!
//! # 第一个命中的变体生效
//!
//! 和作者排的顺序一致：一句话同时带「冷笑」和「轻声」时，排在前面的那个
//! 变体赢。按命中数打分会让结果随措辞里同义词的多少漂移。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 角色的音色设置。存成卡片目录里的一个 JSON 文件（见 `dio_app::tts_lane`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    /// 发给接口的 `voice`。Aurivox 里是「音色」或「音色/配方」，OpenAI 里是
    /// `alloy` 之类。空串表示这个角色还没有声音。
    #[serde(default)]
    pub voice: String,
    /// 覆盖语音一路设置里的模型名；空表示用那一路的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 语速倍数（OpenAI 的取值范围是 0.25 到 4.0）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// 支持指令的模型（如 gpt-4o-mini-tts）读这段话时的说明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// 把括号里的语气原样接到 `instructions` 后面发出去。只对支持指令的模型有用，
    /// 默认关：不认这个字段的服务多半直接忽略它，但也有严格校验的会报错。
    #[serde(default)]
    pub tone_as_instructions: bool,
    /// 原样并进请求体的其他字段（`language`、`engine_params`、`seed` …）。
    /// 不能盖掉 `input`。
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
    /// 语气变体，按作者排的顺序匹配。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tones: Vec<ToneVariant>,
    /// 情绪标签（小写英文，如 `anger`）→ 这种情绪下的读法。没有的标签用默认。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub emotions: BTreeMap<String, EmotionReading>,
}

/// 一种情绪下的读法；没写的字段沿用默认。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmotionReading {
    /// 换成的 `voice`（Aurivox：「角色/配方名」）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl EmotionReading {
    fn is_empty(&self) -> bool {
        non_empty(self.voice.as_deref()).is_none()
            && self.speed.is_none()
            && non_empty(self.instructions.as_deref()).is_none()
            && self.extra.is_empty()
    }
}

/// 一种语气下的读法。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToneVariant {
    /// 给人看的名字（「生气」「耳语」）。
    #[serde(default)]
    pub name: String,
    /// 括号里出现任意一个就算这种语气（「怒」「吼」「咬牙」）。
    #[serde(default)]
    pub keywords: Vec<String>,
    /// 换成的 `voice`；空表示沿用默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// 并到默认 `extra` 上（同名键以变体为准）。
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

/// 一句话实际用的读法：默认读法盖上命中的变体之后的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub voice: String,
    pub model: Option<String>,
    pub speed: Option<f64>,
    pub instructions: Option<String>,
    pub extra: Map<String, Value>,
    /// 命中的变体名；没有命中是 `None`。
    pub tone: Option<String>,
    /// 用上的情绪标签；表里没有这一行（或这一行是空的）是 `None`。
    pub emotion: Option<String>,
}

/// 盖一层：写了的字段换掉，没写的留着。
fn overlay(
    r: &mut Reading,
    voice: Option<&str>,
    speed: Option<f64>,
    instructions: Option<&str>,
    extra: &Map<String, Value>,
) {
    if let Some(v) = non_empty(voice) {
        r.voice = v;
    }
    if speed.is_some() {
        r.speed = speed;
    }
    if let Some(i) = non_empty(instructions) {
        r.instructions = Some(i);
    }
    for (k, v) in extra {
        r.extra.insert(k.clone(), v.clone());
    }
}

impl VoiceProfile {
    /// 这个角色有没有可用的声音。
    #[must_use]
    pub fn is_set(&self) -> bool {
        !self.voice.trim().is_empty()
    }

    /// 按括号里的语气 `cue` 算出这一句的读法（不看情绪）。
    #[must_use]
    pub fn reading(&self, cue: &str) -> Reading {
        self.reading_for(cue, None)
    }

    /// 按情绪标签 `emotion` 和括号语气 `cue` 算出这一句的读法。
    ///
    /// 标签按小写比对；表里没有就当没有情绪。
    #[must_use]
    pub fn reading_for(&self, cue: &str, emotion: Option<&str>) -> Reading {
        let mut r = Reading {
            voice: self.voice.trim().to_owned(),
            model: non_empty(self.model.as_deref()),
            speed: self.speed,
            instructions: non_empty(self.instructions.as_deref()),
            extra: self.extra.clone(),
            tone: None,
            emotion: None,
        };
        let label = emotion
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty());
        if let Some((label, e)) = label
            .as_deref()
            .and_then(|l| self.emotions.get(l).map(|e| (l, e)))
            .filter(|(_, e)| !e.is_empty())
        {
            overlay(
                &mut r,
                e.voice.as_deref(),
                e.speed,
                e.instructions.as_deref(),
                &e.extra,
            );
            r.emotion = Some(label.to_owned());
        }
        if let Some(t) = self.tones.iter().find(|t| t.matches(cue)) {
            overlay(
                &mut r,
                t.voice.as_deref(),
                t.speed,
                t.instructions.as_deref(),
                &t.extra,
            );
            r.tone = Some(t.name.clone());
        }
        let cue = cue.trim();
        if self.tone_as_instructions && !cue.is_empty() {
            r.instructions = Some(match r.instructions {
                Some(base) => format!("{base}\n此刻的语气：{cue}"),
                None => format!("此刻的语气：{cue}"),
            });
        }
        r
    }

    /// 只剩默认读法的一份：情绪表和语气变体都拿掉。换过的声音合成失败
    /// （比如那份配方还没做）时用它再读一次。
    #[must_use]
    pub fn plain(&self) -> Self {
        Self {
            tones: Vec::new(),
            emotions: BTreeMap::new(),
            ..self.clone()
        }
    }
}

impl ToneVariant {
    fn matches(&self, cue: &str) -> bool {
        self.keywords
            .iter()
            .map(|k| k.trim())
            .any(|k| !k.is_empty() && cue.contains(k))
    }
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile() -> VoiceProfile {
        serde_json::from_value(json!({
            "voice": "米迦勒/平静",
            "speed": 1.0,
            "extra": {"language": "zh"},
            "tones": [
                {"name": "生气", "keywords": ["怒", "冷笑"], "voice": "米迦勒/怒", "extra": {"seed": 7}},
                {"name": "耳语", "keywords": ["很轻", "低声"], "speed": 0.9}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn no_cue_reads_with_the_default() {
        let r = profile().reading("");
        assert_eq!(r.voice, "米迦勒/平静");
        assert_eq!(r.tone, None);
        assert_eq!(r.extra.get("language"), Some(&json!("zh")));
    }

    #[test]
    fn a_matching_variant_overrides_only_what_it_sets() {
        let r = profile().reading("冷笑一声，看着你");
        assert_eq!(r.voice, "米迦勒/怒");
        assert_eq!(r.speed, Some(1.0));
        assert_eq!(r.extra.get("language"), Some(&json!("zh")));
        assert_eq!(r.extra.get("seed"), Some(&json!(7)));
        assert_eq!(r.tone.as_deref(), Some("生气"));
    }

    #[test]
    fn the_first_listed_variant_wins() {
        let r = profile().reading("冷笑，声音很轻");
        assert_eq!(r.tone.as_deref(), Some("生气"));
    }

    #[test]
    fn tone_goes_into_instructions_only_when_asked() {
        let mut p = profile();
        assert_eq!(p.reading("声音很轻").instructions, None);
        p.tone_as_instructions = true;
        p.instructions = Some("年轻女性，温柔".into());
        assert_eq!(
            p.reading("声音很轻").instructions.as_deref(),
            Some("年轻女性，温柔\n此刻的语气：声音很轻")
        );
    }

    fn with_emotions() -> VoiceProfile {
        let mut p = profile();
        p.emotions = serde_json::from_value(json!({
            "anger": {"voice": "米迦勒/anger"},
            "sadness": {"speed": 0.8},
            "joy": {}
        }))
        .unwrap();
        p
    }

    #[test]
    fn an_emotion_row_overrides_the_default() {
        let r = with_emotions().reading_for("", Some("Anger"));
        assert_eq!(r.voice, "米迦勒/anger");
        assert_eq!(r.emotion.as_deref(), Some("anger"));
        let r = with_emotions().reading_for("", Some("sadness"));
        assert_eq!(r.voice, "米迦勒/平静");
        assert_eq!(r.speed, Some(0.8));
    }

    #[test]
    fn a_missing_or_empty_emotion_row_reads_with_the_default() {
        for label in [Some("fear"), Some("joy"), Some(" "), None] {
            let r = with_emotions().reading_for("", label);
            assert_eq!(r.voice, "米迦勒/平静", "{label:?}");
            assert_eq!(r.emotion, None, "{label:?}");
        }
    }

    #[test]
    fn a_bracket_tone_beats_the_emotion() {
        let r = with_emotions().reading_for("声音很轻", Some("anger"));
        assert_eq!(r.voice, "米迦勒/anger");
        assert_eq!(r.speed, Some(0.9));
        assert_eq!(r.tone.as_deref(), Some("耳语"));
        let r = with_emotions().reading_for("冷笑", Some("sadness"));
        assert_eq!(r.voice, "米迦勒/怒");
        assert_eq!(r.speed, Some(0.8));
    }

    #[test]
    fn plain_drops_emotions_and_tones() {
        let p = with_emotions().plain();
        assert!(p.emotions.is_empty() && p.tones.is_empty());
        assert_eq!(p.reading_for("冷笑", Some("anger")).voice, "米迦勒/平静");
    }

    #[test]
    fn an_empty_profile_has_no_voice() {
        assert!(!VoiceProfile::default().is_set());
        assert!(profile().is_set());
    }
}
