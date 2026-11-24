//! 守门：产品代码里不许再出现旧占位符写法 `{{char:ID}}` / `{{user:ID}}`。
//!
//! 背景（Hark 验收 #21 必须改项）：清单第 2 项把占位符统一成
//! `{{char_XXXXXXXX:名字}}`，旧写法被拒绝。交付报告里「生产代码零残留」
//! 是手工 grep 的结论；这条测试把它变成每次 `cargo test` 都会检查的事实。
//!
//! # 扫什么
//!
//! - `crates/*/src/**/*.rs` 与 `frontend/src-tauri/src/**/*.rs`，每个文件只扫
//!   第一个 `#[cfg(test)]` 之前的部分（测试模块按惯例在文件末尾；它们本来
//!   就要拿旧写法当输入，断言它被拒绝）。
//! - `crates/*/assets/**`：`include_str!` 进二进制的提示词与脚手架。
//!
//! # 不算违规
//!
//! - 注释行（`//`、`///`、`//!`）：文档要讲旧写法是什么。
//! - `format!` 转义后的 `{{{{char:` / `{{{{user:`：那是告诉用户「旧写法不再
//!   读取」的错误文案。
//!
//! `tests/` 目录整个不扫。

use std::fs;
use std::path::{Path, PathBuf};

const LEGACY: [&str; 2] = ["{{char:", "{{user:"];
const ESCAPED: [&str; 2] = ["{{{{char:", "{{{{user:"];

fn repo_root() -> PathBuf {
    // crates/dio_core → 仓库根
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name == "tests" || name == "target" || name == "node_modules" {
                continue;
            }
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// 一行是否违规（已排除注释与转义写法）。
fn offends(line: &str) -> bool {
    if line.trim_start().starts_with("//") {
        return false;
    }
    let mut s = line.to_owned();
    for e in ESCAPED {
        s = s.replace(e, "");
    }
    LEGACY.iter().any(|l| s.contains(l))
}

/// 一个 Rust 源文件里违规的行号（只看第一个 `#[cfg(test)]` 之前）。
fn offending_lines_rs(text: &str) -> Vec<usize> {
    text.lines()
        .take_while(|l| l.trim() != "#[cfg(test)]")
        .enumerate()
        .filter(|(_, l)| offends(l))
        .map(|(i, _)| i + 1)
        .collect()
}

#[test]
fn the_checker_catches_the_old_spelling_and_spares_comments_and_escapes() {
    assert!(offends(r#"let s = "{{char:char_00000002}}来了";"#));
    assert!(offends(r#"format!("{{user:{id}}}")"#));
    assert!(!offends("/// The old spelling: `{{char:char_00000002}}`."));
    assert!(!offends(
        r#"    "the old `{{{{char:ID}}}}` spelling is not read any more""#
    ));
    assert!(!offends(r#"let s = "{{char_00000002:苏晚}}来了";"#));
    assert_eq!(
        offending_lines_rs("let a = 1;\n#[cfg(test)]\nlet b = \"{{char:x}}\";\n"),
        Vec::<usize>::new()
    );
}

#[test]
fn product_code_never_writes_the_old_placeholder_spelling() {
    let root = repo_root();
    let mut files = Vec::new();

    let crates = root.join("crates");
    for krate in fs::read_dir(&crates).expect("crates/").flatten() {
        let src = krate.path().join("src");
        let mut rs = Vec::new();
        walk(&src, &mut rs);
        files.extend(
            rs.into_iter()
                .filter(|p| p.extension().is_some_and(|e| e == "rs")),
        );
        walk(&krate.path().join("assets"), &mut files);
    }
    let mut tauri = Vec::new();
    walk(&root.join("frontend/src-tauri/src"), &mut tauri);
    files.extend(
        tauri
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "rs")),
    );

    assert!(
        files.len() > 50,
        "scanned only {} files from {} — the walk is not finding the sources",
        files.len(),
        root.display()
    );

    let mut offences = Vec::new();
    for path in &files {
        let Ok(text) = fs::read_to_string(path) else {
            continue; // 二进制资源
        };
        let lines = if path.extension().is_some_and(|e| e == "rs") {
            offending_lines_rs(&text)
        } else {
            text.lines()
                .enumerate()
                .filter(|(_, l)| LEGACY.iter().any(|x| l.contains(x)))
                .map(|(i, _)| i + 1)
                .collect()
        };
        for n in lines {
            let rel = path.strip_prefix(&root).unwrap_or(path);
            offences.push(format!("{}:{n}", rel.display()));
        }
    }

    assert!(
        offences.is_empty(),
        "旧占位符写法 {{{{char:ID}}}} / {{{{user:ID}}}} 出现在产品代码里，\
         请改成 {{{{char_XXXXXXXX:名字}}}}：\n{}",
        offences.join("\n")
    );
}
