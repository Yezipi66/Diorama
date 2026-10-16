# 阶段 2 实施计划：中栏叙事流 + 外壳解耦 + SettingsPage 拆分

**日期**：2026-10-15
**分支**：`feat/frontend-ux-improvement`
**依据**：用户 2026-10-15 四条裁决（见下）+ `FORM-1-DESIGN.md`

---

## 一、用户裁决（本轮）

### 裁决 1：打字机效果 —— 做

用户原话：「做，我想看看什么是打字机效果」。

- 逐字显示，**可跳过**（点击/任意键立即全量）
- `MessageBubble.tsx:43` 已有 25ms/字的实现，复用它而不是重写
- 只在**角色台词**上用，用户自己输入不打字机

### 裁决 2：视角高亮 —— 默认无，选中谁才是谁

用户原话：「没有，只有选中谁，谁的视角才会默认高亮，因为用户本身的视角就偏全知……用户视角永远不需要高亮」。

**这个推翻了原型里的默认高亮设计**。规则：

| 状态 | 表现 |
|---|---|
| 默认（未选中角色） | **全部正常亮度**，无任何降透明 |
| 选中角色 X | 进入 X 视角：X 不知道的内容降透明度到 0.28 |
| 再次点击 X | 退出，回默认 |

交互：左栏 cast strip 点头像 = 选中/取消选中（toggle）。选中态要明显可见（accent 下划线已有，加一个持久标记）。

**用户视角永远不需要高亮** —— 不存在"以用户为视角"这个模式。

### 裁决 3：篇章名 —— 先占位

用户原话：「先占位，理论上篇章都是用户自选的」。

- 顶栏/组头显示占位（如「未命名篇章」），**不编造时间系统**
- 数据源留 `get_story_ruler` 的接口位
- 用户想讨论篇章系统时再展开

### 裁决 4：SettingsPage 775 行 —— 提前拆分解耦

用户原话：「775 页的石这个由你自己拆分呗，趁现在内容还好，提前做好规划，提前解耦」。

---

## 二、SettingsPage 拆分方案

**已侦查**（不是猜的）：775 行里天然 seam 已存在
- `TABS` 数组（第 7 行）定义 6 个 tab：llm / turns / prompt / memory / world / ui
- `PromptTab()` 已抽成独立函数（142-248 行）—— 证明抽离模式可行
- 其余 tab 全是 `{activeTab === "xxx" && (...)}` 内联 JSX
- 7 个 `return (`

**拆分目标**：

```
frontend/src/settings/
  SettingsPage.tsx        ← 壳：TABS + activeTab + Header + 保存逻辑（目标 ~150 行）
  tabs/
    LlmTab.tsx            ← LLM 端点/模型/超时（4 个 LLM，约 60 行）
    TurnsTab.tsx          ← 轮次窗口/回复顺序/工具预算/多角色（约 65 行）
    PromptTab.tsx         ← 4 个 LLM prompt 模板（已存在，搬过来，约 107 行）
    MemoryTab.tsx         ← 检索阈值/冷却期/归因显示
    WorldTab.tsx          ← Lorebook 版本链/基调/细节（从 WorldPage 并）
    InterfaceTab.tsx      ← 主题/字体/聊天风格 + 世界名输入框（新增）
  useSettingsForm.ts      ← settings state + update + save 的 hook（消除 775 行里的 state 噪音）
  fields.tsx              ← 共享的 Field/label 局部组件（若 PromptTab 已有则抽公共）
```

**分段顺序（4 个原子提交）**：

1. `refactor(settings): extract useSettingsForm from SettingsPage` —— 先抽 state hook，零 UI 变化，vitest 必须全绿才算成功
2. `refactor(settings): split tabs into settings/tabs/*` —— 6 个 tab 各成一个文件，SettingsPage 瘦身成壳
3. `refactor(settings): move world lorebook editing into the world tab` —— WorldPage 的编辑能力并入，消除"世界"入口和设置页的世界 tab 两处重复
4. `feat(settings): add the interface tab with theme and world name` —— 补上原型设计里缺失的界面 tab

**验收**：
- `SettingsPage.tsx` ≤ 200 行
- 每个 tab 文件 ≤ 150 行
- 所有现有设置测试无回归
- **不改变任何用户可见行为**（纯搬运），第 4 个提交才加新功能

---

## 三、中栏叙事流（原型主体）

**现状**：`ChatArea.tsx` 269 行，零 TurnGroup/导演条/内心想法/cue rail 痕迹。后端 `group_turns` / `get_story_ruler` / `get_visibility_map` 已就绪。

**目标结构**（对照 `~/form1-mockup-v2.html` 中栏）：

```
TurnGroup
  ├─ group-head      场景路径 + 篇章占位
  ├─ DirectorBar     「下一位 · 云锦」极简单行，hover 展开说人话的细节
  ├─ 用户输入         sans + accent 左条
  ├─ 角色台词         serif 15.5/1.85 + 名牌（名字 + 位置）
  ├─ whisper         内心想法第三种登记（italic serif 降明度）— 数据源 thought 恒 None，先做空态
  ├─ 世界注记        ⟡ ⌘ 混排
  └─ cue rail        2px 竖条，只标记当前说话者
```

**打字机**（裁决 1）：角色台词逐字 25ms，点击/按键跳过，用户输入不参与。

**视角**（裁决 2）：默认全亮；cast strip 选中角色 → 该角色不知道的 TurnGroup 段落降透明度 0.28。

**分段（4 个原子提交）**：

1. `feat(chat): add TurnGroup folding messages into causal groups` —— 调 `group_turns`，按组分渲染，**先不带导演条/cue rail/打字机**
2. `feat(chat): add the director bar with a plain one-line default` —— 极简单行 + hover 展开，措辞说人话（禁「刚说过」「轮转 2/3」这类内部词）
3. `feat(chat): add the typewriter for character lines with skip` —— 25ms 逐字 + 跳过
4. `feat(chat): dim what the selected character could not see` —— cast strip 选中态 + `get_visibility_map` 降透明度

**验收**：
- `npx tsc --noEmit` 0 错
- vitest 无回归
- 打开 dev server 能看到分组结构（无后端数据也要有空态）
- 导演条措辞人工检查：无内部机制词汇

---

## 四、外壳解耦（四个全屏遮罩）

**现状**：`App.tsx:442-503` 四个 `fixed inset-0 z-40` 全屏遮罩（Settings / World / CharacterList / CharacterCard）。

**原型**：没有遮罩，左栏切换内容 or 二级页。

**这个第 2 期做**，因为依赖 SET-1 先拆完（设置页拆小才好嵌入左栏）。先记录，不阻塞中栏。

---

## 五、执行顺序

| 序 | 任务 | 提交数 |
|---|---|---|
| 1 | SettingsPage 拆分（4 提交） | 4 |
| 2 | 中栏叙事流（4 提交） | 4 |
| 3 | 外壳解耦（遮罩改左栏切换） | 待定 |

SET 和中栏**文件范围不重叠**（`src/settings/` vs `src/components/ChatArea.tsx` + 新 `src/components/narrative/`），可并行。

---

## 六、验收标准

| 项 | 标准 |
|---|---|
| 编译 | `npx tsc --noEmit` 0 错 |
| 测试 | vitest 无回归（基线 123） |
| SettingsPage | ≤ 200 行，6 tab 各自 ≤ 150 行 |
| 中栏 | TurnGroup + 导演条 + 打字机 + 视角降透明都看得到 |
| 措辞 | 导演条无内部机制词汇 |
| 视角 | 默认全亮，选中才有降透明 |
