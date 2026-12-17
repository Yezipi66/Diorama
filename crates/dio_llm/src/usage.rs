//! 按通道记录接口返回的 usage，含前缀缓存命中数。
//!
//! # 为什么有它
//!
//! 一个用户回合会走好几条通道（对话、导演、结算、记录……），每条都按自己的
//! 视角拼一份提示词。钱花在哪条通道、前缀缓存实际命中了多少，只有接口回来的
//! `usage` 说得清；凭提示词顺序推断命中率是猜。
//!
//! # 怎么开
//!
//! 设 `DIORAMA_USAGE_LOG=<文件路径>`，每次成功的调用往这个文件追加一行 JSON：
//!
//! ```text
//! {"ts":1765958400,"lane":"chat","model":"sensenova-6.9-flash","streamed":false,
//!  "prompt_tokens":5321,"cached_tokens":4864,"completion_tokens":212,"reasoning_tokens":null}
//! ```
//!
//! 不设就什么也不写，也不读环境以外的任何东西。只记数字：不记提示词、不记
//! 回复、不记密钥。写失败只在 stderr 说一声，不影响这次调用。
//!
//! # 各家字段不一样
//!
//! 缓存命中数在 OpenAI / OpenRouter / 智谱是 `prompt_tokens_details.cached_tokens`，
//! DeepSeek 是 `prompt_cache_hit_tokens`，Anthropic 兼容口是
//! `cache_read_input_tokens`。都认；都没有就记 `null`——「接口没说」和「命中 0」
//! 是两回事，不能混。

use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};

/// 打开 usage 日志的环境变量：值是要追加写入的文件路径。
pub const ENV_USAGE_LOG: &str = "DIORAMA_USAGE_LOG";

/// 一次调用的 token 用量。每个字段都可能缺：接口没给就是 `None`。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// 输入 token 总数（含命中缓存的部分）。
    pub prompt_tokens: Option<u64>,
    /// 输入里命中前缀缓存的 token 数。
    pub cached_tokens: Option<u64>,
    /// 输出 token 数（含思考部分）。
    pub completion_tokens: Option<u64>,
    /// 输出里属于思考过程的 token 数。
    pub reasoning_tokens: Option<u64>,
}

impl Usage {
    /// 四个字段都没有：等于接口什么也没报。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn first_u64(value: &Value, pointers: &[&str]) -> Option<u64> {
    pointers
        .iter()
        .find_map(|p| value.pointer(p).and_then(Value::as_u64))
}

/// 从一份响应体（或一个 SSE 事件）里读出 `usage`。没有 `usage` 对象就是 `None`。
#[must_use]
pub fn parse_usage(response: &Value) -> Option<Usage> {
    let usage = response.get("usage").filter(|u| u.is_object())?;
    let parsed = Usage {
        prompt_tokens: first_u64(usage, &["/prompt_tokens", "/input_tokens"]),
        cached_tokens: first_u64(
            usage,
            &[
                "/prompt_tokens_details/cached_tokens",
                "/prompt_cache_hit_tokens",
                "/cache_read_input_tokens",
                "/input_tokens_details/cached_tokens",
            ],
        ),
        completion_tokens: first_u64(usage, &["/completion_tokens", "/output_tokens"]),
        reasoning_tokens: first_u64(
            usage,
            &[
                "/completion_tokens_details/reasoning_tokens",
                "/output_tokens_details/reasoning_tokens",
            ],
        ),
    };
    (!parsed.is_empty()).then_some(parsed)
}

/// 一行日志的内容。拆出来是为了不碰文件也能测。
#[must_use]
pub fn usage_line(ts: u64, lane: &str, model: &str, streamed: bool, usage: &Usage) -> String {
    json!({
        "ts": ts,
        "lane": lane,
        "model": model,
        "streamed": streamed,
        "prompt_tokens": usage.prompt_tokens,
        "cached_tokens": usage.cached_tokens,
        "completion_tokens": usage.completion_tokens,
        "reasoning_tokens": usage.reasoning_tokens,
    })
    .to_string()
}

/// 往 `path` 追加一行。
pub fn append_usage(
    path: &Path,
    lane: &str,
    model: &str,
    streamed: bool,
    usage: &Usage,
) -> std::io::Result<()> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut line = usage_line(ts, lane, model, streamed, usage);
    line.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line.as_bytes())
}

/// 设了 [`ENV_USAGE_LOG`] 就记一行；没设、或这次没有 usage，什么也不做。
pub fn record(lane: Option<&str>, model: &str, streamed: bool, usage: Option<Usage>) {
    let Some(usage) = usage else { return };
    let Some(path) = std::env::var_os(ENV_USAGE_LOG).filter(|p| !p.is_empty()) else {
        return;
    };
    let lane = lane.unwrap_or("unknown");
    if let Err(e) = append_usage(Path::new(&path), lane, model, streamed, &usage) {
        eprintln!("⚠ usage 日志写入失败：{e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_style_usage_reads_cached_and_reasoning_tokens() {
        let v = json!({"usage": {
            "prompt_tokens": 5000,
            "completion_tokens": 300,
            "prompt_tokens_details": {"cached_tokens": 4096},
            "completion_tokens_details": {"reasoning_tokens": 120}
        }});
        assert_eq!(
            parse_usage(&v),
            Some(Usage {
                prompt_tokens: Some(5000),
                cached_tokens: Some(4096),
                completion_tokens: Some(300),
                reasoning_tokens: Some(120),
            })
        );
    }

    #[test]
    fn deepseek_style_cache_hit_field_is_read() {
        let v = json!({"usage": {
            "prompt_tokens": 2000,
            "completion_tokens": 50,
            "prompt_cache_hit_tokens": 1536,
            "prompt_cache_miss_tokens": 464
        }});
        assert_eq!(parse_usage(&v).and_then(|u| u.cached_tokens), Some(1536));
    }

    #[test]
    fn anthropic_style_fields_are_read() {
        let v = json!({"usage": {
            "input_tokens": 900, "output_tokens": 40, "cache_read_input_tokens": 800
        }});
        let u = parse_usage(&v).unwrap();
        assert_eq!(u.prompt_tokens, Some(900));
        assert_eq!(u.completion_tokens, Some(40));
        assert_eq!(u.cached_tokens, Some(800));
    }

    #[test]
    fn no_cache_field_means_unknown_not_zero() {
        let v = json!({"usage": {"prompt_tokens": 10, "completion_tokens": 2}});
        assert_eq!(parse_usage(&v).unwrap().cached_tokens, None);
    }

    #[test]
    fn missing_or_null_usage_is_none() {
        assert_eq!(parse_usage(&json!({"choices": []})), None);
        assert_eq!(parse_usage(&json!({"usage": null})), None);
        assert_eq!(parse_usage(&json!({"usage": {}})), None);
    }

    #[test]
    fn the_line_carries_numbers_only() {
        let u = Usage {
            prompt_tokens: Some(10),
            cached_tokens: None,
            completion_tokens: Some(3),
            reasoning_tokens: None,
        };
        let line = usage_line(42, "director", "m", true, &u);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ts"], 42);
        assert_eq!(v["lane"], "director");
        assert_eq!(v["streamed"], true);
        assert_eq!(v["prompt_tokens"], 10);
        assert!(v["cached_tokens"].is_null());
        assert_eq!(v.as_object().unwrap().len(), 8);
    }

    #[test]
    fn append_writes_one_line_per_call() {
        let dir = std::env::temp_dir().join(format!("dio_usage_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.jsonl");
        let _ = std::fs::remove_file(&path);
        let u = Usage {
            prompt_tokens: Some(1),
            ..Usage::default()
        };
        append_usage(&path, "chat", "m", false, &u).unwrap();
        append_usage(&path, "state", "m", false, &u).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lanes: Vec<String> = text
            .lines()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["lane"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(lanes, ["chat", "state"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
