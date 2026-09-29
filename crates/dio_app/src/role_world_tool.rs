//! Slice 4d: the tool a character calls when it wants its own reading
//! refreshed — the second of the two triggers, alongside the round counter.
//!
//! # Why this is synchronous
//!
//! The character calls this **inside the turn it is speaking**. Its reply and
//! its tool call are one model response, and the result string comes straight
//! back into the same turn (see `ChatReply`'s `text` and `tool_calls` as parallel
//! fields). Nothing here waits on the write model, because the tool's job is to
//! *submit*, not to generate: a pass that took an LLM round trip to confirm
//! would add a second round to a turn the user is already waiting on, and the
//! generation it schedules runs on the background lane regardless.
//!
//! The one-round delay between calling this and the new reading being available
//! is accepted rather than removed. Blocking to remove it would buy no
//! consistency — asking the same model the same question twice yields two
//! answers — while costing a synchronous model call on a turn the character
//! chose to spend on speaking.
//!
//! # What the character is told, and what the user sees
//!
//! The acknowledgement is written as something the character would say, and
//! `strip_tool_lines` keeps it out of the transcript. The user sees the
//! character thinking about the world, not a queue id.

use dio_bg_queue::types::JobKind;
use dio_bg_queue::Queue;
use serde_json::Value;

use crate::role_world_job::RoleWorldJob;

/// The tool name, as the model sees it.
pub const TOOL_NAME: &str = "reconsider_the_world";

/// Assemble the frozen prompt for `character` and queue a role-world pass.
///
/// ⭐ The prompt is built **here, now**, and the job carries it. That is the
/// decision `role_world_job` documents, and this is where it happens: a
/// character calling this tool is answering "given what I have just seen, what
/// do I make of how this world runs", and the handler running a minute later
/// would be answering about a different moment.
///
/// Returns the queue's job id on success.
///
/// # Credentials
///
/// The assembled prompt is conversation text, the roleplay card and the
/// lorebook. No API key, token, endpoint or config value is read here, so a
/// payload that sits in `background_jobs.db` through several retries carries
/// nothing worth stealing. That is a property of *this* assembly and worth
/// preserving: any future credential-bearing field added to a card would leak
/// into every queued job.
pub fn submit_role_world(
    queue: &mut Queue,
    session: &str,
    character: &str,
    prompt: &str,
    trigger: dio_lorebook::roleworld::RoleWorldSource,
    now: i64,
) -> Result<String, String> {
    // Refused here rather than at the queue: a job with an empty prompt is
    // valid JSON, so it would survive `submit` and fail later, in a different
    // lane, with a different message.
    let job = build_job(session, character, prompt, trigger, now)?;
    queue
        .submit(
            JobKind::RoleWorld,
            serde_json::to_value(&job).map_err(|e| e.to_string())?,
            None,
        )
        .map_err(|e| format!("提交失败：{e}"))
}

/// What the character is told after a successful submit.
///
/// ⭐ Phrased as the character, not as a system message. It is stripped from
/// the transcript, so it is read by the model and never by the user — and a
/// model told "job 47 queued" learns nothing useful about the world.
pub fn acknowledgement() -> String {
    "（你重新想了想这个世界是怎么运转的。）".to_owned()
}

/// The acknowledgement as a tool result, wrapped in the marker the transcript
/// scrubber recognises.
pub fn acknowledgement_result() -> String {
    format!("[role_world_submitted] {}", acknowledgement())
}

/// Build the payload for a submit without touching the queue.
///
/// Split out so the shape can be tested without a queue file, and so the
/// "no credentials" claim above has something to point at.
pub fn build_job(
    session: &str,
    character: &str,
    prompt: &str,
    trigger: dio_lorebook::roleworld::RoleWorldSource,
    now: i64,
) -> Result<RoleWorldJob, String> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Err("没有可提交的上下文".to_owned());
    }
    Ok(RoleWorldJob {
        session_id: session.to_owned(),
        character_id: character.to_owned(),
        prompt: trimmed.to_owned(),
        trigger,
        generated_at: now,
    })
}

/// The job as a queue payload, for callers that submit it themselves.
pub fn payload(
    session: &str,
    character: &str,
    prompt: &str,
    trigger: dio_lorebook::roleworld::RoleWorldSource,
    now: i64,
) -> Result<Value, String> {
    serde_json::to_value(build_job(session, character, prompt, trigger, now)?)
        .map_err(|e| e.to_string())
}

/// How many recent memories a role-world prompt carries.
///
/// ⭐ Bounded rather than "all of them" for the same reason the sliding window
/// is: a prompt that grows with the session stops being a position and starts
/// being a transcript, and the *reading* is what gets stored — not the evidence
/// read to reach it.
pub const MEMORY_WINDOW: usize = 20;

/// Assemble the frozen prompt from the store, for the scheduled trigger.
///
/// ⭐ One assembler, shared with the tool path (`chat_tools::build_role_world_
/// prompt` reads the same three sources). The two triggers must not assemble
/// differently: a reading triggered by a schedule and one triggered by the
/// character are stored in the same column, and a difference here would be a
/// difference nobody could see in the data.
///
/// Returns `None` when there is nothing to read — an unwritten world, or a
/// character that is not in the roster. A character cannot hold a view of rules
/// it has never been shown, and inventing a prompt from an empty lorebook would
/// have it opine about a world it was not told about.
pub fn assemble_prompt(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    session: &dio_core::session::SessionId,
    character: &dio_core::session::CharacterId,
    card: Option<&dio_core::CharacterCard>,
) -> Option<String> {
    use dio_core::memory::CharacterMemoryScope;
    // ⚠ A trait import, not a method. `active_memory_heads_for` belongs to a
    // trait, so without this the same call reads as a missing method rather
    // than a missing scope — and it compiles everywhere else in this crate
    // only because those files happen to have the trait in view already.
    use dio_core::memory::ActiveMemoryHeadSource as _;
    use dio_lorebook::lorebook::LorebookStore;

    let lorebook = repo.read_lorebook().ok()?;
    if lorebook.canon.trim().is_empty() && lorebook.rules.is_none() {
        return None;
    }

    let mut prompt = String::new();
    prompt.push_str("【你是谁】\n");
    match card {
        Some(card) => {
            prompt.push_str(&format!("{}\n", card.core.name));
            if !card.core.core_identity.trim().is_empty() {
                prompt.push_str(&format!("{}\n", card.core.core_identity));
            }
            for line in card
                .core
                .core_personality
                .iter()
                .chain(card.core.core_principles.iter())
            {
                if !line.trim().is_empty() {
                    prompt.push_str(&format!("- {line}\n"));
                }
            }
        }
        // ⚠ Not fatal. The world is the subject of the reading; a card is
        // context. Refusing here would mean one character missing from the
        // roster never forms a position at all.
        None => prompt.push_str("（你没有留下任何个人设定）\n"),
    }

    prompt.push_str("\n【这个世界的规则】\n");
    prompt.push_str(lorebook.canon.as_str());
    prompt.push('\n');
    if let Some(rules) = lorebook.rules.as_deref() {
        prompt.push_str(rules);
        prompt.push('\n');
    }

    // ⭐ Read through the same path `recall_memories` uses — active heads for
    // this character's scope — rather than a convenience query. The reading is
    // meant to be formed from what the character actually remembers, and a
    // second query returning a different set would make the two disagree about
    // the same character.
    prompt.push_str("\n【你记得的事】\n");
    let scope = CharacterMemoryScope::new(session.clone(), character.clone());
    match repo.active_memory_heads_for(&scope) {
        Ok(heads) if heads.is_empty() => prompt.push_str("（你还没有任何记忆）\n"),
        Ok(heads) => {
            for head in heads.iter().rev().take(MEMORY_WINDOW) {
                prompt.push_str(&format!("- {}\n", head.content.body));
            }
        }
        Err(e) => {
            // ⚠ Not fatal, and deliberately so: a character that cannot be
            // shown its own memories can still read the world's rules and form
            // a view of those. Refusing would let one unreadable scope stop a
            // character from ever holding a position.
            prompt.push_str(&format!("（记忆读取失败：{e}）\n"));
        }
    }
    Some(prompt)
}
