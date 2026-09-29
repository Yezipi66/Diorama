//! Slice 4a: the queued unit of work for forming a role-world.
//!
//! # Why the prompt is in here
//!
//! ⭐ The one decision worth arguing about in this file. Every other queued job
//! in the system carries *pointers* — a character id, a session id — and lets
//! the handler read what it needs when it runs. This one carries the assembled
//! prompt instead, frozen at submit time. That is a deliberate departure, and it
//! buys two things pointers cannot:
//!
//! 1. **A retried job means the same thing on every attempt.** A role-world is
//!    the character's settled reading, and it is rendered into every later
//!    prompt — so a retry that produced a *different* answer would leave the
//!    character holding a position whose origin nobody can name. The write-llm
//!    memory job deliberately wants the opposite, which is why the two coexist
//!    rather than one of them being wrong.
//!
//! 2. **Submission time is part of the question.** When a character calls the
//!    tool mid-scene, the reading is about what it had just witnessed. A handler
//!    reading the store later would be answering a different question.
//!
//! The cost is a few KB per job in `background_jobs.db`, and a snapshot rather
//! than the newest window after a long backoff. Accepted for both reasons above.
//!
//! # Where the counter is cleared
//!
//! Not here. The chat loop clears its round counter only after `submit` has
//! confirmed the row is on disk, so a failed submit leaves the counter armed and
//! the next turn tries again. See the call site in `chat.rs`.

use dio_core::session::CharacterId;
use dio_lorebook::roleworld::RoleWorldSource;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One queued role-world generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleWorldJob {
    /// The session the reading belongs to. Part of the identity: the same
    /// character in another story has lived another life.
    pub session_id: String,
    /// Whose reading this is.
    pub character_id: String,
    /// ⭐ The fully assembled prompt, frozen at submit time. See the module
    /// docs for why this is a snapshot rather than a set of pointers.
    pub prompt: String,
    /// What caused the generation — a scheduled pass, or the character asking
    /// for it mid-scene. Recorded on the resulting role-world so an operator
    /// can tell a reading the character arrived at on its own from one it was
    /// asked for.
    pub trigger: RoleWorldSource,
    /// When the job was submitted, as epoch milliseconds.
    pub generated_at: i64,
}

impl RoleWorldJob {
    /// Read a job out of a queue payload.
    ///
    /// ⚠ Refuses rather than defaulting. The alternative — a missing `prompt`
    /// becoming an empty string — would let the handler generate a reading from
    /// nothing and *succeed*, writing a blank position into the store. A refusal
    /// here costs one retry; a silent blank costs the character's actual
    /// understanding, and nothing downstream would show which happened.
    pub fn from_payload(value: &Value) -> Result<Self, String> {
        let job: Self = serde_json::from_value(value.clone())
            .map_err(|e| format!("unreadable role-world job: {e}"))?;
        if job.prompt.trim().is_empty() {
            // Reachable without serde's help, since `prompt: ""` is a
            // well-formed value with nothing in it.
            return Err("role-world job carries no prompt".to_string());
        }
        Ok(job)
    }

    /// The character this job is about, as an id.
    ///
    /// A `Char_` id is well-formed but not one this build minted, and a job
    /// naming one is a job written by something else. Refusing here keeps the
    /// handler from writing a reading against an id no card owns.
    pub fn character(&self) -> Result<CharacterId, String> {
        CharacterId::try_new(&self.character_id)
            .map_err(|e| format!("role-world job names an unusable character: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usable_payload_becomes_a_job() {
        let job = RoleWorldJob {
            session_id: "s1".into(),
            character_id: "char_00000001".into(),
            prompt: "你在夜里的钟楼下。".into(),
            trigger: RoleWorldSource::Initial,
            generated_at: 1,
        };
        let back = RoleWorldJob::from_payload(&serde_json::to_value(&job).unwrap()).unwrap();
        assert_eq!(back, job);
        assert_eq!(
            back.character().unwrap(),
            CharacterId::try_new("char_00000001").unwrap()
        );
    }

    #[test]
    fn a_job_naming_a_malformed_character_is_refused() {
        // Not silently repaired: a role-world written against an id no card owns
        // is a reading nobody can be shown.
        let job = RoleWorldJob {
            session_id: "s1".into(),
            character_id: "not an id".into(),
            prompt: "x".into(),
            trigger: RoleWorldSource::Initial,
            generated_at: 1,
        };
        assert!(job.character().is_err());
    }
}
