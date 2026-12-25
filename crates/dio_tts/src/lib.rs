//! 语音一路的纯逻辑：角色音色、台词怎么读、发出去的请求长什么样。
//!
//! # 只认 OpenAI 兼容接口
//!
//! 请求体就是 `POST {base}/audio/speech` 的 JSON：`model`、`voice`、`input`、
//! `response_format`、`speed`、`instructions`。别家的扩展字段（Aurivox 的
//! `language`、`engine_params` 之类）一律放进音色的「透传参数」，这一层不认识
//! 任何一家，也不为哪一家开专门的字段。
//!
//! # 这里没有网络
//!
//! 发请求、存缓存文件、读密钥在 `dio_app::tts_lane`。这个 crate 只回答三件事：
//! 一句台词里哪些字该读（[`script`]）、用哪份音色读（[`profile`]）、请求体和
//! 缓存键是什么（[`request`]）。

#![forbid(unsafe_code)]

pub mod profile;
pub mod request;
pub mod script;

pub use profile::{EmotionReading, ToneVariant, VoiceProfile};
pub use request::{build, build_for, cache_key, SpeechRequest};
pub use script::{segments, Segment};
