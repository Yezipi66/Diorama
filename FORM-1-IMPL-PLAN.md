# 形态1 实施计划（前端先行）

**日期**：2026-10-15
**分支**：`feat/frontend-ux-improvement`
**依据**：`FORM-1-DESIGN.md`（设计定稿 `126a0bf`）+ 后端缺口侦查结论

---

## 一、执行顺序（2026-10-15 调整：前端先行）

后端三个缺口（内心想法 / 台词权重 / 世界名）**不阻塞前端**。前端骨架先出，世界名先用占位符，等骨架落地后再回头看这三个缺口是否还需要、或者用什么方式实现。

| 顺序 | 工作流 | 内容 | 依赖 |
|---|---|---|---|
| 1 | **F S1** | 设计令牌重写（`index.css` + `App.tsx` 三栏网格） | 无 |
| 2 | **F S2** | 顶栏骨架（品牌 / **世界名占位符** / 设置） | S1 |
| 3 | **B 缺口** | 内心想法 / 台词权重 / 世界名 —— **按需补，可砍** | 不阻塞 1-2 |

**核心原则**：前端不等待后端。凡是 S2 顶栏需要但后端还没给的数据源（世界名），先放占位符诚实显示 `ACT -` 风格的空态，不为一个字段回退整个前端。

---

## 二、F 前端 S1 设计令牌（主线，先行）

**依据**：`FORM-1-DESIGN.md` §4 视觉系统。

**目标**：重写 `frontend/src/index.css`，建立四级明度阶梯 + 零阴影 + 唯一 accent 色 + 衬线叙事字体的设计令牌体系。

**具体内容**：
1. **CSS 变量重写**：现有 `--bg` / `--fg` / `--accent` 等旧名 → 新阶梯（canvas/rail/raised/overlay）+ 四级文字（fg/muted/subtle/faint）+ 三级描边（hairline/border/strong）+ 唯一 accent（lantern 暖金属）
2. **Tailwind v4 `@theme inline` 映射**：让 `bg-canvas` / `text-fg-muted` / `border-hairline` 等 utility 可用（参考 shadcn 适配调研结论）
3. **字体**：叙事正文用衬线（Noto Serif SC / Source Han Serif SC / Songti SC），用户输入和 UI 用 sans；正文永不低于 15px
4. **间距节奏**：4px 基数，节拍内 8px / 节拍间 24px+1px hairline / 注记与输入区 20px
5. **App.tsx 三栏网格**：`grid-template-columns: 268px 1fr 288px`，顶栏 44px，无底栏

**文件**：`frontend/src/index.css` + `frontend/src/App.tsx`

**提交**：`feat(design): establish FORM-1 design tokens in index.css`

**验收**：`npx tsc --noEmit` 通过 + 前端 vitest 无回归

> 注意：`index.css` 里旧变量被 500+ 处引用（`--fg-muted` 169 / `--border` 141 / `--accent` 75 / `--bg-card` 61 / `--bg-hover` 53）。重命名必须同步改全部引用，或先保留旧名映射到新值，分批迁移。

---

## 三、F 前端 S2 顶栏骨架（世界名占位符）

**依据**：`FORM-1-DESIGN.md` §1 顶栏（44px）。

**目标**：按设计稿落地顶栏，世界名先留占位符。

| 元素 | 落地方式 |
|---|---|
| 品牌 | `◇ DIORAMA`（走统一图标集，不混 emoji） |
| 世界名 | **占位符**：后端无此字段，显示空态（如 `⟨世界名⟩` 灰显），点击开世界设置 |
| 故事刻度 | `第 N 轮`（来自 `group_turns`，未开始时显示 `第 - 轮`） |
| 收件箱 | 有未处理项才渲染，0 时不显示（无 ghost zero） |
| 异常 | 同上 |
| 设置 | 打开现有 SettingsPage |

**文件**：`frontend/src/components/TopBar.tsx` + `frontend/src/App.tsx`

**提交**：`feat(topbar): FORM-1 top bar with world-name placeholder`

**验收**：`npx tsc --noEmit` 通过 + 浏览器打开确认布局生效

**明确不放进顶栏**：模型选择（在设置里）、会话切换（会话=世界，不放顶栏）、新建对话（同上）。

---

## 四、B 后端缺口（不阻塞，按需补）

> 前端骨架完成后回头再看这三项是否还需要。能用前端占位符诚实解决的，就不补后端。

### B1 内心想法数据源 —— **暂缓**

**前端需求**：`FORM-1-DESIGN.md` §5「内心想法」—— 第三种排版登记（italic serif + 降明度 + 缩进）。

**现状**（已侦查）：
- `chat.rs:2697` 输出 `@speaker {id}`
- `lib.rs:1124` 解析并 emit `speaker-change` 事件，payload 只有 `{character_id}`
- **缺**：内心想法的文本内容

**决策**：文本源未定（是 Chat LLM 独白还是 Director 理由不明）。**S10 之后、有话可说时再补。** 补法：扩展 `SpeakerChangeEvent` 加 `thought: Option<String>`，`chat.rs` 输出 `@speaker` 时若有数据输出第二行 `@thought {text}`。当前没有数据就诚实给 `None`。

**文件**：`crates/dio_app/src/chat.rs` + `frontend/src-tauri/src/lib.rs` + `frontend/src/types/TauriEvents.ts`

---

### B2 台词权重/发言占比 —— **暂缓**

**前端需求**：导演条展开区显示「近 N 轮各角色发言占比」，让轮转失衡可见。

**现状**：`group_turns` 返回 `reply_count`，没有「各角色发言占比」。

**决策**：S6 导演条做到 hover 展开时再补。补法：扩展 `TurnGroup` 或新增 `get_speaker_stats(session, limit)`，数据从 `turn_groups` 的 `turn_ids` 按 speaker 统计。

**文件**：`crates/dio_store/src/sqlite/mod.rs`（新方法）+ `frontend/src-tauri/src/lib.rs`（新 command）

---

### B3 世界名 —— **前端已绕过**

**前端需求**：顶栏显示世界名。

**现状**：项目没有「世界名」概念（只有 `session_id`）。

**决策**：S2 顶栏先用占位符（见第三节）。**若最终确认需要**，在 `Settings` 加 `world_name: String`（会话级元数据，不是 Lorebook 内容），前端顶栏读它显示，空字符串时显示空态。

**文件**：`crates/dio_app/src/config.rs` + `frontend/src-tauri/src/lib.rs` + `frontend/src/components/SettingsPage.tsx`

---

## 五、执行流程

1. **起草计划**（本文档）✅
2. **派子 Agent 做 F S1** → 独立复核（读码 + tsc + vitest）→ 通过则 commit ✅（`6c7e43e`，已 push）
3. **派子 Agent 做 F S2 返工**（右轨重做）→ 独立复核 → 通过则 commit
4. **S3-S10 按 FORM-1-DESIGN.md 顺序推进**（每条前端链子落地时再回头看 B 缺口是否需要）
5. **复核未通过** → 打回子 Agent 修改 → 重新复核

---

## 五之二、F S1 复盘：为什么右轨返工

| 做了什么 | 结果 |
|---|---|
| `6c7e43e` index.css 令牌 + 三栏网格 + LeftRail 新建 + 289 处变量重命名 | ✅ 落地并 push |
| RightSidebar | ❌ **没动**，还是旧 `w-10` 竖排图标栏，无心跳无行动收件箱 |

**根因（我的管理失误）**：派活时只给了文字规格「三栏网格 268px/1fr/288px」，**没有把 `~/form1-mockup-v2.html` 作为视觉目标交给子 Agent**。子 Agent 按自己的理解保留了旧右栏。设计文档里写清了右轨四块（心跳三条 lane + 行动收件箱），但我没传递到 brief 里。

**教训**：凡有原型的活，brief 里必须写「打开 `~/form1-mockup-v2.html`，逐块对照实现」，而不是只给尺寸数字。

---

## 五之三、F S2 返工：右轨重做

**目标**：把 `RightSidebar.tsx` 从旧图标栏改为原型的右轨。

```
┌──────────────────┐
│ 需要你处理  2     │  ← 行动收件箱（有内容才显示）
│  ┌────────────┐  │
│  │ 新地点 ...  │  │
│  │ 记忆提取 ..│  │
│  └────────────┘  │
│                  │
│ 心跳              │  ← 常驻，贴右轨尾
│  ● 记忆提取  队列2│
│  ● 导演      上轮1│
│  ● 世界状态  降级 │
│ ⚠ 1 项异常        │
└──────────────────┘
```

**硬性要求**：
1. **打开 `~/form1-mockup-v2.html`**，右栏部分逐块对照（不是读描述，是对照 DOM/CSS）
2. 右轨宽 288px，两块：行动收件箱（有内容才显示）+ 心跳（常驻贴尾）
3. 行动收件箱接 `get_action_inbox` + `resolve_action`（后端合约 #8 已就绪）
4. 心跳接 `get_heartbeat`（后端合约 #8 已就绪），三条 lane = 记忆提取 / 导演 / 世界状态，灯用五态色
5. **不加第三块**。用户明确：右轨不是垃圾堆
6. 心跳和收件箱都要 `⭐ Bilingual-ready` 注释

**文件**：`frontend/src/components/RightSidebar.tsx`（重写）+ `frontend/src/App.tsx`（接线）

**提交**：`feat(right-rail): fold heartbeat and action inbox into the right rail`

**验收**：
- `npx tsc --noEmit` 通过 + vitest 无回归
- 右轨逐块和原型一致（不靠描述，靠对照）
- 行动收件箱空态不占位（无内容就只剩心跳）
- 三条 lane 接真实 `get_heartbeat` 数据，不是硬编码

---

## 五之四、F S2 交付：右轨两块（已复核，待决定）

**产出**：`7b4f4fc` feat(right-rail): fold heartbeat and action inbox into the right rail（3 文件 +352/-660）

`RightSidebar.tsx` 685 → 292 行，删掉旧 `w-10` 竖排图标栏。只留两块：

| 块 | 数据源 | 空态 |
|---|---|---|
| 行动收件箱 | `get_action_inbox` + `resolve_action` | 无内容返回 null，不占位 |
| 心跳 | `get_heartbeat`，三条 lane（write→记忆提取 / director→导演 / state→世界状态） | 常驻贴右轨尾部 |

111 passed（106 + 5 新 RightSidebar 测试），tsc 0 错。旧四组件（ToolCallPanel/JobQueuePanel/MemoryBrowser + 在场人物）文件都保留，各自有真实去向。

⚠️ **本提交未 push**，等下面这个缺陷处理完再决定。

---

## 五之五、轮询债（用户 2026-10-15 裁决：事件腿 + 惰性腿）

**缺陷**：右轨用了 2s 轮询，且全前端已累积 **4 处**轮询：

| 位置 | 频率 | 后果 |
|---|---|---|
| `RightSidebar.tsx:147,236`（新写） | 2s | 右轨收件箱 + 心跳各一处 |
| `useDivergence.ts:49` | **1s** | 一整天反复问"有没有异常" |
| `JobQueuePanel.tsx` | 500ms | 最勤的一处 |

用户原话：「轮询可以懒一点，每次投递的时候带上钩子触发更新，更新后记得重置轮询。相当于触发轮询更新两条路」。

**这不是前端偷懒，是后端没给通道**：已 emit 的只有 5 个事件（speaker-change / tool-call / llm-status / world-state / chat-output），`bg-job-outcome` emit 次数 = 0。

**现成的通道**：子进程 stdout 协议管道已跑着 4 种信号（`@turn` / `@speaker` / `@tools`），`lib.rs` 有解析线程消费并 emit。补 `@bg-job` 只需后端一处输出 + 前端解析加一个分支。

**两条腿方案**：
```
事件腿（快）：job 状态变更 → println!("@bg-job {json}") → lib.rs 解析 → emit("bg-job-outcome")
              → 前端 listen → 立刻刷新 + 重置计时器
惰性腿（保险）：兜底轮询放宽到 15s；每次事件触发后重置计时器
```

比纯事件好：纯事件会漏（进程重启 / 事件丢失），惰性腿兜底；事件来过就重置，两条腿不重复干活。

### 分工（按序，B 先）

**B1 后端 emit**（`@bg-job` 协议行 + emit）—— 前置，没有它前端钩子接的是空气
- 文件：`crates/dio_app/src/bg_jobs.rs`（job 状态变更输出协议行）+ `frontend/src-tauri/src/lib.rs`（解析线程加分支 + emit）
- 提交：`feat(bg-queue): announce job outcomes over the stdout protocol`
- 验收：job 完成/失败时确实 emit，新增测试

**F1 前端钩子**（`useEventDrivenRefresh`）
- 钩子语义：`{ event, idleMs, onRefresh }` —— listen 事件立即刷新并重置计时器；无事件则到 idleMs 兜底刷新
- 文件：`frontend/src/hooks/useEventDrivenRefresh.ts`（新）+ `RightSidebar.tsx`（先用上）+ `useDivergence.ts` + `JobQueuePanel.tsx`
- 提交：`feat(frontend): replace polling with an event-driven refresh hook`
- 验收：4 处轮询全部改成钩子；无事件时 15s 兜底；事件到达立即刷新；tsc + vitest 无回归

### 严禁

- 不许用 2s / 1s / 500ms 这类高频轮询
- 事件腿不许只写 listen 不验证后端真的会 emit
- 钩子必须处理 listener 泄漏（unmount 时 removeEventListener）

---

## 六、验收标准

| 项 | 标准 |
|---|---|
| 前端 | `npx tsc --noEmit` 通过 + vitest 无回归 |
| 设计令牌 | `frontend/src/index.css` 含新 CSS 变量 + App.tsx 三栏网格 |
| 顶栏 | 顶栏含品牌 / 世界名（占位符空态）/ 故事刻度 / 设置，44px |
| 后端缺口 | **不是本阶段验收项** —— 前端先行，按需再补 |
