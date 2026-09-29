//! Slice 4a: the `RoleWorld` job — what gets queued for a write-llm pass that
//! forms one character's reading of the world.
//!
//! # Why the prompt travels in the payload
//!
//! ⭐ This is the decision the whole slice turns on, and it is deliberate: the
//! assembled prompt is **frozen at submit time** rather than re-read by the
//! handler.
//!
//! The cost is real — the payload is a few KB of text sitting in
//! `background_jobs.db`, and a job that retries after a five-minute backoff
//! carries a snapshot rather than the newest window. That is accepted, for two
//! reasons that only apply to *this* job:
//!
//! 1. **A retried job must mean the same thing twice.** A role-world is the
//!    character's settled understanding, and it is rendered into every
//!    subsequent prompt. If the handler re-read the store, the same job would
//!    produce a different reading on its second attempt, and nobody could later
//!    say what the character actually concluded. `write_llm` deliberately does
//!    the opposite — it wants the newest window — so the two modes coexist by
//!    design, not by accident.
//!
//! 2. **The moment of submission is part of the meaning.** When a character
//!    calls the tool mid-conversation, the reading is about what it had just
//!    seen. A handler that read the store ten minutes later would be answering
//!    a different question than the one the character asked.
//!
//! The counter that guards this lives in the chat loop and is cleared only once
//! the queue has confirmed the submit — see `role_world_job.rs`.

use dio_bg_queue::types::JobKind;
use std::str::FromStr;

#[test]
fn a_role_world_job_survives_a_round_trip_through_the_queue() {
    use dio_app::role_world_job::RoleWorldJob;

    let job = RoleWorldJob {
        session_id: "s1".to_string(),
        character_id: "char_00000001".to_string(),
        prompt: "你是魏国使者。蜀汉正在北伐。[lorebook] 钟楼敲十三下表示宵禁。".to_string(),
        trigger: dio_lorebook::roleworld::RoleWorldSource::Periodic,
        generated_at: 1_700_000_000_000,
    };

    let value = serde_json::to_value(&job).expect("serializable");
    let back = RoleWorldJob::from_payload(&value).expect("round trip");
    assert_eq!(back, job, "a queued job must reach the handler unchanged");
}

#[test]
fn a_foreign_payload_is_refused_rather_than_parsed_as_empty() {
    use dio_app::role_world_job::RoleWorldJob;

    // ⭐ The failure this prevents: a payload missing `prompt` parsing into a
    // job with an empty prompt, which would then generate a role-world from
    // nothing and *succeed* — writing a blank opinion into the store instead of
    // failing loudly. An error here costs a retry; a silent blank costs the
    // character's actual position.
    let err = RoleWorldJob::from_payload(&serde_json::json!({"nope": 1}))
        .expect_err("a payload without a prompt must not parse");
    // ⚠ Named explicitly, because this assertion once passed for the wrong
    // reason: the JSON was missing *every* field, so serde refused it before
    // the prompt was ever examined, and the empty-prompt case below was riding
    // the same failure. Pinning the reason keeps a missing field from quietly
    // standing in for a blank one.
    assert!(
        err.contains("prompt") || err.contains("session_id"),
        "a wholly foreign payload is refused for a missing field, got: {err}"
    );
    assert!(
        err.contains("role-world"),
        "the message must name what failed, got: {err}"
    );

    let err = RoleWorldJob::from_payload(&serde_json::json!({
        "session_id": "s1", "character_id": "c1", "prompt": "", "trigger": "periodic", "generated_at": 1,
    }))
    .expect_err("an empty prompt must not parse");
    assert!(err.contains("role-world"), "got: {err}");

    // ⭐ Whitespace-only, which is a well-formed value too. A model that fills
    // a field with a newline is not a case to be lenient about here: the
    // failure it prevents is a *successful* write of a blank position.
    let err = RoleWorldJob::from_payload(&serde_json::json!({
        "session_id": "s1", "character_id": "c1", "prompt": "  \n\t ", "trigger": "periodic", "generated_at": 1,
    }))
    .expect_err("a whitespace prompt must not parse");
    assert!(err.contains("role-world"), "got: {err}");
}

#[test]
fn the_new_kind_is_readable_from_its_own_stored_spelling() {
    // ⚠ `FromStr` exists precisely so a kind written to disk can be read back.
    // A new kind added to the enum but not here is a job that is on disk,
    // correct, and unfetchable — the queue would skip it forever without an
    // error anyone sees.
    let kind = JobKind::from_str("role_world").expect("a stored job must be readable");
    assert_eq!(kind, JobKind::RoleWorld);
    assert_eq!(kind.as_str(), "role_world");
    assert_eq!(JobKind::RoleWorld.to_string(), "role_world");
}

#[test]
fn the_new_kind_is_distinct_from_every_other_kind() {
    // ⭐ The reason `StateLongTerm` got its own kind, and the reason this one
    // does too. A role-world payload is shaped nothing like a long-term
    // evaluation's (`prompt` vs `observations`/`field`/`detail`), so the two
    // cannot share a lane: the reader for one would reject the other's jobs,
    // and a shared kind makes that a *silent* mismatch discovered at
    // consumption time rather than at submit time.
    let kinds = [
        JobKind::WriteLlm,
        JobKind::StateLlm,
        JobKind::StateLongTerm,
        JobKind::RoleWorld,
    ];
    let mut unique = kinds.to_vec();
    unique.sort_by_key(|k| k.as_str());
    unique.dedup();
    assert_eq!(unique.len(), kinds.len(), "each kind has its own spelling");
}
