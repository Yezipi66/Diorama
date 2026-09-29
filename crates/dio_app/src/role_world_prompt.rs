//! Slice 4c: consuming a queued role-world job.
//!
//! # Where the work actually happens
//!
//! Two halves, deliberately separated:
//!
//! - **Prompt assembly** happens at submit time, in the chat loop, and travels
//!   frozen in the payload. See [`crate::role_world_job`] for why.
//! - **This file** takes the model's answer and writes it. It cannot influence
//!   what was asked, which is what makes a retry mean the same thing twice.
//!
//! # Why the write is the only thing here that can fail interestingly
//!
//! Everything upstream of `apply_role_world` is the queue's problem: transport,
//! retry, backoff, exhaustion. By the time a job reaches this function there is
//! a prompt and an answer, and the only open questions are whether the answer is
//! a position at all and whether the character it belongs to is one this store
//! can name. Both are refused rather than repaired, because a repaired position
//! is not the character's.

use dio_core::session::SessionId;
use dio_lorebook::roleworld::{RoleWorldError, RoleWorldStore};

use crate::role_world_job::RoleWorldJob;

/// The outcome of a role-world generation, as the queue is told about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleWorldOutcome {
    /// A reading was written.
    Stored {
        /// The new version, as the store assigned it.
        version: u64,
    },
    /// The model declined to say anything. **A success, not a failure** — the
    /// same distinction [`dio_llm::writer::WriteModel::extract`] draws, where an
    /// empty extraction means the segment held nothing worth keeping.
    ///
    /// Retrying it would re-ask a question the model has already answered.
    Declined,
}

/// Apply one role-world generation.
///
/// `job` supplies the identity and the prompt that produced `answer`; `answer`
/// is whatever the write model returned for that prompt.
pub fn apply_role_world<S: RoleWorldStore + ?Sized>(
    store: &S,
    job: &RoleWorldJob,
    answer: &str,
) -> Result<RoleWorldOutcome, String> {
    // ⚠ Checked before anything is written. A blank reading is not a short
    // position, it is the absence of one, and it is rendered into every
    // subsequent prompt as though it were a conclusion.
    let content = answer.trim();
    if content.is_empty() {
        return Ok(RoleWorldOutcome::Declined);
    }

    // Both ids are validated through the same types the store uses, so a job
    // naming a character this build never minted is refused here rather than
    // writing a reading against an id no card owns.
    let session = SessionId::new(&job.session_id);
    let character = job.character()?;

    let written = store
        .write_role_world(&session, &character, content, job.trigger, job.generated_at)
        .map_err(|e: RoleWorldError| e.to_string())?;

    Ok(RoleWorldOutcome::Stored {
        version: written.version,
    })
}
