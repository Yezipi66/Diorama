//! Parsing the write model's reply.
//!
//! Treats the reply as **untrusted input**. Every failure mode here is a normal
//! operating condition, not an exception: models emit code fences, add prose
//! around JSON, invent enum values, and return one more category than asked.
//! Each of those must produce a typed [`WriteModelError`] the caller can
//! degrade on — never a panic, and never a silently "repaired" value that looks
//! like a real decision.

use serde::Deserialize;

use crate::category;
use crate::writer::{SkipReason, WorthVerdict, WriteJudgment, WriteModelError};

#[derive(Debug, Deserialize)]
struct RawReply {
    record: bool,
    #[serde(default)]
    skip_reason: Option<String>,
    #[serde(default)]
    categories: Vec<String>,
}

/// Strip a Markdown code fence if the model wrapped its JSON in one, and trim
/// any prose before the first `{` / after the last `}`.
///
/// This is tolerated because it is a *formatting* artifact that does not change
/// the decision. Semantic deviations (unknown category, bad enum) are **not**
/// tolerated — the distinction is deliberate.
///
/// `pub(crate)` so [`crate::extract`] shares it instead of owning a second copy:
/// two implementations of "find the JSON in this reply" is one that gets fixed
/// and one that keeps mis-slicing.
pub(crate) fn extract_json(raw: &str) -> Result<&str, WriteModelError> {
    let t = raw.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t);
    let t = t.trim();

    let start = t
        .find('{')
        .ok_or_else(|| WriteModelError::MalformedReply("no JSON object in reply".into()))?;
    let end = t.rfind('}').unwrap_or(t.len() - 1);
    if end < start {
        return Err(WriteModelError::MalformedReply(
            "malformed JSON object bounds".into(),
        ));
    }
    Ok(&t[start..=end])
}

/// Attempt to repair a truncated JSON string by closing unclosed brackets,
/// strings, and braces. Returns the repaired string if successful.
///
/// Models under token limits frequently cut off mid-JSON. Rather than
/// discarding the entire reply, we try to close open structures and parse
/// what we have. This is intentionally conservative — only syntactic
/// closure, no semantic invention.
///
/// Strategy:
/// 1. Track open `[`, `{`, and `"` (respecting escapes).
/// 2. Close in reverse order: first any open string, then arrays, then objects.
/// 3. Validate the result parses; if not, give up.
pub(crate) fn repair_json_truncation(original: &str) -> Option<String> {
    // First, try to extract JSON from the raw input (strip fences/prose).
    let t = original.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t);
    let t = t.trim();

    let start = t.find('{')?;
    let json_slice = &t[start..];

    let chars = json_slice.chars().peekable();
    let mut in_string = false;
    let mut escape = false;
    let mut stack: Vec<char> = Vec::new();

    for c in chars {
        if in_string {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
                stack.pop();
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                stack.push(c);
            }
            '[' | '{' => stack.push(c),
            ']' => {
                if stack.last() == Some(&'[') {
                    stack.pop();
                }
            }
            '}' if stack.last() == Some(&'{') => {
                stack.pop();
            }
            _ => {}
        }
    }

    let mut repaired = json_slice.to_string();
    if in_string {
        repaired.push('"');
    }

    while let Some(open) = stack.pop() {
        match open {
            '[' => repaired.push(']'),
            '{' => repaired.push('}'),
            '"' => {}
            _ => {}
        }
    }

    serde_json::from_str::<serde_json::Value>(&repaired).ok()?;
    Some(repaired)
}

fn skip_reason(raw: Option<&str>) -> Result<SkipReason, WriteModelError> {
    match raw.map(str::trim) {
        Some("no_durable_fact") => Ok(SkipReason::NoDurableFact),
        Some("already_known") => Ok(SkipReason::AlreadyKnown),
        Some("transient") => Ok(SkipReason::Transient),
        // A skip with no reason is still a valid skip: the decision (do not
        // record) is unambiguous and only the annotation is missing.
        None | Some("") => Ok(SkipReason::NoDurableFact),
        Some(other) => Err(WriteModelError::MalformedReply(format!(
            "unknown skip_reason: {other}"
        ))),
    }
}

/// Parse one reply into a validated [`WriteJudgment`].
pub fn judgment(raw: &str) -> Result<WriteJudgment, WriteModelError> {
    let json = extract_json(raw)?;
    let reply: RawReply = serde_json::from_str(json)
        .map_err(|e| WriteModelError::MalformedReply(format!("invalid JSON: {e}")))?;

    if !reply.record {
        // Categories on a skipped memory are meaningless — drop them rather
        // than storing categories for content that was never recorded.
        return Ok(WriteJudgment::skip(skip_reason(
            reply.skip_reason.as_deref(),
        )?));
    }

    Ok(WriteJudgment {
        verdict: WorthVerdict::Record,
        categories: category::validate(&reply.categories)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_record_reply() {
        let j = judgment(r#"{"record":true,"skip_reason":null,"categories":["体质"]}"#).unwrap();
        assert!(j.is_record());
        assert_eq!(j.categories.as_slice(), ["体质"]);
    }

    #[test]
    fn zero_categories_is_a_normal_record() {
        let j = judgment(r#"{"record":true,"categories":[]}"#).unwrap();
        assert!(j.is_record());
        assert!(j.categories.is_empty());
    }

    #[test]
    fn code_fence_and_surrounding_prose_are_tolerated() {
        let j =
            judgment("好的。\n```json\n{\"record\":true,\"categories\":[\"喜好\"]}\n```").unwrap();
        assert_eq!(j.categories.as_slice(), ["喜好"]);
    }

    #[test]
    fn skip_drops_categories() {
        let j = judgment(r#"{"record":false,"skip_reason":"transient","categories":["情绪"]}"#)
            .unwrap();
        assert!(!j.is_record());
        assert!(j.categories.is_empty());
        assert_eq!(j.verdict, WorthVerdict::Skip(SkipReason::Transient));
    }

    #[test]
    fn skip_without_reason_still_parses() {
        assert!(!judgment(r#"{"record":false}"#).unwrap().is_record());
    }

    #[test]
    fn semantic_deviations_are_not_repaired() {
        assert!(matches!(
            judgment(r#"{"record":true,"categories":["宠物"]}"#),
            Err(WriteModelError::UnknownCategory(_))
        ));
        assert!(matches!(
            judgment(r#"{"record":false,"skip_reason":"boring"}"#),
            Err(WriteModelError::MalformedReply(_))
        ));
        assert!(matches!(
            judgment("完全不是 JSON"),
            Err(WriteModelError::MalformedReply(_))
        ));
    }

    #[test]
    fn never_panics_on_hostile_input() {
        for s in ["", "{", "}", "{}", "```", "{\"record\":\"yes\"}", "null"] {
            let _ = judgment(s);
        }
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;
    use crate::extract::extraction;
    use dio_core::session::CharacterId;

    #[test]
    fn repair_json_truncation_closes_simple_object() {
        let truncated = r#"{"memories":[{"body":"用户怕打雷。","categories":["恐惧"],"cites":[0"#;
        let repaired = repair_json_truncation(truncated).expect("should repair");
        let parsed: serde_json::Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(parsed["memories"][0]["body"], "用户怕打雷。");
        assert_eq!(parsed["memories"][0]["categories"][0], "恐惧");
    }

    #[test]
    fn repair_json_truncation_closes_string() {
        let truncated = r#"{"memories":[{"body":"用户怕打雷"#;
        let repaired = repair_json_truncation(truncated).expect("should repair");
        let parsed: serde_json::Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(parsed["memories"][0]["body"], "用户怕打雷");
    }

    #[test]
    fn repair_json_truncation_returns_none_for_unrecoverable() {
        let garbage = r#"this is not json at all"#;
        assert!(repair_json_truncation(garbage).is_none());
    }

    #[test]
    fn repair_json_truncation_none_for_already_valid() {
        let valid = r#"{"memories":[]}"#;
        let repaired = repair_json_truncation(valid).expect("should succeed");
        assert_eq!(repaired, valid);
    }

    #[test]
    fn extraction_repairs_truncated_json() {
        // Simulate a model that got cut off mid-reply (cites present, rest truncated).
        let truncated = r#"{"memories":[{"body":"{{user:user_00000001}}怕打雷。","categories":["恐惧"],"cites":[0]"#;
        let result = extraction(
            truncated,
            4,
            &[
                CharacterId::new("user_00000001"),
                CharacterId::new("char_00000002"),
            ],
        );
        let extracted = result.expect("truncated JSON should be repaired");
        assert_eq!(extracted.proposals.len(), 1);
        assert!(extracted.proposals[0].body.contains("怕打雷"));
        assert_eq!(extracted.proposals[0].cites, vec![0]);
    }
}
