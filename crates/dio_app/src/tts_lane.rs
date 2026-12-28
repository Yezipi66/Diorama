//! 语音一路：角色音色存在哪、怎么向 OpenAI 兼容接口要一段音频、音频缓存在哪。
//!
//! # 接口
//!
//! 只认 `POST {endpoint}/audio/speech`（OpenAI 的 TTS 接口）。请求体由
//! [`dio_tts::build`] 拼，回来的是整段音频字节。Aurivox、OpenAI 以及别的兼容
//! 服务都走这一条，这一层不认识任何一家。
//!
//! # 角色音色存在卡片旁边
//!
//! `<cards>/<角色ID>_voice.json`，和立绘 `<角色ID>_portrait.png` 同一个约定。
//! 不写进卡片本体：改音色不是改角色，不该在角色卡的版本历史里多出一版；
//! 也不放进某个世界：同一个角色在哪个世界里都是这副嗓子。
//!
//! # 缓存
//!
//! `<cache>/tts/<sha256>.<格式>`，键是接口地址加完整请求体（[`dio_tts::cache_key`]）。
//! 同一句话同一副嗓子第二次点播放不再请求；改了音色、语速或任何透传参数，
//! 键就变了。缓存目录是可丢的：删掉只是下次重新合成。
//!
//! # 换过的声音读不出来就退回默认
//!
//! 情绪表或语气变体换了 `voice`，那份声音在服务那边可能还没做（Aurivox 回
//! 404 未知配方）。这时用默认读法再请求一次，并把原因带回界面；默认读法本身
//! 失败才算失败。不认任何一家的错误码：换过声音的请求失败一律退一次。
//!
//! # 没接不是错
//!
//! `DIORAMA_TTS_ENDPOINT` 没设时 [`TtsLane::from_settings`] 返回 `None`，界面
//! 不显示朗读按钮。

use std::path::{Path, PathBuf};
use std::time::Duration;

use dio_tts::VoiceProfile;

/// `keys.toml` 里语音一路密钥的名字。
pub const TTS_KEY_ROLE: &str = "tts";

/// 一段话的默认合成时限。零样本引擎第一次要加载权重，宽一点。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(180);

/// 角色音色文件的路径。
#[must_use]
pub fn voice_path(cards_dir: &Path, character_id: &str) -> PathBuf {
    cards_dir.join(format!("{character_id}_voice.json"))
}

/// 读一个角色的音色。没有文件是 `Ok(None)`。
///
/// # Errors
///
/// 文件在但读不了或不是合法的音色 JSON：报出来，不当成「没有声音」——
/// 那会让作者以为自己没配过，再配一遍时把原来的覆盖掉。
pub fn load_voice(cards_dir: &Path, character_id: &str) -> Result<Option<VoiceProfile>, String> {
    let path = voice_path(cards_dir, character_id);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("音色文件读不懂（{}）：{e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("音色文件读取失败（{}）：{e}", path.display())),
    }
}

/// 存一个角色的音色；`None` 或没有 `voice` 的音色就删掉文件。
///
/// # Errors
///
/// 写盘失败。
pub fn save_voice(
    cards_dir: &Path,
    character_id: &str,
    profile: Option<&VoiceProfile>,
) -> Result<(), String> {
    let path = voice_path(cards_dir, character_id);
    match profile {
        Some(p) if p.is_set() => {
            let json = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, json).map_err(|e| format!("音色写盘失败：{e}"))?;
            std::fs::rename(&tmp, &path).map_err(|e| format!("音色写盘失败：{e}"))
        }
        _ => match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("音色删除失败：{e}")),
        },
    }
}

/// 格式名对应的 MIME。界面拿它拼 data URL，浏览器靠它认解码器。
#[must_use]
pub fn mime_for(format: &str) -> &'static str {
    match format {
        "mp3" => "audio/mpeg",
        "opus" | "ogg" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        _ => "audio/wav",
    }
}

/// 一段合成好的音频。
#[derive(Debug, Clone)]
pub struct Audio {
    /// 音频字节。
    pub bytes: Vec<u8>,
    /// MIME 类型，如 `audio/mpeg`。
    pub mime: String,
    /// 这次是从缓存读的。
    pub cached: bool,
    /// 命中的语气变体名。
    pub tone: Option<String>,
    /// 用上的情绪标签。
    pub emotion: Option<String>,
    /// 换过的声音没读出来、退回默认读法时，原来那份声音和失败原因。
    pub fallback: Option<String>,
}

impl Audio {
    /// `data:<mime>;base64,…`，界面直接塞进 `<audio>`，桌面和安卓一个写法。
    #[must_use]
    pub fn data_url(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime,
            crate::base64::encode(&self.bytes)
        )
    }
}

/// 语音一路的连接设置。
#[derive(Debug, Clone)]
pub struct TtsLane {
    /// OpenAI 兼容的基址；请求发往 `{endpoint}/audio/speech`。
    pub endpoint: String,
    /// 模型名；`None` 不发送。
    pub model: Option<String>,
    /// 要的音频格式（`mp3`、`wav` …）。
    pub format: String,
    /// 单次请求超时。
    pub timeout: Duration,
    /// 这一路的密钥；没有就是 `None`。明文只经 `bearer_header` 上请求头。
    pub key: Option<dio_llm::hub::SecretKey>,
}

impl TtsLane {
    /// 从设置读出语音一路；没接（没有地址）是 `None`。密钥另给，见
    /// [`TtsLane::with_key`]。
    #[must_use]
    pub fn from_settings(settings: &crate::config::Settings) -> Option<Self> {
        let endpoint = settings
            .tts_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())?
            .trim_end_matches('/')
            .to_owned();
        Some(Self {
            endpoint,
            model: settings.tts_model.clone().filter(|m| !m.trim().is_empty()),
            format: settings.tts_format.clone(),
            timeout: settings.tts_timeout.unwrap_or(DEFAULT_TIMEOUT),
            key: None,
        })
    }

    /// 带上这一路的密钥（空的当没有）。
    #[must_use]
    pub fn with_key(mut self, key: Option<dio_llm::hub::SecretKey>) -> Self {
        self.key = key.filter(|k| !k.is_empty());
        self
    }

    /// 从标准密钥链（环境变量，再 `keys.toml`）读这一路的密钥。读不了当没有：
    /// 本机的语音服务多半不要密钥。
    #[must_use]
    pub fn with_standard_key(self) -> Self {
        use dio_llm::hub::{ChainKeyStore, KeyStore};
        let key = ChainKeyStore::standard()
            .lookup(&dio_llm::Role::new(TTS_KEY_ROLE))
            .ok()
            .flatten();
        self.with_key(key)
    }

    /// 这一句用这副嗓子读出来的请求体。
    #[must_use]
    pub fn request(&self, profile: &VoiceProfile, text: &str, cue: &str) -> dio_tts::SpeechRequest {
        self.request_for(profile, text, cue, None)
    }

    /// 同 [`TtsLane::request`]，再按情绪标签选读法。
    #[must_use]
    pub fn request_for(
        &self,
        profile: &VoiceProfile,
        text: &str,
        cue: &str,
        emotion: Option<&str>,
    ) -> dio_tts::SpeechRequest {
        dio_tts::build_for(
            profile,
            text,
            cue,
            emotion,
            self.model.as_deref(),
            &self.format,
        )
    }

    /// 缓存文件路径。
    #[must_use]
    pub fn cache_file(&self, cache_dir: &Path, body: &serde_json::Value) -> PathBuf {
        let ext = match self.format.as_str() {
            "opus" => "ogg",
            other => other,
        };
        cache_dir.join("tts").join(format!(
            "{}.{ext}",
            dio_tts::cache_key(&self.endpoint, body)
        ))
    }
}

#[cfg(feature = "llm-http")]
impl TtsLane {
    /// 读一句话：先看缓存，没有再请求，请求成功写回缓存（写缓存失败不算失败）。
    ///
    /// # Errors
    ///
    /// 连不上、超时、对方回了非 2xx（带上状态码和对方的话，截到 300 字）、
    /// 回了空内容。
    pub fn speak(
        &self,
        profile: &VoiceProfile,
        text: &str,
        cue: &str,
        cache_dir: Option<&Path>,
    ) -> Result<Audio, String> {
        self.speak_as(profile, text, cue, None, cache_dir)
    }

    /// 同 [`TtsLane::speak`]，按情绪标签选读法；换过的声音失败时退回默认读一次。
    ///
    /// # Errors
    ///
    /// 默认读法也失败。
    pub fn speak_as(
        &self,
        profile: &VoiceProfile,
        text: &str,
        cue: &str,
        emotion: Option<&str>,
        cache_dir: Option<&Path>,
    ) -> Result<Audio, String> {
        let req = self.request_for(profile, text, cue, emotion);
        match self.fetch(&req, cache_dir) {
            Ok(audio) => Ok(audio),
            Err(err) => {
                let plain = profile.plain();
                let base = self.request(&plain, text, "");
                //  声音没换过：失败与哪份声音无关（连不上、超时），再请求一次只是多等。
                if base.body.get("voice") == req.body.get("voice") {
                    return Err(err);
                }
                let tried = req
                    .body
                    .get("voice")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let mut audio = self.fetch(&base, cache_dir)?;
                audio.fallback = Some(format!("「{tried}」没读出来，改用默认声音：{err}"));
                Ok(audio)
            }
        }
    }

    fn fetch(
        &self,
        req: &dio_tts::SpeechRequest,
        cache_dir: Option<&Path>,
    ) -> Result<Audio, String> {
        let mime = mime_for(&self.format).to_owned();
        let cache = cache_dir.map(|d| self.cache_file(d, &req.body));
        let done = |bytes, cached| Audio {
            bytes,
            mime: mime.clone(),
            cached,
            tone: req.tone.clone(),
            emotion: req.emotion.clone(),
            fallback: None,
        };
        if let Some(path) = &cache {
            if let Ok(bytes) = std::fs::read(path) {
                if !bytes.is_empty() {
                    return Ok(done(bytes, true));
                }
            }
        }
        let bytes = self.post(&req.body)?;
        if let Some(path) = &cache {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, &bytes);
        }
        Ok(done(bytes, false))
    }

    /// 发一次请求，不碰缓存。试听用这一条：作者点「试听」就是想听现在的效果。
    ///
    /// # Errors
    ///
    /// 同 [`TtsLane::speak`]。
    pub fn post(&self, body: &serde_json::Value) -> Result<Vec<u8>, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|e| format!("语音一路无法建立连接：{e}"))?;
        let mut request = client
            .post(format!("{}/audio/speech", self.endpoint))
            .json(body);
        if let Some(auth) = self
            .key
            .as_ref()
            .and_then(dio_llm::hub::SecretKey::bearer_header)
        {
            request = request.header(reqwest::header::AUTHORIZATION, auth);
        }
        let response = request.send().map_err(|e| {
            if e.is_timeout() {
                format!("语音合成超时（{} 秒）", self.timeout.as_secs())
            } else {
                format!("连不上语音服务：{e}")
            }
        })?;
        let status = response.status();
        let bytes = response
            .bytes()
            .map_err(|e| format!("语音数据没收全：{e}"))?;
        if !status.is_success() {
            let said: String = String::from_utf8_lossy(&bytes).chars().take(300).collect();
            return Err(format!("语音服务回了 {status}：{said}"));
        }
        if bytes.is_empty() {
            return Err("语音服务回了空内容".to_owned());
        }
        Ok(bytes.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_round_trips_and_empty_deletes() {
        let dir = std::env::temp_dir().join(format!("dio_tts_voice_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_voice(&dir, "char_00000001").unwrap(), None);
        let p = VoiceProfile {
            voice: "米迦勒".into(),
            speed: Some(1.1),
            ..Default::default()
        };
        save_voice(&dir, "char_00000001", Some(&p)).unwrap();
        assert_eq!(load_voice(&dir, "char_00000001").unwrap(), Some(p));
        save_voice(&dir, "char_00000001", Some(&VoiceProfile::default())).unwrap();
        assert_eq!(load_voice(&dir, "char_00000001").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unset_endpoint_is_no_lane() {
        let s = crate::config::Settings::default();
        assert!(TtsLane::from_settings(&s).is_none());
        let s = crate::config::Settings {
            tts_endpoint: Some("http://127.0.0.1:9886/v1/".into()),
            ..crate::config::Settings::default()
        };
        let lane = TtsLane::from_settings(&s).unwrap();
        assert_eq!(lane.endpoint, "http://127.0.0.1:9886/v1");
        assert_eq!(lane.format, "wav");
        assert_eq!(lane.timeout, DEFAULT_TIMEOUT);
    }

    #[test]
    fn the_cache_file_follows_the_request() {
        let lane = TtsLane {
            endpoint: "http://h/v1".into(),
            model: None,
            format: "opus".into(),
            timeout: DEFAULT_TIMEOUT,
            key: None,
        };
        let a = VoiceProfile {
            voice: "a".into(),
            ..Default::default()
        };
        let b = VoiceProfile {
            voice: "b".into(),
            ..Default::default()
        };
        let dir = Path::new("/c");
        let fa = lane.cache_file(dir, &lane.request(&a, "你好。", "").body);
        let fb = lane.cache_file(dir, &lane.request(&b, "你好。", "").body);
        assert_ne!(fa, fb);
        assert_eq!(fa.extension().unwrap(), "ogg");
        assert!(fa.starts_with("/c/tts"));
    }

    #[test]
    fn the_emotion_picks_the_voice_in_the_request() {
        let lane = TtsLane {
            endpoint: "http://h/v1".into(),
            model: None,
            format: "wav".into(),
            timeout: DEFAULT_TIMEOUT,
            key: None,
        };
        let mut p = VoiceProfile {
            voice: "mikael/neutral".into(),
            ..Default::default()
        };
        p.emotions.insert(
            "anger".into(),
            dio_tts::EmotionReading {
                voice: Some("mikael/anger".into()),
                ..Default::default()
            },
        );
        let req = lane.request_for(&p, "走。", "", Some("anger"));
        assert_eq!(req.body["voice"], "mikael/anger");
        assert_eq!(req.emotion.as_deref(), Some("anger"));
        assert_eq!(
            lane.request_for(&p, "走。", "", Some("fear")).body["voice"],
            "mikael/neutral"
        );
    }
}
