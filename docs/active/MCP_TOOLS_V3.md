# MCP 工具设计（历史最终版）

> **状态提议部分已废弃。** `propose_state_change` 已从 Chat 工具面移除，角色只能通过 `set_own_state` 修改自己的健康状态；State LLM 只在完整角色回合结束后统一结算。本文保留用于解释旧 queued-job 格式，不再作为当前 Chat 工具规范。当前规范见 [`MCP_TOOLS_ACTION.md`](MCP_TOOLS_ACTION.md)。

## 核心问题

### 1. 对话太长怎么办？

100 轮对话不可能塞进 LLM context。所以每个 LLM 都需要"扫对话"的工具——不是 MCP，是 Rust 内部 API。

| LLM | 对话太长怎么办 |
|-----|---------------|
| Chat | 滑动窗口（最近 N 轮）+ 记忆检索（recall_memories） |
| Director | 摘要 + 状态快照（不读全文） |
| State | 分页读取 + 关键词过滤 |
| Memory | 分页读取 + 水位线 |

### 2. Chat 改状态要走流程

Chat LLM **不能直接改状态**。它只能**提议**，State LLM **审核后应用**。

```
Chat LLM: "画师被刺了一刀，我提议画师受伤"
  ↓
State LLM 收到提议
  ↓
State LLM 读对话上下文
  ↓
判断: 证据充分 → 应用
    证据不足 → 拒绝
```

Chat LLM 是"报案人"，State LLM 是"法官"。

---

## 四 LLM 工具需求

### Chat LLM（角色视角 — 我在世界里行动）

| 工具 | 类型 | 用途 |
|------|------|------|
| `perceive_nearby` | 读 | 我能看到谁 |
| `get_character_public` | 读 | 查角色卡 |
| `get_character_state` | 读 | 查实时状态 |
| `recall_memories` | 读 | 搜记忆 |
| `propose_state_change` | 写（提议） | 提议改状态（需 State LLM 审核） |
| `move_to` | 写 | 移动（直接生效，因为移动是客观事实） |

**为什么 move_to 可以直接改？**
- 移动是客观事实：用户说"我去酒馆"，角色就在酒馆了
- 状态变更是推断：用户说"画师受伤了"，这是 Chat LLM 的判断，需要审核

### Director LLM（编排视角 — 决定谁上场）

| 工具 | 类型 | 用途 |
|------|------|------|
| `get_participants` | 读 | 所有参与者状态 |
| `get_dialog_summary` | 读 | 对话摘要（不是全文） |
| `get_interaction_stats` | 读 | 轮次/衰减统计 |
| `submit_interaction` | 写 | 强制触发互动 |

**为什么 Director 需要 MCP？**
因为 Director 要读 100+ 轮对话做编排决策，不能塞进 context。`get_dialog_summary` 返回压缩后的摘要。

### State LLM（上帝视角 — 世界变了没）

| 工具 | 类型 | 用途 |
|------|------|------|
| `scan_dialog` | 读 | 分页读对话（带过滤） |
| `get_state_history` | 读 | 状态变更历史 |
| `apply_state_change` | 写 | 应用状态变更 |

**State LLM 的工作流**：
```
1. scan_dialog(keywords=["受伤", "死亡", "治愈"]) → 只返回含触发词的片段
2. 判断: 证据充分？
   → 是: apply_state_change(character, new_status)
   → 否: 跳过
```

### Memory LLM（角色视角 — 值不值得记）

| 工具 | 类型 | 用途 |
|------|------|------|
| `scan_dialog` | 读 | 分页读对话（从水位线开始） |
| `read_my_memories` | 读 | 这个角色已有的记忆 |
| `write_memory` | 写 | 写入新记忆 |

**Memory LLM 的工作流**：
```
1. scan_dialog(from=watermark) → 只返回新对话
2. 判断: 值不值得记？
   → 是: write_memory(text, subject_ref)
   → 否: 跳过
3. 更新水位线
```

---

## 工具清单（共 13 个）

| Server | Tool | 谁用 | 读写 |
|--------|------|------|------|
| **game** | `perceive_nearby` | Chat | 读 |
| **game** | `get_character_public` | Chat | 读 |
| **game** | `get_character_state` | Chat | 读 |
| **game** | `recall_memories` | Chat | 读 |
| **game** | `propose_state_change` | Chat | 写（提议） |
| **game** | `move_to` | Chat | 写（直接） |
| **director** | `get_participants` | Director | 读 |
| **director** | `get_dialog_summary` | Director | 读 |
| **director** | `get_interaction_stats` | Director | 读 |
| **director** | `submit_interaction` | Director | 写 |
| **state** | `scan_dialog` | State | 读 |
| **state** | `get_state_history` | State | 读 |
| **state** | `apply_state_change` | State | 写 |
| **memory** | `scan_dialog` | Memory | 读 |
| **memory** | `read_my_memories` | Memory | 读 |
| **memory** | `write_memory` | Memory | 写 |

---

## 关键流程：Chat 提议 → State 审核

```
用户输入: "（一刀捅向画师）"
  ↓
Chat LLM 处理:
  1. perceive_nearby → [药师, 画师]
  2. get_character_state(画师) → 正常
  3. 判断: 被捅了 → 应该受伤
  4. propose_state_change(画师, injured, reason="被一刀捅了")
  ↓
State LLM 收到提议:
  1. scan_dialog(keywords=["受伤", "捅"]) → 找到对话片段
  2. 判断: "被一刀捅了" → 证据充分
  3. apply_state_change(画师, injured)
  ↓
character_states 表更新
  ↓
下一轮 drain 时: "（世界变化了：画师受伤）"
```

**如果证据不足**：
```
Chat LLM: propose_state_change(画师, injured, reason="他看起来不太好")
  ↓
State LLM: scan_dialog → 没找到"受伤"的直接证据
  ↓
State LLM: 拒绝（不应用）
  ↓
Chat LLM 看到提议被拒，知道"画师没受伤"
```

---

## 工具描述（MCP 规范）

### perceive_nearby
```json
{
  "name": "perceive_nearby",
  "description": "查询角色能感知到的其他角色。基于位置（同 scene 清楚看到，相邻 zone 模糊感知）、健康（昏迷/睡觉/缺席无法被感知）、短期记忆（之前见过但现在已经不在身边的）。返回空列表表示附近没人。Chat LLM 应该在行动前调用这个工具，确保角色只和能感知到的角色互动。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "character_id": {"type": "string", "description": "感知者角色 ID (char_00000001)"}
    },
    "required": ["character_id"]
  },
  "annotations": {"readOnlyHint": true}
}
```

### propose_state_change
```json
{
  "name": "propose_state_change",
  "description": "提议修改角色的健康状态。这是写操作——会触发 State LLM 审核。State LLM 会检查对话上下文，只有证据充分时才会应用。请求不保证成功。如果证据不足，State LLM 会拒绝。不要重试被拒的提议，除非有新的证据。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "character_id": {"type": "string", "description": "被提议修改的角色 ID"},
      "proposed_status": {
        "type": "string",
        "enum": ["normal", "injured", "unconscious", "dead", "sleeping", "absent"],
        "description": "提议的新状态（必须使用枚举值，不接受同义词）"
      },
      "reason": {"type": "string", "description": "提议的依据（State LLM 会验证这个理由是否有对话支持）"}
    },
    "required": ["character_id", "proposed_status", "reason"]
  },
  "annotations": {"readOnlyHint": false, "destructiveHint": false}
}
```

### scan_dialog
```json
{
  "name": "scan_dialog",
  "description": "分页读取对话历史。支持关键词过滤（只返回含触发词的片段）和水位线过滤（只返回新对话）。用于后台 LLM 扫描长对话。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "from_watermark": {"type": "integer", "description": "水位线（只返回 seq > 这个值的对话）"},
      "keywords": {"type": "array", "items": {"type": "string"}, "description": "关键词过滤（只返回包含这些词的对话）"},
      "limit": {"type": "integer", "description": "返回数量上限（默认 20，最大 100）", "default": 20}
    },
    "required": ["from_watermark"]
  },
  "annotations": {"readOnlyHint": true}
}
```

### get_dialog_summary
```json
{
  "name": "get_dialog_summary",
  "description": "获取对话的压缩摘要。不是全文，而是 Director LLM 做编排决策需要的信息：最近谁说了什么、互动频率、衰减状态。",
  "inputSchema": {
    "type": "object",
    "properties": {
      "last_n_turns": {"type": "integer", "description": "最近 N 轮（默认 10）", "default": 10}
    }
  },
  "annotations": {"readOnlyHint": true}
}
```

---

## 架构图

```
┌────────────────────────────────────────────────────────┐
│ 用户输入                                                │
│   ↓                                                     │
│ Chat LLM（MCP: perceive, get, recall, propose, move）   │
│   ├─ perceive_nearby → 我能看到谁                       │
│   ├─ get_character_public → 查角色卡                    │
│   ├─ get_character_state → 查状态                      │
│   ├─ recall_memories → 搜记忆                          │
│   ├─ propose_state_change → 提议改状态（需审核）        │
│   ├─ move_to → 直接移动                                │
│   └─ 输出回复                                            │
├────────────────────────────────────────────────────────┤
│ Director LLM（MCP: get_participants, get_summary, etc） │
│   → 读摘要 + 状态                                       │
│   → 输出: 下一个谁上场                                   │
├────────────────────────────────────────────────────────┤
│ State LLM（MCP: scan_dialog, apply_state_change）       │
│   → scan_dialog 找触发词                                │
│   → 审核 Chat 的提议                                    │
│   → apply_state_change 应用变更                         │
├────────────────────────────────────────────────────────┤
│ Memory LLM（MCP: scan_dialog, write_memory）            │
│   → scan_dialog 从水位线开始                            │
│   → 判断值不值得记                                      │
│   → write_memory 写入                                   │
└────────────────────────────────────────────────────────┘
```

---

## 实现路线图

### Phase 1: HTTP API（Rust，3-4 天）

- [ ] `GET /api/v1/presence/{character_id}/nearby`
- [ ] `GET /api/v1/characters/{id}/public`
- [ ] `GET /api/v1/characters/{id}/state`
- [ ] `GET /api/v1/memory/recall?character_id=&query=`
- [ ] `POST /api/v1/state/propose`（Chat 提议）
- [ ] `POST /api/v1/state/apply`（State 应用）
- [ ] `POST /api/v1/characters/move`
- [ ] `GET /api/v1/dialog/scan?from=&keywords=`
- [ ] `GET /api/v1/dialog/summary?last_n=`
- [ ] `GET /api/v1/participants`
- [ ] `POST /api/v1/memory/write`

### Phase 2: MCP Server（Python FastMCP，2-3 天）

- [ ] `dio_game_mcp` — 6 个 tool（Chat 用）
- [ ] `dio_director_mcp` — 4 个 tool
- [ ] `dio_state_mcp` — 3 个 tool
- [ ] `dio_memory_mcp` — 3 个 tool

### Phase 3: Chat LLM 集成（2-3 天）

- [ ] Chat LLM prompt 中加入工具列表
- [ ] 解析工具调用（JSON）并执行
- [ ] 工具结果注入下一轮上下文

### Phase 4: 后台 LLM 集成（2-3 天）

- [ ] Director LLM 通过 MCP 读摘要
- [ ] State LLM 通过 MCP 扫对话 + 审核提议
- [ ] Memory LLM 通过 MCP 扫对话 + 写记忆

### Phase 5: 端到端测试（2 天）

---

## 验收标准

1. Chat LLM 调 `propose_state_change` 后，State LLM 审核证据
2. 证据充分 → 应用；证据不足 → 拒绝
3. Chat LLM 调 `move_to` 直接生效
4. Director LLM 通过 `get_dialog_summary` 做编排
5. State LLM 通过 `scan_dialog` 找触发词
6. Memory LLM 通过 `scan_dialog` 从水位线开始提取
7. 所有现有测试不回归
