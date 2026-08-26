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
fn extract_json(raw: &str) -> Result<&str, WriteModelError> {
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
    let end = t
        .rfind('}')
        .ok_or_else(|| WriteModelError::MalformedReply("unterminated JSON object".into()))?;
    if end < start {
        return Err(WriteModelError::MalformedReply(
            "malformed JSON object bounds".into(),
        ));
    }
    Ok(&t[start..=end])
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
