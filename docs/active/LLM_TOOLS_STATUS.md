# LLM Tools — Diorama 四 LLM 工具调用系统

## 状态: ✅ 8 Phase 全部完成（feat/llm-tools 分支，2026-09-23）

七闸门 SEVEN-GATES-OK：1072 passed / 0 failed / guard 3/3。

## 目标

给四个 LLM（Chat/Director/State/Memory）提供"主动获取信息 + 表达行动意图"的能力。

**核心原则**：
- 读数据 = LLM 输出工具调用请求 → Rust 执行 → 结果喂回
- 写操作 = Chat 只能提议，State/Memory LLM 审核后才应用
- 每个 LLM 只能拿到它该拿到的信息，不多不少

## 四 LLM 视角与工具（已实现）

| LLM | 视角 | 工具 | 提交 |
|-----|------|------|------|
| Chat | 角色视角 | `perceive_nearby`, `get_character_public`, `get_character_state`, `recall_memories`, `mark_for_memory`, `set_own_state` | cd0057c |
| Director | 编排视角 | `get_participants`, `get_dialog_summary`, `get_interaction_stats`, `submit_interaction`（终止动作） | 168c079 |
| State | 全知 | `scan_dialog`, `get_state_history`, `apply_state_change`（经裁决格式） | dcc3a2c |
| Memory | 角色视角 | 无工具循环 — `ExtractionRequest` 已带全量对话+已知记忆+角色卡；只做 marks 通道 | 9b66294 |

## 各 Phase 落地情况

### Phase 1: Memory 视角修复 ✅
- `visible_turns(character, turns, positions)`：异 scene 轮次过滤；用户输入恒可见；无位置记录 fail-open
- 提取链路（bg_jobs / chat.rs fallback）传 positions；bind 时持久化位置到 character_states（修复 fail-open 全知）
- 删除死代码 `build_per_char_visible_turns`（两个 match 分支都 push，从未过滤过）
- 测试：`extraction_backlog.rs` 重写钉死角色视角

### Phase 2: 工具调用框架 ✅
- `tool_call.rs`：行协议 `{"tool": "...", "args": {...}}` 独占一行（非 OpenAI tool_calls，兼容任意 HTTP 后端）
- 预算常量：`MAX_TOOL_ITERATIONS=3` 轮循环 / `MAX_TOOL_CALLS_PER_ITERATION=4` 次调用
- `render_tools_section` / `parse_tool_calls` / `strip_tool_lines` / `render_tool_result` 纯函数

### Phase 3: Schema v8 ✅
- `marked_memories`（Chat→Memory 标记，consumed 标志保证只投递一次）
- `state_history`（append-only 状态审计）
- v7→v8 升级测试（防 BUG-15 复发）；GATE6e schema-additive OK

### State semantics ✅
- `set_own_state` is the only Chat state-write action and can only target the current character.
- Legacy `propose_state_change` calls are rejected and are not advertised; they never enqueue a new job.
- State LLM runs once after all character replies as end-of-round settlement, not as a per-character proposal path.

### Phase 5: Director 4 工具 ✅
- 只读工具 + `submit_interaction` 作为终止动作（带 reason）
- 裸 ID 输出兼容保留；超时/失败 fallback round-robin 不变

### Phase 6: State 读工具 + proposal 裁决 ✅
- `StateProposal` 结构 + `evaluate_state_with_proposal`（trait 默认实现忽略 proposal，旧实现不受影响）
- proposal 在 prompt 中呈现为 "Claim to verify"——意见不是命令，同套"非必要不变更"规则裁决
- 裁决格式不变（单 JSON），BUG-12 严格解析完全保留
- 每次状态变更 append `state_history`

### Phase 7: Memory marks 通道 ✅
- `ExtractionRequest.marks: &[MarkedSpan]`；PROMPT_VERSION 7→8（marks 段 + 修复 v7 遗留重复块）
- marks 提交后才 consume（Declined/NotDue 留给下一轮）
- **不做工具循环**：侦查确认 Memory 信息已给足

### Phase 8: e2e 收口 ✅
- `llm_tools_e2e.rs` 3 钉子：工具轮隐藏+结果注入 / mark 落库 / Memory 视角端到端
- 退出排空队列（15s 上限）：修复 BUG-10 异步化后 extraction_wire flaky
- clippy -D warnings 全 workspace 清零

## 关键边界

- Memory LLM = 角色视角（修复后），和 Chat LLM 同视角
- State LLM = 全知（上帝视角，客观世界）
- Chat 读记忆 ✅（角色回忆），写记忆 ❌（只能提议）
- State 唯一改状态的 LLM，Memory 唯一写记忆的 LLM

## 已知限制（记录在案，非 bug）

1. **位置近似**：memory 视角过滤用 character_states 的**当前**位置，不是轮次发生时的位置。角色中途换 scene，早前轮次按当前位置判。要精确需位置快照表（本轮 scope 外）。
2. **Memory 无工具循环**：Memory LLM 拿全量对话+已知+角色卡，靠 prompt 引导；不做 scan_dialog 式主动查询。
3. **单角色不注入工具段**：`characters.len() > 1` 才有工具；单角色路径行为与之前完全一致。
4. **Mock 环境限制**：EchoModel 类 stub 不会真的发工具调用，工具循环只能用 ScriptedModel 或真实 LLM 验证。

## 不在 Scope

- ❌ MCP 协议（stdio/HTTP transport）
- ❌ Python FastMCP server
- ❌ HTTP API server / 前端
- ❌ COC 对抗系统

## 相关文档

- `.hermes/plans/llm-tools-steps.md` — 8 Phase 实施计划（已全部执行）
- `.hermes/plans/mcp-tools-impl.md` — 实现计划
- `.hermes/plans/mcp-tools-effects.md` — 预期效果
- `docs/active/MCP_TOOLS_ACTION.md` — 工具行动设计
- `docs/active/MCP_TOOLS_V3.md` — 早期设计（部分过时）
