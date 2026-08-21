# HaremCore Rust — 项目恢复审计报告

> 审计日期: 2026-07-24 · 审计性质: 只读恢复与状态重建 · 审计员: 秘书代理

---

## 1. 仓库身份

| 项目 | 值 | 证据 |
|---|---|---|
| 仓库根目录 | `\\wsl.localhost\Ubuntu-24.04\home\surfacepro7\Project\Haremcore` | 目录遍历 |
| 当前分支 | **master** | `git branch --show-current` |
| HEAD commit | `633dbb0` — "B3b: Rendered input (A2 Step 5 no-op + Step 6 identity render)" | `git rev-parse HEAD` |
| 是否 Rust 重写 | **是** — Cargo.toml + rust-toolchain.toml + 全 `.rs` 源文件 | `Cargo.toml`, `rust-toolchain.toml` |
| Workspace 结构 | `crates/haremcore_core` + `crates/haremcore_cli` | `Cargo.toml` 第 5-8 行 |
| 构建系统 | Cargo (workspace resolver "2") | `Cargo.toml` |
| 主入口 | `crates/haremcore_cli/src/main.rs` → `haremcore_core::dispatch` | `main.rs`, `lib.rs` |

---

## 2. Git 状态

| 项目 | 状态 | 证据 |
|---|---|---|
| 当前分支 | **master** | `git branch --show-current` |
| HEAD commit | `633dbb0f25b286019c2b15d9237951d2f834d54c` | — |
| 工作树 | **干净** — 无修改、无暂存、无未跟踪 | `git status --short` 输出空 |
| 未完成工作证据 | 无 | — |

### 提交历史（最近 6 个）

```
633dbb0 B3b: Rendered input (A2 Step 5 no-op + Step 6 identity render)
69277b1 B3a: Composer ordering pipeline (A2 Step 3 + Step 4, ordering-only)
89e7688 B2: Character Card authoring asset schema (four sections, types-only)
9c0bb4c docs: retire README, archive B0/B1 reports, record B1 CR
d76ebb7 B1: RuntimeInput Scope skeleton types (three-axis annotation, CurrentUserInput non-compressible)
b086ee0 B0: Rust engineering baseline + salvaged docs
```

---

## 3. 项目状态文档

### 3.1 文档清单与权威性

| 文档路径 | 性质 | 权威性 | 与仓库现实的一致性 |
|---|---|---|---|
| `docs/active/SYSTEM_SCOPE_SPEC.md` (A1) | System Scope 规格 | **权威** — 宪法级 spec | ✅ 与 `scope.rs` 结构一致 |
| `docs/active/INPUT_COMPOSER_CONTRACT.md` (A2) | Input Composer 规格 | **权威** — 与 A1 共享 Joint Invariants | ✅ 与 `composer.rs` 行为一致 |
| `docs/instructions/RUNTIME_INPUT_SCOPE_MODEL.md` | RuntimeInput Scope Model | **最高权威** — 宪法级,地位高于 ESSENCE_SPEC | ✅ 与 `runtime_input.rs`/`scope.rs` 结构一致 |
| `docs/instructions/ESSENCE_SPEC.md` | Legacy 精髓规格 | 权威(但被 RUNTIME_INPUT_SCOPE_MODEL 覆盖渲染策略部分) | ✅ 概念一致 |
| `docs/instructions/CHARACTER_CARD_SPEC.md` | Character Card 规格 | **权威** — 定义四段主结构 | ✅ 与 `character_card.rs` 一致 |
| `docs/instructions/MEMORY_SCOPE_SPEC.md` (v3) | Memory Scope 规格 | **权威** — 双路径写入模型 | ⚠️ 文档已写,但 Rust 代码未实现 Memory 引擎 |
| `docs/review/Review_B1.md` | B1 代码审查 | **权威** — APPROVED | ✅ 与 `runtime_input.rs` 当前内容一致 |
| `docs/archive/REPORT.md` | B0 执行报告 | 历史参考 | ✅ B0 已通过 CR |
| `docs/draft/HaremCore_Vision_Charter_v0.md` | 愿景宪章草稿 | 参考(非最终) | ✅ 仅愿景,无具体实现主张 |

### 3.2 文档间冲突检查

- A1 ↔ A2 的 Joint Invariants 章节: ✅ 两份文档逐字一致(符合契约要求)
- ESSENCE_SPEC ↔ RUNTIME_INPUT_SCOPE_MODEL: ✅ 后者明确将前者 §3.B/§3.C 归为"渲染策略",地位声明清晰
- B1 Review 与代码: ✅ v2 overlay 审查已通过,当前代码与审查结论一致

**无文档间冲突。**

---

## 4. 最后完成的里程碑

基于源码 `lib.rs` 的文档注释和 Git 提交历史:

| 里程碑 | 内容 | 实现状态 | 测试状态 |
|---|---|---|---|
| **B0** | 工程骨架 + CLI dispatch + serde 冒烟 | ✅ 已实现 | ✅ 11 tests (8 unit + 1 golden + 2 smoke) |
| **B1** | RuntimeInput Scope 骨架类型(axes, scope, runtime_input) | ✅ 已实现 | ✅ 6 integration tests |
| **B2** | Character Card 资源 schema(character_card) | ✅ 已实现 | ✅ 9 integration tests |
| **B3a** | Composer 排序管线(composer: Step 3 + Step 4) | ✅ 已实现 | ✅ 10 integration tests |
| **B3b** | 渲染输入(render: Step 5 no-op + Step 6 identity) | ✅ 已实现 | ✅ 8 integration tests |

**最后完整闭环的里程碑: B3b**

证据:
- `lib.rs` 第 28-34 行完整描述了 B3b 的 Step 5 + Step 6 行为
- `render.rs` 实现了 `rendered()` 管线,含 `noop_compress` + `rendered_from_ordered`
- 8 个 B3b 集成测试存在并覆盖了 golden / verbatim / segment order / roundtrip / determinism
- Git 提交 `633dbb0` 为最新提交,标题 "B3b: Rendered input"

---

## 5. 当前活跃任务

**B3b 已完成,无明确的"下一任务"文档化记录。**

推断的下一阶段(但**未在仓库中找到正式任务定义**):
- B4+: 真实压缩 / Token 预算 / 分词器集成
- B5+: CharacterCard → CharacterScope 投影
- B5+: Memory 引擎(Extractor/Store/Retriever/Cache)
- B5+: Provider 适配器(OpenAI/Anthropic 消息格式)
- B5+: 对话 runtime 循环

**⚠️ 诚实声明:** 仓库中没有任何 `docs/active/` 或 `docs/instructions/` 文档定义 B3b 之后的下一个具体任务。工作可能处于"等待下一任务定义"状态,而非"实施中"。

---

## 6. Rust 实现状态

### 6.1 已实现并含测试

| 模块 | 文件 | 说明 |
|---|---|---|
| 渲染三轴 | `axes.rs` | Priority(6 档) / Compressibility(4 档) / Compressible marker trait / Annotated\<T\> |
| Scope 节点类型 | `scope.rs` | SystemScope / WorldScope / CharacterScope / UserScope / CurrentUserInput newtype + 占位类型 |
| RuntimeInput 顶层 | `runtime_input.rs` | 结构体定义 + Scene/Runtime 占位 + axis_report() |
| Character Card | `character_card.rs` | 四段主结构(Core/ColdStart/AdaptiveInterface/Extensions) + character_id + schema_version |
| Composer 排序 | `composer.rs` | Step 3(静态默认表) + Step 4(U 形排序) + SortKey + RenderNode |
| 渲染 | `render.rs` | Step 5(noop 压缩) + Step 6(identity render) + RenderedInput / RenderedSegment |
| CLI 调度 | `lib.rs` | dispatch() 纯函数 + CliError + SmokeFixture |
| CLI 入口 | `main.rs` | 薄壳委托 core |

### 6.2 已实现但测试覆盖有限

| 模块 | 说明 |
|---|---|
| 无 | 所有实现模块均有对应测试文件 |

### 6.3 仅接口/占位(未真正实现)

| 模块 | 说明 |
|---|---|
| Scene Scope | `SceneScopePlaceholder` — 存在但不实现(JI-8) |
| Runtime Scope | `RuntimeScopePlaceholder` — 存在但不实现(JI-8) |
| Character State | `CharacterStatePlaceholder` — 存在但不实现(JI-8) |
| Perception | `PerceptionPlaceholder` — 存在但不实现(JI-8) |
| Cold Start Projection | `ColdStartProjectionPlaceholder` — 投影槽位预留,B3+ 填充 |
| Memory 引擎 | 完全未实现(Extractor/Store/Retriever/Cache 均未写) |
| Director/Visibility/Broadcast | 完全未实现 |
| 真实压缩算法 | `noop_compress` 占位 |
| Provider 适配器 | 完全未实现 |
| Token 预算 | 完全未实现 |
| 对话 runtime | 完全未实现 |
| 持久化/数据库 | 完全未实现 |
| 配置处理 | 完全未实现 |
| 日志/可观测性 | 完全未实现 |

### 6.4 文档化但未实现(来自 spec)

| 功能 | 对应 spec |
|---|---|
| Memory 双路径写入(Lazy + Slash) | `MEMORY_SCOPE_SPEC.md` |
| subject_ref 归因逻辑 | `MEMORY_SCOPE_SPEC.md` §8 |
| provenance/revision 溯源链 | `MEMORY_SCOPE_SPEC.md` §9 |
| CharacterCard → CharacterScope 投影 | `CHARACTER_CARD_SPEC.md` §7 |
| Cold Start include/omit 判定 | `CHARACTER_CARD_SPEC.md` §5 |
| Provider trait/adapter | `ESSENCE_SPEC.md` §4.5 |
| 离线保证测试(网络拦截) | `ESSENCE_SPEC.md` §3.E |

### 6.5 完全不存在

| 功能 | 说明 |
|---|---|
| API / 桌面 / 前端 | 仅 CLI |
| 多角色调度 | 仅单角色 |
| TTS/SD 集成 | Extensions 预留引用,无实现 |
| 世界观系统 | WorldScope 存在但 `world_rules` 为 Option |
| TRPG 规则引擎 | 未实现 |

---

## 7. 验证

### 7.1 环境检查

| 检查项 | 结果 | 说明 |
|---|---|---|
| `rustc --version` | ✅ 1.97.1 (8bab26f4f 2026-07-14) | WSL Ubuntu-24.04 环境 |
| `cargo --version` | ✅ 1.97.1 (c980f4866 2026-06-30) | — |
| `cargo check` | ✅ 编译通过，无警告 | 11.98s |
| `cargo fmt --check` | ✅ 格式干净 | 无差异 |
| `cargo test` | ✅ **44/44 tests 通过** | 0.15s + 0.05s |

### 7.2 测试分布

| 测试文件 | 数量 | 覆盖 |
|---|---|---|
| `tests/smoke_parse.rs` | 2 | B0: fixture 解析 + roundtrip |
| `tests/golden.rs` | 1 | B0: golden 快照 |
| `tests/runtime_input.rs` | 6 | B1: Scope 骨架 + 三轴标注 + CurrentUserInput |
| `tests/character_card.rs` | 9 | B2: 四段 schema + Cold Start + Extensions |
| `tests/composer_ordering.rs` | 10 | B3a: 静态默认表 + U 形排序 + fail-fast |
| `tests/rendered_input.rs` | 8 | B3b: identity render + verbatim + segment |
| `src/lib.rs` (unit) | 8 | B0: dispatch + parse_smoke + CliError |
| **总计** | **44** | **B0 → B3b 全链路** |

### 7.3 代码审查(只读)

基于源码静态检查:

| 检查项 | 结果 | 证据 |
|---|---|---|
| 模块边界清晰 | ✅ | 每个文件职责单一,无跨模块耦合 |
| JI-2 类型级强制 | ✅ | `CurrentUserInput` 不 impl Compressible,`compressibility()` 恒 Forbidden |
| JI-3 三轴独立 | ✅ | Priority 不含 Scope 名,Annotated 字段独立 |
| JI-7 四边界不混 | ✅ | System/World/Character/User 为不同类型 |
| JI-8 预留不假装 | ✅ | 占位类型为空 struct,deserialize 不伪造 |
| serde roundtrip | ✅ | 所有测试含 roundtrip 验证 |
| golden 测试覆盖 | ✅ | B0/B1/B2/B3a/B3b 均有 golden 文件 |

---

## 8. Legacy 污染检查

### 8.1 文档中的 Legacy 引用

| 位置 | 引用 | 判定 |
|---|---|---|
| `ESSENCE_SPEC.md` 全文 | 引用 legacy Python 实现 | ✅ 明确标注为抢救材料,不反向主导 |
| `MEMORY_SCOPE_SPEC.md` 全文 | 引用 legacy 记忆系统成熟度地图 | ✅ 明确标注"legacy 是半成品,只抢救契约与教训" |
| `CHARACTER_CARD_SPEC.md` | 引用 legacy seed_memories → Cold Start | ✅ 明确 KEEP/REWRITE/DROP 判定 |
| `SYSTEM_SCOPE_SPEC.md` §6 | 引用 legacy 抢救矩阵 | ✅ 明确 KEEP/REWRITE/DROP |

### 8.2 代码中的 Legacy 污染

**无。** Rust 代码中未发现:
- Python 实现细节引用
- 旧 Layer 编号(L0-L6)结构
- Legacy embedding 模型或阈值
- Legacy 流程文档结构

**结论:** Legacy 引用仅存在于设计文档中,且均有明确的 KEEP/REWRITE/DROP 判定。Rust 代码本身干净,符合"新架构以 Scope Model 为主导"的口径。

---

## 9. 恢复结论

### 9.1 当前验证的项目阶段

**B3b 完成 — "Scope 树 → 三轴标注 → U 形排序 → 渲染" 最小闭环已实现。**

具体:
- Scope 骨架(System/World/Character/Conversation/User + Memory/Runtime 占位)
- 三轴标注类型系统(Priority/Compressibility/Compressible)
- Character Card 四段 schema
- Composer 静态默认表 + U 形排序
- 渲染管线(identity passthrough)
- 全套 fixture + golden 测试方法论

### 9.2 最后完整完成的任务

**B3b — Rendered Input (A2 Step 5 + Step 6)**

证据:
- `render.rs` 实现了 `rendered()` → `noop_compress` + `rendered_from_ordered`
- 8 个集成测试覆盖 golden / verbatim / segment / order / roundtrip / determinism
- `lib.rs` 文档注释完整描述 B3b 边界
- Git 提交 `633dbb0` 为 HEAD,标题 "B3b: Rendered input"

### 9.3 当前活跃/中断任务

**无正式定义的活跃任务。**

B3b 之后的下一步未在仓库中正式文档化。

### 9.4 工作停止的工作流阶段

**任务定义阶段** — 代码已推进到 B3b,但下一个具体任务尚未定义和文档化。

### 9.5 工作树状态

**干净。** 无修改、无暂存、无未跟踪文件。

### 9.6 构建/测试状态

**已验证。** `cargo check` 通过,`cargo fmt --check` 干净,`cargo test` 44/44 通过。

### 9.7 重要未解决风险

| # | 风险 | 严重度 | 证据 |
|---|---|---|---|
| R1 | **B3b 之后的任务未定义** — 工作流可能出现方向迷失 | 🟡 中等 | `docs/active/` 中无 B3b 后任务 |
| R2 | **Memory/Director/Provider 完全未实现** — 距"可玩单角色 RP"仍有距离 | 🟡 中等 | 代码审查确认 |
| R3 | **Cargo.lock 存在但未验证** — 依赖版本是否钉住需确认 | 🟢 低 | `Cargo.lock` 存在 |

### 9.8 推荐的立即下一步行动

> ⚠️ **以下建议不执行,需用户显式授权。**

1. **[中优先] 定义下一任务** — 在 `docs/active/` 中新建下一任务的任务定义文档
2. **[低优先] 确认 Cargo.lock 状态** — 确保依赖版本已钉住

---

## 状态符号汇总

| 符号 | 含义 |
|---|---|
| `[✓]` | 已检查并通过 |
| `[ ]` | 未检查 / 待确认 |
| `[x]` | 失败 / 不正确 / 未通过 |

| 检查项 | 状态 |
|---|---|
| Git 仓库存在 | `[✓]` |
| Rust 工具链可用 | `[✓]` |
| 文档间一致性 | `[✓]` |
| JI-2 类型级强制 | `[✓]` |
| JI-3 三轴独立 | `[✓]` |
| JI-7 四边界不混 | `[✓]` |
| JI-8 预留不假装 | `[✓]` |
| serde roundtrip | `[✓]` |
| golden 测试存在 | `[✓]` |
| 代码编译通过(实测) | `[✓]` |
| 测试通过(实测) | `[✓]` — 44/44 |
|| Legacy 污染(代码中) | `[✓]` — 无污染 |
| Legacy 引用(文档中)已标注 | `[✓]` |
| Memory 引擎实现 | `[x]` — 未实现 |
| Provider 适配器实现 | `[x]` — 未实现 |
| 对话 runtime 实现 | `[x]` — 未实现 |

---

*— 恢复审计完 · B3b 闭环已实现并验证通过;Git 仓库干净;首要任务 = 定义下一阶段工作 —*
