//! Parsing the write model's **extraction** reply.
//!
//! The sibling of [`crate::parse`], and it keeps that module's one rule: a
//! *formatting* artifact is tolerated, a *semantic* deviation is never
//! repaired. Both modules share one JSON-extraction routine rather than each
//! owning a copy (`crate::parse::extract_json`, crate-private and deliberately
//! not linked from here — a public page must not point at a private item),
//! because two implementations of "find the JSON in this reply"
//! is one that gets fixed and one that keeps mis-slicing.
//!
//! # Skip over refuse
//!
//! Individual malformed proposals are **skipped**, not refused. One "named
//! nobody" entry no longer sinks the other four good ones in the same reply —
//! V2 testing showed this cost ~4 extraction passes across 775 turns. The
//! watermark still advances for the kept proposals.
//!
//! The only case that still fails the whole reply is `MAX_PROPOSALS` being
//! exceeded — that is a blast-radius concern, not a per-proposal validation.
//!
//! # Which conventions are checked here, and which are not
//!
//! Checked, because a wrong answer is unambiguous:
//!
//! - the body is well-formed placeholder text
//!   (`dio_core::placeholder::participants`);
//! - every identity it names was actually in the segment;
//! - it names **somebody** — a body with no participant cannot be about anyone;
//! - the citations exist and point at turns the model was shown;
//! - the categories are in the closed vocabulary.
//!
//! **Not** checked: "one sentence", "no bare pronouns", "in-fiction time".
//! Those are in the prompt and only in the prompt. A substring rule for Chinese
//! pronouns has no word boundary to hold on to — `他` is inside `他乡` — and
//! because a rejection throws away the entire pass, a guard that fires on a
//! *correct* body costs more than the convention it was protecting. A check
//! that cannot be exactly right does not belong on this side of the boundary.

use serde::Deserialize;

use dio_core::placeholder;
use dio_core::session::CharacterId;

use crate::category;
use crate::parse::extract_json;
use crate::writer::{Extraction, ProposalAction, ProposedMemory, WriteModelError, MAX_PROPOSALS};

#[derive(Debug, Deserialize)]
struct RawExtraction {
    #[serde(default)]
    memories: Vec<RawMemory>,
}

#[derive(Debug, Deserialize)]
struct RawMemory {
    #[serde(default)]
    body: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    cites: Vec<usize>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    target: Option<String>,
    /// 这条替换【已记录记忆】里的第几条（可选）。
    #[serde(default)]
    replaces: Option<usize>,
    #[serde(default)]
    reason: Option<String>,
}

fn malformed(message: impl Into<String>) -> WriteModelError {
    WriteModelError::MalformedReply(message.into())
}

/// Validate one body's placeholders against the cast the model was shown.
fn checked_body(raw: &str, cast: &[CharacterId]) -> Result<String, WriteModelError> {
    let body = raw.trim();
    if body.is_empty() {
        return Err(malformed("a proposed memory had an empty body"));
    }

    let named =
        placeholder::participants(body).map_err(|e| malformed(format!("body malformed: {e}")))?;
    if named.is_empty() {
        return Err(malformed("a proposed memory named nobody"));
    }
    for id in &named {
        if !cast.contains(id) {
            let who = id.as_str();
            return Err(malformed(format!("body names an absent identity: {who}")));
        }
    }

    Ok(body.to_owned())
}

/// Validate one memory's citations against the segment it was extracted from.
fn checked_cites(raw: &[usize], turn_count: usize) -> Result<Vec<usize>, WriteModelError> {
    let mut cites: Vec<usize> = Vec::new();
    for &c in raw {
        if c >= turn_count {
            return Err(malformed(format!(
                "cited line {c} is not in the segment ({turn_count} lines)"
            )));
        }
        if !cites.contains(&c) {
            cites.push(c);
        }
    }
    if cites.is_empty() {
        return Err(malformed("a proposed memory cited nothing"));
    }
    // Ascending so two replies that cite the same lines in different orders
    // produce the same value; the caller turns these into `cites` on a proposal,
    // which is compared for equality on the idempotency path.
    cites.sort_unstable();
    Ok(cites)
}

/// Parse one extraction reply into validated proposals.
///
/// `turn_count` is the number of lines the model was shown and `cast` is the
/// identities it was allowed to name — both come from the
/// [`crate::writer::ExtractionRequest`] the reply is answering, so a reply can
/// never be validated against a segment other than its own.
///
/// Individual malformed proposals are **skipped**, not refused. One "named
/// nobody" entry no longer sinks the other four good ones in the same reply —
/// V2 testing showed this cost ~4 extraction passes across 775 turns. The
/// watermark still advances for the kept proposals.
pub fn extraction(
    raw: &str,
    turn_count: usize,
    cast: &[CharacterId],
) -> Result<Extraction, WriteModelError> {
    let json = extract_json(raw)?;
    let reply: RawExtraction = match serde_json::from_str(json) {
        Ok(r) => r,
        Err(e) => {
            // JSON may be truncated by model token limits. Attempt repair
            // from the raw input (extract_json's rfind('}') can land inside a
            // string value, corrupting the repair).
            let Some(repaired) = crate::parse::repair_json_truncation(raw) else {
                return Err(malformed(format!("invalid JSON: {e}")));
            };
            serde_json::from_str(&repaired)
                .map_err(|e| malformed(format!("invalid JSON (repair failed): {e}")))?
        }
    };

    if reply.memories.len() > MAX_PROPOSALS {
        return Err(malformed(format!(
            "reply proposed {} memories, max is {MAX_PROPOSALS}",
            reply.memories.len()
        )));
    }

    let mut proposals: Vec<ProposedMemory> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for memory in reply.memories {
        let body = match checked_body(&memory.body, cast) {
            Ok(b) => b,
            Err(e) => {
                skipped.push(format!("body '{}' rejected: {}", memory.body.trim(), e));
                continue;
            }
        };
        let cites = match checked_cites(&memory.cites, turn_count) {
            Ok(c) => c,
            Err(e) => {
                skipped.push(format!("body '{}' cite rejected: {}", body, e));
                continue;
            }
        };
        let categories = match category::validate(&memory.categories) {
            Ok(cat) => cat,
            Err(e) => {
                skipped.push(format!("body '{}' category rejected: {}", body, e));
                continue;
            }
        };

        // An exact repeat inside one reply is the model listing one fact twice,
        // not two facts. The repeat's *citations* are still evidence, so they
        // are merged in rather than dropped -- collapsing the duplicate must not
        // cost provenance. Categories are taken from the first copy; merging
        // those could push past `MAX_CATEGORIES` and would be inventing a third
        // opinion out of two.
        if let Some(seen) = proposals.iter_mut().find(|p| p.body == body) {
            for c in cites {
                if !seen.cites.contains(&c) {
                    seen.cites.push(c);
                }
            }
            seen.cites.sort_unstable();
            continue;
        }

        let action = match memory.action.as_deref() {
            Some("Update") | Some("update") => ProposalAction::Update,
            _ => ProposalAction::Create,
        };

        proposals.push(ProposedMemory {
            body,
            categories,
            cites,
            action,
            target: memory.target,
            replaces: memory.replaces,
            reason: memory.reason,
        });
    }

    // If every proposal was skipped, treat the whole reply as empty — the
    // watermark still advances (these turns contained nothing storable).
    Ok(Extraction {
        proposals,
        card_suggestions: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cast() -> Vec<CharacterId> {
        vec![
            CharacterId::new("user_00000001"),
            CharacterId::new("char_00000002"),
        ]
    }

    fn parse(raw: &str) -> Result<Extraction, WriteModelError> {
        extraction(raw, 4, &cast())
    }

    const ONE: &str = r#"{"memories":[{"body":"{{user_00000001:旅人}}怕打雷。",
        "categories":["恐惧"],"cites":[0]}]}"#;

    #[test]
    fn a_plain_reply_parses() {
        let e = parse(ONE).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e.proposals[0].categories.as_slice(), ["恐惧"]);
        assert_eq!(e.proposals[0].cites, [0]);
    }

    #[test]
    fn an_empty_extraction_is_a_success_not_an_error() {
        // The finding "nothing here is worth keeping" is what lets the
        // watermark advance past a segment of small talk.
        let e = parse(r#"{"memories":[]}"#).unwrap();
        assert!(e.is_empty());
    }

    #[test]
    fn a_missing_memories_key_reads_as_an_empty_extraction() {
        assert!(parse(r#"{}"#).unwrap().is_empty());
    }

    #[test]
    fn code_fence_and_surrounding_prose_are_tolerated() {
        let raw = format!("好的。\n```json\n{ONE}\n```");
        assert_eq!(parse(&raw).unwrap().len(), 1);
    }

    #[test]
    fn zero_categories_is_a_normal_proposal() {
        let raw = r#"{"memories":[{"body":"{{char_00000002:苏晚}}住在城南。","cites":[1]}]}"#;
        let e = parse(raw).unwrap();
        assert!(e.proposals[0].categories.is_empty());
    }

    #[test]
    fn categories_are_validated_exactly_as_on_the_judging_path() {
        // Unknown category: the bad proposal is **skipped**, not the whole reply
        // refused. This is the "skip over refuse" design — one bad entry no longer
        // sinks the other good ones.
        let raw = r#"{"memories":[{"body":"{{user_00000001:旅人}}养猫。",
            "categories":["宠物"],"cites":[0]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert!(e.is_empty(), "bad proposal should be silently dropped");
    }

    #[test]
    fn a_body_naming_somebody_who_was_not_there_is_refused() {
        // At a write boundary the rule is skip, not refuse: the other good
        // proposals in the same reply are still kept.
        let raw = r#"{"memories":[{"body":"{{char_00000009:苏晚}}怕打雷。",
            "categories":[],"cites":[0]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert!(e.is_empty(), "bad proposal should be silently dropped");
    }

    #[test]
    fn a_body_that_names_nobody_is_refused() {
        let raw = r#"{"memories":[{"body":"天气很好。","categories":[],"cites":[0]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert!(e.is_empty(), "bad proposal should be silently dropped");
    }

    #[test]
    fn a_malformed_placeholder_is_refused_rather_than_stored() {
        let raw = r#"{"memories":[{"body":"{{user:user_00000001 怕打雷。",
            "categories":[],"cites":[0]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert!(e.is_empty(), "bad proposal should be silently dropped");
    }

    #[test]
    fn an_update_proposal_is_parsed() {
        let raw = r#"{"memories":[{"action":"Update",
            "body":"{{user_00000001:旅人}}与{{char_00000002:苏晚}}结伴同行。",
            "target":"{{user_00000001:旅人}}与{{char_00000002:苏晚}}成为朋友。",
            "categories":["关系"],"cites":[0],
            "reason":"结伴同行事件新增重要节点"}]}"#;
        let e = parse(raw).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e.proposals[0].action, ProposalAction::Update);
        assert_eq!(
            e.proposals[0].target.as_deref(),
            Some("{{user_00000001:旅人}}与{{char_00000002:苏晚}}成为朋友。")
        );
        assert_eq!(
            e.proposals[0].reason.as_deref(),
            Some("结伴同行事件新增重要节点")
        );
    }

    #[test]
    fn a_create_proposal_has_no_target_or_reason() {
        let e = parse(ONE).unwrap();
        assert_eq!(e.proposals[0].action, ProposalAction::Create);
        assert!(e.proposals[0].target.is_none());
        assert!(e.proposals[0].reason.is_none());
    }

    #[test]
    fn citations_must_exist_and_must_be_present() {
        let out_of_range = r#"{"memories":[{"body":"{{user_00000001:旅人}}怕打雷。",
            "categories":[],"cites":[9]}]}"#;
        let e = extraction(out_of_range, 4, &cast()).unwrap();
        assert!(
            e.is_empty(),
            "out-of-range citation should drop the proposal"
        );

        let none = r#"{"memories":[{"body":"{{user_00000001:旅人}}怕打雷。",
            "categories":[],"cites":[]}]}"#;
        let e = extraction(none, 4, &cast()).unwrap();
        assert!(e.is_empty(), "empty citation should drop the proposal");
    }

    #[test]
    fn an_empty_body_is_refused() {
        let raw = r#"{"memories":[{"body":"   ","categories":[],"cites":[0]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert!(e.is_empty(), "empty body should be silently dropped");
    }

    #[test]
    fn a_segment_with_no_turns_can_cite_nothing_at_all() {
        // Not a case the caller should reach -- extraction runs on arrears, and
        // arrears of zero is not a pass -- but the arithmetic must not underflow
        // or accept a citation into an empty segment.
        let raw = r#"{"memories":[{"body":"{{user_00000001:旅人}}怕打雷。",
            "categories":[],"cites":[0]}]}"#;
        let e = extraction(raw, 0, &cast()).unwrap();
        assert!(
            e.is_empty(),
            "out-of-range citation should drop the proposal"
        );
    }

    #[test]
    fn the_same_fact_listed_twice_collapses() {
        let raw = r#"{"memories":[
            {"body":"{{user_00000001:旅人}}怕打雷。","categories":[],"cites":[0]},
            {"body":"{{user_00000001:旅人}}怕打雷。","categories":[],"cites":[1]}]}"#;
        let e = extraction(raw, 4, &cast()).unwrap();
        assert_eq!(e.len(), 1);
        // The duplicate's evidence survives the collapse.
        assert_eq!(e.proposals[0].cites, [0, 1]);
    }

    #[test]
    fn too_many_proposals_is_rejected_not_truncated() {
        let one = r#"{"body":"{{user_00000001:旅人}}怕打雷。","categories":[],"cites":[0]}"#;
        let many = [one; MAX_PROPOSALS + 1];
        let raw = format!("{{\"memories\":[{}]}}", many.join(","));
        assert!(matches!(
            extraction(&raw, 4, &cast()),
            Err(WriteModelError::MalformedReply(_))
        ));
    }

    #[test]
    fn a_malformed_proposal_does_not_sink_the_others() {
        // The core guarantee of the skip design: one bad proposal is dropped,
        // the other good ones survive.
        let raw = r#"{"memories":[
            {"body":"{{user_00000001:旅人}}怕打雷。","categories":[],"cites":[0]},
            {"body":"天气很好。","categories":[],"cites":[1]},
            {"body":"{{char_00000002:苏晚}}住在城南。","categories":[],"cites":[2]},
            {"body":"{{char_00000009:苏晚}}不存在。","categories":[],"cites":[3]},
            {"body":"{{user_00000001:旅人}}养猫。","categories":["宠物"],"cites":[4]}
        ]}"#;
        let e = extraction(raw, 5, &cast()).unwrap();
        // Valid: body 0 (good), body 2 (good). Rest are skipped.
        assert_eq!(e.len(), 2);
        assert_eq!(e.proposals[0].body, "{{user_00000001:旅人}}怕打雷。");
        assert_eq!(e.proposals[1].body, "{{char_00000002:苏晚}}住在城南。");
    }

    #[test]
    fn never_panics_on_hostile_input() {
        for s in [
            "",
            "{",
            "}",
            "{}",
            "```",
            r#"{"memories":"yes"}"#,
            r#"{"memories":[null]}"#,
            r#"{"memories":[{"body":123}]}"#,
            "null",
            "完全不是 JSON",
        ] {
            let _ = parse(s);
        }
    }
}
