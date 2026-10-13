# 前端 UX 改进计划（FRONTEND-UX-PLAN）

基于 AI-RP 前端调研报告 + 用户反馈的 4 个问题。**多用户支持不做**（SillyTavern 也是单用户，MVP 不需要）。

参考：
- Goose `ui/desktop`：SettingsView 按 tab 组织 + URL 参数直达（`?section=models`）
- SillyTavern：角色卡独立详情页 + Advanced Definitions 默认折叠 + Group Chat 回复策略
- Rivet：可折叠 section 持久化 + 统一视觉语言

---

## 从 dev 切新分支

```
git checkout dev
git checkout -b feat/frontend-ux-improvement
```

基线：`dev` = `be31e5e`（全量测试 132 文件 0 失败）

---

## Phase A：设置页面分 tab（最大功能）

**目标**：设置页面从单页 LLM 配置 → 6 个 tab，支持 URL 直达。

**参考**：Goose `SettingsView.tsx`（models / providers / app / extensions / recipes / skills / sessions 8 个 tab）

### 任务拆分

| 任务 | 文件 | 内容 |
|---|---|---|
| A1 设置 Tab 框架 | `components/SettingsPage.tsx` | Tab 导航（横向 tab 条）+ 内容区切换 |
| A2 LLM tab | 同上 | 迁移现有 4 个 endpoint/模型/超时/thinking 到 LLM tab |
| A3 轮次 tab | 同上 | 用户轮次窗口（默认 20）、角色轮次窗口、回复顺序（Natural/List/Auto）、每角色独立轮次 |
| A4 提示词 tab | 同上 | 展示当前 prompt 模板（PROMPT_VERSION）、只读 + 可编辑切换 |
| A5 记忆 tab | 同上 | 检索阈值、冷却期、归因显示开关、长期记忆策略 |
| A6 世界 tab | 同上 | 迁移现有世界设定（版本链/基调/细节） |
| A7 界面 tab | 同上 | 主题、字体、聊天风格（Flat/Bubbles/Document） |
| A8 URL 直达 | `App.tsx` | `?section=xxx` 参数解析，打开设置时直达指定 tab |

**验收**：
- `npx tsc --noEmit` 通过
- 前端 vitest 86+ 全绿
- 6 个 tab 都能切换
- URL `?section=memory` 直达记忆 tab
- 后端 command 支持新设置项的读写（如需要）

**风险**：中。设置项多，需要后端配合暴露部分配置（如 PROMPT_VERSION、轮次窗口）。

---

## Phase B：角色卡展示增强

**目标**：角色卡页面有折叠式高级定义 + 多条欢迎语 + 直接添加到会话。

**参考**：SillyTavern 角色详情页（Description / First Message / Alternative Greetings / Personality / Scenario / Talkativeness / Example Messages / Creator's Notes + Advanced Definitions 默认折叠）

### 任务拆分

| 任务 | 文件 | 内容 |
|---|---|---|
| B1 高级定义折叠 | `character/CharacterCardPage.tsx` | 「角色读法」「开场白」「嵌入标签」默认折叠，点击展开（参考 Rivet 折叠视觉语言） |
| B2 多条欢迎语 | 同上 | Alternative Greetings 支持多条，滑动/切换展示 |
| B3 添加到会话 | 同上 | 角色卡页面直接「添加到会话」按钮 |
| B4 出场人物入口 | `components/CharacterList.tsx` | 点「出场人物」→ 进入角色卡浏览页面（而非直接跳目录） |

**验收**：
- `npx tsc --noEmit` 通过
- vitest 全绿
- 折叠/展开有动画（150ms，参考 Rivet）
- 多条欢迎语可切换

**风险**：低。纯前端改动。

---

## Phase C：多角色回复顺序控制

**目标**：多角色场景支持回复顺序控制。

**参考**：SillyTavern Group Chat 的 Reply strategy（Natural order / List order / Auto Mode）

### 任务拆分

| 任务 | 文件 | 内容 |
|---|---|---|
| C1 回复顺序设置 | `components/ChatArea.tsx` 或 `SettingsPage.tsx` | 新增回复顺序选择器（Natural/List/Auto） |
| C2 后端支持 | `crates/dio_app/src/chat.rs` | 按回复顺序控制角色发言顺序（如 List order 按固定顺序） |
| C3 UI 指示 | `components/ChatArea.tsx` | 当前回复顺序状态显示 |

**验收**：
- `cargo test --workspace` 全绿
- `npx tsc --noEmit` 通过
- List order 模式下角色按固定顺序发言
- Auto mode 自动轮流

**风险**：中。后端 chat.rs 改动需要仔细测试。

---

## Phase D：消息级操作菜单

**目标**：每条消息有操作菜单（重新生成/编辑/删除）。

**参考**：SillyTavern 消息级操作（Swipe 重新生成、编辑、删除）

### 任务拆分

| 任务 | 文件 | 内容 |
|---|---|---|
| D1 消息操作菜单 | `components/MessageBubble.tsx` | hover 显示操作按钮（重新生成/编辑/删除） |
| D2 重新生成 | 同上 + `App.tsx` | 调用后端重新生成该轮回复 |
| D3 编辑 | 同上 | 编辑消息内容 |
| D4 删除 | 同上 | 删除消息（软删除，不破坏 revision 链） |

**验收**：
- vitest 全绿
- 操作菜单 hover 显示，click 外部隐藏
- 重新生成/编辑/删除都有确认提示

**风险**：低。纯前端 + 简单后端。

---

## Phase E：「写入新版本」按钮样式修正

**目标**：按钮可辨别，主次分明。

**参考**：Rivet 统一视觉语言 + SillyTavern Drawer 主次操作区分

### 任务拆分

| 任务 | 文件 | 内容 |
|---|---|---|
| E1 按钮样式 | `character/WorldPage.tsx` 或 `SettingsPage.tsx` | 「写入新版本」改为高对比度实色 + 图标，放右下角；「召回设定」改为描边次要样式 |

**验收**：
- `npx tsc --noEmit` 通过
- 按钮视觉可辨别

**风险**：极低。

---

## 执行顺序

```
Phase A（设置分 tab）── 最大，先做
    ↓
Phase B（角色卡增强）── 独立
    ↓
Phase C（回复顺序）── 依赖 A 的轮次 tab
    ↓
Phase D（消息操作）── 独立
    ↓
Phase E（按钮样式）── 独立，最后
```

每个 Phase 完成后：
1. 子 Agent 实现 → 原子化提交
2. 独立子 Agent 核实（读码 + 编译 + 测试）
3. 全量验收（cargo test + tsc + vitest）
4. merge 到 dev → push
5. 更新本计划文档标记完成

---

## 多用户支持：不做

**理由**：
- SillyTavern（最成熟 AI-RP 前端）也是单用户程序
- Risuai 有账户系统但属于长期增强
- Diorama 当前单用户 + 多角色 + 多会话已满足 MVP 需求
- 多用户需要：用户角色卡管理、会话内用户切换、多人回复顺序控制 —— 工作量大，非 MVP 必须

长期参考 Risuai 账户系统。

---

## 总工作量估算

| Phase | 预计时间 | 子 Agent 数 |
|---|---|---|
| A 设置分 tab | 3-4 小时 | 4-6 |
| B 角色卡增强 | 2 小时 | 3-4 |
| C 回复顺序 | 2 小时 | 2-3 |
| D 消息操作 | 1.5 小时 | 2-3 |
| E 按钮样式 | 15 分钟 | 1 |
| **总计** | **9-10 小时** | **12-17** |

---

## 验收标准（全部完成）

- `cargo test --workspace` 全绿
- `cargo fmt --check` 干净
- `npx tsc --noEmit` 通过
- 前端 vitest 86+ 全绿
- 设置页面 6 个 tab + URL 直达
- 角色卡折叠高级定义 + 多条欢迎语
- 多角色回复顺序控制
- 消息级操作菜单
- 「写入新版本」按钮可辨别
