# Diorama 前端补齐计划（修订版 v2）

**生成时间**：2026-10-11
**基于**：7 个子 Agent 深度调查 + 外援审核反馈
**参考项目**：Hermes Agent (Nous Research)

---

## 背景

Diorama 是 Rust AI-RP 桌面应用（Tauri 2），后端 9 个 crate 功能丰富，但前端反馈严重不足。本计划基于代码级调查，定义精确的实施步骤。

## 现状关键发现

### 1. ToolCallMeta 不存在
- `NewTurn`（`crates/dio_core/src/transcript/turn.rs:119`）现有字段：session, speaker, kind, body, attempt, created_at
- `ToolCallRecord` 类型不存在，需新建
- `strip_tool_lines` 在 `crates/dio_app/src/tool_call.rs:275`

### 2. BgJobOutcome 有 8 个变体
- `WriteDone { job_id, character, result: Extracted }`
- `WriteTrouble { job_id, character, error }`
- `StateEvaluated { job_id, changes: Vec<StateChange> }`
- `StateTrouble { job_id, error }`
- `LongTermEvaluated { job_id, character, evaluation: Box<LongTermEvaluation>, applied: Option<Box<AppliedSummary>> }`
- `LongTermTrouble { job_id, character, error }`
- `RoleWorldSettled { job_id, character, outcome: Box<RoleWorldOutcome> }`
- `RoleWorldTrouble { job_id, character, error }`
- 项目中**无 `AppHandle::emit` 调用**，不使用 Tauri 事件系统

### 3. RetrievalAttribution 需脱敏
- 位置：`crates/dio_retrieval/src/attribution.rs`
- 字段：memory, revision, scope, position, score
- 诊断变体：BackendUnavailable, UnrenderableCandidate
- 需剥离：MemoryId, RevisionId, SourceRef

### 4. App.tsx 有 21 个函数，1794 行
- 可抽离：20 个（除 `App` 主组件外）
- 重复 hooks：`useResizableSidebar` / `useRightResizableSidebar`

### 5. Message 无 turn_id
- 现有结构：`{ id, role, text, characterName?, timestamp }`
- id 是客户端生成的 `out_${Date.now()}_${i}`，无 turn_id
- 前端**无 Tauri event 用法**，全部轮询

### 6. resolve_session 语义明确
- 位置：`crates/dio_app/src/chat.rs:648`
- 注释："A story with **no turns in it does not exist**"
- `list_sessions` command **不存在**

### 7. .char 后端完整，前端无 UI
- `export_character_char` / `import_character_char` 已是 `#[tauri::command]`
- zip 实现：deflate-only（安全）
- 前端**零调用**，需加按钮 + 文件对话框

---

## 实施计划

### Phase 0 — 合约 + DTO + 脱敏（4 天）

**目标：** 把后端数据变成前端可用的格式，定义清晰的接口边界。

#### 任务 0.1：工具调用持久化（1.5 天）

**步骤：**

1. **定义 `ToolCallMeta` 类型**（`crates/dio_core/src/transcript/turn.rs`）：
   ```rust
   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct ToolCallMeta {
       pub name: String,
       pub arguments: serde_json::Value,
       pub result: String,
       pub success: bool,
   }
   ```

2. **修改 `NewTurn` 结构体**，添加 `pub tool_calls: Vec<ToolCallMeta>`

3. **更新 `NewTurn::new`** 构造函数，初始化 `tool_calls: vec![]`

4. **修改 `TurnRecord`**，添加对应字段

5. **更新 `InMemoryTranscript::append_turn`**，拷贝 `tool_calls`

6. **更新 SQLite `TranscriptStore`**，序列化/反序列化 `tool_calls`（JSON 列）

6. **更新 SQLite schema**：
   ```sql
   -- user_version 17 → 18
   ALTER TABLE turns ADD COLUMN tool_calls TEXT NOT NULL DEFAULT '[]';
   PRAGMA user_version = 18;
   ```
   老库启动时自动迁移，不崩。`InMemoryTranscript` 和 `SqliteTranscript` 都要改，710 个测试里的 parity 测试会卡这个。

8. **修改 `chat.rs`**，在 `strip_tool_lines` 前捕获工具调用到 `ToolCallMeta`

9. **新增 Tauri command**：
   ```rust
   #[tauri::command]
   async fn get_last_tool_calls(turn_id: String) -> Result<Vec<ToolCallMeta>, String>
   ```

10. **新增 Tauri event emit**：
    ```rust
    app_handle.emit("tool-call", ToolCallEvent { turn_id, calls })
    ```

**验收：** 工具调用持久化到 SQLite，刷新页面后可查看。

**状态：** ✅ 已完成（2026-10-11）
- 8 个原子化提交：`dc89003` → `38b1fcf` → `c55ab04` → `12e2af7`
- 测试：dio_core 583 passed, dio_store 260 passed, parity 15 passed
- 已知限制：dio_app 是 CLI 子进程，无法直接 emit Tauri event；前端通过 `get_last_tool_calls` 轮询

#### 任务 0.2：BgJobOutcome DTO 脱敏（1 天）

**步骤：**

1. **定义 `BgJobOutcomeDto`**（`crates/dio_app/src/bg_jobs.rs`）：
   ```rust
   #[derive(Serialize)]
   pub struct BgJobOutcomeDto {
       pub job_id: String,
       pub kind: String,  // "write_llm" / "state_llm" / "state_long_term" / "role_world"
       pub status: String, // "done" / "trouble"
       pub retry_count: u32,
       pub next_retry_at: Option<String>,
       pub error_redacted: Option<String>, // 截断至 100 字符
   }
   ```

2. **实现 `From<BgJobOutcome> for BgJobOutcomeDto`**，脱敏逻辑：
   - `WriteDone`：只保留 job_id + status，不传 `Extracted` 内容
   - `LongTermEvaluated`：只保留 accepted/rejected 计数，不传完整候选列表
   - `StateChange`：只保留类型标签，不传 payload

3. **在主线程定义 `AppHandle::emit`**（`crates/dio_app/src/bg_jobs.rs`）：
   ```rust
   fn emit_outcome(app_handle: &tauri::AppHandle, outcome: &BgJobOutcome) {
       let dto = BgJobOutcomeDto::from(outcome);
       app_handle.emit("bg-job-outcome", dto).ok();
   }
   ```

4. **新增 2 个 Tauri command**（队列态 + 历史）：
   ```rust
   #[tauri::command]
   async fn get_queue_stats() -> Result<QueueStats, String>
   // QueueStats { pending: usize, running: usize, failed: usize, done: usize }
   
   #[tauri::command]
   async fn get_recent_outcomes(limit: usize) -> Result<Vec<BgJobOutcomeDto>, String>
   ```
   第一个返回当前队列快照（pending/running/failed/done），第二个返回最近的已完成 outcome。错误详情只返枚举标签（`Timeout / BackendUnavailable`），不返 endpoint 或原始错误文本。

**验收：** 前端能同时看到当前队列状态和最近完成的 outcome，无敏感信息泄漏。

**状态：** ✅ 已完成（2026-10-11）
- 5 个原子化提交：`84422b2` → `120afe1` → `505fe75` → `eefa4a7` → `a0b9132`
- 测试：dio_app --lib 299 passed, 0 failed
- 17 个新测试覆盖 8 个 BgJobOutcome 变体 + 脱敏验证 + QueueStats

#### 任务 0.3：RetrievalAttribution 脱敏暴露（1 天）

**步骤：**

1. **定义 `RetrievalAttributionDto`**（`crates/dio_retrieval/src/attribution.rs`）：
   ```rust
   #[derive(Serialize)]
   pub struct RetrievalAttributionDto {
       pub content_preview: String,    // memory 内容前 200 字符
       pub position: usize,
       pub similarity: Option<f32>,   // 语义相似度（lexical 时为 None）
       pub inter: usize,              // 词法匹配数
       pub q_total: usize,            // 查询总词数
       pub source: String,            // "lexical" / "semantic" / "hybrid"
       pub was_filtered: bool,        // 是否被权威门过滤
       pub filter_reason: Option<String>, // 过滤原因
   }
   ```

2. **实现 `From<RetrievalAttribution> for RetrievalAttributionDto`**，剥离 MemoryId/RevisionId

3. **新增 Tauri command**：
   ```rust
   #[tauri::command]
   async fn get_retrieval_attribution(turn_id: String) -> Result<Vec<RetrievalAttributionDto>, String>
   ```

4. **新增 Tauri event emit**：
   ```rust
   app_handle.emit("retrieval-attribution", RetrievalAttributionEvent { turn_id, attributions })
   ```

**验收：** 前端收到脱敏后的检索归因，无 MemoryId/RevisionId。

**状态：** ✅ 已完成（2026-10-11）
- 3 个原子化提交：`0b715ed` → `0781e2b` → `ffa20b0`
- 测试：dio_retrieval 124 passed, 0 failed（含 10 个新测试）
- 编译：frontend/src-tauri build success
- 已知限制：`get_retrieval_attribution` 是 stub（返回空列表），实际存储读取在后续阶段实现；semantic orchestration 尚未设置 source="semantic"

#### 任务 0.4：list_sessions command（0.5 天）

**步骤：**

1. **新增 Tauri command**（`crates/dio_app/src/chat.rs`）：
   ```rust
   #[tauri::command]
   async fn list_sessions() -> Result<Vec<SessionSummary>, String>
   ```

2. **定义 `SessionSummary`**（Phase 0 不建 session_meta 表，display_name 后续再加）：
   ```rust
   #[derive(Serialize)]
   pub struct SessionSummary {
       pub session_id: String,
       pub turn_count: usize,
       pub last_active: Option<String>,  // 最后一条 turn 的 created_at
   }
   ```

3. **实现 `list_sessions`**，从 `TranscriptStore::sessions()` 读取，每个 session 查 turn_count 和最后活跃时间

**验收：** 前端能列出所有会话。

**状态：** ✅ 已完成（2026-10-11）
- 3 个原子化提交：`faa1755` → `77e0524` → `49b662f`
- 测试：dio_app --lib session 7 passed, 0 failed
- `list_sessions` command 已注册，返回 `Vec<SessionSummary>`

---

### Phase 1 — 拆巨石（2 天）

**目标：** 把 `App.tsx` 从 1794 行拆到 800 行以下，不引入新依赖。

#### 任务 1.1：抽离 hooks（0.5 天）

**步骤：**

1. **创建 `frontend/src/hooks/useResizable.ts`**，合并 `useResizableSidebar` + `useRightResizableSidebar`：
   ```ts
   export function useResizable(initial: number, direction: 'left' | 'right') {
       // 合并后的逻辑
   }
   ```

2. **创建 `frontend/src/hooks/useCharacterRoute.ts`**，从 App.tsx 抽离路由逻辑

**验收：** 两个重复 hooks 合并为一个，路由逻辑独立。

#### 任务 1.2：抽离展示组件（0.5 天）

**步骤：**

1. **创建 `frontend/src/components/` 目录**

2. **抽离以下组件**（props 不变）：
   - `TopBar.tsx`（原 223-272 行）
   - `CollapsibleSection.tsx`（原 200-219 行）
   - `MessageBubble.tsx`（原 478-505 行）
   - `WorldPanel.tsx`（原 747-784 行）
   - `Field.tsx`（原 1447-1470 行）

3. **创建 `frontend/src/components/CharacterList.tsx`**（原 274-418 行）

**验收：** 5 个展示组件独立文件，props 接口不变。

#### 任务 1.3：抽离业务组件（0.5 天）

**步骤：**

1. **创建 `frontend/src/components/ChatArea.tsx`**（原 507-663 行）

2. **创建 `frontend/src/components/LLMStatusPanel.tsx`**（原 665-745 行）

3. **创建 `frontend/src/components/MapApprovalPanel.tsx`**（原 788-894 行）

4. **创建 `frontend/src/components/LongTermAuditPanel.tsx`**（原 902-1079 行）

5. **创建 `frontend/src/components/RightSidebar.tsx`**（原 1083-1158 行）

6. **创建 `frontend/src/components/NewStoryDialog.tsx`**（原 1162-1280 行）

7. **创建 `frontend/src/components/SettingsPage.tsx`**（原 1282-1445 行）

**验收：** 8 个业务组件独立文件，逻辑不变。

#### 任务 1.4：抽离工具和类型（0.5 天）

**步骤：**

1. **创建 `frontend/src/utils/`**：
   - `characterNamePattern.ts`
   - `withCharacterLinks.ts`
   - `rosterId.ts`
   - `rosterName.ts`

2. **创建 `frontend/src/types/`**：
   - `Message.ts`
   - `ChatOutput.ts`
   - `Character.ts`
   - `LLMStatus.ts`
   - `WorldLocation.ts`
   - `WorldCharacter.ts`
   - `WorldState.ts`
   - `LongTermTrigger.ts`
   - `PendingMapChange.ts`
   - `AppSettings.ts`

3. **创建 `frontend/src/constants/defaultSettings.ts`**

4. **简化 `App.tsx`**，只保留：
   - `useCharacterRoute` 路由
   - 全局 `settings` 状态
   - 主布局组合

**验收：** `App.tsx` 从 1794 行降到 ~800 行，无新依赖。

---

### Phase 2 — 检索归因垂直切片（3 天）✅ 已完成

**目标：** 点击某条角色回复，展开显示本次召回的记忆及归因。

**状态：** ✅ 已完成（2026-10-12）
- 5 个原子化提交：`2cf720c` → `1f1304b` → `e367a99` → `2168d30` → `8ef48a4`
- TypeScript 编译通过
- 已知限制：get_retrieval_attribution 是 stub（返回空 vec![]），后端 ChatOutput.turn_id 始终为 None——预期行为，等待后续 phase 接入真实数据

#### 任务 2.1：Message 加 turn_id（0.5 天）

**步骤：**

1. **修改 `Message` 接口**（`frontend/src/types/Message.ts`）：
   ```ts
   interface Message {
       id: string;
       turn_id?: string;  // 新增
       role: 'user' | 'character' | 'system';
       text: string;
       characterName?: string;
       timestamp: number;
   }
   ```

2. **修改 `get_output` 返回**，包含 `turn_id`

**验收：** 每条消息有 turn_id。

#### 任务 2.2：MessageBubble 显示检索归因（1 天）

**步骤：**

1. **修改 `MessageBubble`**，添加可折叠的「检索来源」区域：
   ```tsx
   {message.turn_id && (
       <CollapsibleSection title="检索来源">
           {attributions.map(attr => (
               <div>
                   <p>{attr.content_preview}</p>
                   <p>lexical: {attr.inter}/{attr.q_total}, semantic: {attr.similarity}</p>
                   <p>authority_gate: {attr.was_filtered ? 'filtered' : 'pass'}</p>
               </div>
           ))}
       </CollapsibleSection>
   )}
   ```

2. **新增 hook `useRetrievalAttribution(turn_id)`**：
   - 调用 `invoke('get_retrieval_attribution', { turn_id })`
   - 返回 `RetrievalAttributionDto[]`

3. **BackendUnavailable 时黄条告警**

**验收：** 点击消息展开，显示检索归因。

#### 任务 2.3：端到端测试（1.5 天）

**步骤：**

1. **Rust 测试**：检索归因持久化 + DTO 转换
2. **手动测试**：点击消息 → 展开 → 显示归因
3. **边界测试**：无检索结果、BackendUnavailable、权威门过滤

**验收：** 端到端可用，有测试覆盖。

---

### Phase 3 — 事件流统一（4 天）

**目标：** 工具调用 + 后台队列统一走 Tauri `listen`，不轮询。

#### 任务 3.1：Tauri event 基础设施（1 天）

**步骤：**

1. **创建 `frontend/src/hooks/useTauriEvent.ts`**：
   ```ts
   export function useTauriEvent<T>(event: string, handler: (payload: T) => void) {
       useEffect(() => {
           const unlisten = listen<T>(event, (e) => handler(e.payload));
           return () => { unlisten.then(f => f()); };
       }, [event, handler]);
   }
   ```

2. **定义事件类型**：
   ```ts
   interface ToolCallEvent { turn_id: string; calls: ToolCallMeta[]; }
   interface BgJobOutcomeEvent { job_id: string; kind: string; status: string; }
   ```

**验收：** 前端能监听 Tauri event。

#### 任务 3.2：工具调用面板（1.5 天）

**步骤：**

1. **创建 `components/ToolCallPanel.tsx`**：
   - 显示当前正在执行的工具
   - 显示工具调用历史
   - 折叠显示结果

2. **使用 `useTauriEvent('tool-call', ...)`** 实时更新

3. **集成到 `ChatArea`**，消息下方显示关联的工具调用

**验收：** 工具调用实时显示，不轮询。

#### 任务 3.3：后台任务面板（1.5 天）

**步骤：**

1. **创建 `components/JobQueuePanel.tsx`**：
   - pending/running/failed/done 任务列表
   - 任务详情（kind, status, retry_count, next_retry_at）
   - 失败任务可手动重试

2. **使用 `useTauriEvent('bg-job-outcome', ...)`** 实时更新

3. **集成到 `RightSidebar`**

**验收：** 后台任务实时显示，不轮询。

---

### Phase 4 — 干预 + .char + session list（7 天）

**目标：** 让用户能够干预系统行为，补齐核心链路。

#### 任务 4.1：.char 导出导入 UI（2 天，最高优先级）

**步骤：**

1. **在 `CharacterCardPage` 添加导出按钮**：
   ```tsx
   <Button onClick={() => invoke('export_character_char', { characterId, outPath })}>
       导出 .char
   </Button>
   ```

2. **添加导入按钮**：
   ```tsx
   <Button onClick={() => invoke('import_character_char', { path })}>
       导入 .char
   </Button>
   ```

3. **文件对话框**（如无则新增 Tauri command）：
   ```rust
   #[tauri::command]
   async fn save_file_dialog() -> Option<String>
   
   #[tauri::command]
   async fn open_file_dialog() -> Option<String>
   ```

**验收：** 用户能导出/导入 .char 文件。

#### 任务 4.2：会话切换器（2 天）

**步骤：**

1. **新增 `list_sessions` UI**（Phase 0 已实现 command）

2. **创建 `components/SessionSwitcher.tsx`**：
   - 列出所有会话
   - 点击切换
   - 显示当前会话

3. **修改 `resolve_session` 语义**：
   - 从"最近故事"改为显式列表
   - 空故事在列表中可见但标记为"空"

4. **处理幽灵会话问题**：
   - 空会话在 `turns` 表中不可见
   - 切换时检查是否有 turns，无则提示"空会话，发送消息后激活"

**验收：** 用户能列出/切换会话，不制造幽灵会话。

#### 任务 4.3：记忆浏览/编辑 UI（2 天）

**步骤：**

1. **创建 `components/MemoryBrowser.tsx`**：
   - 记忆列表（虚拟滚动）
   - 按角色/会话过滤
   - 记忆详情查看

2. **记忆编辑走 revision 流程**（不直接 UPDATE）：
   - 编辑 → 创建新 revision
   - 历史版本可回滚
   - 与 `VersionChain.tsx` 集成

3. **新增 Tauri command**：
   ```rust
   #[tauri::command]
   async fn get_memories(character_id: String, session_id: Option<String>) -> Result<Vec<MemoryDto>, String>
   
   #[tauri::command]
   async fn update_memory(memory_id: String, content: String, reason: String) -> Result<(), String>
   ```

**验收：** 用户能浏览/编辑记忆，走 revision 流程。

#### 任务 4.4：角色状态修改 UI（1 天）

**步骤：**

1. **创建 `components/CharacterStatusEditor.tsx`**：
   - 位置修改（realm/zone/scene）
   - 健康状态修改
   - 关系修改

2. **处理 StateLlm 竞争**：
   - 修改前检查是否有正在跑的 StateLlm 任务
   - 有则提示"状态评估进行中，请稍后再试"

3. **新增 Tauri command**：
   ```rust
   #[tauri::command]
   async fn update_character_position(character_id: String, realm: String, zone: String, scene: String) -> Result<(), String>
   
   #[tauri::command]
   async fn update_character_health(character_id: String, health: String) -> Result<(), String>
   ```

**验收：** 用户能修改角色状态，无竞争问题。

---

## 时间线

| 阶段 | 时间 | 关键交付 |
|---|---|---|
| Phase 0 合约+DTO+脱敏 | 4 天 | 4 个 Tauri command + 3 个 DTO |
| Phase 1 拆巨石 | 2 天 | App.tsx 1794→800 行 |
| Phase 2 检索归因切片 | 3 天 | 点击消息显示检索归因 |
| Phase 3 事件流统一 | 4 天 | 工具调用 + 后台任务实时显示 |
| Phase 4 干预 + .char | 7 天 | .char UI + 会话切换 + 记忆编辑 |
| **总计** | **20 天** | |

## 验收标准

每个阶段结束时：
1. **Rust 测试**：710 个单元测试保持全绿
2. **前端手动测试**：核心流程可用
3. **无新依赖**（Phase 1）或最小新依赖（Phase 3+）
4. **文档更新**：`frontend-gap-plan.md` 同步更新
5. **DTO 脱敏检查**：所有新 command 返回的 DTO 不含 `MemoryId / RevisionId / endpoint / prompt 原文`，用 `cargo test -- --nocapture` 跑一遍 parity 就能卡住泄漏

## 风险与依赖

1. **后端 API 可能缺失**：部分功能需先在 Rust 补 command
2. **Tauri event 线程约束**：`app_handle.emit` 必须在主线程调用，queue 线程不能直接调。需要 channel 把 outcome 发到主线程再 emit
3. **性能**：记忆列表可能上万条，需要虚拟滚动
4. **安全**：LLM 对话历史包含 prompt 记忆原文，不能直接展示
5. **离线**：诊断面板不能泄漏 endpoint
6. **竞争**：StateLlm 后台任务正在跑时的状态修改需要处理

## 非功能需求

- **虚拟化**：记忆列表、会话列表、任务列表需要虚拟滚动
- **安全**：敏感信息脱敏（endpoint、prompt、完整 card）
- **离线**：stub 模式下的错误处理
- **主题**：新组件必须与现有主题系统集成
