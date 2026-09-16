//! B6c2-beta Persistence Slice 2C: the storage layer stays backend-neutral.
//!
//! The architecture boundary requires that persistence never depends on a
//! concrete embedding implementation. This guard scans this crate's production
//! sources for the names of runtimes, model families, and providers.
//!
//! Two failure modes are guarded against explicitly:
//!
//! * **a guard that scans nothing passes vacuously.** The scan asserts that the
//!   source directory exists and that a plausible number of files were actually
//!   read before it asserts anything about their contents;
//! * **a guard that cannot fail proves nothing.** A counter-control feeds the
//!   same matcher a line that should be rejected and asserts that it is.
//!
//! Comments are scanned too. A comment naming a backend is not a dependency, but
//! it is exactly how a neutral layer starts drifting, so mentions are reported
//! rather than silently ignored.

use std::path::{Path, PathBuf};

/// Concrete runtimes, model families, and providers this crate must not name.
const BANNED: &[&str] = &[
    "onnx",
    "candle",
    "stub",
    "e5",
    "bge",
    "cuda",
    "tokenizer",
    "ort",
    "torch",
    "gguf",
];

fn source_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory must be readable") {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Which banned term a line contains, matched on whole words so that ordinary
/// identifiers (`sort`, `report`, `verse`) cannot produce a false positive.
fn banned_term(line: &str) -> Option<&'static str> {
    let lowered = line.to_lowercase();
    let words: Vec<String> = lowered
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_string)
        .collect();
    BANNED
        .iter()
        .copied()
        .find(|term| words.iter().any(|w| w == term))
}

fn is_comment(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
}

#[test]
fn the_storage_production_code_names_no_embedding_backend() {
    let root = source_root();
    assert!(
        root.is_dir(),
        "the guard would scan nothing: {root:?} does not exist"
    );

    let mut files = Vec::new();
    rust_files(&root, &mut files);
    assert!(
        files.len() >= 5,
        "the guard scanned only {} files; it is not seeing the crate",
        files.len()
    );

    let mut code_hits: Vec<String> = Vec::new();
    let mut comment_hits: Vec<String> = Vec::new();

    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for (number, line) in text.lines().enumerate() {
            let Some(term) = banned_term(line) else {
                continue;
            };
            let name = file.strip_prefix(&root).unwrap().display().to_string();
            let hit = format!("{name}:{}: {term}", number + 1);
            if is_comment(line) {
                comment_hits.push(hit);
            } else {
                code_hits.push(hit);
            }
        }
    }

    assert!(
        code_hits.is_empty(),
        "the storage layer names a concrete embedding backend in code: {code_hits:?}"
    );

    // Disclosed, never folded into the pass: a comment mention is not a
    // dependency, but it is worth seeing in the test output.
    if !comment_hits.is_empty() {
        eprintln!("comment-only backend mentions (disclosed, not a failure): {comment_hits:?}");
    }
}

#[test]
fn the_matcher_would_actually_catch_a_violation() {
    // Counter-control: if this fails, the test above is meaningless.
    assert_eq!(banned_term("use ort::Session;"), Some("ort"));
    assert_eq!(
        banned_term("    let model = onnx::load(path)?;"),
        Some("onnx")
    );
    assert_eq!(banned_term("// runs on CUDA"), Some("cuda"));

    // ...and would not fire on ordinary storage vocabulary.
    assert_eq!(banned_term("    entries.sort();"), None);
    assert_eq!(banned_term("    let report = summarize();"), None);
    assert_eq!(banned_term("    // support for the reverse order"), None);
}
