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
2. **派子 Agent 做 F S1** → 独立复核（读码 + tsc + vitest）→ 通过则 commit
3. **派子 Agent 做 F S2**（世界名占位符）→ 独立复核 → 通过则 commit
4. **S3-S10 按 FORM-1-DESIGN.md 顺序推进**（每条前端链子落地时再回头看 B 缺口是否需要）
5. **复核未通过** → 打回子 Agent 修改 → 重新复核

---

## 六、验收标准

| 项 | 标准 |
|---|---|
| 前端 | `npx tsc --noEmit` 通过 + vitest 无回归 |
| 设计令牌 | `frontend/src/index.css` 含新 CSS 变量 + App.tsx 三栏网格 |
| 顶栏 | 顶栏含品牌 / 世界名（占位符空态）/ 故事刻度 / 设置，44px |
| 后端缺口 | **不是本阶段验收项** —— 前端先行，按需再补 |
