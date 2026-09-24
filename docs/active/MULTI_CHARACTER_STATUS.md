# 多角色架构 — 当前状态与待办

> 最后更新: 2026-09-27
> 分支: feat/multi-character

---

## 术语表

| 术语 | 定义 | 英文 |
|------|------|------|
| **轮** | 用户的每次有效输入（获得了回复的输入） | user turn / round |
| **互动** | 同一轮内角色的连续发言次数 | interaction / character exchange |
| **导演** | 决定角色发言顺序的决策层 | director |
| **视角过滤** | 按观察者位置决定能看到什么内容 | witness filtering / perspective filtering |
| **在场感知** | 角色对场景中其他角色的知晓程度 | presence awareness |
| **关系深度** | 两个角色之间的亲疏程度（0=陌生, 1=认识, 2+=亲密） | relation depth |
| **可见性深度** | 角色卡信息公开的层级（0=名字+外貌, 1=公开信息, 2=全量） | visibility depth |
| **健康状态** | 角色的生理/处境状态 | health status |
| **Communicative** | 能说话的状态（正常/受伤） | communicative |
| **非 Communicative** | 不能说话的状态（死亡/昏迷/沉睡/缺席） | non-communicative |

### 健康状态枚举

| 状态 | 中文 | 英文 | Communicative |
|------|------|------|:---:|
| Normal | 正常 | Normal | ✅ |
| Injured | 受伤 | Injured | ✅ |
| Unconscious | 昏迷 | Unconscious | ❌ |
| Dead | 死亡 | Dead | ❌ |
| Sleeping | 沉睡 | Sleeping | ❌ |
| Absent | 缺席 | Absent | ❌ |

> ⭐ 术语统一规则：CLI 参数、/heal 命令、/status 显示、错误提示、Display trait 全部使用上述中文。

---

## 当前状态

### 已完成 ✅

| 模块 | 完成度 | 说明 |
|------|:------:|------|
| 视角过滤（composer.rs） | 100% | `flatten_with_positions()` 按位置过滤对话内容 |
| 导演系统 | 100% | 规则驱动 + LLM 决策，失败自动回退 |
| 状态层 API | 100% | `set_position()` / `set_health()` / `position()` / `health()` / `character_positions()` |
| HealthStatus 导演联动 | 100% | `/heal` 同步导演轮次，非 communicative 角色移出 |
| relation_depth → visibility_depth | 100% | 0→0, 1→1, 2+→2 |
| 导演 LLM 配置化 | 100% | 走 `Settings` + `Hub`，与 chat_llm / write_llm 地位平等 |
| 术语统一（睡眠/沉睡） | 100% | CLI 和 /heal 都接受两个词 + to_lowercase |
| 导演 LLM relation_depth | 100% | 不再硬编码 0，使用真实值 |
| 对话历史视角过滤 | 100% | `windowed_history` 按 observer position 过滤历史 turns |
| Bug 修复（5 个） | 100% | /heal 同步、术语统一、--director-model 删除、relation_depth、离线模式 |

### 未完成 ❌

| 模块 | 优先级 | 工作量 | 依赖 |
|------|:------:|:------:|------|
| MCP/harness 在场感知 | **P2** | 大 | 无 |
| COC 风格对抗系统 | **P3** | 大 | P2 |

---

## 待办详情

### P2: MCP/harness 在场感知

**现状**：导演"全知"——知道所有角色位置。实际场景应该是：

```
角色 A 在 scene_1，用 MCP query: "scene_1 附近有哪些角色？"
→ 返回 [A, B]（B 也在 scene_1）
→ 角色 A 不知道 C 在 scene_2
```

**设计目标**：
- 每个角色有自己的"感知状态"（知道/不知道/怀疑）
- 感知范围受位置、技能、状态影响
- 独立开关：可以启用/禁用

**子模块**：
1. MCP server（场景查询接口）
2. harness 在场探测逻辑
3. 角色感知状态机
4. NPC 自主写记忆（后续扩展）

**开关设计**：
```toml
[presence]
enabled = true
mode = "mcp"  # "omniscient" | "mcp" | "harness"
```

**工作量**：独立大模块，需要外部工具集成。

---

### P3: COC 风格对抗系统

**现状**：HealthStatus 映射层已建好（D0 始终可见），但对抗检定未实现。

**设计**：
- **装死**：HealthStatus=Dead 但实际是 `FeignedDeath`（需要额外状态）
- **伪装**：角色可以"假装有某种状态"
- **观察**：其他角色用 `Observe` 技能/检定看穿

**依赖**：需要 P2 的在场感知作为基础。

**开关设计**：
```toml
[coc]
enabled = true
deception = true  # 伪装/装死
observation = true  # 观察检定
```

**工作量**：独立大模块。

---

## 设计讨论

### 导演 LLM 与 Chat LLM 的关系

**当前**：两者地位平等，都走 `Settings` + `Hub`，但共用同一个 endpoint（`Role::director()` 和 `Role::chat()` 指向同一 URL）。

**未来**：可以在 `Hub` 内部加 `Role → endpoint` 映射，让导演用小模型、回复用大模型。

### 视角过滤的边界

**当前**：只过滤对话内容中的 `()` `（）` `*...*`。

**待讨论**：
- 是否过滤整个 turn（如果 speaker 不在 observer 的场景中）？
- 是否过滤 rolling summary（摘要中可能包含位置信息）？

### 在场感知的粒度

**待讨论**：
- 精确位置（知道谁在哪个 scene）vs 模糊感知（知道附近有人但不知道是谁）
- 感知是导演决定还是角色自主判断？

---

## 参考

- `crates/dio_core/src/composer.rs` — 视角过滤实现
- `crates/dio_app/src/director_llm.rs` — 导演 LLM trait
- `crates/dio_app/src/multi_char.rs` — 导演规则驱动
- `crates/dio_core/src/session/position.rs` — 位置/健康状态
- `crates/dio_core/src/session/binding.rs` — 角色绑定
