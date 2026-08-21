# HaremCore 收口操作单 · 2026-08-20

> ⚠️ **本文件中的所有代码改动均未经编译验证** —— 沙箱内无 Rust 工具链。
> 请按 `docs/CI_GATES.md` 的顺序在权威环境跑完门禁后再合入。
>
> 四项互相独立,可分四笔提交,任何一项失败不影响其余三项。

---

## 1️⃣ `.gitignore` —— 豁免 `docs/Hermes/Notes/`

### 背景

`docs/Hermes/` 整目录被排除在版本控制之外。这对**证据文件**是正确的
(CR 报告、门禁日志都是一次性快照),但 `Notes/` 下放的是**工作流文档**,
不是快照 —— 它们需要长期演进,却因为不在 git 里而无人维护、无从追溯。

`TESTBED.md` 烂到引用一个不存在的 `scripts/` 目录都没被发现,根因就在这里。

### 改动

**文件:`.gitignore`**

改前(全文 4 行):

```gitignore
/target
**/*.rs.bk
Cargo.lock.orig
docs/Hermes/
```

改后:

```gitignore
/target
**/*.rs.bk
Cargo.lock.orig

# Review correspondence and gate evidence are one-shot snapshots of a single
# run; they are deliberately kept out of version control.
docs/Hermes/
# Working notes are the exception: they are long-lived process documents, not
# snapshots, and must be reviewable and diffable like any other doc.
!docs/Hermes/Notes/
!docs/Hermes/Notes/**
```

### ⚠️ 一个 gitignore 语义陷阱

git 的规则是:**如果父目录已被排除,git 不会下降进去,子项的 `!` 否定不生效。**

上面之所以能工作,是因为 `docs/Hermes/` 结尾**没有** `/*` 通配 —— 但为了绝对
保险,请务必用下面这条命令**实测**,不要假设:

```sh
git check-ignore -v docs/Hermes/Notes/TESTBED.md
```

- **无输出 + 退出码 1** ⇒ ✅ 豁免生效
- **打印出规则行** ⇒ ❌ 未生效,改用下面这个等价写法:

```gitignore
docs/Hermes/*
!docs/Hermes/Notes/
```

### 生效后需手动补一步

`.gitignore` 只影响未跟踪文件。`Notes/` 下的文件从未被跟踪过,所以要显式加入:

```sh
git add docs/Hermes/Notes/
git status --short          # 确认只多出 Notes/ 下的文件,没有别的
```

---

## 2️⃣ 删除废弃的 `test` 分支

### 依据(实测,非推测)

| 观察 | 结论 |
|---|---|
| 本机 `logs/refs/heads/test` **为空文件** | 该分支从未被 checkout 或更新过 |
| `HEAD` reflog 显示实际做法 = 从 `master` 拉特性分支直接 commit | `test` 不在任何现行路径上 |
| 旧文档写 `test @ 6a3901b`,实际 packed-refs 是 `2a34f9c` | 文档与实际早已脱节 |

⇒ 保留它只会误导下一个读文档的人。

### 操作

```sh
# 先留一份可回溯的记录,再删(hash 记下来,后悔了随时能恢复)
git rev-parse test
# 预期:2a34f9c375327de8c0e8e696540621ff94b4cf42

git branch -d test          # 若提示未合并,确认上面的 hash 已记录后用 -D
git push origin --delete test
```

> 💡 `legacy-python-freeze`(`f9326b62`)**保持不动** —— 它是有意冻结的,
> 与 `test` 的性质完全不同,别一起删了。

---

## 3️⃣ B0 陈旧声明清理(5 个文件 / 6 处)

### 判据

**声称「我现在处于什么阶段」的注释会过期;记录「哪一步做了什么」的不会。**

⇒ 因此下面**只删阶段性现状声称,保留演进史叙述**。

### ✅ 明确保留(不要动)

| 位置 | 原文 | 保留理由 |
|---|---|---|
| `haremcore_core/src/lib.rs:3` | `B0 established the engineering baseline: ...` | **过去时**,是 B0→B6 演进史的第一段,准确 |
| `haremcore_core/src/lib.rs:158` | `... a throwaway shape for B0 verification.` | **至今仍然属实**,`SmokeFixture` 确实是 B0 遗留 |

### 改动 3.1 —— 工作区根 `Cargo.toml`

改前(第 1-2 行):

```toml
# HaremCore — Cargo workspace (B0 engineering baseline)
# B0 scope: engineering skeleton verification ONLY. No business logic.
```

改后:

```toml
# HaremCore — Cargo workspace.
# Crate layout: core (runtime input assembly + memory domain), store
# (persistence), retrieval (embedding + recall), cli (thin shell).
```

### 改动 3.2 —— `crates/haremcore_core/Cargo.toml`

改前(第 7 行):

```toml
description = "HaremCore core library (B0 skeleton: no business logic)"
```

改后:

```toml
description = "HaremCore core library: runtime input assembly and the character memory domain"
```

### 改动 3.3 —— `crates/haremcore_cli/Cargo.toml`

改前(第 7 行):

```toml
description = "HaremCore CLI binary (B0 skeleton: hello / version / parse)"
```

改后:

```toml
description = "HaremCore CLI binary: a thin shell over haremcore_core"
```

> 说明:原文的 `hello / version / parse` **本身是准确的**,但把命令清单写进
> 包描述意味着**每加一个命令就要改一次** —— 同样是会过期的写法。
> 命令清单的单一事实源是 `help_text()`,不复制。

### 改动 3.4 —— `crates/haremcore_cli/src/main.rs`

改前(第 1 行):

```rust
//! HaremCore CLI — B0 engineering baseline.
```

改后:

```rust
//! HaremCore CLI — the process shell.
```

> 紧随其后的 `//! Thin shell: collect args, delegate to ...` 那段
> **完全准确,原样保留**。

### 改动 3.5 —— `crates/haremcore_core/src/lib.rs` 的 CLI banner ⭐

这是**唯一一处用户能直接看见的**陈旧声明。

改前(第 180-196 行):

```rust
/// CLI help text.
pub fn help_text() -> String {
    format!(
        "haremcore {VERSION} — B0 engineering baseline

USAGE:
```

改后:

```rust
/// CLI help text.
pub fn help_text() -> String {
    format!(
        "haremcore {VERSION}

USAGE:
```

**其余部分(USAGE / COMMANDS / OPTIONS 全部内容)一字不改。**

> ✅ 已核实:banner 文本**未被任何 golden 文件或测试断言**
> (`crates/` 全树 grep `engineering baseline` 只命中 `main.rs:1`),
> 因此本改动不会让任何测试变红。
>
> 💡 只留版本号是有意的:版本号由 `env!("CARGO_PKG_VERSION")` 自动跟随
> `Cargo.toml`,**永远不会过期**。任何手写的阶段/状态描述都会。

---

## 4️⃣ ONNX Runtime 环境配置(交给本地 AI 执行)

### 目的

关掉 B6c2-α 唯一显式未关的门 —— 真实模型验证。没有这一步,
基线台建好也跑不动真模型。

### 需要满足的两个环境变量

代码里的读取点是 `crates/haremcore_retrieval/src/embedding/real/onnx.rs`:

| 变量 | 出处 | 要求 |
|---|---|---|
| `HAREMCORE_E5_SMALL_MODEL_DIR` | `onnx.rs:32` | 目录,**必须同时含** `model.onnx` / `tokenizer.json` / `config.json` |
| `HAREMCORE_ONNXRUNTIME_DYLIB` | `onnx.rs:37` | 指向 ONNX Runtime 动态库**文件本身**(Linux 上是 `libonnxruntime.so`),不是目录 |

⭐ 第二个变量存在是因为 `ort` 走 **load-dynamic** 模式 ——
它**不会**自己去系统路径找库,必须显式告诉它。这是最常见的配置失败点。

### 关键约束

- ⭐ **全程离线**:模型必须预先下载到本地目录,代码运行期**不联网**
- 模型:`intfloat/multilingual-e5-small`,HF commit
  `614241f622f53c4eeff9890bdc4f31cfecc418b3`,输出维度 384
- ONNX Runtime 取 **CPU 版本**即可(本项目不依赖 GPU 执行提供器)
- ⚠️ 动态库的 ABI 版本要与 `Cargo.toml` 里 `ort` 的版本匹配;不匹配的表现是
  **运行期 panic 而不是编译错误**

### 验证顺序(逐级排除,别跳步)

```sh
# ① 只验编译,不需要任何环境变量。失败 = 代码问题,与配置无关
cargo test -p haremcore_retrieval --features semantic-onnx --no-run

# ② 确认两个变量都指向真实存在的东西
ls -l "$HAREMCORE_E5_SMALL_MODEL_DIR"       # 应看到 3 个文件齐全
ls -l "$HAREMCORE_ONNXRUNTIME_DYLIB"        # 应是一个 .so 文件

# ③ 真正运行。⭐ --show-output 不可省
cargo test -p haremcore_retrieval --features semantic-onnx -- --show-output
```

### ⚠️ 怎么判断它是真跑了还是偷偷跳过了

`evaluation_real` 在缺少环境变量时会**自我跳过并 pass**。
所以「绿了」不等于「跑了」。

⇒ 判据是:③ 的输出里**不能**出现 SKIP 说明行。
如果仍然出现,说明变量没被子进程读到(常见于 `sudo`、不同 shell、
或写在 `.bashrc` 但用非交互 shell 跑)。

### 顺带

```sh
set -o pipefail
```

凡是要 `| tee` 存证的链条都必须先开这个 —— 否则退出码取自 `tee`,
测试全红也照样打印 `OK`。

---

## 提交建议

四笔独立提交,互不依赖:

1. `chore: exempt docs/Hermes/Notes from gitignore and track working notes`
2. `docs: rewrite TESTBED.md to match the current verification workflow`
3. `chore: remove stale B0 stage claims from package metadata and CLI banner`
4. (环境配置无代码改动,不产生提交)
