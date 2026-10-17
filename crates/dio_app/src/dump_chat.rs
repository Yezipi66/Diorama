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

/// Append one **non-chat** model's section to the same dump file.
///
/// The chat model already has [`ChatDump`]; the director, state and write
/// models had nothing, so "was it called at all?" was unanswerable from disk.
/// They share the one file `--dump-chat` names (the Tauri frontend passes a
/// single path and nothing else) and are separated by a banner, so a reader
/// can tell one model's turn from another's without a second flag:
///
/// ```text
/// ==================== director ====================
/// ==================== state ====================
/// ==================== write ====================
/// ```
///
/// `role` is the banner word and is expected to be one of those three; it is
/// not validated because an unknown word is still a legible banner.
pub fn append_section(path: &Path, role: &str, body: &str) -> Result<(), AppError> {
    let mut out = String::new();
    out.push_str(&format!(
        "==================== {role} ====================\n"
    ));
    out.push_str(body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');

    let shown = path.display();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| AppError::Io(format!("cannot open the {shown} dump: {e}")))?;
    file.write_all(out.as_bytes())
        .map_err(|e| AppError::Io(format!("cannot write the {shown} dump: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The director, state and write sections share the one file `--dump-chat`
    /// names — the Tauri frontend passes that flag and nothing else — so the
    /// banner is what tells one model's turn from another's. Break the banner
    /// and the three roles become unreadable again.
    #[test]
    fn role_sections_share_one_file_and_are_separated_by_a_banner() {
        let path =
            std::env::temp_dir().join(format!("dio_dump_chat_roles_{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);

        append_section(&path, "director", "outcome: selected char_1").unwrap();
        append_section(&path, "state", "outcome: StateEvaluated: applied 2 changes").unwrap();
        append_section(&path, "write", "outcome: answered: 3 proposals").unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(text.contains(
            "==================== director ====================\noutcome: selected char_1\n"
        ));
        // Appends, oldest first, each with its own banner.
        let director = text
            .find("==================== director")
            .expect("director");
        let state = text.find("==================== state").expect("state");
        let write = text.find("==================== write").expect("write");
        assert!(director < state && state < write, "out of order:\n{text}");
    }

    /// A dump that cannot be written is an error the caller reports and
    /// swallows — it must never look like success, or the record and the
    /// conversation silently disagree about what happened.
    #[test]
    fn a_dump_that_cannot_be_written_is_an_error() {
        let err = append_section(&std::env::temp_dir(), "write", "body").unwrap_err();
        assert!(
            matches!(err, AppError::Io(_)),
            "expected an Io error, got {err:?}"
        );
    }
}
