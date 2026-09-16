//! A readable record of the full prompt sent to the chat model.
//!
//! This is the "chat-side" counterpart to the extraction dump: it writes down
//! exactly what the chat model was shown, including character card, memory
//! candidates, conversation window, and the user's current input. This is the
//! instrument that makes "is memory injection actually working?" answerable.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use dio_llm::ChatRequest;

use crate::AppError;

/// Where chat dumps are appended.
#[derive(Debug, Clone)]
pub struct ChatDump {
    path: PathBuf,
}

impl ChatDump {
    /// A dump that appends to `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file being written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one turn's full prompt.
    pub fn write(&self, request: &ChatRequest<'_>) -> Result<(), AppError> {
        let mut out = String::new();

        out.push_str("================ 第 N 轮 ================\n");

        for seg in &request.rendered.segments {
            out.push_str(&format!("--- {} ---\n", seg.label));
            out.push_str(seg.text.trim_end());
            out.push_str("\n\n");
        }

        let shown = self.path.display();
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| AppError::Io(format!("cannot open the chat dump {shown}: {e}")))?;
        file.write_all(out.as_bytes())
            .map_err(|e| AppError::Io(format!("cannot write the chat dump {shown}: {e}")))?;

        Ok(())
    }
}
