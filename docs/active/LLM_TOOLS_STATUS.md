# LLM Tools — Diorama 四 LLM 工具调用系统

## 状态: 进行中

## 目标

给四个 LLM（Chat/Director/State/Memory）提供“主动获取信息 + 表达行动意图”的能力。

**核心原则**：
- 读数据 = LLM 输出工具调用请求 → Rust 执行 → 结果喂回
- 写操作 = Chat 只能提议，State/Memory LLM 审核后才应用
- 每个 LLM 只能拿到它该拿到的信息，不多不少

## 四 LLM 视角与工具

| LLM | 视角 | 工具 |
|-----|------|------|
| Chat | 角色视角 | `perceive_nearby`, `get_character_public`, `get_character_state`, `recall_memories`, `mark_for_memory`, `propose_state_change` |
| Director | 编排视角 | `get_participants`, `get_dialog_summary`, `get_interaction_stats`, `submit_interaction` |
| State | 全知 | `scan_dialog`, `get_state_history`, `apply_state_change` |
| Memory | 角色视角 | `scan_dialog`, `read_my_memories`, `write_memory` |

## 实现计划（6 个 Phase）

### Phase 1: Memory LLM 视角修复
- `visible_turns` 不再忽略 character 参数
- 每个角色的 Memory LLM 只提取自己视角内的记忆
- 验收：画师和药师在不同 scene，画师记不住药师在别处做的事

### Phase 2: 工具调用框架
- `crates/dio_app/src/tool_call.rs` 新模块
- `ToolCall` 结构 + `parse_tool_call` 解析器
- 四种 LLM 共用同一个解析器

### Phase 3: Chat LLM 工具（6 个）
- prompt 中加入工具列表和调用示例
- 解析 LLM 输出中的工具调用
- 执行工具并把结果拼进下一轮上下文
- `propose_state_change` 走正常 State LLM 流程

### Phase 4: Director LLM 工具（4 个）
- `get_participants`, `get_dialog_summary`, `get_interaction_stats`, `submit_interaction`

### Phase 5: State LLM 工具（3 个）
- `scan_dialog`, `get_state_history`, `apply_state_change`

### Phase 6: Memory LLM 工具（3 个）
- `scan_dialog`, `read_my_memories`, `write_memory`

## 关键边界

- Memory LLM = 角色视角（修复后），和 Chat LLM 同视角
- State LLM = 全知（上帝视角，客观世界）
- Chat 读记忆 ✅（角色回忆），写记忆 ❌（只能提议）
- State 唯一改状态的 LLM，Memory 唯一写记忆的 LLM

## 不在 Scope

- ❌ MCP 协议（stdio/HTTP transport）
- ❌ Python FastMCP server
- ❌ HTTP API server / 前端
- ❌ COC 对抗系统

## 相关文档

- `.hermes/plans/mcp-tools-impl.md` — 实现计划
- `.hermes/plans/mcp-tools-effects.md` — 预期效果
- `docs/active/MCP_TOOLS_ACTION.md` — 工具行动设计
- `docs/active/MCP_TOOLS_V3.md` — 早期设计（部分过时）
