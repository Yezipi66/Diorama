//! Recording LLM backend for architecture verification.
//!
//! This is a test double that logs ALL calls (chat, write, director) to a
//! shared log, then returns deterministic responses. Use it to verify:
//! - Call sequence: Director → Chat → Director → Chat → ...
//! - Trigger timing: every 5 rounds or every 20 interactions
//! - Perspective filtering: Write LLM sees only what Chat LLM sees
//! - Memory isolation: each character has separate memories

use std::sync::{Arc, Mutex};

use crate::chat::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole};
use crate::writer::{
    Extraction, ExtractionRequest, WriteModel, WriteModelError, WriteModelMetadata,
    WriteJudgment, WriteRequest,
};

/// A logged LLM call with all relevant context.
#[derive(Debug, Clone)]
pub struct Call {
    pub role: LlmRole,
    pub request_summary: String,
}

/// Which LLM role made this call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LlmRole {
    Chat,
    WriteExtract,
    WriteJudge,
    WriteSummarize,
    Director,
}

impl std::fmt::Display for LlmRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmRole::Chat => write!(f, "chat"),
            LlmRole::WriteExtract => write!(f, "write_extract"),
            LlmRole::WriteJudge => write!(f, "write_judge"),
            LlmRole::WriteSummarize => write!(f, "write_summarize"),
            LlmRole::Director => write!(f, "director"),
        }
    }
}

/// The shared recording backend.
#[derive(Debug)]
pub struct RecordingLlm {
    log: Arc<Mutex<Vec<Call>>>,
}

impl RecordingLlm {
    pub fn new() -> Self {
        Self {
            log: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Get a cloneable ChatModel.
    pub fn chat_model(&self) -> RecordingChatModel {
        RecordingChatModel {
            log: self.log.clone(),
        }
    }

    /// Get a cloneable WriteModel.
    pub fn write_model(&self) -> RecordingWriteModel {
        RecordingWriteModel {
            log: self.log.clone(),
        }
    }

    /// Get all logged calls.
    pub fn log(&self) -> Vec<Call> {
        self.log.lock().unwrap().clone()
    }

    /// Get calls filtered by role.
    pub fn calls_by_role(&self, role: LlmRole) -> Vec<Call> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.role == role)
            .cloned()
            .collect()
    }
}

impl Default for RecordingLlm {
    fn default() -> Self {
        Self::new()
    }
}

/// Recording ChatModel implementation.
#[derive(Debug, Clone)]
pub struct RecordingChatModel {
    log: Arc<Mutex<Vec<Call>>>,
    metadata: ChatModelMetadata,
}

impl RecordingChatModel {
    fn new(log: Arc<Mutex<Vec<Call>>>) -> Self {
        Self {
            log,
            metadata: ChatModelMetadata {
                provider: "recording".to_owned(),
                model: "architecture-test".to_owned(),
            },
        }
    }
}

impl ChatModel for RecordingChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let messages = request.messages();
        let last_user_msg = messages
            .iter()
            .rev()
            .find(|m| m.role == ChatRole::User)
            .map(|m| m.content.as_str())
            .unwrap_or("");

        let summary = format!(
            "chat: {} messages, last_user: {:?}",
            messages.len(),
            &last_user_msg[..last_user_msg.len().min(50)]
        );

        self.log.lock().unwrap().push(Call {
            role: LlmRole::Chat,
            request_summary: summary,
        });

        Ok(ChatReply {
            text: format!(
                "[recording-chat] {}",
                &last_user_msg[..last_user_msg.len().min(30)]
            ),
            finish_reason: Some("stop".into()),
            usage: None,
        })
    }
}

/// Recording WriteModel implementation.
#[derive(Debug, Clone)]
pub struct RecordingWriteModel {
    log: Arc<Mutex<Vec<Call>>>,
    metadata: WriteModelMetadata,
}

impl RecordingWriteModel {
    fn new(log: Arc<Mutex<Vec<Call>>>) -> Self {
        Self {
            log,
            metadata: WriteModelMetadata {
                provider: "recording".to_owned(),
                model: "architecture-test".to_owned(),
                prompt_version: 1,
                vocab_version: 1,
            },
        }
    }
}

impl WriteModel for RecordingWriteModel {
    fn metadata(&self) -> &WriteModelMetadata {
        &self.metadata
    }

    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        let summary = format!(
            "judge: body={:?}, known_count={}",
            &request.body[..request.body.len().min(50)],
            request.known.len()
        );

        self.log.lock().unwrap().push(Call {
            role: LlmRole::WriteJudge,
            request_summary: summary,
        });

        // Return a valid judgment - accept the memory
        Ok(WriteJudgment::keep("accepted".into()))
    }

    fn extract(&self, request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError> {
        let summary = format!(
            "extract: {} chars, scope={}",
            request.segment.len(),
            request.scope.as_str()
        );

        self.log.lock().unwrap().push(Call {
            role: LlmRole::WriteExtract,
            request_summary: summary,
        });

        // Return empty extraction - no memories extracted
        Ok(Extraction::empty())
    }

    fn summarize(&self, _turns: &[dio_core::transcript::TurnRecord]) -> Result<String, WriteModelError> {
        self.log.lock().unwrap().push(Call {
            role: LlmRole::WriteSummarize,
            request_summary: "summarize: called".to_owned(),
        });

        Ok("[recording-summarize]".to_owned())
    }
}
