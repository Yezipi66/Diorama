# MCP 工具设计 — LLM 主动行动

## 核心问题

四个 LLM 都能生成文本，但**只有生成文本不够**——它们需要**行动**。

| LLM | 能生成 | 需要行动 |
|-----|--------|---------|
| Chat | 角色回复 | "这段要记下来"、"画师应该受伤了" |
| Director | 下一个谁 | "强制触发互动" |
| State | 状态判断 | "应用这个状态变更" |
| Memory | 记忆判断 | "写入这条记忆" |

**MCP 工具 = LLM 的行动能力**。不是读数据（数据在 prompt 里），是**表达意图并让 Rust 执行**。

---

## 行动工具清单

### Chat LLM 的行动

| 工具 | 输入 | Chat LLM 什么时候调 | Rust 做什么 |
|------|------|-------------------|------------|
| `mark_for_memory` | `text, reason` | "这段对话值得记" | 标记高优先级给 Memory LLM |
| `propose_state_change` | `target_id, status, reason` | "画师被捅了，应该受伤" | 走正常 State LLM 流程 |

**为什么不是直接写 DB？**
- Chat LLM 是角色视角，它的判断可能是错的
- State LLM 是上帝视角，负责审核
- 流程：Chat 提议 → State 审核 → 应用/拒绝

### Director LLM 的行动

| 工具 | 输入 | Director 什么时候调 | Rust 做什么 |
|------|------|-------------------|------------|
| `submit_interaction` | `character_id` | "强制让画师说话" | 触发 Chat LLM 为该角色生成回复 |

### State LLM 的行动

| 工具 | 输入 | State 什么时候调 | Rust 做什么 |
|------|------|-----------------|------------|
| `apply_state_change` | `character_id, status, evidence` | "证据充分，应用变更" | 写 DB + 同步导演轮次 |

### Memory LLM 的行动

| 工具 | 输入 | Memory 什么时候调 | Rust 做什么 |
|------|------|-----------------|------------|
| `write_memory` | `text, subject_ref, reason` | "这段值得记" | 写 memory.db + 更新水位线 |

---

## 流程：Chat 标记记忆 → Memory 提取

```
Chat LLM 生成回复:
  "（这件事很重要，画师应该记住）"
  → 调 mark_for_memory(text="...", reason="画师亲历")
  ↓
Rust 代码: 标记为高优先级
  ↓
Memory LLM 下一轮扫描:
  → 看到高优先级标记
  → 评估: 值不值得记？
  → 是: write_memory(...)
  → 否: 忽略
```

**为什么不直接写？**
- Chat LLM 可能标记太多噪音
- Memory LLM 做最终判断，确保质量

---

## 流程：Chat 提议状态 → State 审核

```
Chat LLM:
  → 调 propose_state_change(target=画师, status=injured, reason="被刺了一刀")
  ↓
Rust 代码: 提交 State LLM job
  ↓
State LLM:
  → 读对话上下文
  → 判断: "被刺了一刀" 有直接对话支持 → 证据充分
  → 调 apply_state_change(画师, injured)
  ↓
Rust 代码: 写 DB + 同步导演轮次
```

**如果证据不足？**
```
State LLM:
  → 读对话上下文
  → 判断: 只有 Chat 的输出，没有用户确认 → 证据不足
  → 不调 apply_state_change
  ↓
Chat LLM 看到没变化，知道"画师没受伤"
```

---

## 实现方式：不是真 MCP

**后台 LLM（State/Memory/Director）不需要 MCP 协议。** 它们是 Rust 代码调用的，直接走函数调用：

```rust
// State LLM 的"工具调用"就是函数调用
fn handle_state_eval(job: &Job, state_llm: &dyn StateLlm, repo: &mut SqliteRepo) {
    let changes = state_llm.evaluate(...);  // State LLM 判断
    for change in changes {
        repo.apply_state_change(change);     // 直接执行
    }
}
```

**只有 Chat LLM 需要 MCP**，因为 Chat LLM 在生成回复过程中需要"举手"。

---

## 最终设计

### Chat LLM（2 个 MCP 工具）

| 工具 | 用途 |
|------|------|
| `mark_for_memory` | "这段要记" |
| `propose_state_change` | "状态应该改" |

### 内部函数（不是 MCP，直接 Rust 调用）

| LLM | "工具" | 实现 |
|------|--------|------|
| State | `apply_state_change` | Rust 函数调用 |
| Memory | `write_memory` | Rust 函数调用 |
| Director | `submit_interaction` | Rust 函数调用 |

---

## 架构图

```
┌────────────────────────────────────────────────────────┐
│ 用户输入                                                │
│   ↓                                                     │
│ Chat LLM                                                │
│   ├─ prompt 里: 角色卡、状态、位置、对话、自动召回的记忆  │
│   ├─ MCP: mark_for_memory("...")                       │
│   ├─ MCP: propose_state_change(画师, injured, "被捅")   │
│   └─ 输出回复                                            │
├────────────────────────────────────────────────────────┤
│ Director LLM (Rust 直接调，拼好 prompt)                  │
│   → 输出: char_00000101                                 │
│   → 需要行动: Rust 检测到"强制互动"→ submit_interaction  │
├────────────────────────────────────────────────────────┤
│ State LLM (Rust 后台扫对话)                             │
│   → 读对话片段                                          │
│   → Rust 检测到"应该受伤"→ apply_state_change           │
├────────────────────────────────────────────────────────┤
│ Memory LLM (Rust 后台扫对话)                            │
│   → 读对话片段                                          │
│   → Rust 检测到"值得记"→ write_memory                   │
└────────────────────────────────────────────────────────┘
```

---

## 工具描述（MCP 规范）

### mark_for_memory
```json
{
  "name": "mark_for_memory",
  "description": "标记当前对话中的某段内容为'值得记忆'。Memory LLM 会优先处理被标记的内容，但最终是否写入记忆仍由 Memory LLM 决定。Chat LLM 应该在角色经历重要事件、获得关键信息、或产生强烈情感时使用。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "text": {"type": "string", "description": "要标记的原文片段"},
      "reason": {"type": "string", "description": "为什么值得记（帮助 Memory LLM 判断）"}
    },
    "required": ["text", "reason"]
  },
  "annotations": {"readOnlyHint": false, "idempotentHint": true}
}
```

### propose_state_change
```json
{
  "name": "propose_state_change",
  "description": "提议修改角色的健康状态。会触发 State LLM 审核——State LLM 检查对话上下文，只有证据充分时才应用。不要重试被拒的提议，除非有新的对话证据。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "target_id": {"type": "string", "description": "被提议修改的角色 ID"},
      "proposed_status": {
        "type": "string",
        "enum": ["normal", "injured", "unconscious", "dead", "sleeping", "absent"]
      },
      "reason": {"type": "string", "description": "提议的依据（State LLM 会验证）"}
    },
    "required": ["target_id", "proposed_status", "reason"]
  },
  "annotations": {"readOnlyHint": false}
}
```

---

## 实现路线图

### Phase 1: Chat LLM MCP 工具（2-3 天）

- [ ] `mark_for_memory` — Chat 标记，Memory LLM 优先处理
- [ ] `propose_state_change` — Chat 提议，State LLM 审核
- [ ] Chat LLM prompt 中加入工具调用说明
- [ ] Rust 解析 LLM 输出中的 MCP tool_call

### Phase 2: 内部 LLM 行动（1-2 天）

- [ ] State LLM 内部函数调用 `apply_state_change`
- [ ] Memory LLM 内部函数调用 `write_memory`
- [ ] 确保 State/Memory LLM 的输出被 Rust 正确解析和执行

### Phase 3: 端到端测试（1-2 天）

---

## 验收标准

1. Chat LLM 调 `mark_for_memory` 后，Memory LLM 优先处理
2. Chat LLM 调 `propose_state_change` 后，State LLM 审核证据
3. 证据充分 → 应用；证据不足 → 拒绝
4. 后台 LLM（State/Memory/Director）通过 Rust 函数调用行动
5. 所有现有测试不回归
