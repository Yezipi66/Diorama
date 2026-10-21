#!/usr/bin/env node
/**
 * 把 `diorama` CLI 编出来，放进 Tauri 的 sidecar 位置。
 *
 * # 为什么需要这个脚本
 *
 * 打包出来的应用原来**没有** CLI：`tauri.conf.json` 的 `externalBin` 是空的，
 * 而界面起对话进程时找的就是这个二进制 —— 于是装出来的 AppImage / deb / msi
 * 里没有它，任何普通用户机器上「开新对话」都报「没有那个文件或目录」。
 * （所有者本机能跑通只是因为 `~/.local/bin/diorama` 那条手工软链。）
 *
 * 现在 `bundle.externalBin: ["binaries/diorama"]` 让应用自带 CLI。Tauri 找的
 * 是**带 target triple 的文件名**：`external_binaries()`（tauri-utils）会给
 * 路径拼上 `-{target_triple}`，Windows 再加 `.exe` —— 所以磁盘上必须是
 *
 *     frontend/src-tauri/binaries/diorama-x86_64-unknown-linux-gnu
 *
 * 这个脚本负责把它放到那里，并在放之前先 `cargo build --release -p dio_cli`。
 *
 * # 什么时候跑
 *
 * `tauri.conf.json` 的 `beforeDevCommand` / `beforeBuildCommand` —— 也就是
 * `npm run tauri dev` 和 `npm run tauri build` 都会先走这里。Tauri 在跑这两个
 * hook 之前 `set_current_dir(src-tauri)`（tauri-cli 的 `build.rs::setup` /
 * `dev.rs`），所以 `__dirname` 就是 `frontend/src-tauri`，脚本不用猜 cwd。
 *
 * # dev 与 build 的产物在哪
 *
 * `tauri-build` 的 build script 会在**编译期**把 `binaries/diorama-<triple>`
 * 复制到 `target/{debug,release}/`（跟主程序同目录），bundler 打包时再复制进
 * 包里。所以：
 * - dev：界面跑 `target/debug/diorama-ui`，旁边的 `target/debug/diorama` 就是
 *   这里编出来的（release 构建的 CLI —— CLI 用 release 是刻意的，见下）。
 * - 打包：deb → `/usr/bin/`，AppImage → `usr/bin/`，macOS `.app` →
 *   `Contents/MacOS/`，msi/nsis → 安装目录。都在主程序旁边，
 *   `lib.rs` 的 `diorama_command()` 就是按「主程序旁边」找的。
 *
 * # 为什么 CLI 用 release 编
 *
 * 界面本身可能是 debug（`tauri dev`），但 CLI 是被**等结果**的那一方：它跑
 * 一整局对话循环。debug 版慢一个数量级，用户感受到的是「界面卡住了」。
 *
 * # 为什么 feature 是 `llm-http` 而不是 `llm-http,rich-input`
 *
 * `rich-input` 会把终端切成 raw mode（自己画提示行、读方向键）。而界面是用
 * `Stdio::piped()` 起这个子进程的 —— 那不是终端，是两条管道。管道上要的是
 * `PipedLines`，不是 `RichLines`。所以给界面用的 CLI 不带 `rich-input`。
 * （人自己在终端里跑 `diorama chat` 时，用仓库 README 里那条
 * `--features llm-http,rich-input` 的命令另编一份即可，两者互不相干。）
 */

"use strict";

const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const TAURI_DIR = __dirname;
const WORKSPACE_ROOT = path.resolve(TAURI_DIR, "..", "..");

/** `rustc -vV` 的 `host:` 行 —— 不猜、不硬编码。 */
function hostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const m = out.match(/^host: (\S+)$/m);
  if (!m) throw new Error(`rustc -vV 里没有 host: 行：\n${out}`);
  return m[1];
}

const host = hostTriple();
// Tauri 跑 hook 时会设 `TAURI_ENV_TARGET_TRIPLE`（tauri-cli 的
// `Interface::env()`）。`tauri build --target x86_64-pc-windows-msvc` 之类就靠
// 它知道要哪个 triple；没设（直接调脚本）就按本机编。
const triple = process.env.TAURI_ENV_TARGET_TRIPLE || host;
const cross = triple !== host;
// 用 triple 判断而不是 `process.platform`：交叉编译到 Windows 时宿主不是
// Windows，而产物要 `.exe`。
const exe = triple.includes("windows") ? ".exe" : "";

const cargoArgs = [
  "build",
  "--release",
  "-p",
  "dio_cli",
  "--bin",
  "diorama",
  "--features",
  "llm-http",
];
if (cross) cargoArgs.push("--target", triple);

console.log(`[sidecar] cargo ${cargoArgs.join(" ")}`);
execFileSync("cargo", cargoArgs, { cwd: WORKSPACE_ROOT, stdio: "inherit" });

const builtDir = cross
  ? path.join(WORKSPACE_ROOT, "target", triple, "release")
  : path.join(WORKSPACE_ROOT, "target", "release");
const built = path.join(builtDir, `diorama${exe}`);
if (!fs.existsSync(built)) {
  throw new Error(`cargo 说编好了，但找不到 ${built}`);
}

const binDir = path.join(TAURI_DIR, "binaries");
fs.mkdirSync(binDir, { recursive: true });
const staged = path.join(binDir, `diorama-${triple}${exe}`);
fs.copyFileSync(built, staged);
// copyFileSync 会带走源文件的权限位，但显式设一遍：可执行这件事不该依赖
// 「源文件恰好是 755」。
fs.chmodSync(staged, 0o755);

console.log(`[sidecar] ${built} -> ${staged}`);
