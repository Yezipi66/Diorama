//! A readable record of the full prompt sent to the chat model.
//!
//! This is the "chat-side" counterpart to the extraction dump: it writes down
//! exactly what the chat model was shown, including character card, memory
//! candidates, conversation window, and the user's current input. This is the
//! instrument that makes "is memory injection actually working?" answerable.
//!
//! # The file is the conversation, so it is not world-readable
//!
//! What lands in here is the whole prompt: every character card, the user's own
//! turns, and whatever memory injection put in front of the model. Under a fixed
//! name in a shared `/tmp` at the default mode, that is the user's story readable
//! by every other account on the machine — not after a bug, but as the ordinary
//! consequence of the umask of whoever created the file first. So creation asks
//! for `0600`, and a symlink at the destination is refused rather than followed.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use dio_llm::ChatRequest;

use crate::AppError;

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Open the dump for appending, creating it privately if it is not there yet.
///
/// `0600` is set at **creation** only: this file is appended to across turns, and
/// re-deciding a mode the user may deliberately have changed on an existing file
/// is not this function's business. The umask can only take permissions away from
/// what is asked for, so asking for `0600` is the whole of the guarantee.
///
/// The parent directory is created because the default destination is now under
/// the cache root, which does not exist on a machine that has never run Diorama —
/// and a debugging instrument that fails because the user's first debug run
/// needed a `mkdir` first is an instrument nobody debugs with.
///
/// A symlink is refused for the reason `FileKeyStore` gives for the same check on
/// `keys.toml`: the test is on the path itself, not on what it points at, so
/// whoever placed the link chose the destination — and in a shared directory that
/// is the entire attack. `/tmp/diorama_ui_dump.txt` is a fixed, guessable name,
/// so an earlier account can leave a link there and have the next run's whole
/// conversation appended into a file it owns.
fn open_append(path: &Path, what: &str) -> Result<File, AppError> {
    let shown = path.display();
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(AppError::Io(format!(
            "refusing to open the {what} at {shown}: it is a symlink, and the file behind \
             it is not one this run was asked to write"
        )));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::Io(format!("cannot create {}: {e}", parent.display())))?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    options
        .open(path)
        .map_err(|e| AppError::Io(format!("cannot open the {what} at {shown}: {e}")))
}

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
    ///
    /// **This is the wire body, not a sketch of it.** The segments are
    /// rendered through the same message mapping the HTTP backend uses, and
    /// the **speaker prefix** is applied the same way — so a reader of this
    /// file sees exactly what the model received, prefixes included.
    ///
    /// Why the prefixes matter: a dump that shows bare segments is *not*
    /// what the model saw. The prefixes (`{{char_00000004:吟游诗人}}：`) are
    /// half of how the model learns who is speaking, and a dump without them
    /// would let a reader conclude the model had no speaker attribution at
    /// all — the very mistake that made the OOC bug hard to see.
    pub fn write(&self, request: &ChatRequest<'_>) -> Result<(), AppError> {
        let mut out = String::new();

        out.push_str("================ 第 N 轮 ================\n");

        for (i, m) in request.messages().iter().enumerate() {
            let role = match m.role {
                dio_llm::ChatRole::System => "system",
                dio_llm::ChatRole::User => "user",
                dio_llm::ChatRole::Assistant => "assistant",
            };
            //  复刻 `http_chat::speaker_prefix` —— 那是私有函数，所以这里
            //  按它的形状重写一遍。前缀是模型的一半上下文，不是装饰。
            let content = match (&m.role, &m.speaker) {
                (dio_llm::ChatRole::User, Some(dio_core::scope::TurnSpeaker::User { id })) => {
                    format!(
                        "{}：{}",
                        dio_core::placeholder::reference(id, request.names.label_for(id)),
                        m.content
                    )
                }
                (
                    dio_llm::ChatRole::Assistant,
                    Some(dio_core::scope::TurnSpeaker::Character { id }),
                ) => format!(
                    "{}：{}",
                    dio_core::placeholder::reference(id, request.names.label_for(id)),
                    m.content
                ),
                _ => m.content.clone(),
            };
            out.push_str(&format!("--- [{i}] {role} ---\n"));
            out.push_str(content.trim_end());
            out.push_str("\n\n");
        }

        let mut file = open_append(&self.path, "chat dump")?;
        file.write_all(out.as_bytes()).map_err(|e| {
            AppError::Io(format!(
                "cannot write the chat dump {}: {e}",
                self.path.display()
            ))
        })?;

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

    let what = format!("{role} dump");
    let mut file = open_append(path, &what)?;
    let shown = path.display();
    file.write_all(out.as_bytes())
        .map_err(|e| AppError::Io(format!("cannot write the {shown} {what}: {e}")))?;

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

    /// The dump is the **wire body**, prefixes included.
    ///
    /// A dump of bare segments is not what the model received: the backend
    /// writes `{{char_00000004:吟游诗人}}：` in front of every attributed
    /// line, and that prefix is how the model learns who is speaking. A
    /// reader of a prefix-less dump would conclude the model had no speaker
    /// attribution at all — which is exactly the conclusion that made the
    /// OOC bug hard to see.
    #[test]
    fn the_dump_carries_the_speaker_prefix_the_model_receives() {
        use dio_core::render::{RenderedInput, RenderedSegment};
        use dio_core::scope::TurnSpeaker;
        use dio_core::session::CharacterId;
        use std::collections::BTreeMap;

        let path =
            std::env::temp_dir().join(format!("dio_dump_chat_prefix_{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let bard = CharacterId::new("char_00000004");
        let traveller = CharacterId::new("user_00000002");
        let mut names_map: BTreeMap<CharacterId, String> = BTreeMap::new();
        names_map.insert(bard.clone(), "吟游诗人".to_owned());
        names_map.insert(traveller.clone(), "旅人".to_owned());
        let names = dio_core::placeholder::CastNames::of(names_map);

        let rendered = RenderedInput {
            segments: vec![
                RenderedSegment {
                    label: "conversation.recent_context[0]".to_owned(),
                    text: "你好，我迷路了。".to_owned(),
                    speaker: Some(TurnSpeaker::User {
                        id: traveller.clone(),
                    }),
                },
                RenderedSegment {
                    label: "conversation.recent_context[1]".to_owned(),
                    text: "迷路？说说，怎么个迷法？".to_owned(),
                    speaker: Some(TurnSpeaker::Character { id: bard.clone() }),
                },
            ],
        };

        ChatDump::new(&path)
            .write(&ChatRequest::new(&rendered).with_names(&names))
            .unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(
            text.contains("{{user_00000002:旅人}}：你好，我迷路了。"),
            "the user's line must carry its prefix:\n{text}"
        );
        assert!(
            text.contains("{{char_00000004:吟游诗人}}：迷路？说说，怎么个迷法？"),
            "the character's line must carry its prefix:\n{text}"
        );
    }

    /// A dump created world-readable in a shared directory is a leak with no bug
    /// in it: the file is the whole prompt, and the name is guessable.
    #[cfg(unix)]
    #[test]
    fn a_created_dump_is_not_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ui-dump.txt");

        append_section(&path, "chat", "body").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o077,
            0,
            "group- or world-accessible dump at {:o}: every other account on the \
             machine can read the user's conversation",
            mode & 0o077
        );
    }

    /// The destination was chosen by whoever put the link there, so following it
    /// means writing into a file this run never asked for — and in a shared
    /// directory the link is somebody else's.
    #[cfg(unix)]
    #[test]
    fn a_symlink_destination_is_refused_rather_than_written_through() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("someone-else.txt");
        std::fs::write(&target, "not yours\n").unwrap();
        let link = dir.path().join("ui-dump.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = append_section(&link, "chat", "the user's whole conversation").unwrap_err();
        let message = err.to_string();
        assert!(message.contains("symlink"), "{message}");
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "not yours\n",
            "the refusal must be before the write, not after appending to it"
        );
    }

    /// The default destination moved under the cache root, which is not there on
    /// a machine that has never run Diorama. Creating it is the difference
    /// between a first debug run working and one failing on a missing directory.
    #[test]
    fn a_dump_in_a_directory_that_does_not_exist_yet_is_still_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cache").join("diorama").join("ui-dump.txt");

        append_section(&path, "chat", "body").unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "==================== chat ====================\nbody\n\n"
        );
    }
}
