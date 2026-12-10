//! Prompt templates the owner can rewrite.
//!
//! # The ruling
//!
//! Every prompt is the user's to change (2026-10-19, "用户至上"). The
//! *output-format* parts are open too (2026-10-21) — the JSON a model must
//! answer with, the id-only answer the director must give, the placeholder
//! spelling, the tool protocol — even though the parsers and the renderer
//! depend on them. That is the highest-risk edit in the program, and this
//! module's job is to make it **visible**, never to forbid it:
//!
//! - the built-in text is compiled in and is always one step away
//!   ([`reset_override`]);
//! - a rewrite lives in its own file beside a copy of the built-in it was
//!   written against, so a later release that changes the built-in can say so
//!   ([`TemplateIssue::BuiltinChanged`]);
//! - every way a rewrite can quietly stop doing its job is reported as a
//!   [`TemplateIssue`] — a slot it dropped, a slot it misspelled, an empty
//!   file — and none of them stops the rewrite from being used, except the
//!   empty file (see [`TemplateIssue::Empty`]);
//! - provenance can tell a built-in prompt from a rewritten one
//!   ([`TemplateSource`]), so a memory produced under a rewrite is not
//!   mistaken for one produced under the release's wording.
//!
//! # Slots
//!
//! A template names the values the program fills in as `{%name%}`. Not
//! `{name}` — the prompts contain JSON examples full of braces. Not
//! `{{name}}` — that is the reference placeholder's spelling
//! (`{{char_00000001:苏晚}}`), and a prompt that teaches the model to write
//! references must be able to show one.
//!
//! Filling is a **single pass**: a value that happens to contain `{%x%}` is
//! inserted as written and never expanded again. A transcript line is user
//! text; expanding it would let a sentence in the story rewrite the prompt.
//!
//! # Where the active text comes from
//!
//! [`install`] reads the owner's directory when a conversation starts, and
//! every [`render`] after that uses what it found until the next start. A
//! process that never calls it — every test, every tool that is not the chat —
//! renders the built-ins. That is deliberate: a test that asserts on a
//! prompt's wording must not depend on what happens to be in somebody's prompt
//! directory.
//!
//! One-shot calls that run outside any conversation (AI world creation, the
//! drafted reply, the line rewrite) use [`render_fresh`] instead: they read the
//! directory on every call, so a rewrite saved a moment ago is the one used.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use sha2::{Digest, Sha256};

/// One prompt the owner can rewrite.
#[derive(Debug)]
pub struct TemplateSpec {
    /// Stable id. Also the file name of a rewrite: `<id>.txt`.
    pub id: &'static str,
    /// What the prompt is for, in the words the settings page shows.
    pub title: &'static str,
    /// The text this release ships with.
    pub builtin: &'static str,
    /// The slots the program fills in. A rewrite that drops one still loads,
    /// but the value it carried no longer reaches the model.
    pub slots: &'static [Slot],
}

/// One value the program fills into a template, and what losing it costs.
///
/// The two sentences are what the settings page shows when a rewrite drops
/// the slot. "The value will not reach the model" is true of every slot and
/// tells the owner nothing; what they need is what the model will do
/// *instead*, because that is what will go wrong in the story, silently.
#[derive(Debug)]
pub struct Slot {
    /// The name inside `{%…%}`.
    pub name: &'static str,
    /// What the value is, in a few words (「封闭类目表」).
    pub carries: &'static str,
    /// What happens when a rewrite drops it, in one or two sentences.
    pub if_missing: &'static str,
}

/// How much a [`TemplateIssue`] puts at risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The prompt will do something other than its job, and nothing else in
    /// the program will notice.
    High,
    /// Worth reading before the next conversation; nothing breaks silently.
    Medium,
}

/// Where the text a render used came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSource {
    /// The text this release ships with.
    Builtin,
    /// The owner's rewrite. `fingerprint` is the first 16 hex digits of the
    /// SHA-256 of the rewrite, so two memories written under the same rewrite
    /// can be told apart from two written under different ones.
    Override {
        /// Short SHA-256 of the rewrite's text.
        fingerprint: String,
    },
}

impl TemplateSource {
    /// One word for provenance: `builtin`, or `override:<fingerprint>`.
    pub fn label(&self) -> String {
        match self {
            TemplateSource::Builtin => "builtin".to_owned(),
            TemplateSource::Override { fingerprint } => format!("override:{fingerprint}"),
        }
    }
}

/// Something about a rewrite the owner should know.
///
/// None of these is an error: the rewrite is the owner's, and it is used.
/// They exist so the settings page can say what the rewrite will do before
/// the owner finds out from the story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateIssue {
    /// The rewrite no longer contains this slot, so the value the program
    /// fills in there will not reach the model.
    MissingSlot(String),
    /// The rewrite contains a slot this prompt does not have. It will reach
    /// the model literally, braces and all — most likely a misspelling.
    UnknownSlot(String),
    /// The release's built-in text has changed since the rewrite was saved.
    /// The rewrite still wins; the owner may want to compare.
    BuiltinChanged,
    /// The rewrite file is empty or only whitespace. This is the one case
    /// that falls back to the built-in: an empty prompt is far more likely a
    /// file that was cleared by accident than a decision, and sending a model
    /// nothing reads as the program being broken.
    Empty,
    /// The rewrite file exists and could not be read.
    Unreadable(String),
}

impl TemplateIssue {
    /// How much this puts at risk.
    pub fn severity(&self) -> Severity {
        match self {
            TemplateIssue::MissingSlot(_) | TemplateIssue::Unreadable(_) => Severity::High,
            TemplateIssue::UnknownSlot(_)
            | TemplateIssue::BuiltinChanged
            | TemplateIssue::Empty => Severity::Medium,
        }
    }

    /// What this means for the story, in the words the settings page shows.
    pub fn describe(&self, spec: &TemplateSpec) -> String {
        match self {
            TemplateIssue::MissingSlot(name) => {
                match spec.slots.iter().find(|s| s.name == name.as_str()) {
                    Some(slot) => format!(
                        "删掉了 {{%{name}%}}（{}）。{}",
                        slot.carries, slot.if_missing
                    ),
                    None => format!("删掉了 {{%{name}%}}。"),
                }
            }
            TemplateIssue::UnknownSlot(name) => format!(
                "{{%{name}%}} 不是这个提示词的变量，多半是拼错了。它会原样发给模型，\
                 模型很可能把它照抄进输出。"
            ),
            TemplateIssue::BuiltinChanged => "默认版本已更新。你的改写照常生效；\
                 可以在「查看默认」里看新默认，需要时恢复默认。"
                .to_owned(),
            TemplateIssue::Empty => "改写文件是空的，已退回默认。".to_owned(),
            TemplateIssue::Unreadable(err) => format!("改写文件读不了（{err}），已退回默认。"),
        }
    }
}

/// The text a template renders from, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// The text a render fills in.
    pub text: String,
    /// Built-in or rewrite.
    pub source: TemplateSource,
    /// What the owner should know about the rewrite. Empty for a built-in.
    pub issues: Vec<TemplateIssue>,
}

/// The file a rewrite of `spec` lives in.
pub fn override_path(dir: &Path, spec: &TemplateSpec) -> PathBuf {
    dir.join(format!("{}.txt", spec.id))
}

/// The copy of the built-in a rewrite of `spec` was written against.
fn base_path(dir: &Path, spec: &TemplateSpec) -> PathBuf {
    dir.join(format!("{}.base.txt", spec.id))
}

/// Short SHA-256 of a text, as hex.
fn fingerprint(text: &str) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(16);
    for b in digest.iter().take(8) {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Every `{%name%}` in a text, in order of appearance.
fn slots_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{%") {
        let after = &rest[start + 2..];
        match after.find("%}") {
            Some(end) => {
                found.push(after[..end].to_owned());
                rest = &after[end + 2..];
            }
            None => break,
        }
    }
    found
}

/// What a text does to the slots of `spec`.
pub fn check(spec: &TemplateSpec, text: &str) -> Vec<TemplateIssue> {
    let present = slots_in(text);
    let mut issues = Vec::new();
    for slot in spec.slots {
        if !present.iter().any(|p| p == slot.name) {
            issues.push(TemplateIssue::MissingSlot(slot.name.to_owned()));
        }
    }
    for p in &present {
        if !spec.slots.iter().any(|s| s.name == p.as_str())
            && !issues.contains(&TemplateIssue::UnknownSlot(p.clone()))
        {
            issues.push(TemplateIssue::UnknownSlot(p.clone()));
        }
    }
    issues
}

/// Read the text `spec` renders from, given the owner's directory.
///
/// No file → the built-in, with no issues. A file → the rewrite, with
/// whatever [`check`] and the base copy say about it. An empty or unreadable
/// file → the built-in, with the issue that explains why.
pub fn load_from(dir: &Path, spec: &TemplateSpec) -> Loaded {
    let builtin = || Loaded {
        text: spec.builtin.to_owned(),
        source: TemplateSource::Builtin,
        issues: Vec::new(),
    };
    let text = match fs::read_to_string(override_path(dir, spec)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return builtin(),
        Err(e) => {
            let mut loaded = builtin();
            loaded.issues.push(TemplateIssue::Unreadable(e.to_string()));
            return loaded;
        }
    };
    if text.trim().is_empty() {
        let mut loaded = builtin();
        loaded.issues.push(TemplateIssue::Empty);
        return loaded;
    }
    let mut issues = check(spec, &text);
    //  A rewrite with no base copy was written by hand, not through the
    //  settings page. Nothing says which built-in it was written against, so
    //  nothing can say the built-in changed since.
    if let Ok(base) = fs::read_to_string(base_path(dir, spec)) {
        if base != spec.builtin {
            issues.push(TemplateIssue::BuiltinChanged);
        }
    }
    Loaded {
        source: TemplateSource::Override {
            fingerprint: fingerprint(&text),
        },
        text,
        issues,
    }
}

/// Save a rewrite of `spec`, and the built-in it was written against.
///
/// Both files are written to a temporary name and renamed into place, so a
/// crash mid-save leaves the old rewrite (or none), never half of a new one.
pub fn save_override(
    dir: &Path,
    spec: &TemplateSpec,
    text: &str,
) -> io::Result<Vec<TemplateIssue>> {
    fs::create_dir_all(dir)?;
    write_atomic(&base_path(dir, spec), spec.builtin)?;
    write_atomic(&override_path(dir, spec), text)?;
    Ok(load_from(dir, spec).issues)
}

/// Throw the rewrite away; the built-in is used from the next start.
pub fn reset_override(dir: &Path, spec: &TemplateSpec) -> io::Result<()> {
    for path in [override_path(dir, spec), base_path(dir, spec)] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// Fill `text`'s slots from `values`, in one pass.
///
/// A slot with no value, and a `{%` with no closing `%}`, are left exactly as
/// written. A value is inserted as written and never scanned again.
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{%") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("%}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match values.iter().find(|(k, _)| *k == name) {
            Some((_, v)) => out.push_str(v),
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

static ACTIVE: RwLock<Option<HashMap<&'static str, Loaded>>> = RwLock::new(None);

/// Read every template's rewrite from `dir` and make it the active text.
/// Returns what the owner should know, per template id.
///
/// Called once per conversation start. It used to be once per process, which
/// was right while every conversation was its own `diorama chat` child; with
/// the conversation running inside the app, once per process meant a rewrite
/// saved after the first conversation never took effect until the app
/// restarted. Each call now replaces the active set, so a rewrite takes effect
/// from the next conversation start, as the settings page says.
pub fn install(
    dir: &Path,
    specs: &[&'static TemplateSpec],
) -> Vec<(&'static TemplateSpec, Vec<TemplateIssue>)> {
    let mut report = Vec::new();
    let mut active = HashMap::new();
    for spec in specs {
        let loaded = load_from(dir, spec);
        if !loaded.issues.is_empty() {
            report.push((*spec, loaded.issues.clone()));
        }
        active.insert(spec.id, loaded);
    }
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = Some(active);
    report
}

/// The text `spec` renders from in this process.
pub fn active(spec: &TemplateSpec) -> (String, TemplateSource) {
    let guard = ACTIVE.read().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref().and_then(|m| m.get(spec.id)) {
        Some(loaded) => (loaded.text.clone(), loaded.source.clone()),
        None => (spec.builtin.to_owned(), TemplateSource::Builtin),
    }
}

/// Render `spec` with `values`, from the active text.
pub fn render(spec: &TemplateSpec, values: &[(&str, &str)]) -> String {
    fill(&active(spec).0, values)
}

/// Render `spec` from the rewrite on disk right now, ignoring what a
/// conversation installed. For one-shot calls outside a conversation.
/// No prompt directory → the built-in.
pub fn render_fresh(spec: &TemplateSpec, values: &[(&str, &str)]) -> String {
    match default_dir() {
        Some(dir) => fill(&load_from(&dir, spec).text, values),
        None => fill(spec.builtin, values),
    }
}

/// Where the owner's rewrites live: the config root's `prompts/`.
///
/// Beside `env.conf` and `keys.toml`, and derived from the config root the
/// settings page derives those from — `dio_core::paths` — so the page that saves
/// a rewrite and the chat that reads it cannot disagree about where it is. There
/// is no `env.conf` key for it for the same reason.
///
/// `DIORAMA_PROMPT_DIR` overrides it, for tests only; the settings page does
/// not offer it. `None` when neither is set: no directory, no rewrites, the
/// built-ins.
pub fn default_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("DIORAMA_PROMPT_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(dio_core::paths::config_dir().ok()?.join("prompts"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: TemplateSpec = TemplateSpec {
        id: "t",
        title: "测试",
        builtin: "A {%x%} B {%y%}",
        slots: &[
            Slot {
                name: "x",
                carries: "甲",
                if_missing: "模型看不到甲。",
            },
            Slot {
                name: "y",
                carries: "乙",
                if_missing: "模型看不到乙。",
            },
        ],
    };

    #[test]
    fn fill_replaces_known_slots_and_keeps_the_rest() {
        assert_eq!(fill("A {%x%} B {%z%}", &[("x", "1")]), "A 1 B {%z%}");
    }

    #[test]
    fn fill_never_expands_a_value() {
        // A line of the story that happens to look like a slot is still a
        // line of the story.
        assert_eq!(
            fill("{%x%}|{%y%}", &[("x", "{%y%}"), ("y", "2")]),
            "{%y%}|2"
        );
    }

    #[test]
    fn fill_keeps_an_unclosed_opener() {
        assert_eq!(fill("a {%x b", &[("x", "1")]), "a {%x b");
    }

    #[test]
    fn fill_leaves_reference_placeholders_alone() {
        let text = "写 {{char_00000001:苏晚}}，{%x%}";
        assert_eq!(fill(text, &[("x", "1")]), "写 {{char_00000001:苏晚}}，1");
    }

    #[test]
    fn no_file_is_the_builtin() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_from(dir.path(), &SPEC);
        assert_eq!(loaded.source, TemplateSource::Builtin);
        assert_eq!(loaded.text, SPEC.builtin);
        assert!(loaded.issues.is_empty());
    }

    #[test]
    fn a_saved_rewrite_is_used_and_fingerprinted() {
        let dir = tempfile::tempdir().unwrap();
        let issues = save_override(dir.path(), &SPEC, "C {%x%} D {%y%}").unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        let loaded = load_from(dir.path(), &SPEC);
        assert_eq!(loaded.text, "C {%x%} D {%y%}");
        match &loaded.source {
            TemplateSource::Override { fingerprint } => assert_eq!(fingerprint.len(), 16),
            other => panic!("expected an override, got {other:?}"),
        }
    }

    #[test]
    fn a_rewrite_that_drops_or_misspells_a_slot_is_used_and_reported() {
        // Open, not refused: the owner ruled the high-risk parts are theirs
        // to change. The report is what makes the risk visible.
        let dir = tempfile::tempdir().unwrap();
        let issues = save_override(dir.path(), &SPEC, "C {%x%} D {%yy%}").unwrap();
        assert_eq!(
            issues,
            vec![
                TemplateIssue::MissingSlot("y".into()),
                TemplateIssue::UnknownSlot("yy".into())
            ]
        );
        assert_eq!(load_from(dir.path(), &SPEC).text, "C {%x%} D {%yy%}");
    }

    #[test]
    fn an_empty_rewrite_falls_back_to_the_builtin() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(override_path(dir.path(), &SPEC), " \n ").unwrap();
        let loaded = load_from(dir.path(), &SPEC);
        assert_eq!(loaded.text, SPEC.builtin);
        assert_eq!(loaded.source, TemplateSource::Builtin);
        assert_eq!(loaded.issues, vec![TemplateIssue::Empty]);
    }

    #[test]
    fn a_changed_builtin_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        save_override(dir.path(), &SPEC, "C {%x%} D {%y%}").unwrap();
        // The release that wrote the base copy shipped different wording.
        fs::write(base_path(dir.path(), &SPEC), "older wording {%x%} {%y%}").unwrap();
        assert_eq!(
            load_from(dir.path(), &SPEC).issues,
            vec![TemplateIssue::BuiltinChanged]
        );
    }

    #[test]
    fn a_hand_written_rewrite_has_no_base_and_no_changed_report() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(override_path(dir.path(), &SPEC), "C {%x%} D {%y%}").unwrap();
        assert!(load_from(dir.path(), &SPEC).issues.is_empty());
    }

    #[test]
    fn reset_brings_back_the_builtin() {
        let dir = tempfile::tempdir().unwrap();
        save_override(dir.path(), &SPEC, "C {%x%} D {%y%}").unwrap();
        reset_override(dir.path(), &SPEC).unwrap();
        assert_eq!(load_from(dir.path(), &SPEC).source, TemplateSource::Builtin);
        // Twice is fine: nothing to remove is not a failure.
        reset_override(dir.path(), &SPEC).unwrap();
    }

    #[test]
    fn a_dropped_slot_says_what_the_model_will_do_instead() {
        let text = TemplateIssue::MissingSlot("y".into()).describe(&SPEC);
        assert_eq!(text, "删掉了 {%y%}（乙）。模型看不到乙。");
        assert_eq!(
            TemplateIssue::MissingSlot("y".into()).severity(),
            Severity::High
        );
    }

    #[test]
    fn a_misspelled_slot_says_it_will_be_copied() {
        let text = TemplateIssue::UnknownSlot("yy".into()).describe(&SPEC);
        assert!(text.starts_with("{%yy%} 不是这个提示词的变量"), "{text}");
        assert!(text.contains("照抄"), "{text}");
    }
}
