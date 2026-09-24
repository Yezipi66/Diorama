//! The tool-call framework every LLM shares (feat/llm-tools Phase 2).
//!
//! None of Diorama's four LLMs could ask a question mid-generation: the Rust
//! side composed a prompt, the model answered once, and if the answer needed
//! facts the prompt did not carry, the model guessed. This module is the
//! vocabulary that changes that — a *line protocol* the model can speak when
//! it wants something executed, and the Rust-side pieces that parse, budget
//! and render it.
//!
//! # The wire format
//!
//! One call per line, JSON, at the start of the line:
//!
//! ```text
//! {"tool": "recall_memories", "args": {"query": "那把刀"}}
//! ```
//!
//! ⭐ Deliberately **not** the OpenAI `tool_calls` API. Our backends are
//! provider-neutral on purpose ([`dio_llm::ChatRole`] carries only the three
//! roles every provider agrees on), and a provider-native tool API would put
//! the protocol inside the transport where a stub or a mock server cannot
//! speak it. A line protocol works on every backend, including the stubs the
//! tests use.
//!
//! # Budget
//!
//! A model that loops on tools is the tool-side version of the runaway
//! director loop (the 20k-calls regression): bounded by
//! [`MAX_TOOL_ITERATIONS`] ask-again rounds and
//! [`MAX_TOOL_CALLS_PER_ITERATION`] calls per round. Extra calls are dropped,
//! not fatal — the model still gets its final answer out.
//!
//! # What is *not* here
//!
//! Execution. Parsing is pure; dispatch lives with each LLM's integration
//! (`chat_tools`, `director_llm`, `state_llm_http`) because what a tool may
//! touch (repo, kernel, queue) differs per caller.

use serde_json::Value;

/// How many ask-again rounds one reply may take before the loop is cut off.
///
/// 3 = the model may query, see results, query again on what it learned, then
/// must answer. The final round's text is used verbatim even if it still
/// contains tool lines (they are stripped, see [`strip_tool_lines`]).
///
/// Use [`max_tool_iterations`] to read the configured value (env var
/// `DIORAMA_MAX_TOOL_ITERATIONS` overrides this default).
pub const MAX_TOOL_ITERATIONS: usize = 3;

/// How many tool calls survive from one model message.
///
/// Calls beyond this are dropped silently; the results section tells the model
/// which calls were answered, so a dropped call is visible as a missing entry.
///
/// Use [`max_tool_calls_per_iteration`] to read the configured value (env var
/// `DIORAMA_MAX_TOOL_CALLS` overrides this default).
pub const MAX_TOOL_CALLS_PER_ITERATION: usize = 4;

/// Get the max tool iterations from `DIORAMA_MAX_TOOL_ITERATIONS` env var,
/// falling back to [`MAX_TOOL_ITERATIONS`] if absent or unparseable.
pub fn max_tool_iterations() -> usize {
    std::env::var("DIORAMA_MAX_TOOL_ITERATIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(MAX_TOOL_ITERATIONS)
}

/// Get the max tool calls per iteration from `DIORAMA_MAX_TOOL_CALLS` env var,
/// falling back to [`MAX_TOOL_CALLS_PER_ITERATION`] if absent or unparseable.
pub fn max_tool_calls_per_iteration() -> usize {
    std::env::var("DIORAMA_MAX_TOOL_CALLS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(MAX_TOOL_CALLS_PER_ITERATION)
}

/// One parsed tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// Which tool. Compared against the registered specs at dispatch time.
    pub name: String,
    /// The arguments object. May be empty; dispatch validates per-tool.
    pub args: serde_json::Map<String, Value>,
}

impl ToolCall {
    /// A string argument, if present and a string.
    pub fn arg_str(&self, key: &str) -> Option<&str> {
        self.args.get(key).and_then(Value::as_str)
    }

    /// A number argument as `usize`, if present and a non-negative integer.
    pub fn arg_usize(&self, key: &str) -> Option<usize> {
        self.args
            .get(key)
            .and_then(Value::as_u64)
            .map(|v| v as usize)
    }

    /// A string-array argument, if present and an array of strings.
    pub fn arg_str_array(&self, key: &str) -> Option<Vec<String>> {
        self.args.get(key).and_then(|v| {
            v.as_array().map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
        })
    }
}

/// The shape of one parameter, for prompt rendering only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// A plain string.
    String,
    /// A number.
    Number,
    /// true/false.
    Bool,
    /// A list of strings.
    StringArray,
}

impl ParamKind {
    /// How the parameter is spelled in the tools section.
    pub fn as_str(self) -> &'static str {
        match self {
            ParamKind::String => "string",
            ParamKind::Number => "number",
            ParamKind::Bool => "boolean",
            ParamKind::StringArray => "string[]",
        }
    }
}

/// One parameter of a tool.
#[derive(Debug, Clone)]
pub struct ParamSpec {
    /// The parameter name as the model spells it.
    pub name: &'static str,
    /// One line of what it means.
    pub description: String,
    /// Whether omitting it is an error.
    pub required: bool,
    /// The value's shape.
    pub kind: ParamKind,
}

/// A tool's name, description and parameters — everything the prompt needs.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    /// The tool name as the model spells it.
    pub name: &'static str,
    /// One line of what it does.
    pub description: String,
    /// Its parameters.
    pub params: Vec<ParamSpec>,
}

impl ToolSpec {
    /// A spec with no parameters.
    pub fn no_params(name: &'static str, description: impl Into<String>) -> Self {
        Self {
            name,
            description: description.into(),
            params: Vec::new(),
        }
    }

    /// A spec with parameters.
    pub fn with_params(
        name: &'static str,
        description: impl Into<String>,
        params: Vec<ParamSpec>,
    ) -> Self {
        Self {
            name,
            description: description.into(),
            params,
        }
    }
}

/// Parse the tool calls out of one model message.
///
/// A line is a tool call when it starts (after whitespace) with `{"tool":`.
/// Lines that fail to parse are left alone — they are ordinary prose that
/// happens to look like JSON, and a model quoting the syntax in dialogue must
/// not have its words eaten. Only unambiguous calls count.
///
/// At most [`MAX_TOOL_CALLS_PER_ITERATION`] calls are returned; the rest are
/// dropped.
/// Parse tool calls from model output text.
///
/// At most [`MAX_TOOL_CALLS_PER_ITERATION`] calls are returned; the rest are
/// dropped.
pub fn parse_tool_calls(text: &str) -> Vec<ToolCall> {
    let mut calls = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("{\"tool\":") {
            continue;
        }
        let Some(value) = serde_json::from_str::<Value>(trimmed).ok() else {
            continue;
        };
        let Some(name) = value.get("tool").and_then(Value::as_str) else {
            continue;
        };
        let args = value
            .get("args")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        calls.push(ToolCall {
            name: name.to_owned(),
            args,
        });
        if calls.len() >= max_tool_calls_per_iteration() {
            break;
        }
    }
    calls
}

/// Remove tool-call lines from a model message, leaving the prose.
///
/// Used on the *final* reply so the character's recorded utterance never
/// contains protocol. Non-tool lines, including lines that merely resemble
/// the syntax, pass through untouched.
pub fn strip_tool_lines(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            // Only strip lines that actually PARSE as a call — a lookalike
            // that fails to parse is dialogue, not protocol.
            if trimmed.starts_with("{\"tool\":") {
                if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                    return value.get("tool").and_then(Value::as_str).is_none();
                }
            }
            true
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render the tools section that gets appended to a prompt.
///
/// ⭐ Bilingual-ready: the section is Chinese today; the wording is kept in
/// one function so a future i18n layer has a single place to swap.
pub fn render_tools_section(specs: &[ToolSpec]) -> String {
    let mut out = String::from(
        "## 可用工具\n\
         需要额外信息时，在回复中单独一行输出 JSON 调用工具，然后停止生成：\n\
         {\"tool\": \"工具名\", \"args\": {...参数...}}\n\
         系统会执行并把结果返回给你，你再继续。最多 3 轮。不要编造工具结果，不要在对话中提及工具。\n\n",
    );
    for spec in specs {
        out.push_str(&format!("- **{}**: {}\n", spec.name, spec.description));
        if !spec.params.is_empty() {
            let parts: Vec<String> = spec
                .params
                .iter()
                .map(|p| {
                    let req = if p.required { "必填" } else { "可选" };
                    format!(
                        "`{}` ({}, {}): {}",
                        p.name,
                        p.kind.as_str(),
                        req,
                        p.description
                    )
                })
                .collect();
            out.push_str(&format!("  参数: {}\n", parts.join("; ")));
        }
    }
    out
}

/// Render one tool result as the segment fed back to the model.
///
/// `ok=false` results carry the error text — the model is told *what* failed
/// so it can decide to fix its call (an error it cannot read is an error it
/// will repeat).
pub fn render_tool_result(call: &ToolCall, ok: bool, result: &str) -> String {
    let status = if ok { "成功" } else { "失败" };
    format!("[工具结果] {} ({status}):\n{result}", call.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_call() {
        let calls = parse_tool_calls(
            "前面是台词\n{\"tool\": \"recall_memories\", \"args\": {\"query\": \"那把刀\"}}\n",
        );
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "recall_memories");
        assert_eq!(calls[0].arg_str("query"), Some("那把刀"));
    }

    #[test]
    fn parses_multiple_calls_across_lines() {
        let text = "{\"tool\": \"a\", \"args\": {}}\n普通文本\n{\"tool\": \"b\", \"args\": {}}";
        let calls = parse_tool_calls(text);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "a");
        assert_eq!(calls[1].name, "b");
    }

    #[test]
    fn missing_args_defaults_to_empty() {
        let calls = parse_tool_calls("{\"tool\": \"perceive_nearby\"}");
        assert_eq!(calls.len(), 1);
        assert!(calls[0].args.is_empty());
    }

    #[test]
    fn malformed_json_line_is_ignored() {
        let calls = parse_tool_calls("{\"tool\": \"recall_memories\", \"args\": ");
        assert!(calls.is_empty(), "a truncated line is prose, not a call");
    }

    #[test]
    fn tool_without_name_field_is_ignored() {
        let calls = parse_tool_calls("{\"tool\": 42, \"args\": {}}");
        assert!(calls.is_empty());
    }

    #[test]
    fn plain_text_produces_no_calls() {
        assert!(parse_tool_calls("你好，我是画师。\n*风声*").is_empty());
    }

    #[test]
    fn lookalike_in_prose_is_not_stripped() {
        // A character quoting the syntax inside dialogue: parses as JSON but
        // has no "tool" string → dialogue, kept everywhere.
        let text = "他说：{\"tool\": \"不是真的调用\", \"args\": {}} 然后笑了。";
        assert!(parse_tool_calls(text).is_empty());
        assert_eq!(strip_tool_lines(text), text);
    }

    #[test]
    fn mid_line_json_is_not_a_call() {
        let text = "台词 {\"tool\": \"a\", \"args\": {}} 继续台词";
        assert!(
            parse_tool_calls(text).is_empty(),
            "line must START with the JSON"
        );
    }

    #[test]
    fn strip_removes_only_real_calls() {
        let text =
            "第一行\n{\"tool\": \"recall_memories\", \"args\": {\"query\": \"x\"}}\n最后一行";
        assert_eq!(strip_tool_lines(text), "第一行\n最后一行");
    }

    #[test]
    fn budget_caps_calls_per_iteration() {
        let mut text = String::new();
        for i in 0..10 {
            text.push_str(&format!("{{\"tool\": \"t{i}\", \"args\": {{}}}}\n"));
        }
        assert_eq!(parse_tool_calls(&text).len(), MAX_TOOL_CALLS_PER_ITERATION);
    }

    #[test]
    fn renders_all_spec_names() {
        let specs = vec![
            ToolSpec::no_params("perceive_nearby", "看看周围有谁"),
            ToolSpec::with_params(
                "recall_memories",
                "搜索记忆",
                vec![ParamSpec {
                    name: "query",
                    description: "关键词".into(),
                    required: true,
                    kind: ParamKind::String,
                }],
            ),
        ];
        let section = render_tools_section(&specs);
        assert!(section.contains("perceive_nearby"));
        assert!(section.contains("recall_memories"));
        assert!(section.contains("query"));
        assert!(section.contains("string"));
        assert!(section.contains("必填"));
    }

    #[test]
    fn tool_result_renders_status_and_payload() {
        let call = ToolCall {
            name: "recall_memories".into(),
            args: serde_json::Map::new(),
        };
        let ok = render_tool_result(&call, true, "无相关记忆");
        assert!(ok.contains("recall_memories"));
        assert!(ok.contains("成功"));
        assert!(ok.contains("无相关记忆"));
        let err = render_tool_result(&call, false, "角色不存在");
        assert!(err.contains("失败"));
    }

    #[test]
    fn arg_accessors_type_check() {
        let call = ToolCall {
            name: "t".into(),
            args: serde_json::json!({
                "s": "文本", "n": 3, "neg": -1, "arr": ["a", "b"], "mixed": [1, "x"]
            })
            .as_object()
            .unwrap()
            .clone(),
        };
        assert_eq!(call.arg_str("s"), Some("文本"));
        assert_eq!(call.arg_usize("n"), Some(3));
        assert_eq!(call.arg_usize("neg"), None, "negative is not a usize");
        assert_eq!(
            call.arg_str_array("arr"),
            Some(vec!["a".into(), "b".into()])
        );
        // mixed arrays keep only the string entries
        assert_eq!(call.arg_str_array("mixed"), Some(vec!["x".into()]));
        assert_eq!(call.arg_str("missing"), None);
    }

    #[test]
    fn max_tool_iterations_from_env_var() {
        std::env::set_var("DIORAMA_MAX_TOOL_ITERATIONS", "5");
        assert_eq!(max_tool_iterations(), 5);
        std::env::remove_var("DIORAMA_MAX_TOOL_ITERATIONS");
    }

    #[test]
    fn max_tool_iterations_invalid_env_var_uses_default() {
        std::env::set_var("DIORAMA_MAX_TOOL_ITERATIONS", "not_a_number");
        assert_eq!(max_tool_iterations(), MAX_TOOL_ITERATIONS);
        std::env::remove_var("DIORAMA_MAX_TOOL_ITERATIONS");
    }

    #[test]
    fn max_tool_calls_from_env_var() {
        std::env::set_var("DIORAMA_MAX_TOOL_CALLS", "7");
        assert_eq!(max_tool_calls_per_iteration(), 7);
        std::env::remove_var("DIORAMA_MAX_TOOL_CALLS");
    }

    #[test]
    fn max_tool_calls_invalid_env_var_uses_default() {
        std::env::set_var("DIORAMA_MAX_TOOL_CALLS", "xyz");
        assert_eq!(max_tool_calls_per_iteration(), MAX_TOOL_CALLS_PER_ITERATION);
        std::env::remove_var("DIORAMA_MAX_TOOL_CALLS");
    }

    #[test]
    fn env_var_absent_uses_default_iterations() {
        std::env::remove_var("DIORAMA_MAX_TOOL_ITERATIONS");
        assert_eq!(max_tool_iterations(), MAX_TOOL_ITERATIONS);
    }

    #[test]
    fn env_var_absent_uses_default_calls() {
        std::env::remove_var("DIORAMA_MAX_TOOL_CALLS");
        assert_eq!(max_tool_calls_per_iteration(), MAX_TOOL_CALLS_PER_ITERATION);
    }
}
