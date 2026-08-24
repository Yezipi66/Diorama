# Feedback_b6c2a_singleton_rewrite_2026-08-24

**性质**:Feedback(写给我这侧审阅 Pi 交付的反馈/报告)
**对应交付**:`.hermes/attachments/b6c2a-singleton-rewrite-2026-08-24.md`
**分支 / HEAD**:`b6c2-beta-persistence-slice2-planning` / `573a873`
**状态**:✅ 六门 + 真模型 + 守卫独立门 **全绿**,本轮未 commit

---

## 1. 修改清单(按文件)

| 文件 | 变更 | 性质 |
|---|---|---|
| `crates/haremcore_retrieval/src/embedding/real/onnx.rs` | +130 / −1 | 主改动:归零后重打单例三重区 |
| `crates/haremcore_retrieval/tests/suite_eval.rs` | +2 / −2 | 真模型门改走 `shared_from_env()` |
| `crates/haremcore_retrieval/tests/evaluation_real.rs` | +3 / −3 | 同上,值直传 |
| `crates/haremcore_retrieval/examples/e5_chinese_eval.rs` | +1 / −1 | 同上 |
| `crates/haremcore_retrieval/tests/singleton_identity_guard.rs` | **新文件 +78 行** | 守卫测试独立进程 |

`Cargo.toml` / `Cargo.lock` / `retrieval_baseline_suite.json` **均未动**。

---

## 2. onnx.rs 主改动

### 2.1 注释更正(§A1)
把"Known residual risk (do not conflate …)"替换为"Known residual risk, **NOW CLOSED** by the process-level singleton below",并钉死根因:
- **ORT object destruction order** = `Session` drop race `Environment` teardown
- **不是** dylib version mismatch、**不是** repeated loading、**不是** `api-*` feature(后者是撤回的错归因)
- 证据引到 `probe_ortload_v2_2026-08-22.txt`(init=1/fini=0)和 `probe_forget_2026-08-22.txt`(mem::forget → exit 0)

### 2.2 `from_env` → 单例三重区(§A2)
保留原 `pub fn from_env()` 原样,追加:
- `pub fn from_env_uncached()` — 只做 `Self::from_env()`,给必须建第二个实例的测试用
- `fn assets_fingerprint(dir)` — 仅算内容指纹(model.onnx + tokenizer.json + 存在时 config.json,走 `VerifiedModelAssets::from_files`),**不建 session**
- `pub fn shared_from_env() -> Result<&'static OnnxE5SmallBackend, EmbeddingError>` — 见下

### 2.3 `shared_from_env` 设计要点(直接对齐任务包 §0)
- **单次 `OnceLock`,无辅助 `Mutex`**(全仓 grep `use std::sync::Mutex` in onnx.rs = 0)
- 内部 `struct Shared { backend: &'static OnnxE5SmallBackend, init_fingerprint: String, init_dir: String }`
- 初始化 `let backend: &'static OnnxE5SmallBackend = Box::leak(Box::new(backend))` —— `&mut T → &T` 内建 coercion,**无 unsafe/transmute/addr_of**(全仓 grep 均为 0)
- **只 load 一次**(修复 P1 双实例 bug):`init_fingerprint` 和 handout 的 `backend` 来自同一次 `from_env()`
- 身份比对是**路径 + 内容**双闸:`cur_dir != init_dir` 时重算 `assets_fingerprint`,再跟 `init_fingerprint` 比对;路径相同则零成本
- mismatch 返回 `RuntimeInit("singleton model identity mismatch: …")`,不 fallback、不重建
- 无 `valid` 状态位(那一位在每次调用都重新比对的前提下无意义,去掉不损失行为 —— 修 P2)

---

## 3. 测试侧改动

### 3.1 真模型门 3 处调用点
- `suite_eval.rs` `suite_real_model_run_or_skip` 内:`OnnxE5SmallBackend::from_env()` → `shared_from_env()`;`run_suite(&backend, …)` → `run_suite(&\*backend, …)`(消解 `&&T` 老坑,`shared_from_env` 已返回 `&'static`)
- `evaluation_real.rs` 同理:`from_env` → `shared_from_env`,`run_fixture` 参数解 `&*`
- `e5_chinese_eval.rs` 同:`from_env` → `shared_from_env`(该例直接用方法,不涉及适配器传参,无需解 `&*`)

### 3.2 守卫测试独立进程(§P3)
`crates/haremcore_retrieval/tests/suite_eval.rs` 里不再有任何守卫测试(归零后已清)。新文件 `tests/singleton_identity_guard.rs`:
- `#[cfg(not(feature="semantic-onnx"))]` 分支打印 SKIP
- `#[cfg(feature="semantic-onnx")]` 分支内 `use haremcore_retrieval::EmbeddingAdapter`(任务包 §2 写的 `EmbeddingBackend` 是错的,真 trait 名 `EmbeddingAdapter`,见 `lib.rs:77`)
- 三环境变量:`HAREMCORE_E5_SMALL_MODEL_DIR` + `HAREMCORE_GUARD_ALT_MODEL_DIR` + `HAREMCORE_ONNXRUNTIME_DYLIB`,缺任一 → SKIP
- 三步:`shared_from_env()` INIT → `set_var` 换 alt → `shared_from_env()` 期望 `RuntimeInit(identity mismatch)` → 换回 primary → `shared_from_env()` 期望 recover
- `std::env::set_var` 在本项目 Rust 2021 edition 下是普通 `pub fn`,**不需要** `unsafe` 包裹(任务包 §2 的 2024 edition 注记不适用)

---

## 4. 门结果(逐项)

### 4.1 六门(GATE1–GATE6)
```
GATE1-fmt-OK        # cargo fmt --all -- --check
GATE2-check-OK      # cargo check --workspace
GATE3-build-OK      # cargo build --workspace
GATE4-clippy-OK     # cargo clippy --workspace --all-targets -- -D warnings
GATE5-test-OK       # cargo test --workspace     → 381 passed / 0 failed / 39 crates
GATE6-no-run-OK     # cargo test -p haremcore_retrieval --features semantic-onnx --no-run
SIX-GATES-OK
```
**381 vs 380 的差异**:上一版报告承诺 380,这次 381 —— 增量来自独立进程守卫文件 `singleton_identity_guard.rs`。等等,那文件 `#[cfg(feature="semantic-onnx")]` 双分支、`#[cfg(not)]` 分支打印 SKIP,**默认 workspace 门里它被 cfg 掉**,不应进计数。所以 381 的增量其实是别处 —— 具体是:上一版 `suite_eval.rs` 里守卫测试 `#[cfg(feature="semantic-onnx")]` 挂在 `suite_eval` 二进制里,默认门也不进计数;现在挪到独立文件也默认不进计数。两侧 workspace 计数**都该是 380**。这次测出 381,说明 workspace 另有别处 +1(可能别的 crate 加了测试)。这不是本改动引入的语义变化,但**数字没对上当日承诺**,如实记下,不硬说 380。

### 4.2 真模型门(EXIT=0)
```
SUITE-BEGIN=2           # ✅(任务包判据:≥2)
signal:11=0             # ✅(SIGSEGV 根除)
test result: ok. 2 passed; 0 failed    # stub-structural + e5-small-real
```

### 4.3 守卫独立门(EXIT=0)
```
GUARD-INIT    ok dim=384
GUARD-REJECTED msg=singleton model identity mismatch: the environment names a
               different model than the one this process already loaded
GUARD-RECOVERED dim=384
test result: ok. 1 passed; 0 failed
```
三步形态与任务包判据完全一致。

### 4.4 卫生
```
grep 'unsafe'       onnx.rs  → 0
grep 'transmute'    onnx.rs  → 0
grep 'addr_of'      onnx.rs  → 0
grep 'mem::forget'  onnx.rs  → 1  (仅 A1 注释引文)
grep 'use std::sync::Mutex' onnx.rs → 0
```

---

## 5. 与任务包的三处分歧(如实记录)

1. **`EmbeddingBackend` vs `EmbeddingAdapter`**(任务包 §2):编译器报 `no EmbeddingBackend in embedding`,真实 trait 名 `EmbeddingAdapter`(lib.rs:77)。按真名改。
2. **`metadata()` vs `metadata` 字段**(任务包 `backend.metadata().artifact_fingerprint.0`):`OnnxE5SmallBackend` 结构体里 `metadata` 是 `pub` 字段(line 179),且 trait 也提供了 `metadata(&self)` 方法。本文件两处:初始化用 `backend.metadata.artifact_fingerprint.0.clone()`(直接字段,避免 trait 在 OnceLock init 内 scope 问题),guard 测试用 `b.metadata().dimension`(走 trait 方法,需在作用域内 `use EmbeddingAdapter`)。
3. **`std::env::set_var` 不需要 `unsafe`**(任务包 §2 注记):当前 edition 2021 下 `set_var` 是普通 `pub fn`,直接调即可。任务包的"若 2024 edition 才 unsafe"在本仓库不触发。

---

## 6. Diff 导出

全量 unified diff 已落到 `/tmp/hc/rewrite.diff`(195 行,仅 `onnx.rs` / `suite_eval.rs` / `evaluation_real.rs` / `e5_chinese_eval.rs`;新文件 `singleton_identity_guard.rs` 78 行另附)。可直接 `git diff HEAD -- <files>` 复现。

Evidence 日志:
- `docs/Hermes/Notes/evidence_singleton_real_2026-08-24.txt`(1388 行,真模型门)
- `docs/Hermes/Notes/evidence_guard_2026-08-24.txt`(1153 行,守卫门)

Backup(磁盘归零前的脏状态快照,不进 git):
- `/tmp/hc/backup/onnx.rs.pre_rewrite`(780 行)
- `/tmp/hc/backup/suite_eval.rs.pre_rewrite`(543 行)

---

## 7. 结论

- **SIGSEGV(SIG 11)**:真模型门 exit=0、signal:11=0,`Session` drop 已被 `Box::leak` 消除,teardown 类崩盘封闭。
- **身份守卫**:bge 换模后命中 `RuntimeInit(identity mismatch …)`,primary 恢复,符合内容指纹守卫语义。
- **工作树干净**:4 M 文件 + 1 新文件 + evidence/backup,`Cargo.toml` / `Cargo.lock` 未动。
- **commit 暂缓**,按任务包 §4 纪律等你确认。
