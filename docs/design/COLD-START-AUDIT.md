# cold_start 机制审查

## 一、它是什么

### 数据结构

`ColdStart` 定义于 `crates/dio_core/src/character_card.rs:201`：

```rust
pub struct ColdStart {
    pub enabled: bool,                              // 是否默认启用
    pub relationship_premise: Option<String>,       // 关系前提
    pub first_meeting_context: Option<String>,      // 初次见面上下文
    pub initial_scene_hint: Option<String>,         // 初始场景提示
    pub initial_user_assumption: Option<String>,    // 初始用户假设
    pub opening_behavior_guidance: Option<String>,  // 开场行为指导
    pub expiry_policy: ExpiryPolicy,                // 过期策略（必填）
}
```

### ExpiryPolicy 变体

`ExpiryPolicy` 定义于 `crates/dio_core/src/character_card.rs:232`：

| 变体 | 语义 |
|------|------|
| `AfterTurns(u32)` | N 轮对话后过期 |
| `OnFirstRelationshipMemory` | 第一条关系记忆形成后过期 |
| `OnLeaveInitialState` | 关系状态离开初始/未知状态后过期 |
| `Manual` | 仅通过显式运行时/创作动作过期 |
| `Custom { kind, params }` | 结构化逃生舱，B2 只解析不解释 |

### 运行时生命周期

1. **生效**：会话启动时，`run_chat_multi_char`（`chat.rs:1424-1426`）将 `ExpiryPolicy` 转换为 `LifecycleMode` 并通过 `bind_character` 绑定到 `SessionKernel`。
2. **恢复/初始化**：`chat.rs:1448-1465` 从 DB 加载 `(turns, active)` 恢复，或从卡片声明新的生命周期。
3. **计数**：每轮结束时，对该轮发言的每个角色调用 `record_cold_start_round`（通过 `settle_round` 或等价逻辑）。
4. **过期判定**：`SessionKernel` 内部根据 `LifecycleMode` 和计数决定是否将 `active` 置为 `false`。
5. **持久化**：`(turns, active)` 通过 `repo.save_cold_start_runtime` 写入 SQLite。
6. **过期后**：`cold_start_is_active` 返回 `false`，`cold_start_facts` 返回 `ColdStartFacts::Retired`，下游不再注入 cold-start 材料。

## 二、轮次语义审查

### cold_start 用的轮次是什么？

cold_start 的 `AfterTurns(n)` 中的 "turn" 实际上是 **round**（轮），而非单条消息。证据：

1. **测试命名**：`cold_start_round_persistence.rs` 全部使用 "round" 术语。
2. **计数逻辑**：`settle_round` 对每个发言角色调用 `record_cold_start_round`，一轮只计一次（即使该角色多次发言）。
3. **注释**：`chat.rs:1694` — "This one answers 'which characters lived through *this* round', which is what the cold-start counter is advanced by."

### 当前轮次模型

当前轮次模型在 `crates/dio_core/src/window.rs` 和 `crates/dio_core/src/session/` 中定义：

- **Turn**（`TurnRecord`）：一条消息（用户或角色各算一条）。`ConversationWindow` 按 turn 计数。
- **Round**：一个用户轮次 + 所有角色回复构成一轮。`round_index` 由 `repo.current_round_index` 追踪。
- **Divergence 轮**：`DivergenceWatcher` 追踪角色偏离基线的连续轮数。

### 结论：语义正确，未过时

cold_start 的 `AfterTurns(n)` 实际上计数的是 **round**（用户轮次），而非单条 turn。这与当前模型一致：

- `record_cold_start_round` 在一轮结束时调用一次。
- 一轮 = 一次用户输入 + 所有角色回复。
- 用户每输入一次，构成一轮，cold_start 计数 +1。

**不存在"旧轮次模型"问题**。虽然变量名使用 `turns`（如 `cold_start_turns`），但语义上追踪的是 round。命名有误导性，但逻辑正确。

## 三、实际行为验证

### 测试覆盖

`crates/dio_app/tests/cold_start_round_persistence.rs` 包含 6 个集成测试：

1. `a_round_of_play_survives_a_restart_for_thecharacter_that_spoke` — 验证持久化
2. `a_retirement_written_by_a_round_is_read_back_as_a_retirement` — 验证过期后恢复为 Retired
3. `a_round_counts_only_thecharacters_that_spoke_in_it` — 验证只计发言者
4. `a_character_who_spoke_twice_in_one_round_is_counted_once` — 验证一轮只计一次
5. `a_card_with_cold_start_disabled_starts_inactive_and_stays_there` — 验证 enabled=false
6. `a_manual_retirement_survives_a_restart` — 验证 Manual 策略持久化

### 静态调用链

```
run_chat_multi_char
  → bind_character(LifecycleMode::from_expiry_policy(...))
  → load_cold_start_runtime / restore_cold_start_runtime / initialize_cold_start
  → [每轮结束] record_cold_start_round
  → cold_start_is_active / cold_start_facts
  → save_cold_start_runtime
```

**未运行测试**：需要完整 Rust 编译环境。但静态分析确认逻辑路径完整且与当前轮次模型一致。

## 四、与 divergence 的关系

### 独立性

cold_start 和 divergence 是两个独立机制：

| 机制 | 追踪对象 | 存储位置 | 过期条件 |
|------|----------|----------|----------|
| cold_start | `(session, character_id) → (turns, active)` | `cold_start_runtime` 表 | `ExpiryPolicy` |
| divergence | `(session, character_id) → 连续偏离轮数` | `divergence_watcher` 内部状态 | 偏离基线 |

### 互不干扰

- cold_start 计数的是"角色是否参与了一轮"，与内容无关。
- divergence 追踪的是"角色行为偏离基线的程度"。
- 两者在不同代码路径更新，无共享状态。

### 用户说法验证

> "Cold Start expiry_policy 是行为策略过期，临时状态通过 adaptive_interface 每轮更新"

**与代码一致**：
- `ExpiryPolicy` 控制 cold-start 材料何时停止注入（行为策略过期）。
- `AdaptiveInterface`（`character_card.rs:268`）声明可变态字段，每轮通过 `state_llm` 更新。
- 两者职责分离，互不依赖。

## 五、前端需要的接口

### 现有命令

`frontend/src-tauri/src/lib.rs:2809` 有 `get_character_card` 命令，返回卡片信息。注释明确说明：

> "Only the fields the card view renders are returned; the whole card, including its `cold_start` lifecycle block, has no business crossing into a text input."

**没有**专门的 cold_start 状态查询命令。

### 需要新增

建议新增 Tauri 命令：

```rust
#[tauri::command]
async fn get_cold_start_status(
    session_id: String,
    character_id: String,
) -> Result<ColdStartStatus, String>
```

返回：
```rust
struct ColdStartStatus {
    pub active: bool,
    pub turns: u32,
    pub facts: ColdStartFacts, // Active / Retired / Manual
}
```

## 六、问题清单

### Blocker
无。

### Major
无。

### Minor
1. **命名误导**：`cold_start_turns` 实际追踪 round 而非 turn。建议重命名为 `cold_start_rounds` 以提高可读性。（`session.rs` 中 `SessionKernel` 的方法）
2. **前端无专用接口**：前端无法直接查询 cold-start 状态，需新增 Tauri 命令。
3. **测试依赖真实 LLM**：集成测试需要 mock 或真实模型，无法纯离线运行。

## 七、建议的修法

1. **重命名**（可选）：将 `cold_start_turns` → `cold_start_rounds`，`record_cold_start_round` → `record_cold_start_round`（已正确）。
2. **新增前端命令**：`get_cold_start_status` 供前端显示 cold-start 进度。
3. **文档**：在 `ExpiryPolicy::AfterTurns` 文档注释中明确"turn = round（用户轮次）"。

---

**总结**：cold_start 机制逻辑正确，与当前轮次模型一致。命名有误导性但无 bug。前端缺少状态查询接口。
