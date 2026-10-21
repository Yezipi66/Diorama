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
//! [`install`] reads the owner's directory once, when a process starts, and
//! every render after that uses what it found. A process that never calls it
//! — every test, every tool that is not the chat — renders the built-ins.
//! That is deliberate: a test that asserts on a prompt's wording must not
//! depend on what happens to be in somebody's prompt directory.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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
    pub slots: &'static [&'static str],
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
        if !present.iter().any(|p| p == slot) {
            issues.push(TemplateIssue::MissingSlot((*slot).to_owned()));
        }
    }
    for p in &present {
        if !spec.slots.iter().any(|s| *s == p.as_str())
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

static ACTIVE: OnceLock<HashMap<&'static str, Loaded>> = OnceLock::new();

/// Read every template's rewrite from `dir`, once, for the rest of the
/// process. Returns what the owner should know, per template id.
///
/// Called a second time it changes nothing and returns nothing: the prompts
/// a running conversation is using do not change under it. A rewrite takes
/// effect from the next start, which is when the chat process is restarted
/// anyway.
pub fn install(dir: &Path) -> Vec<(&'static str, Vec<TemplateIssue>)> {
    let mut report = Vec::new();
    let mut active = HashMap::new();
    for spec in ALL {
        let loaded = load_from(dir, spec);
        if !loaded.issues.is_empty() {
            report.push((spec.id, loaded.issues.clone()));
        }
        active.insert(spec.id, loaded);
    }
    if ACTIVE.set(active).is_err() {
        return Vec::new();
    }
    report
}

/// The text `spec` renders from in this process.
pub fn active(spec: &TemplateSpec) -> (String, TemplateSource) {
    match ACTIVE.get().and_then(|m| m.get(spec.id)) {
        Some(loaded) => (loaded.text.clone(), loaded.source.clone()),
        None => (spec.builtin.to_owned(), TemplateSource::Builtin),
    }
}

/// Render `spec` with `values`, from the active text.
pub fn render(spec: &TemplateSpec, values: &[(&str, &str)]) -> String {
    fill(&active(spec).0, values)
}

/// Every template the owner can rewrite.
///
/// A prompt joins this list when its wording moves out of a `format!` call
/// and into a [`TemplateSpec`]. The settings page lists exactly these.
pub const ALL: &[&TemplateSpec] = &[&crate::prompt::WRITE_JUDGE];

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: TemplateSpec = TemplateSpec {
        id: "t",
        title: "测试",
        builtin: "A {%x%} B {%y%}",
        slots: &["x", "y"],
    };

    #[test]
    fn fill_replaces_known_slots_and_keeps_the_rest() {
        assert_eq!(fill("A {%x%} B {%z%}", &[("x", "1")]), "A 1 B {%z%}");
    }

    #[test]
    fn fill_never_expands_a_value() {
        // A line of the story that happens to look like a slot is still a
        // line of the story.
        assert_eq!(fill("{%x%}|{%y%}", &[("x", "{%y%}"), ("y", "2")]), "{%y%}|2");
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
    fn every_builtin_has_exactly_its_slots() {
        // A built-in that drops or misspells its own slot would ship a prompt
        // missing a value, and nothing else would notice.
        for spec in ALL {
            assert!(check(spec, spec.builtin).is_empty(), "{}", spec.id);
        }
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<_> = ALL.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ALL.len());
    }
}
