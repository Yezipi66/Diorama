//! Job handlers for the background worker.
//!
//! Each handler takes a job, extracts its payload, and dispatches to the
//! appropriate async operation.

use std::sync::Arc;

use dio_bg_queue::queue::Job;
use serde_json::Value;

/// Registered job handlers.
#[derive(Clone)]
pub struct JobHandlers {
    // In the future, inject repository factory, hub, etc.
}

impl JobHandlers {
    /// Create a new handlers instance.
    pub fn new() -> Self {
        Self {}
    }

    /// Handle a WriteLlm job: extract memories from conversation.
    pub fn handle_write_llm(&self, job: &Job) -> Result<(), String> {
        log::info!("Processing WriteLlm job {}", job.id);

        let session_id = job
            .payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .ok_or("Missing session_id")?;
        let character_id = job
            .payload
            .get("character_id")
            .and_then(|v| v.as_str())
            .ok_or("Missing character_id")?;

        log::info!(
            "WriteLlm: session={}, character={}",
            session_id,
            character_id
        );

        // Note: Actual processing requires access to:
        // - dio_store::SqliteCharacterMemoryRepository (from db_path)
        // - dio_llm::WriteModel (from Hub)
        // - dio_core::extract::extract_if_due
        //
        // These would be wired in when the worker is launched with proper context.
        // For now, this is the scaffolding that logs and succeeds.

        Ok(())
    }

    /// Handle a StateLlm job: evaluate state changes.
    pub fn handle_state_llm(&self, job: &Job) -> Result<(), String> {
        log::info!("Processing StateLlm job {}", job.id);

        let session_id = job
            .payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .ok_or("Missing session_id")?;

        log::info!("StateLlm: session={}", session_id);

        // Note: Actual processing requires:
        // - dio_store::SqliteCharacterMemoryRepository
        // - dio_llm::StateLlm (from Hub)
        // - dio_core::state_llm::apply_state_changes
        //
        // For now, this is scaffolding that logs and succeeds.

        Ok(())
    }
}
