# 行动工具设计 — LLM 主动行动

> 当前状态：Chat LLM 不再拥有 `propose_state_change`。角色行动只能通过 `set_own_state` 改变自己的健康状态；State LLM 在完整角色回合结束后统一结算状态，并可确认或补正客观变化。

## 行动工具清单

### Chat LLM 的行动

| 工具 | 输入 | Chat LLM 什么时候调 | Rust 做什么 |
|------|------|-------------------|------------|
| `mark_for_memory` | `text, reason` | 当前对话值得进入记忆评估 | 写 marked memory 提示，Memory LLM 后续判断 |
| `set_own_state` | `status, reason, timing?` | 当前角色的健康状态确实改变 | 生成受约束动作标记；Chat 循环按 `now` 或 `after_reply` 时序直接更新该角色状态与历史 |

`set_own_state` 的 `target_id` 只能省略或等于当前角色；指向其他角色必定拒绝。它不创建 State LLM 任务。

旧模型若仍输出 `propose_state_change`，运行时明确拒绝并提示改用 `set_own_state`。该工具不再出现在 Chat 的可用工具清单中。

### State LLM 的角色

State LLM 是**每轮结束时的统一结算器**，不是单个角色行动的状态提议处理器。它读取本轮完整 transcript、当前状态和状态历史，确认、保持或补正状态；它不赋予角色新的行动机会。

旧版本已经持久化到 `bg_jobs` 的 State LLM 任务仍由队列保留兼容。新的 Chat 工具路径不再创建此类任务。

## 流程：角色改变自身状态 → 回合结束后统一结算

```text
Chat LLM:
  → set_own_state(status=injured, reason="被刺伤", timing=after_reply)
  ↓
Rust Chat 循环:
  → 校验目标必须是当前角色
  → 回复成功落盘后更新 character_states + state_history
  ↓
所有角色完成本轮回复并落盘
  ↓
State LLM:
  → 读取完整本轮 transcript 与当前状态
  → 确认、保持或补正状态
```

`timing=now` 会在角色回复中途中止剩余输出，再立即写入状态；因此不会留下半截角色回复。

## 工具规范

### mark_for_memory

```json
{
  "name": "mark_for_memory",
  "description": "标记当前对话中值得记忆评估的内容；最终是否写入由 Memory LLM 决定。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "text": {"type": "string"},
      "reason": {"type": "string"}
    },
    "required": ["text", "reason"]
  }
}
```

### set_own_state

```json
{
  "name": "set_own_state",
  "description": "直接改变当前角色自己的健康状态；不能修改其他角色。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "status": {
        "type": "string",
        "enum": ["normal", "injured", "unconscious", "dead", "sleeping", "absent"]
      },
      "target_id": {
        "type": "string",
        "description": "可选；若填写必须等于当前角色 ID"
      },
      "reason": {"type": "string"},
      "timing": {
        "type": "string",
        "enum": ["now", "after_reply"]
      }
    },
    "required": ["status", "reason"]
  }
}
```

## 验收标准

1. `set_own_state` 只能改变当前角色自己的健康状态。
2. 其他角色写入被拒绝，失败不得产生状态写入或后台状态任务。
3. Chat 工具清单不再暴露 `propose_state_change`。
4. 每个完成回合只运行一次 State LLM 收尾。
5. 已有 `bg_jobs` State LLM 任务仍可恢复和执行。
