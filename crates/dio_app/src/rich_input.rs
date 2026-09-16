//! A [`LineSource`](crate::chat::LineSource) for a real terminal.
//!
//! # Why this is a separate build
//!
//! Everything else in this crate reads bytes. This reads a *terminal*: it puts
//! the tty into raw mode, draws the prompt itself, and repaints the line as the
//! user moves through it. That is a different kind of program, and it is why
//! the dependency is optional and off by default, exactly as `llm-http` is. A
//! build without `rich-input` links no terminal library, and a conversation
//! played from a pipe behaves identically in both builds — which is the whole
//! reason `LineSource` exists rather than a `#[cfg]` inside the loop.
//!
//! # What the user gets that they did not have
//!
//! - **The arrow keys work.** Left and right move through the line being typed;
//!   up and down walk what has already been said. Before this, a typo in a long
//!   message meant backspacing over everything after it, and the arrow keys
//!   emitted escape sequences into the message body.
//! - **Ctrl-C stops being fatal.** Without a line editor, Ctrl-C is the kernel
//!   terminating the process: the conversation ends, in the middle, because the
//!   user wanted to retype a sentence. Inside `readline` it arrives here
//!   instead, as [`Spoken::Cancelled`], and the line is discarded. Whether the
//!   *session* then ends is not decided here — this module reports the key, and
//!   the chat loop asks the user about it.
//! - **Ctrl-D leaves cleanly**, the way it always did, now by name.
//!
//! # What it deliberately does not do
//!
//! ⚠ **Ctrl-C during a reply does not arrive here, and does not make the wait
//! shorter.** This module only sees the key while `readline` is holding the
//! terminal. For the whole of the wait, control is inside
//! [`ChatModel::reply`](dio_llm::chat::ChatModel::reply) — a blocking call —
//! and the key goes to [`crate::interrupt`] instead, which sets a flag. The
//! request still runs to completion and is still paid for; what changes is that
//! the answer is discarded and the prompt comes back, rather than the process
//! having died. ⛔ Saying "Ctrl-C cancels the reply" would be a lie the user
//! discovers at the worst moment: it cancels the *outcome*, not the call.
//! Cancelling the call means an interruptible request — a change to the model
//! port that has to abort the retry loop and not merely the attempt inside it —
//! and that is a separate piece of work.
//!
//! ⚠ **History lives for one conversation.** Persisting it means choosing a
//! file, an owner, and a redaction policy for text the user may not expect to
//! survive the session. None of those are decided, so none of them are
//! guessed.

use std::io::{Error, Write};

use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;

use crate::chat::{LineSource, Spoken};

/// Reads the user's side of the conversation from the terminal.
pub struct RichLines {
    editor: DefaultEditor,
}

impl RichLines {
    /// Take the terminal.
    ///
    /// Fails when there is no terminal to take — which is not a bug to be
    /// hidden but the signal to fall back to reading bytes; see
    /// [`crate::chat::run_chat`].
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            editor: DefaultEditor::new().map_err(readline_failed)?,
        })
    }
}

impl LineSource for RichLines {
    fn next_line(&mut self, prompt: &str, _out: &mut dyn Write) -> Result<Spoken, Error> {
        // `_out` is untouched on purpose, and the trait's doc says why: this
        // implementation owns the cursor and has already drawn `prompt` itself.
        // Writing it here too would print it twice.
        match self.editor.readline(prompt) {
            Ok(line) => {
                // Blank lines are not utterances (the loop drops them), so they
                // are not history either — otherwise pressing Enter would push
                // the last real message one step further out of reach.
                if !line.trim().is_empty() {
                    // A full history is not worth failing a conversation over.
                    let _ = self.editor.add_history_entry(line.as_str());
                }
                Ok(Spoken::Line(line))
            }
            // Ctrl-C. Not an error, and not an exit *decided here* — the caller
            // is the one that knows whether a session is worth asking about.
            //
            // ⚠ rustyline reports the keystroke and not the buffer, so there is
            // no telling from here whether the user was clearing half a sentence
            // or sitting at an empty prompt. Anything that wants to treat those
            // differently needs `bind_sequence` and a conditional handler, which
            // is a much larger dependency on this crate than the four calls this
            // module is allowed.
            Err(ReadlineError::Interrupted) => Ok(Spoken::Cancelled),
            // Ctrl-D on an empty line.
            Err(ReadlineError::Eof) => Ok(Spoken::EndOfInput),
            Err(other) => Err(readline_failed(other)),
        }
    }
}

/// The terminal itself failed.
///
/// Kept as one function so that every path out of `rustyline` is described the
/// same way, and so the crate's error type appears in exactly one place.
fn readline_failed(e: ReadlineError) -> Error {
    match e {
        // Keep the real kind when there is one: a caller that wants to tell a
        // closed terminal from a broken one still can.
        ReadlineError::Io(io) => io,
        // `Error::other` rather than `Error::new(ErrorKind::Other, ..)`:
        // clippy's `io_other_error` rejects the second form, and GATE6d runs
        // clippy with `-D warnings`. Stable since 1.74, which is this
        // workspace's `rust-version`.
        other => Error::other(other.to_string()),
    }
}
