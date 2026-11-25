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
//! Deliberately **not** the OpenAI `tool_calls` API. Our backends are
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
/// [`ENV_MAX_TOOL_ITERATIONS`] overrides this default).
pub const MAX_TOOL_ITERATIONS: usize = 3;

/// How many tool calls survive from one model message.
///
/// Calls beyond this are dropped silently; the results section tells the model
/// which calls were answered, so a dropped call is visible as a missing entry.
///
/// Use [`max_tool_calls_per_iteration`] to read the configured value (env var
/// [`ENV_MAX_TOOL_CALLS`] overrides this default).
pub const MAX_TOOL_CALLS_PER_ITERATION: usize = 4;

/// Environment variable overriding [`MAX_TOOL_ITERATIONS`].
///
/// The name the Tauri settings page writes into `env.conf`, so the tool budget
/// a user sets in the app is the one the next `diorama chat` process spends.
/// Worth overriding because the shipped number is a guess about a model's
/// manners, not a law: a provider that queries once per turn wants a longer
/// leash, and one that loops wants a shorter and cheaper one.
pub const ENV_MAX_TOOL_ITERATIONS: &str = "DIORAMA_MAX_TOOL_ITERATIONS";

/// Environment variable overriding [`MAX_TOOL_CALLS_PER_ITERATION`].
///
/// Present for the same reason [`ENV_MAX_TOOL_ITERATIONS`] is, and settable
/// from the same place. The cap is what a runaway model hits first, so the
/// person paying for the calls should own it.
pub const ENV_MAX_TOOL_CALLS: &str = "DIORAMA_MAX_TOOL_CALLS";

/// Get the max tool iterations from [`ENV_MAX_TOOL_ITERATIONS`],
/// falling back to [`MAX_TOOL_ITERATIONS`] if absent or unparseable.
pub fn max_tool_iterations() -> usize {
    parse_max_tool_iterations(crate::config::env_conf_value(ENV_MAX_TOOL_ITERATIONS))
}

fn parse_max_tool_iterations(raw: Option<String>) -> usize {
    raw.and_then(|s| s.parse().ok())
        .unwrap_or(MAX_TOOL_ITERATIONS)
}

/// Get the max tool calls per iteration from [`ENV_MAX_TOOL_CALLS`],
/// falling back to [`MAX_TOOL_CALLS_PER_ITERATION`] if absent or unparseable.
///
/// Read by [`parse_tool_calls`], which is what the chat loop, the director and
/// the state role call — none of them carries a `Settings` down to that point,
/// so this is the one pacing knob still resolved from the surroundings rather
/// than handed over as data. Until that threading happens, the honest
/// consequence is that a test exercising more calls than the machine's saved
/// number sees them trimmed; the parse tests above therefore use
/// [`parse_tool_calls_with_limit`] and pin the constant themselves.
pub fn max_tool_calls_per_iteration() -> usize {
    parse_max_tool_calls(crate::config::env_conf_value(ENV_MAX_TOOL_CALLS))
}

fn parse_max_tool_calls(raw: Option<String>) -> usize {
    raw.and_then(|s| s.parse().ok())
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

/// Parse the tool calls out of one model message, with the shipped budget.
///
/// The budget is the configured one — [`max_tool_calls_per_iteration`], read
/// from `env.conf` first and the process environment after. A caller that must
/// be independent of what the machine happens to have saved uses
/// [`parse_tool_calls_with_limit`] and hands the number in.
///
/// A line is a tool call when it starts (after whitespace) with `{"tool":`.
/// Lines that fail to parse are left alone — they are ordinary prose that
/// happens to look like JSON, and a model quoting the syntax in dialogue must
/// not have its words eaten. Only unambiguous calls count.
///
/// At most [`MAX_TOOL_CALLS_PER_ITERATION`] calls are returned; the rest are
/// dropped.
pub fn parse_tool_calls(text: &str) -> Vec<ToolCall> {
    parse_tool_calls_with_limit(text, max_tool_calls_per_iteration())
}

/// The same parse with the per-message budget as an argument.
///
/// This exists because a test of *parsing* cannot afford the ambient version:
/// under [`parse_tool_calls`], a machine whose `env.conf` held
/// `DIORAMA_MAX_TOOL_CALLS="2"` — a number its owner typed into a box on
/// purpose — turned the assertion that a runaway message yields four calls into
/// a failure that mentions nothing about the setting behind it. The production
/// callers below still read the configuration; the tests hand over the constant.
pub fn parse_tool_calls_with_limit(text: &str, max_calls: usize) -> Vec<ToolCall> {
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
        if calls.len() >= max_calls {
            break;
        }
    }
    calls
}

/// Remove tool-call syntax from a model message, leaving the prose.
///
/// Used on the *final* reply so the character's recorded utterance never
/// contains protocol. Non-tool lines, including lines that merely resemble
/// the syntax, pass through untouched.
///
/// # Why position cannot decide this
///
/// The first version of this scrubber matched a line that *starts* with
/// `{"tool":`, and a real run leaked 240 of 866 turns through it. Models do not
/// put the call on its own line: they narrate, then call, in one breath —
///
/// ```text
/// 我看看自己现在的状态。{"tool": "get_own_state", "args": {"target_id": "char_00000101"}}
/// ```
///
/// A line-prefix matcher cannot see that, so the JSON was recorded as something
/// the character said, written to `turns`, and later extracted into long-term
/// memory as dialogue — where it fed every future turn. Making the model
/// well-behaved is not an option: the request body carries no `tools` field, so
/// the prompt example is the entire contract, and how the model punctuates it is
/// not ours to dictate.
///
/// So the decision is made on **structure**, not position: scan the whole text
/// for a JSON object, and cut out the ones that are protocol by shape. Where
/// the object sat, how it was indented, and whether it shared a line with
/// speech are all irrelevant by construction.
///
/// # Why the evidence rule is a recognised form, not a position
///
/// A block counts as protocol only when it carries a machine form this build
/// can recognise on sight. That holds for the JSON objects below and for the
/// foreign-dialect tags the next layer handles, and for the same reason: a
/// character may legitimately talk *about* markup or about a tool, and eating
/// that would delete dialogue. Anything that is not a recognised machine form
/// is the character speaking — the rule fails safe.
///
/// # What is deliberately *not* here
///
/// [`parse_tool_calls`] still requires the call to open its line. An inline
/// call is therefore removed from the reply without being executed, which is no
/// loss: before this change it was not executed either, it was just recorded as
/// speech as well. Widening the executor's grammar is a separate question from
/// keeping protocol out of the transcript, and conflating them would make the
/// transcript guarantee depend on the executor accepting a shape.
pub fn strip_tool_lines(text: &str) -> String {
    let after_json = strip_json_tool_objects(text);
    strip_foreign_tool_protocol(&after_json)
}

/// Cut out every embedded JSON object that has the **shape of a tool call**.
///
/// Structure-based, so where the object sits in the text is not consulted. An
/// object is cut only when it **parses** and carries both a name field and an
/// arguments field (see [`is_protocol_call_object`]): a lookalike that fails to
/// parse, or an object with only one of the two, is the character speaking and
/// stays.
///
/// A cut takes the run of spaces immediately before it with it. Those spaces
/// were the model's separation between narration and call, and leaving them
/// behind puts a gap at the end of a sentence the character finished — which
/// then lands in `turns` verbatim.
///
/// A line emptied by a cut is dropped rather than left blank: a leftover empty
/// line is a paragraph break nobody wrote, and it is one more artifact of the
/// protocol in the character's voice.
fn strip_json_tool_objects(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // Line indices a cut touched, so the blank-line cleanup can be limited to
    // lines that lost their content to a call and leave authored blank lines —
    // which are a real pause in a turn — alone.
    let mut cut_lines: Vec<usize> = Vec::new();
    let mut line = 0usize;
    let mut i = 0usize;

    while i < text.len() {
        let rest = &text[i..];
        let Some(c) = rest.chars().next() else {
            break;
        };

        if c == '{' {
            if let Some(end) = json_object_end(text, i) {
                // Only a parseable object can be a call. A failed parse leaves
                // the character mid-sentence (`{"tool": 是啥}`) and the scan
                // resumes one character in, so a real call later in the same
                // line is still found.
                if let Ok(value) = serde_json::from_str::<Value>(&text[i..end]) {
                    if is_protocol_call_object(&value) {
                        while out.ends_with(' ') {
                            out.pop();
                        }
                        cut_lines.push(line);
                        i = end;
                        continue;
                    }
                    // A parsed object that is not a call: skip its whole body
                    // rather than rescanning inside it. Whatever is nested in an
                    // argument value is that argument, not a call of ours. The
                    // body is still the character's, so it is carried over.
                    out.push_str(&text[i..end]);
                    i = end;
                    continue;
                }
            }
        }

        if c == '\n' {
            line += 1;
        }
        out.push(c);
        i += c.len_utf8();
    }

    drop_emptied_lines(&out, &cut_lines)
}

/// The byte just past the JSON object that opens at `start`.
///
/// Brace depth with string and escape awareness, because a `}` or `{` inside a
/// string value is text: an argument quoting JSON would otherwise close the
/// object early and leave a tail of protocol behind. `None` when the object
/// never closes — a truncated call, which the caller treats as prose rather
/// than guessing where the author meant it to end.
fn json_object_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (offset, c) in text[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset + c.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether this parsed object has the **shape of a tool call**, independent of
/// whether the named tool is one this build has.
///
/// The signature is the pairing, not either key alone: a name field
/// (`tool`/`function`/`name`) with a string value **and** an arguments field
/// (`args`/`arguments`/`parameters`). A bare `{"tool": "锤子"}` is a character
/// writing JSON about a tool; `{"tool": "send_email", "args": {…}}` is a call
/// to a tool this build may not have. Requiring the pair is what keeps the
/// first in the transcript while still catching the second.
fn is_protocol_call_object(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    let names_the_call = ["tool", "function", "name"]
        .iter()
        .any(|key| obj.get(*key).and_then(Value::as_str).is_some());
    let carries_arguments = ["args", "arguments", "parameters"]
        .iter()
        .any(|key| obj.contains_key(*key));
    names_the_call && carries_arguments
}

/// Drop lines a cut emptied, and trim the tail of the lines it touched.
///
/// Scoped to the cut lines on purpose: a reply the model wrote with a blank line
/// in it means a pause, and a scrubber that tidies prose is a scrubber that can
/// eat prose.
fn drop_emptied_lines(text: &str, cut_lines: &[usize]) -> String {
    let mut kept: Vec<&str> = Vec::with_capacity(8);
    for (index, line) in text.lines().enumerate() {
        if !cut_lines.contains(&index) {
            kept.push(line);
            continue;
        }
        let trimmed = line.trim_end();
        if !trimmed.is_empty() {
            kept.push(trimmed);
        }
    }
    // `lines()` drops a trailing newline, so a reply that ended in one comes
    // back without it. A recorded turn's trailing newline is not worth a
    // second mechanism to preserve, and no reader of a character's speech
    // distinguishes the two.
    kept.join("\n")
}

/// Remove tool-call syntax written in a dialect other than ours.
///
/// A model that was trained on some other protocol (OpenAI-style `<tool_call>`,
/// Hermes/function-calling `<tool_call><function=NAME>`, …) will emit that
/// protocol when shown only an example of ours. Because this loop carries no
/// `tools` field, the prompt example is the *entire* contract the model has,
/// so it falls back on whatever dialect it knows best. Our JSON matcher sees
/// nothing in those, and the raw protocol is recorded as the character's line
/// and later extracted as dialogue — a self-sustaining corruption.
///
/// A block counts as protocol on a **machine signature**, independent of
/// whether the named tool is one this build has: the opener must be
/// `<tool_call` (a keyword no in-world tag borrows) or `<function=` (the
/// `key=value` attribute form — a character writing markup writes
/// `<function>…</function>`, never `function=…`). A bare `<function>` or
/// `<信件>` is the character speaking and is left untouched.
/// Drop the invisible characters a model may slip into a tag.
///
/// U+200B (zero-width space) is the one that actually showed up inside
/// `<tool_call>`, but the whole zero-width family plus the BOM and the
/// directional marks go: none of them carry meaning in a protocol tag, and each
/// one is a way for a dialect to slip past a matcher that wanted it.
fn strip_invisible(s: &str) -> String {
    s.chars().filter(|c| !is_invisible(*c)).collect()
}

/// Whether this character is one of the invisible marks a model slips into a
/// protocol tag.
///
/// Asked per character rather than re-listed at each call site, because the
/// stripper and the offset mapper must agree on exactly which bytes disappear:
/// if they disagreed, a mapped offset would point into the middle of a
/// character and the cut would corrupt the prose beside the tag.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}'
            | '\u{feff}' | '\u{00ad}'
    )
}

fn strip_foreign_tool_protocol(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;

    while i < lines.len() {
        let clean = strip_invisible(lines[i]);
        let opens = count_protocol_opens(&clean) > 0;

        if !opens {
            out.push(lines[i].to_string());
            i += 1;
            continue;
        }

        // Collect the whole block: opener, body, closer. The tool name in
        // function-call dialects is on an inner line, so the decision cannot be
        // made until the block is read whole.
        //
        // Depth, not "first close": these dialects nest (`<tool_call>` wrapping
        // `<function>`), and stopping at the inner `</function>` leaves the outer
        // `</tool_call>` behind as a stray tag in the character's line — the
        // exact leak this is here to prevent, just one tag smaller.
        let start = i;
        let mut depth = 0i32;
        let mut j = i;
        let mut saw_close = false;
        while j < lines.len() {
            let c = strip_invisible(lines[j]);
            depth += count_protocol_opens(&c) - count_protocol_closes(&c);
            if depth <= 0 {
                saw_close = true;
                break;
            }
            j += 1;
        }
        // Unterminated block: swallow to end of text. A truncated tool call is
        // still a tool call, and leaving its tail behind is how a half-emitted
        // argument block becomes a paragraph of nonsense in the transcript.
        let end = if saw_close { j + 1 } else { lines.len() };

        if start + 1 == end {
            // The whole block sat on one line, so the line is not the block.
            //
            // Models do not reserve a line for the call any more than they
            // reserve one for the JSON — a model that narrates and calls in one
            // breath emits `<tool_call>…</tool_call>` mid-sentence too.
            // Dropping the line would drop the sentence around it, which is the
            // mirror image of the leak this scrubber exists to stop: dialogue
            // destroyed by protocol rather than protocol recorded as dialogue.
            //
            // Only the tag span goes. What the character said on either side of
            // it stays, in order. A line the cut emptied is dropped; an authored
            // blank line is a pause and stays — the same rule the JSON layer's
            // `drop_emptied_lines` follows.
            let cut = cut_inline_block(lines[start]);
            if !cut.trim().is_empty() {
                out.push(cut);
            }
        } else {
            // A block that owns its lines takes them with it; the character
            // never said them.
        }
        i = end;
    }

    out.join("\n")
}

/// Remove a protocol block that shares its line with prose, keeping the prose.
///
/// # Why the offsets are mapped rather than reused
///
/// The tags are found in a zero-width-stripped copy, because the observed
/// sample carries a zero-width space inside `<tool_call>` — the model slips one
/// in, and that is the whole reason this layer exists. A stripped copy is
/// *shorter* than the line, so its byte offsets cannot be used to slice the
/// line: doing so cuts a character or two early and leaves tag fragments behind.
/// Every offset therefore carries the position it came from.
fn cut_inline_block(line: &str) -> String {
    let clean = strip_invisible(line);
    // `offsets[n]` is where byte `n` of `clean` sits in `line`. One extra entry
    // maps the end of `clean` to the end of `line`, so a span running to the end
    // of the stripped copy does not run past the end of the original.
    //
    // One entry per **byte**, not per character: a reply is mostly CJK, so a
    // character step and a byte step disagree about nearly every offset, and an
    // index built per character would be off by a factor of three on the first
    // hanzi.
    let mut offsets: Vec<usize> = Vec::with_capacity(clean.len() + 1);
    for (at, c) in line.char_indices() {
        if is_invisible(c) {
            continue;
        }
        // `offsets[n]` is where byte `n` of `clean` **starts** in `line`: a
        // 3-byte hanzi at line byte `at` contributes starts `at, at+1, at+2`.
        // (Emitting `at+step` instead recorded the *end* of each byte, so a
        // cut kept the tag's leading `<` whenever the tag followed a
        // multi-byte character.)
        for step in 0..c.len_utf8() {
            offsets.push(at + step);
        }
    }
    offsets.push(line.len());
    debug_assert_eq!(offsets.len(), clean.len() + 1);

    let Some(open_at) = clean
        .find("<tool_call")
        .or_else(|| clean.find("<function="))
    else {
        // No tag in the stripped copy means no tag in the line, so the line is
        // the character's own.
        return line.to_string();
    };
    // `rfind` on the closing tag, for the same reason the marker parsers use
    // one: a dialect can nest, so the *last* closer is the one that ends this
    // block. An unterminated inline block runs to the end of the line, which
    // is what a truncated call written mid-sentence actually is.
    let tail = clean[open_at..]
        .rfind("</tool_call")
        .or_else(|| clean[open_at..].rfind("</function"));
    let end_at = tail
        .map(|at| open_at + at + closing_tag_len(&clean[open_at + at..]))
        .unwrap_or(clean.len());

    let before = line[..offsets[open_at]].trim_end();
    let after = line[offsets[end_at.min(offsets.len() - 1)]..].trim_start();
    format!("{before}{after}")
}

/// The byte length of the closing tag starting at the front of `s`.
///
/// The dialects disagree on where the name ends (`</tool_call>` versus
/// `</tool_call >`), so the length is measured to the tag's own `>` rather than
/// assumed, and a tag with no `>` falls back to the whole remainder.
fn closing_tag_len(s: &str) -> usize {
    s.find('>').map_or(s.len(), |at| at + 1)
}

/// How many protocol **openers** a line carries.
///
/// Counted, not merely detected: a line can open a dialect block and close a
/// nested one (`<tool_call><function=x></function>`), and the depth must see
/// that difference. A boolean presence test reads such a line as balanced, so
/// the block boundary lands one line late and the line after a single-line
/// block is swallowed.
fn count_protocol_opens(line: &str) -> i32 {
    // `<function=` (with the `key=value` attribute) is machine syntax; a bare
    // `<function>` is an in-world noun tag and must survive.
    line.matches("<tool_call").count() as i32 + line.matches("<function=").count() as i32
}

/// How many protocol **closers** a line carries. See [`count_protocol_opens`].
fn count_protocol_closes(line: &str) -> i32 {
    line.matches("</tool_call").count() as i32 + line.matches("</function>").count() as i32
}

/// Render the tools section that gets appended to a prompt.
///
/// Bilingual-ready: the section is Chinese today; the wording is kept in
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
        let calls = parse_tool_calls_with_limit(
            "前面是台词\n{\"tool\": \"recall_memories\", \"args\": {\"query\": \"那把刀\"}}\n",
            MAX_TOOL_CALLS_PER_ITERATION,
        );
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "recall_memories");
        assert_eq!(calls[0].arg_str("query"), Some("那把刀"));
    }

    #[test]
    fn parses_multiple_calls_across_lines() {
        let text = "{\"tool\": \"a\", \"args\": {}}\n普通文本\n{\"tool\": \"b\", \"args\": {}}";
        let calls = parse_tool_calls_with_limit(text, MAX_TOOL_CALLS_PER_ITERATION);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "a");
        assert_eq!(calls[1].name, "b");
    }

    #[test]
    fn missing_args_defaults_to_empty() {
        let calls = parse_tool_calls_with_limit(
            "{\"tool\": \"perceive_nearby\"}",
            MAX_TOOL_CALLS_PER_ITERATION,
        );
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
    fn a_call_shaped_object_in_prose_is_stripped_though_the_executor_ignores_it() {
        // A character quoting the syntax inside dialogue: the shape is a call, so
        // the scrubber cuts it — but the executor still refuses the unknown name,
        // so nothing was run either. The transcript guarantee does not depend on
        // the executor accepting the shape.
        let text = "他说：{\"tool\": \"不是真的调用\", \"args\": {}} 然后笑了。";
        assert!(parse_tool_calls(text).is_empty());
        let cleaned = strip_tool_lines(text);
        assert!(
            !cleaned.contains("不是真的调用"),
            "call shape leaked: {cleaned}"
        );
        assert!(
            cleaned.contains("他说：") && cleaned.contains("然后笑了。"),
            "prose lost: {cleaned}"
        );
    }

    #[test]
    fn mid_line_json_is_not_a_call() {
        let text = "台词 {\"tool\": \"a\", \"args\": {}} 继续台词";
        assert!(
            parse_tool_calls(text).is_empty(),
            "line must START with the JSON"
        );
    }

    /// A model trained on some other tool protocol will emit *that* protocol
    /// when we only show it an example of ours. The dialects are endless, so
    /// this cannot be fixed by teaching a second one — the reply must be
    /// scrubbed of tool syntax in any dialect before it is recorded as speech.
    ///
    /// Observed in a real run: the reply carried an XML-ish tool call
    /// (`<tool_call><function=perceive_nearby>…`) straight into the
    /// transcript, where it became a turn the character supposedly said and
    /// was then extracted into memory as dialogue. Once written, that
    /// pollution is self-sustaining, so the cost of missing a dialect is
    /// permanent.
    #[test]
    fn a_foreign_tool_dialect_is_scrubbed_from_the_reply() {
        let text =
            "我四下看了看。\n<tool_call>\n<function=perceive_nearby>\n</function>\n</tool_call>";
        let cleaned = strip_tool_lines(text);
        assert!(
            !cleaned.contains("tool_call") && !cleaned.contains("function="),
            "tool protocol reached the character\'s speech: {cleaned}"
        );
        assert!(
            cleaned.contains("我四下看了看。"),
            "prose was lost: {cleaned}"
        );
    }

    /// Scrubbing must not eat the character\'s own words.
    ///
    /// The risk in a dialect-agnostic scrubber is over-reach: a model that
    /// *talks about* markup, or a character reading a letter that contains
    /// angle brackets, must keep its line. Only a block carrying a machine
    /// signature is protocol.
    #[test]
    fn markup_in_prose_is_not_scrubbed() {
        let text = "（他念着信上的字）<信件>父亲大人安好</信件>";
        assert_eq!(
            strip_tool_lines(text),
            text,
            "a character quoting markup is speaking, not calling a tool"
        );
    }

    /// The `function=` attribute is the machine signature, and it condemns the
    /// block even when the tool is one this build does not have: no in-world
    /// character writes `function=…` inside a tag, so a hallucinated tool name
    /// is still protocol, not speech.
    #[test]
    fn a_block_with_function_attribute_is_stripped_even_when_the_tool_is_unknown() {
        let text = "（她低声）<function=send_email>寄给远方</function>";
        assert_eq!(strip_tool_lines(text), "（她低声）");
    }

    /// The flip side: a bare `<function>` tag — no `=` attribute — is an
    /// in-world noun tag, exactly like `<信件>`. It must survive.
    #[test]
    fn a_bare_function_tag_without_attribute_is_kept_as_prose() {
        let text = "（他翻着笔记）<function>解析几何</function>这一章。";
        assert_eq!(strip_tool_lines(text), text);
    }

    /// A single-line block must not swallow the line after it: its depth hits
    /// zero on the opening line, and the boundary has to land there.
    #[test]
    fn a_single_line_block_does_not_swallow_the_next_line() {
        let text = "<tool_call>x</tool_call>\n她笑了。";
        assert_eq!(strip_tool_lines(text), "她笑了。");
    }

    /// Same for the `function=` dialect, mid-sentence.
    #[test]
    fn a_single_line_function_block_does_not_swallow_the_next_line() {
        let text = "（她低声）<function=send_email>寄给远方</function>\n她笑了。";
        assert_eq!(strip_tool_lines(text), "（她低声）\n她笑了。");
    }

    /// An authored blank line is a pause, not protocol debris: it survives.
    #[test]
    fn an_authored_blank_line_survives() {
        let text = "第一段\n\n第二段";
        assert_eq!(strip_tool_lines(text), text);
    }

    /// The blank lines around a block survive too; only the block's line goes.
    #[test]
    fn blank_lines_around_a_block_survive() {
        let text = "第一段\n\n<tool_call>x</tool_call>\n\n第二段";
        assert_eq!(strip_tool_lines(text), "第一段\n\n\n第二段");
    }

    #[test]
    fn strip_removes_only_real_calls() {
        let text =
            "第一行\n{\"tool\": \"recall_memories\", \"args\": {\"query\": \"x\"}}\n最后一行";
        assert_eq!(strip_tool_lines(text), "第一行\n最后一行");
    }

    // -----------------------------------------------------------------------
    // Where the protocol sits does not decide whether it is protocol
    //
    // The observed leak: a model narrates, then emits the call in the middle of
    // the same sentence — `我看看自己现在的状态。{"tool": …}`. A line-prefix
    // matcher sees no call there, so the JSON is recorded as something the
    // character said, written to `turns`, and extracted into long-term memory
    // as dialogue. 240 of 866 real turns carried protocol this way.
    //
    // The fix is to decide by *structure*, not by position: an embedded JSON
    // object that names a tool this build has is protocol wherever it appears,
    // and everything around it stays speech.
    // -----------------------------------------------------------------------

    /// The exact shape that leaked: a call after a sentence, on one line.
    #[test]
    fn a_call_inside_a_sentence_is_stripped_and_the_sentence_survives() {
        let text = "我看看自己现在的状态。\
             {\"tool\": \"get_own_state\", \"args\": {\"target_id\": \"char_00000101\"}}";
        let cleaned = strip_tool_lines(text);
        assert_eq!(cleaned, "我看看自己现在的状态。", "the prose must survive");
        assert!(!cleaned.contains("\"tool\""), "protocol reached the speech");
    }

    /// A call at the end of a line, after the narration.
    #[test]
    fn a_call_at_the_end_of_a_line_is_stripped() {
        let text = "她四下看了看。 {\"tool\": \"perceive_nearby\", \"args\": {}}";
        assert_eq!(strip_tool_lines(text), "她四下看了看。");
    }

    /// A call after a bracketed stage direction — the shape the RP prompt makes
    /// most natural, because the character is mid-action when it calls.
    #[test]
    fn a_call_after_a_stage_direction_is_stripped() {
        let text = "（她烦躁地搅动着碗）\
             {\"tool\": \"set_own_emotional_state\", \"args\": {\"emotional_state\": \"烦躁\"}}\
             她没抬头。";
        let cleaned = strip_tool_lines(text);
        assert_eq!(cleaned, "（她烦躁地搅动着碗）她没抬头。", "got: {cleaned}");
    }

    /// Two calls on one line. A line-oriented pass can only ever remove the
    /// whole line or none of it, so this is the case that proves the pass is no
    /// longer line-oriented at all.
    #[test]
    fn two_calls_on_one_line_are_both_stripped() {
        let text = "先看四周，再回忆。\
             {\"tool\": \"perceive_nearby\", \"args\": {}}\
             {\"tool\": \"recall_memories\", \"args\": {\"query\": \"刀\"}}\
             她想。";
        let cleaned = strip_tool_lines(text);
        assert_eq!(cleaned, "先看四周，再回忆。她想。", "got: {cleaned}");
    }

    /// A call on its own line must leave no blank line behind: a leftover `""`
    /// is a paragraph break the character never intended, and it lands in
    /// `turns` as one.
    #[test]
    fn a_call_on_its_own_line_leaves_no_blank_line() {
        let text =
            "第一行\n{\"tool\": \"recall_memories\", \"args\": {\"query\": \"x\"}}\n最后一行";
        assert_eq!(strip_tool_lines(text), "第一行\n最后一行");
    }

    /// Indentation does not save a protocol, and neither does a single leading
    /// space: the model indents when it is writing a block of speech.
    #[test]
    fn an_indented_call_is_stripped() {
        let text = "  {\"tool\": \"get_own_card\", \"args\": {}}";
        assert_eq!(strip_tool_lines(text), "");
    }

    /// The character is *talking about* the syntax. `是啥` is not JSON, so
    /// there is no object here and nothing to remove — over-reach here would
    /// delete a line of the character's speech.
    #[test]
    fn prose_that_mentions_the_syntax_without_being_it_is_kept() {
        let text = "{\"tool\": 是啥}";
        assert_eq!(strip_tool_lines(text), text);
    }

    /// A well-formed object with the call shape is stripped even when the tool
    /// is one this build does not have: the shape, not the name, is the
    /// evidence. (A character talking about a tool writes prose; a
    /// `{"tool": …, "args": …}` object is a call.)
    #[test]
    fn an_embedded_object_with_call_shape_is_stripped_even_when_the_tool_is_unknown() {
        let text = "她说：{\"tool\": \"send_letter\", \"args\": {\"to\": \"母亲\"}} 然后笑了。";
        let cleaned = strip_tool_lines(text);
        assert!(
            !cleaned.contains("send_letter"),
            "unknown-tool call shape leaked: {cleaned}"
        );
        assert!(
            cleaned.contains("她说：") && cleaned.contains("然后笑了。"),
            "prose lost: {cleaned}"
        );
    }

    /// The pair is what condemns: a name field alone, with no arguments field,
    /// is a character writing JSON about a tool, not a call to one.
    #[test]
    fn an_object_without_call_shape_is_kept() {
        let text = "他取出{\"tool\": \"锤子\"}掂了掂。";
        assert_eq!(strip_tool_lines(text), text);
    }

    /// A known tool name in ordinary prose is not protocol. Only an object that
    /// *parses* is ever cut.
    #[test]
    fn a_known_tool_name_in_prose_is_kept() {
        let text = "她想，也许该 recall_memories 了。";
        assert_eq!(strip_tool_lines(text), text);
    }

    /// The two layers compose: a foreign dialect is scrubbed even when it is
    /// embedded in a sentence, and a JSON call is scrubbed even when it is not
    /// on its own line. Neither pass may eat the other's speech.
    #[test]
    fn both_dialects_are_scrubbed_from_the_same_sentence() {
        let text = "她看看四周。 <tool_call>\
             <function=perceive_nearby></function></tool_call> \
             我记起来了。{\"tool\": \"recall_memories\", \"args\": {\"query\": \"刀\"}} 真的吗？";
        let cleaned = strip_tool_lines(text);
        assert!(!cleaned.contains("tool_call"), "xml leaked: {cleaned}");
        assert!(!cleaned.contains("\"tool\""), "json leaked: {cleaned}");
        assert!(cleaned.contains("她看看四周。"), "prose lost: {cleaned}");
        assert!(cleaned.contains("真的吗？"), "prose lost: {cleaned}");
    }

    /// The cap trims, and it trims to the number it was handed.
    ///
    /// `parse_tool_calls_with_limit`, not `parse_tool_calls`: the wrapper reads
    /// `DIORAMA_MAX_TOOL_CALLS` from the owner's saved settings, so a test of the
    /// trimming rule run through it would fail on the machine of whoever set that
    /// box — and say nothing about why.
    #[test]
    fn budget_caps_calls_per_iteration() {
        let mut text = String::new();
        for i in 0..10 {
            text.push_str(&format!("{{\"tool\": \"t{i}\", \"args\": {{}}}}\n"));
        }
        assert_eq!(
            parse_tool_calls_with_limit(&text, MAX_TOOL_CALLS_PER_ITERATION).len(),
            MAX_TOOL_CALLS_PER_ITERATION
        );
        assert_eq!(parse_tool_calls_with_limit(&text, 2).len(), 2);
        // Fewer calls than the budget: nothing is trimmed, nothing is invented.
        assert_eq!(parse_tool_calls_with_limit(&text, 99).len(), 10);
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
    fn max_tool_iterations_parses_the_configured_value() {
        assert_eq!(parse_max_tool_iterations(Some("5".to_owned())), 5);
    }

    #[test]
    fn max_tool_iterations_invalid_value_uses_default() {
        assert_eq!(
            parse_max_tool_iterations(Some("not_a_number".to_owned())),
            MAX_TOOL_ITERATIONS
        );
    }

    #[test]
    fn max_tool_calls_parses_the_configured_value() {
        assert_eq!(parse_max_tool_calls(Some("7".to_owned())), 7);
    }

    #[test]
    fn max_tool_calls_invalid_value_uses_default() {
        assert_eq!(
            parse_max_tool_calls(Some("xyz".to_owned())),
            MAX_TOOL_CALLS_PER_ITERATION
        );
    }

    #[test]
    fn an_absent_knob_uses_default_iterations() {
        assert_eq!(
            parse_max_tool_iterations(None),
            MAX_TOOL_ITERATIONS,
            "no file line and no exported variable must not mean zero"
        );
    }

    #[test]
    fn an_absent_knob_uses_default_calls() {
        assert_eq!(
            parse_max_tool_calls(None),
            MAX_TOOL_CALLS_PER_ITERATION,
            "no file line and no exported variable must not mean zero"
        );
    }
}
