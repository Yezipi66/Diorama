# 切片 1 方案：中间叙事流 + 输入框（最终版）

**日期**：2026-10-17
**状态**：已实现，待验收
**依据**：外援裁决 + 用户裁决

---

## 用户裁决

| 项 | 裁决 |
|---|---|
| 主题 | **默认暗色**（`index.html` 加 `class="dark"`） |
| 快捷芯片 | **不做**（后端只认斜杠命令，芯片语法后端不认） |
| OOC | **暂不做**（后端没有输入侧语法） |

---

## 一、shadcn 组件

| 组件 | 用途 |
|---|---|
| `Button` | 发送按钮 |
| `Textarea` | 输入框 |
| `ScrollArea` | 叙事流容器 + 自动滚动 |
| `Avatar` | 名牌旁头像（AvatarImage + AvatarFallback） |
| `Sonner` | api 失败的用户可见提示 |

**不引入 shadcn-chatbot-kit**，理由：
- 它带附件、语音等本项目不要的功能
- 它的输入组件没有快捷芯片
- 它的 `ChatMessage` 是单角色气泡式，和 demo 的无气泡叙事排版冲突

（已核实：kit 的 `MessageInput` 是 props 驱动（`value` / `onChange` / `isGenerating`），不绑 Vercel AI SDK。）

**自己写的**：`TurnGroup`（demo 的 `.turn-group`，kit 无对应物）、`NarrativeMessage`（四种登记渲染，含内心想法分支）、`Composer`（无芯片的输入区）。

`InnerThought` 不单独成组件，是 `NarrativeMessage` 的渲染分支。括号解析抽成纯函数 `parseInnerThought`。

---

## 二、数据来源

| 可见元素 | 来源 | 字段 |
|---|---|---|
| 叙事流消息 | `api/getSessionHistory(sessionId)` | `Message[]` |
| 消息分组 | `api/groupTurns(sessionId, limit)` | `TurnGroupDto` |
| 实时新消息 | `chat-output` 事件 | `ChatOutput { text, character_name, turn_id }` |
| 正在输入 | `speaker-change` 事件 | `SpeakerChangeEvent.character_id` |
| 内心想法 | **解析台词括号**（纯函数） | 中英文括号内文本，**不用** `thought` 字段 |
| 视角变暗 | `useNarrativePerspective` | `{ selected, toggle }` |
| 可见性 | `useVisibilityMap` → `api/getVisibilityMap` | `VisibilityEntry` |
| 角色位置 | `api/getSceneTree()` | `SceneTree.character_ids` / `current_path` |
| 用户输入 | `send_message` 命令 | — |
| 世界注记 | **`world-state` 事件，前后两次比较** | `health` / `location` 差异；首次不生成；时间用**事件真实时间** |
| 开局状态 | `send_message` 返回 `"No active chat session"` | 收到就切禁用 + 提示 |

### 思考点清除的 id 对齐

- `speaker-change` 给 **character_id**（`char_xxx`）
- `chat-output` 给 **character_name**（形如 `"云锦 (char_001)"`）

**对齐方式**：`utils/roster.ts` 的 `rosterId(name, index)` 从 name 解析出 `char_xxx`。

**解析不到时**：`rosterId` 返回索引兜底值（不是任何真实 id），所以不会错误匹配；下一次 `speaker-change` 会清掉，**不会一直挂着**。

### 历史和分组的窗口不一致

以 `group_turns` 的分组结构为准，用 `turn_id` join 历史。join 不上的进「未分组」尾组，组头留空 —— 不丢也不编。

### 缺数据（本切片不做）

下一位理由（后端无 reason 字段）、可发言名单（无资格接口）、章节/轮次（`act_index` 恒 None）、工具调用口头禅（后端写入 transcript）、快捷芯片、OOC。

---

## 三、内心想法的可见性

- 括号里的内心想法**只属于说话人**
- 切到别的角色视角时，**别人的内心想法不渲染**（不是变暗，是不在 DOM 里）
- 全知视角和说话人自己的视角才显示
- 括号解析**只作用于角色台词**，不作用于用户输入

---

## 四、测试（21 条新增）

| 文件 | 测试 |
|---|---|
| `parseInnerThought.test.ts`（7） | 中英文括号切分、无括号、开头括号、相邻合并、空括号、空串 |
| `NarrativeMessage.test.tsx`（6） | 用户消息不解析括号、台词括号渲染为内心想法、切视角时别人的想法不在 DOM、自己视角显示、全知视角显示、名牌去 id 后缀 |
| `useWorldNotes.test.ts`（4） | 首次不生成、只对 health 变化生成、location 变化生成移动注记、无变化不生成 |
| `Composer.test.tsx`（4） | 未开局禁用 + 原因、正常可用、rosterId 对齐、解析不到时兜底 |

---

## 五、交付

- 已在 Tauri 里跑起来（暗色渲染，空态「暂无消息」，输入框底部居中）
- commit hash + tsc/vitest 输出见提交信息
