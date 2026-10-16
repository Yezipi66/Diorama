# P0/P1 修正计划 — Diorama 前端接线返工

基于外援审查报告 + 独立验收的 17 条发现，逐条给出修复方案。

**原则**：每个任务 = 1 个子 Agent = 1 个原子提交。子 Agent 只改 1-3 个文件，prompt 内给完整实现代码。

---

## P0-1：修复 Chain B off-by-one（turn_id 错配到上一轮）

**根因**：`chat.rs:3659` 先打印 `[name] text`，`3675` 才打印 `@turn {id}`。Tauri 解析器在看到 `[name]` 行时 emit `chat-output`，此刻 `last_turn_id` 还是上一轮的。

**修复方案**：在 `chat.rs` 中，把 `@turn` 打印**移到** `[name] text` 之前。但 turn_id 需要 `append_turn` 才能拿到，所以需要**预分配** turn_id。

具体做法：
1. 在 `chat.rs` 的 `run_chat_multi_char` 中，**先**调用 `append_turn` 拿到 `character_turn_id`
2. **再**打印 `@turn {id}`
3. **再**打印 `[name] text`
4. 归因持久化逻辑保持不变（已经在 `append_turn` 之后）

这样 Tauri 解析器在看到 `[name]` 行时，`last_turn_id` 已经是当前轮的了。

**涉及文件**：
- `crates/dio_app/src/chat.rs`（`run_chat_multi_char` 函数，约 3650-3690 行）

**验收**：
- `cargo test -p dio_app --test chat_memory` 全绿
- 新增测试：第一条回复的 `turn_id` 不为 None
- 新增测试：连续两条回复，各自的 `turn_id` 正确对应

**风险**：低。只改打印顺序，不改逻辑。

---

## P0-2：实现 `tool-call` emit（ToolCallPanel 死链）

**根因**：`tool-call` 事件从未 emit，`hasToolCalls` 永远 false，ToolCallPanel 永远不可达。

**修复方案**：在 stdout 协议中加 `@tools` 行，Tauri 解析后 emit `tool-call` 事件。

**注意**：`ChatOutput` 结构体只有 `text`、`character_name`、`turn_id` 三个字段，**没有** `tool_calls`。所以不能从 `chat-output` 事件里提取。

具体做法：
1. 在 `chat.rs` 的 `run_chat_multi_char` 中，`append_turn` 后打印 `@tools {turn_id} {json}` 行，json 是 `tool_calls_meta` 的序列化
2. 在 `lib.rs` 的解析线程中，识别 `@tools` 前缀，emit `tool-call` 事件

**涉及文件**：
- `crates/dio_app/src/chat.rs`（`run_chat_multi_char`，约 3675 行附近，加一行 `writeln!`）
- `frontend/src-tauri/src/lib.rs`（解析线程，约 577 行附近，加 `@tools` 解析分支）
- `frontend/src/types/TauriEvents.ts`（`ToolCallEvent` 类型定义）

**验收**：
- `cargo test --workspace` 全绿
- 新增测试：解析线程在收到带 tool_calls 的 chat-output 后 emit tool-call

**风险**：低。只是多一个 emit。

---

## P0-3：App.tsx 拆分到 <800 行

**根因**：计划承诺 1794→800 行，实际 1381 行，巨石从未缩减。

**修复方案**：按功能模块抽取，每个文件一个组件/hook。

**抽取清单**：

| 源行号 | 组件 | 目标文件 | 行数 |
|---|---|---|---|
| 129-154 | `useResizableSidebar` | `hooks/useResizable.ts` | ~26 |
| 155-177 | `CollapsibleSection` | `components/CollapsibleSection.tsx` | ~23 |
| 178-232 | `TopBar` | `components/TopBar.tsx` | ~55 |
| 233-395 | `CharacterList` | `components/CharacterList.tsx` | ~163 |
| 396-436 | `characterNamePattern` + `withCharacterLinks` | `utils/characterLinks.ts` | ~41 |
| 437-482 | `MessageBubble` | `components/MessageBubble.tsx` | ~46 |
| 483-660 | `ChatArea` | `components/ChatArea.tsx` | ~178 |
| 661-780 | `NewStoryDialog` | `components/NewStoryDialog.tsx` | ~120 |
| 781-945 | `SettingsPage` | `components/SettingsPage.tsx` | ~165 |
| 946-981 | `Field` | `components/Field.tsx` | ~36 |
| 982-1005 | `rosterId` + `rosterName` | `utils/roster.ts` | ~24 |
| 1006+ | `useCharacterRoute` | `hooks/useCharacterRoute.ts` | ~10 |

**抽取后 App.tsx 剩余**：
- 类型定义（Message, Character, LLMStatus, WorldState, AppSettings）
- 主 App 组件（状态管理、事件处理、路由）
- 约 38 个 useState + 5 个 useEffect + 若干 handler
- 预计 **~500-600 行**

**执行顺序**（每个子 Agent 只抽 1-2 个文件，避免冲突）：
1. 先抽 `hooks/useResizable.ts` + `hooks/useCharacterRoute.ts`（独立，无依赖）
2. 抽 `components/CollapsibleSection.tsx` + `components/Field.tsx`（叶子组件）
3. 抽 `utils/characterLinks.ts` + `utils/roster.ts`（工具函数）
4. 抽 `components/TopBar.tsx` + `components/CharacterList.tsx`
5. 抽 `components/MessageBubble.tsx` + `components/ChatArea.tsx`
6. 抽 `components/NewStoryDialog.tsx` + `components/SettingsPage.tsx`

**涉及文件**：
- `frontend/src/App.tsx`（缩减）
- 上述 12 个新文件

**验收**：
- `npx tsc --noEmit` 通过
- 前端 vitest 86/86 全绿
- App.tsx < 800 行

**风险**：中。需要确保 props 传递正确，事件处理函数绑定正确。

---

## P0-4：统一角色分类

**根因**：实时路径 `role: character_name ? "character" : "system"`，历史路径 `role: character_name ? "character" : "user"`。

**修复方案**：统一为 `"user"`。`system` 是居中灰字，`user` 是右气泡，混用导致样式错乱。

**涉及文件**：
- `frontend/src/App.tsx` 第 1151 行：`"system"` → `"user"`

**验收**：
- `npx tsc --noEmit` 通过

**风险**：极低。改一个字符串。

---

## P1-5：bg-job-outcome 事件

**根因**：`bg-job-outcome` 从未 emit，JobQueuePanel 靠 500ms 轮询。

**两个选项**：

**选项 A（推荐，简单）**：删除 `useTauriEvent('bg-job-outcome')` 假监听，文档改成"500ms 轮询版"。

**选项 B（复杂）**：在 `dio_app` 子进程线程和 Tauri 主进程之间加 channel，BgJobRunner 通过 channel 发消息给 Tauri 主进程 emit。

**建议**：选 A。轮询 500ms 对后台任务状态更新完全够用，不值得引入跨进程 channel 的复杂度。

**涉及文件**：
- `frontend/src/components/JobQueuePanel.tsx`（删除 useTauriEvent 监听）
- `frontend-gap-plan-v2.md`（更新验收标准）

**验收**：
- 前端 vitest 全绿
- 文档与实现一致

**风险**：低。

---

## P1-6：会话切换联动运行时

**根因**：`handleSwitchSession` 只切视图，不通知运行时。

**两个选项**：

**选项 A（推荐）**：`handleSwitchSession` 改为 `stop_chat + start_chat { session: newId }`，实现真正的运行时切换。

**选项 B（保守）**：文档明确写"仅查看历史，不切换运行时"，删除误导性的 UI 暗示。

**建议**：选 A。计划 Phase 4.2 本就要求改 `resolve_session` 语义，且 `stop_chat`/`start_chat` 命令已存在。

**涉及文件**：
- `frontend/src/App.tsx`（`handleSwitchSession`）

**验收**：
- 前端 vitest 全绿
- 新增测试：切换会话后 `start_chat` 被调用

**风险**：中。需要处理子进程重启的闪断。

---

## P1-7：output_buffer 无界增长

**根因**：`output_buffer` 每次 `chat-output` 都 push，从不清理，`get_output` 无前端调用方。

**修复方案**：删除 `output_buffer` 和 `get_output` command，只走 event。

**涉及文件**：
- `frontend/src-tauri/src/lib.rs`（删除 `output_buffer` 字段和 `get_output` command）

**验收**：
- `cargo build` 通过

**风险**：低。

---

## P2-8：similarity 列（读 + 写）

**根因**：`retrieval_attributions` 表无 `similarity` 列，`get_retrieval_attribution` 里 `similarity: None` 写死，`save_retrieval_attribution` 也没有 similarity 字段。

**修复方案**：
1. `SCHEMA_V22`：`ALTER TABLE retrieval_attributions ADD COLUMN similarity REAL`
2. `repo.rs`：`RetrievalAttributionRecord` 加 `similarity: Option<f32>` 字段
3. `repo.rs`：`save_retrieval_attribution` 的 INSERT 加 similarity 参数
4. `repo.rs`：`get_retrieval_attributions` 的 SELECT 读取 similarity
5. `chat.rs`：`persist_retrieval_attributions` 构造 `RetrievalAttributionRecord` 时填 similarity（lexical 路径填 None，semantic 路径填真实值）
6. `lib.rs`：`get_retrieval_attribution` 从 DB 读取 similarity，不再硬编码 None
7. 回填：现有行 similarity 为 NULL（lexical 路径无 similarity）

**涉及文件**：
- `crates/dio_store/src/sqlite/schema.rs`（SCHEMA_V22 迁移）
- `crates/dio_store/src/sqlite/repo.rs`（Record 结构 + save + get）
- `crates/dio_app/src/chat.rs`（写入路径填 similarity）
- `frontend/src-tauri/src/lib.rs`（读取路径）

**验收**：
- `cargo test -p dio_store` 全绿
- `cargo test --workspace` 全绿
- 新增测试：semantic 路径的 similarity 正确写入和读回

**风险**：低。

---

## P2-9：文档注释修正

**根因**：`get_retrieval_attribution` 注释写"未持久化，返回空"，实际已读真实表。

**修复方案**：删除或重写注释。

**涉及文件**：
- `frontend/src-tauri/src/lib.rs`（1961-1976 行）

**验收**：
- 注释与实现一致

**风险**：极低。

---

## P2-10：.char 导出导入

**根因**：外援点名说这是 RP 核心链路，计划里自己写最高优先级，没做。

**修复方案**：
1. `CharacterCardPage` 加导出/导入按钮
2. `@tauri-apps/plugin-dialog` 权限
3. `.char` 是 zip-deflate-only（`zip` crate 禁 bzip2/lzma）

**涉及文件**：
- `frontend/src/character/CharacterCardPage.tsx`
- `frontend/src-tauri/capabilities/default.json`
- `crates/dio_cli/src/`（导出/导入命令）

**验收**：
- 前端可导出 `.char` 文件
- 前端可导入 `.char` 文件
- `cargo test --workspace` 全绿

**风险**：中。需要处理 zip 编解码和文件对话框。

---

## 执行顺序

```
P0-1 (off-by-one)     ─┐
P0-4 (角色统一)        │ 可并行（不同文件）
P2-9 (文档注释)       ─┘
        ↓
P0-2 (tool-call emit)  ── 依赖 P0-1（同一区域）
        ↓
P1-7 (output_buffer)   ── 依赖 P0-2（同一文件 lib.rs）
        ↓
P0-3 (App.tsx 拆分)    ── 大工程，独立子 Agent 串行
        ↓
P1-5 (bg-job-outcome)  ── 依赖 P0-3（JobQueuePanel 可能搬走）
P1-6 (会话切换)        ── 依赖 P0-3
        ↓
P2-8 (similarity 列)   ── 独立
P2-10 (.char 导出)     ── 独立，最后做
```

## 总工作量估算

| 任务 | 预计时间 | 子 Agent 数 |
|---|---|---|
| P0-1 off-by-one | 30 分钟 | 1 |
| P0-2 tool-call emit | 1 小时 | 1 |
| P0-3 App.tsx 拆分 | 2-3 小时 | 4-6 |
| P0-4 角色统一 | 5 分钟 | 1 |
| P1-5 bg-job-outcome | 30 分钟 | 1 |
| P1-6 会话切换 | 1 小时 | 1 |
| P1-7 output_buffer | 15 分钟 | 1 |
| P2-8 similarity 列 | 30 分钟 | 1 |
| P2-9 文档注释 | 5 分钟 | 1 |
| P2-10 .char 导出 | 2 小时 | 2 |
| **总计** | **8-10 小时** | **13-16** |

---

## 验收标准

每个 P0 任务完成后：
- `cargo test --workspace` 全绿
- `npx tsc --noEmit` 通过
- 前端 vitest 全绿

全部完成后：
- 全 workspace 1961+ 测试全绿
- App.tsx < 800 行
- 3 条核心事件链路（tool-call / bg-job-outcome / chat-output）全部真实 emit
- off-by-one 修复，turn_id 正确对应
- 角色分类统一
- 文档与实现一致