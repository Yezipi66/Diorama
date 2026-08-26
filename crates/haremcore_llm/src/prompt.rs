//! The prompt handed to the **writing** model.
//!
//! ⛔ This prompt never reaches the roleplay model. The RP model reads
//! `head.content.body` via the composer's visible path; categories and this
//! instruction block travel a completely separate path and are invisible to it.
//! That separation is structural, not a convention: the embedding path and the
//! visible path read different fields.
//!
//! # Why the whole vocabulary is inlined
//!
//! Owner decision (B): show the model the entire closed table. A model that can
//! see all 19 options picks *from* them; a model shown only instructions invents
//! near-synonyms, and near-synonyms are exactly what destroys the shared-key
//! property that makes categories useful.

use crate::vocab;

/// Prompt template revision. Bump on **any** wording change.
///
/// ⚠ Participates in embedding preprocessing identity via
/// `WriteModelMetadata::prompt_version`: different wording can yield different
/// categories, which yields different embedded text.
pub const PROMPT_VERSION: u32 = 1;

/// The vocabulary block: one `词 —— 释义` line per entry.
pub fn vocabulary_block() -> String {
    let mut out = String::new();
    for (w, gloss) in vocab::VOCAB {
        out.push_str(w);
        out.push_str(" —— ");
        out.push_str(gloss);
        out.push('\n');
    }
    out
}

/// The full system instruction for the write model.
pub fn system_prompt() -> String {
    format!(
        "你是记忆写入判定器。你会收到一条候选记忆，只做两件判断，不做任何改写。\n\
         \n\
         【一、值不值得记】\n\
         值得记：会在往后多轮里仍然成立的事实——身份、关系、长期偏好、硬性禁忌、\n\
         重要经历、约定与目标。\n\
         不值得记：寒暄与语气词；当轮就会失效的临时状态；已经记过的同一件事。\n\
         \n\
         【二、属于哪些类目】\n\
         只能从下面这张封闭表里挑，最多 {max} 个，**允许挑 0 个**。\n\
         ⛔ 拿不准就挑 0 个：挑错类目比不挑更糟。不要为了凑数而挑。\n\
         ⛔ 不要发明表以外的词，不要改写表里的词。\n\
         \n\
         {vocab}\n\
         【输出格式】\n\
         只输出一个 JSON 对象，不要代码块，不要解释：\n\
         {{\"record\": true, \"skip_reason\": null, \"categories\": [\"体质\"]}}\n\
         record 为 false 时，skip_reason 从 \
         \"no_durable_fact\" / \"already_known\" / \"transient\" 里选一个，\
         categories 留空数组。\n",
        max = vocab::MAX_CATEGORIES,
        vocab = vocabulary_block(),
    )
}

/// The per-candidate user message.
pub fn user_prompt(body: &str, known: &[&str]) -> String {
    let mut out = String::new();
    if !known.is_empty() {
        out.push_str("【本角色已记录的记忆】\n");
        for k in known {
            out.push_str("- ");
            out.push_str(k);
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str("【候选记忆】\n");
    out.push_str(body);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_vocabulary_word_reaches_the_model() {
        let p = system_prompt();
        for w in vocab::words() {
            assert!(p.contains(w), "vocabulary word {w} missing from prompt");
        }
    }

    #[test]
    fn prompt_states_that_zero_categories_is_allowed() {
        // This instruction is load-bearing: a wrong category measured worse
        // than no category (40.0% vs 43.3%). Guard it against edits.
        let p = system_prompt();
        assert!(p.contains("允许挑 0 个"));
        assert!(p.contains("挑错类目比不挑更糟"));
    }

    #[test]
    fn known_memories_are_omitted_when_absent() {
        assert!(!user_prompt("x", &[]).contains("已记录"));
        assert!(user_prompt("x", &["y"]).contains("已记录"));
    }
}
