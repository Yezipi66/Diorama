//! A readable record of what extraction was asked and what it answered.
//!
//! The gate in `dio_llm::extract` can prove a proposed memory is *storable* —
//! that it parses, names somebody who was present, and cites turns that exist.
//! It cannot prove the memory is *true*, or that it was worth writing down. A
//! body describing a conversation that never happened passes every check in the
//! file, because every check is about the shape of the body and none of them is
//! about the world.
//!
//! That gap is not an oversight; it is the bet the design makes. Extraction is
//! one model call producing finished memories, and judging whether a memory
//! deserves to exist is delegated to the model's own restraint. A bet like that
//! is only allowed to stand if somebody can lose it in public, so this module
//! exists to make the losing visible: it writes down exactly what the model was
//! shown and exactly what it sent back, in a form a person can read.
//!
//! It is an **instrument, not a log**. A log is for a program that has to keep
//! running; this is for a human comparing five failure modes against a real
//! transcript — a memory that should have been written and was not, a memory of
//! nothing, the same memory written twice, one fact split into fragments, and a
//! memory of something that never occurred. Only the last of those is invisible
//! to every other tool in the tree.
//!
//! # What it never writes
//!
//! Prompt body and reply only. **No request headers, no endpoint URL, no API
//! key, no configuration.** A dump is a file a person is expected to read,
//! attach to a message, and paste into a report; the moment it can carry a
//! credential it becomes a file that leaks one. The type below is given no way
//! to reach a `Hub`, an `Endpoint`, or a config value, so this is a property of
//! what it can see and not a rule someone has to remember.
//!
//! # Why the prompt is rebuilt rather than captured
//!
//! The prompt text is not threaded out of the backend. It is rebuilt here from
//! the same request, by calling the same public function the HTTP backend calls
//! to build it. Threading it out would mean widening `WriteModel::extract`'s
//! return type for the benefit of a debugging aid — every implementation of a
//! trait paying, permanently, for one caller's instrument.
//!
//! The cost of rebuilding is that this is the prompt the request *would*
//! produce, not a transcript of bytes observed on a socket. They are the same
//! text because they come from the same function; if that ever stops being true
//! this file will be quietly wrong, which is why the rebuild happens through the
//! public builder and not through a copy of its logic.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use dio_llm::prompt;
use dio_llm::{Extraction, ExtractionRequest};

use crate::extract::Observer;
use crate::AppError;

/// Where extraction dumps are appended.
#[derive(Debug, Clone)]
pub struct Dump {
    path: PathBuf,
}

impl Dump {
    /// A dump that appends to `path`.
    ///
    /// The file is opened per write rather than held open: a chat session can
    /// last hours, and a handle held across it is a handle that survives the
    /// file being moved or read.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file being written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one pass.
    ///
    /// `outcome` is the reply, or the failure message when the model declined.
    /// A failure is written too, and with the prompt attached: "what did we
    /// send that it refused" is the first question anybody asks, and a dump that
    /// only records successes cannot answer it.
    pub fn write(
        &self,
        request: &ExtractionRequest<'_>,
        outcome: Result<&Extraction, &str>,
    ) -> Result<(), AppError> {
        let mut out = String::new();
        out.push_str("================ 提取 ================\n");
        out.push_str(&format!("会话  {}\n", request.scope.session.as_str()));
        out.push_str(&format!("角色  {}\n", request.scope.character));
        out.push_str(&format!(
            "轮次  {}   已知记忆  {}\n\n",
            request.turns.len(),
            request.known.len()
        ));

        out.push_str("---------------- 系统提示 ----------------\n");
        if let Some(card) = request.card {
            out.push_str(&format!(
                "【角色卡信息】\n姓名：{}\n身份：{}\n性格：{}\n原则：{}\n\n",
                card.core.name,
                card.core.core_identity,
                card.core.core_personality.join("、"),
                card.core.core_principles.join("、"),
            ));
        }
        out.push_str(prompt::extraction_system_prompt().trim_end());
        out.push_str("\n\n---------------- 送出的提示 ----------------\n");
        let cast = request.cast();
        let body = prompt::extraction_user_prompt(
            &cast,
            request.turns,
            request.known,
            request.marks,
            request.names,
        );
        out.push_str(body.trim_end());
        out.push_str("\n\n---------------- 模型的回答 ----------------\n");

        match outcome {
            Err(why) => {
                out.push_str("（失败）");
                out.push_str(why);
                out.push('\n');
            }
            Ok(extraction) if extraction.proposals.is_empty() => {
                // Spelled out rather than left blank, because an empty answer
                // and an answer that never arrived look identical in a blank
                // section, and they are opposite findings.
                out.push_str("（模型认为这一段没有值得记的）\n");
            }
            Ok(extraction) => {
                for (i, p) in extraction.proposals.iter().enumerate() {
                    out.push_str(&format!("[{i}] {}\n", p.body));
                    out.push_str(&format!("    引用行  {:?}\n", p.cites));
                    // The cited lines are reprinted under the body they were
                    // used for. Checking a memory against its evidence is the
                    // one thing this file is for, and making the reader scroll
                    // back up to the segment to do it is how the check stops
                    // being done.
                    for c in &p.cites {
                        if let Some(turn) = request.turns.get(*c) {
                            out.push_str(&format!("      [{c}] {}\n", turn.body.trim()));
                        }
                    }
                    let cats = p.categories.as_slice();
                    if !cats.is_empty() {
                        out.push_str(&format!("    分类  {}\n", cats.join("、")));
                    }
                }
            }
        }
        out.push('\n');

        let shown = self.path.display();
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| AppError::Io(format!("cannot open the dump {shown}: {e}")))?;
        file.write_all(out.as_bytes())
            .map_err(|e| AppError::Io(format!("cannot write the dump {shown}: {e}")))
    }
}

/// Wraps a [`Dump`] as an [`Observer`] so background extraction can record
/// what it asked and what it got back.
///
/// `Dump` is `Clone` — moved into the background thread, no references.
#[derive(Debug)]
pub struct DumpObserver {
    dump: Option<Dump>,
    /// Everything written, for the caller to relay.
    pub out: Vec<u8>,
    /// The last trouble line, if any.
    pub trouble: Option<String>,
}

impl DumpObserver {
    /// Wrap an optional dump; `None` swallows everything.
    pub fn new(dump: Option<Dump>) -> Self {
        Self {
            dump,
            out: Vec::new(),
            trouble: None,
        }
    }
}

impl Observer for DumpObserver {
    fn asking(&mut self, _request: &ExtractionRequest<'_>) {
        let _ = writeln!(self.out, "…回想中");
    }

    fn answered(&mut self, request: &ExtractionRequest<'_>, answer: Result<&Extraction, &str>) {
        if let Some(dump) = &self.dump {
            if let Err(err) = dump.write(request, answer) {
                self.trouble = Some(err.to_string());
            }
        }
    }
}
