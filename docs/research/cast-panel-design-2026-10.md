# 左侧「场景阵容 + 角色管理」双面板设计调研

调研日期：2026-10-14 · 目标：为 Diorama 左侧栏融合两个功能（上场阵容 / 角色卡管理）提供可直接实施的设计依据。

调研范围：SillyTavern 群聊（源码级）、RisuAI 角色管理、Zoom Multi-speaker 布局、虚拟社交/视觉小说阵容条、FLIP 与 flex-basis 撑开动画技术。

---

## 0. 现状基线（决定了哪些能复用、哪些必须新建）

| 事实 | 位置 | 影响 |
|---|---|---|
| 底部角色栏已存在：`CharacterBar.tsx`，w-10(40px)/w-14(56px)、`ring-2 ring-accent`、`opacity-50`、三点 `animate-bounce` | `frontend/src/components/CharacterBar.tsx:40-86` | 视觉语言已有，本次是把它升级为纵向左侧栏的「阵容区」 |
| App.tsx 已有 `activeSpeaker` / `typingCharacters` 状态 | `frontend/src/App.tsx:155-156` | 撑开动画的数据源已存在，无需新状态 |
| `activeSpeaker` 用 `output.character_name.includes(c.id)` 字符串匹配 | `frontend/src/App.tsx:276-281` | **应改为事件带 `character_id`**，见 §6.4 |
| `typingCharacters` 在「对话 LLM working」时把所有角色一次性点亮 | `frontend/src/App.tsx:229-236` | 「思考中」目前不是逐角色的，需要新增逐角色信号 |
| 角色管理页 `CharacterCardListPage.tsx` 已实现（列表 + 详情 + 删除 + 启用/停用） | `frontend/src/character/CharacterCardListPage.tsx` | 下半区直接复用，只需改成左栏内嵌布局 |
| 已有 Tauri 命令：`list_characters` / `create_character` / `delete_character` / `set_character_active` / `add_character_to_session` / `get_character_card` / `get_character_avatar` / `edit_card_field` / `update_character_health` / `update_character_position` | `frontend/src-tauri/src/lib.rs` | 功能面齐全，缺的是 DTO 字段与视觉整合 |
| `CharacterCardSummary` 只有 `character_id / name / species / active` | `lib.rs:2099-2104` | 要显示健康与位置**必须扩 DTO**（join `character_states`） |
| `WorldCharacter` 只有 `name / location / health` | `lib.rs:48-53` | 上场阵容的数据源；缺 `character_id`（现在靠 `roster.ts` 正则从名字里抠 ID） |
| `get_character_avatar` 返回 base64 data URL，且每次都重读整张卡 JSON | `lib.rs:1898-1966` | 性能问题，见 §7.4 |
| 左栏宽 `e.clientX`、右栏宽 `rect.right - e.clientX`；折叠态是 40px 竖条 | `useResizable.ts`、`RightSidebar.tsx:613-682` | 直接沿用，无需重写 |
| 前端依赖：无动画库（React 19 + Tailwind 4 + Zustand） | `frontend/package.json` | §7 结论：不新增依赖 |

---

## 1. 上半区：场景阵容（Cast Rail）

### 1.1 布局选择：横向 flex rail，不是网格

调研结论（三方一致）：

- **SillyTavern 群聊**（`public/css/rm-groups.css`）：`.group_member { display:flex; flex-direction:row }` + `.group_member .avatar { flex-shrink: 0 }`，右侧一列 20px 图标按钮（`data-action="speak" / "disable" / "view"`）。它做的是**竖向列表**，但每个成员行内部是横向的，且明确禁止头像收缩（`flex-shrink:0`）。禁用态用 `.group_member.disabled` 类切换按钮可见性 + `filter: brightness(0.5)`。
- **Zoom Multi-speaker view**：活动发言者的 tile 放大并成为焦点，其余缩为下方小图；官方文档明确「动态适应当前发言者，高亮并放大其 tile」。这是「谁说话谁大」最成熟的工业级参考。
- **VRChat / VUdon Playerlist / 视觉小说阵容条**：横向一排头像，超过宽度横向滚动（`Recycling Scroll Rect` 的横向模式即为阵容条优化而生）。
- **网格**只在「角色数多且要同时看到全部」时成立。Diorama 场景通常 2–5 人，且「谁在说话」需要强视觉焦点 —— 网格会把所有人平权，正好破坏目标。

**Diorama 定案：横向 flex rail（单行 + `overflow-x-auto`），超过 6 人自动换行成两行**（`flex-wrap: wrap`，同一套组件，只切一个 class）。左侧栏宽 280–360px 时，56px 头像一行放得下 4–5 个。

```
┌─ 场景阵容 ──────── 3 ─┐   ← 28px 眉题行（可折叠）
│  ●  阿镜    狐妖  陆迟 │   ← rail，flex-1 min-w-0 overflow-x-auto
│  56    56     56      │      说话者 88px 撑开，其余 flex-shrink:0 不压缩
│  ──────────────────  │   ← 名字牌 11px，激活者 accent 色
└──────────────────────┘
```

### 1.2 尺寸规范

| 状态 | 尺寸 | 不透明度 | 边框/光环 | 附加 |
|---|---|---|---|---|
| `idle` 静止在场 | 56px | 0.55 | 无 | 名字牌 `fg-muted` |
| `active` 正在说话 | 88px（1.57×） | 1.0 | `ring-2 ring-accent` + `shadow-lg shadow-accent/20` | 名字牌 accent 色、轻微上浮 `translateY(-2px)`、`z-10` |
| `thinking` 思考中（导演已选角、Chat LLM 未落字） | 56px | 0.85 | `ring-1 ring-accent/40` + 呼吸脉冲 `animate-pulse` | 头像下方三点 bounce（沿用 CharacterBar 现有实现） |
| `absent` 离场/缺席/昏迷/死亡 | 40px | 0.35 | `grayscale` + 虚线环 | 无 hover 动作、`aria-disabled` |
| `hover` | +2px 上浮 + 提 z | 不变 | +`ring-1 ring-fg/30` | tooltip |

依据：40→56 的比例沿用现有 CharacterBar；88px = 56 × 1.57，让「撑开」在 300px 宽度下可见（吃掉约 32px，两侧各推 16px）。缺席态 40px 是 iOS 联系人/IM 常用最小可辨识圆直径。

### 1.3 三种状态的区分手段

必须**同时**用三个通道，否则单通道会被忽略：

1. **尺寸**（56 / 88 / 40）—— 主通道，最强。
2. **颜色**（accent ring + 满不透明 / 灰 + grayscale）—— 冗余通道。
3. **微动效**（思考中脉冲 / 说话者上浮；缺席者静止）—— 时间通道，「正在动」= 正在发生。

不要用颜色单独表达状态：项目已有 5 态 LLM 颜色约定（idle 灰 / working 蓝 / error 红 / degraded 黄 / inactive 深灰），阵容区复用同一套色板才不会打架。

### 1.4 撑开（push away）的实现

**主方案：flex-basis 过渡。**

```tsx
<div className="flex items-end justify-center gap-2 overflow-x-auto min-w-0">
  {cast.map((c) => (
    <div
      key={c.id}
      className="flex flex-col items-center gap-1 shrink-0
                 transition-[flex-basis] duration-[280ms] ease-[cubic-bezier(.2,.8,.2,1)]"
      style={{ flexBasis: sizeOf(c.state) }}   // 40 | 56 | 88
    >
      {/* 头像圆：宽度 100%，尺寸跟随 flex-basis，无需自己算 */}
      <div className="w-full aspect-square rounded-full …" />
      <span className="text-[11px] truncate max-w-full">{c.name}</span>
    </div>
  ))}
</div>
```

原理：每个 tile 是 flex 子项，默认 `flex: 0 1 auto`；把「尺寸」表达成 `flex-basis`（28px 父容器宽度、56px 静止、88px 说话）并在其上做 CSS 过渡，浏览器每帧重新分配空间，**兄弟项因此被真实推开**。因为布局由 flex 算法负责，遮挡在几何上不可能发生——这正是它优于 transform 方案的地方。

配套三条硬性规则：

- `min-w-0` 加在 rail 容器上，不是 tile 上（tile 要 `shrink-0`）。
- tile 宽度用 `w-full aspect-square` 跟随 `flex-basis`，不要写死 `w-14/w-10` 之类（写死会让过渡只动 basis 不动盒子，出现拉伸）。
- 头像 `overflow-hidden rounded-full`，否则缩放过渡期间圆角会露角。

**为什么不用其他方案：**

| 方案 | 问题 |
|---|---|
| `transform: scale(1.57)`（Netflix 式） | 不改变文档流，兄弟不会真的让位；要靠 `.is-active ~ .tile { translate: 16px }` 逐个补偿，角色数一多间隙计算就脆；命中区与视觉不一致（点击目标仍是 56px） |
| `position: absolute` 居中排布 | 丢掉文档流与焦点顺序（Tab 顺序与视觉顺序分离，a11y 硬伤），还要手算 x 偏移 |
| JS 测 `getBoundingClientRect` + FLIP | 正确但重：一个 turn 一次布局重算 + 手写 delta；这套场景 flex 一行就够 |
| `grid-column: span 2` 放大 | 窄栏里 grid 断行位置不可预测，且「一行一排」的心智模型被破坏；Zoom 的 multi-speaker 是视频大图场景，左栏没有那么多像素 |

**transform 变体（性能敏感时可切换）**：若将来 cast 超过 12 人，改用「视觉平移」——

```css
.rail:has(.tile.is-active) .tile { translate: -16px 0; }   /* 左侧全体左移 */
.tile.is-active ~ .tile               { translate:  16px 0; } /* 右侧全体右移 */
.tile.is-active                       { translate: 0; scale: 1.57; z-index: 10; }
```

零布局重算，只合成层。代价：需要 tile 之间留足 gap，否则平移后互相重叠；且必须给 `:has()` 兜底（见 §7.3）。

### 1.5 「思考中」信号从哪来

现状问题：`App.tsx:229-236` 在「对话 LLM working」时把**全部**角色标为 typing，等于全员亮灯，没有信息量。

需要新增逐角色信号，推荐做法（与现有行协议一致，改动最小）：

后端在导演选定 `target_character`、调用 Chat LLM **之前**往 stdout 打一行 `@speaker <character_id>`，Tauri 解析后 emit `speaker-change` 事件；`@turn`（发言落盘）保持不变，用于切回 `idle`。前端：`chat-output` 到达 → 该角色转 `active`；`speaker-change` → 该角色转 `thinking`，其余 `idle`。

这样三种状态由真实事件驱动，而不是由「对话 LLM 是否在跑」这种全局信号猜。

---

## 2. 下半区：角色管理面板（Roster Panel）

### 2.1 分区

直接抄 SillyTavern 群聊编辑器的双列表结构（`#rm_group_members` 在场 / `#rm_group_add_members` 候选），这是被验证过的分法：

| Section | 数据来源 | 行内动作 |
|---|---|---|
| **在场**（`active: true`） | `list_characters` 过滤 | 移出场景 / 详情 |
| **未加入**（`active: false`） | `list_characters` 过滤 | 加入场景 / 详情 |
| 顶部统计行 | — | `在场 3 · 共 12` |
| 底部固定行 | — | `+ 新建角色` |

「离场」不要单独开一个 section —— 在场角色里 `位置` 不等于当前 scene 的那些，就是离场，**在行内用位置文字 + 灰色点表示**即可。开第三个 section 会让用户以为是三种不同的东西。

### 2.2 每行展示什么

| 字段 | 位置 | 展示规则 |
|---|---|---|
| 头像 | 左，28px 圆 | `get_character_avatar`；无头像用名字首字 + 角色色底 |
| 名字 | 主行 | 用户侧**永远不出现 `char_…`**，ID 只进 tooltip 与 aria-label |
| 物种 | 主行右侧，`text-xs` muted | 有值才显示 |
| 健康 | 副行 chip | 正常/受伤/昏迷/死亡/沉睡/缺席 六值 → 六色（与 LLM 状态色板同源） |
| 位置 | 副行，`truncate` | `realm:zone:scene`，超长只留末两段 |
| 在场/未加入 | 行首 6px 圆点 | 在场 `success`，未加入 `idle`（沿用 CharacterCardListPage 现有配色） |
| 分歧徽章 | 右侧 | 已有 `DivergenceBadge`，长周期评估偏离时出现 |

`list_characters` 今天的 `CharacterCardSummary` 只有 4 个字段，**要显示健康和位置必须扩 DTO**：在 `list_characters` 里 join `character_states(session, character)`（或读 kernel），把 `health` 与 `position` 一并返回。前端侧写 `CharacterSummary` 类型时用显式字段类型，不要从 payload `as const` 推断（新增后端值时推断的 union 会变成无提示的类型错误）。

### 2.3 角色卡预览

**不要新建弹窗。** 项目已有 `CharacterCardPage.tsx`（28KB，含版本链、PortraitPanel、SkinPanel、DivergenceBadge、CardFieldRow、`.char` 导入导出）以及 `useCharacterRoute`（`#/character/<id>` 路由）。列表点「详情」→ 走现有路由回到那个页面，零新组件。

两级预览：

1. **行内 hover / focus → Popover**（SillyTavern 的 `right_menu_button` 模式）：名字、物种、健康、位置 + 三个动作按钮（加入/移出/详情）。160ms 淡入 + 4px 位移，tooltip 跟随 focus（键盘用户可见）。
2. **点击 → 路由到 CharacterCardPage** 全量编辑。

### 2.4 新建角色表单字段

与现有 `create_character(cards_dir, name, species, core_identity, core_personality, core_principles)` **完全对齐**，一个字段不多：

| 字段 | 控件 | 必填 | 说明 |
|---|---|---|---|
| 名字 `name` | 单行输入 | ✅ | 同时作为无头像时的首字 |
| 物种 `species` | 单行输入 | ✅ | |
| 核心身份 `core_identity` | 多行文本 | ✅ | 一句话：这个角色是谁 |
| 性格 `core_personality` | 标签输入（回车加标签） | — | `Vec<String>` |
| 原则 `core_principles` | 标签输入 | — | `Vec<String>` |
| 头像 | 拖放 / 选择图片 | — | `create_character` 不收头像，需创建后单独走已有上传路径；提交后提示「已创建，可继续设置头像」 |

底部主按钮文案：**「创建并加入当前场景」**（而不是「确定」）—— 它同时说明会发生什么。旁边放次按钮「仅创建」。

标签输入不要用逗号分隔的纯文本框：`Vec<String>` 的语义是集合，逗号分隔会让「含逗号的性格」无法表达。

---

## 3. 上下区比例与分隔

| 项 | 定案 |
|---|---|
| 容器 | `flex flex-col`，左栏总宽 280–360px（`useResizable`，拖拽把手放在面板**右侧**、宽 4px；左栏用 `e.clientX`） |
| 上区 | `shrink-0`，**内容自适应**：`32px` 眉题 + `~104px` rail + `24px` 内边距 ≈ **140–160px**。不给百分比 —— 3 人和 8 人的合理高度不同，写死 30% 会在两种情况下都错 |
| 下区 | `flex-1 min-h-0 overflow-y-auto` |
| 分隔 | `border-b border-[var(--border)]` + 眉题行。眉题用 Goose 模式：`text-xs uppercase tracking-wider text-fg-muted` + 右侧 Chevron，点击折叠该区 |
| 折叠 | ① 眉题点击 = 只折叠单区；② 面板级箭头（沿用 RightSidebar 收起态：`w-10` 竖条，只留圆形头像列 + 展开箭头）。面板级箭头放左下角，方向 `◀` 折叠 / `▶` 展开（指向折叠方向） |

若必须给固定比例，用 **32% / 68%** 并同时写 `min-h-[132px]` / `min-h-[200px]`，让内容驱动与比例驱动在人数少时不冲突。

---

## 4. 交互细节

### 4.1 hover

- 上浮 2px + `z-index` 提层 + 亮环 —— 纯 transform/opacity，不触发布局（hover 引发布局变化会计入 CLS）。
- Popover：名字（12px/500）+ 状态（11px muted）+ 三按钮；`160ms ease` 淡入 + 4px 上移。**跟随 focus**（`:focus-visible` 同样触发）。
- **hover 不得改变阵容区的尺寸状态** —— 尺寸是状态驱动的（`activeSpeaker` / `typingCharacters`），hover 只改 transform 和边框。一旦 hover 引发 flex-basis 变化，鼠标扫过整排就会让所有 tile 依次跳动。

### 4.2 点击头像

单击 = 打开该角色的 Popover / 或直接跳角色卡（二选一，建议单击→跳详情，因为 Popover 里已有按钮）。不要让单击既开 tooltip 又开页面。

### 4.3 与消息流联动

**方向一：点阵容头像 → 跳到该角色最后一条消息。**

实现：
- 每条 `MessageBubble` 渲染 `data-character={characterId}` 与 `data-turn-id={turn_id}`。
- `ChatArea` 维护 `Map<characterId, HTMLElement>`（每个角色最后一次渲染的 bubble 节点），在 messages 变化时更新。
- 点击 → `el.scrollIntoView({ behavior: 'smooth', block: 'center' })` + 给该节点加 `ring-2 ring-accent` 闪 1.2s 后移除。
- 无该角色消息时禁用点击（`aria-disabled`，不做空跳转）。

ID 映射今天就能work：`chat-output` 的 `character_name` 形如 `狐妖 (char_00000102)`，`utils/roster.ts` 的 `rosterId()` 已在抠 ID。

**方向二（消息流 → 阵容）**：`chat-output` 到达时更新 `activeSpeaker`，阵容里对应 tile 撑开。这条已经存在，但匹配方式要改（见 §6.4）。

**方向三：跳转后不应抢滚动**。用户在手动向上翻历史时，任何自动 `scrollIntoView` 都是骚扰。加一个「用户已上滑」标志，置位后禁止自动跟随。

### 4.4 键盘可达性

阵容 rail 用 `role="group"`，每个 tile 是真 `<button>`（`aria-label="狐妖，正在说话"` / `"狐妖，在场"` / `"狐妖，缺席，无法互动"`），roving tabindex + 左右方向键 + Home/End。状态文字进 `aria-label`，视觉状态只是视觉。

---

## 5. 组件结构（建议）

```
frontend/src/components/sidebar/
├── LeftSidebar.tsx            // flex col：<CastRail/> + <Divider/> + <RosterPanel/>，宽/折叠/拖拽
├── CastRail.tsx               // 上区。props: cast: CastEntry[], activeId, thinkingIds, onSelect
│   ├── CastTile.tsx           // 单个头像 + 名字牌 + 状态叠加（thinking 点 / absent 虚线环）
│   └── CastRailTooltip.tsx    // Popover：状态 + 三动作
├── RosterPanel.tsx            // 下区。props: cardsDir, onOpenCard(id)；内部调 list_characters
│   ├── RosterSection.tsx      // 「在场」/「未加入」两段，可折叠，标题带计数
│   ├── RosterRow.tsx          // 头像 + 名字 + 物种 + 健康 chip + 位置 + 在场点 + 行内动作
│   └── RosterToolbar.tsx      // 顶部统计 + 底部「+ 新建角色」
└── CreateCharacterDialog.tsx  // 5 个 core 字段 + 标签输入 + 头像拖放；「创建并加入当前场景」

复用（不改）：
├── components/CharacterBar.tsx      // 逐点逻辑（打字三点、名字牌状态色）搬进 CastTile，组件本身退休
├── character/CharacterCardPage.tsx  // 详情页，路由 #/character/<id>
├── character/DivergenceBadge.tsx    // 行尾分歧徽章
├── components/CollapsibleSection.tsx // 眉题 + Chevron（与 RightSidebar 已统一风格）
├── hooks/useResizable.ts            // 左栏用 e.clientX（现成正确）
└── hooks/useCharacterRoute.ts       // 详情路由
```

数据层保持不变：`invoke` 调 Tauri 命令，`useTauriEvent` 订阅 `world-state` / `chat-output` / 新增的 `speaker-change`。

---

## 6. 需要动的后端契约

| # | 改动 | 位置 | 理由 |
|---|---|---|---|
| 6.1 | `CharacterCardSummary` 增 `health: String`、`position: Option<String>`，由 `character_states` join 而来 | `lib.rs:2099-2176` | 否则行内显示不了健康与位置 |
| 6.2 | `WorldCharacter` 增 `character_id` | `lib.rs:48-53` | 现在前端靠正则从名字抠 ID，改名即失效 |
| 6.3 | `ChatOutput` 增 `character_id: Option<String>` | `lib.rs:55-60` | 发言者归属必须走 ID，不走显示名（项目已定原则：AI 看 ID，用户看名字） |
| 6.4 | `App.tsx:276-281` 改为读 `output.character_id` | `App.tsx` | 替掉 `output.character_name.includes(c.id)` 的子串匹配 |
| 6.5 | 新增 stdout 协议行 `@speaker <id>`（导演选角后、Chat LLM 调用前），Tauri 解析后 `emit("speaker-change", …)` | `crates/dio_app/src/chat.rs` 约 2695（`director.advance_round_robin()` 之后）+ `lib.rs::handle_protocol_line` | 逐角色「思考中」信号的真实来源 |
| 6.6 | 新增（或改造）`get_character_avatar_path`：返回**已校验**的绝对路径，前端用 `convertFileSrc` 加载 | `lib.rs:1898` | 去掉 base64，见 §7.4 |

---

## 7. 技术实现参考

### 7.1 撑开效果的 CSS 原理（一句话版）

`flex-basis` 是 flex 子项的**初始主轴尺寸**，把静态尺寸表达成 basis 并在其上做 transition，浏览器每帧重跑 flex 分配算法 → 兄弟项被真实推开，几何上不可能重叠。全程只改一个属性，无 JS、无 `getBoundingClientRect`。

### 7.2 动画库选择：不加依赖

| 需求 | 用什么 | 理由 |
|---|---|---|
| 撑开 / 缩放 / 变暗 | CSS transition（280ms `cubic-bezier(.2,.8,.2,1)`） | 一行 flex-basis 过渡的事；引入 Motion 只是为它包一层 |
| 思考中三点 / 呼吸环 | Tailwind `animate-bounce` / `animate-pulse`（沿用 CharacterBar 现有实现） | |
| 上下区折叠 | 已有 `CollapsibleSection` 的高度/透明度过渡 | |
| 角色进出场（召唤 / 离场） | **唯一可能值得加 `motion`（原 framer-motion，`motion/react`）的 `layout` prop** —— 它用 FLIP + transform 实现，可打断、不阻塞指针 | 真需要时再加；注意 `layout` 用 `scale` 缩放会让孩子元素变形，名字牌要单独给 `layout="position"`，或用 WAAPI 手写 ~30 行 FLIP |
| View Transitions API | 不建议 | 截屏式，无法打断，动画进行中会阻塞交互，性能低于 layout 动画 |

`prefers-reduced-motion: reduce` 时：所有位移/缩放瞬时完成，`animate-pulse`/`animate-bounce` 关闭，但尺寸与状态**照常改变**（状态是信息，不是装饰）。

### 7.3 WebView 兼容注意

Tauri v2 在 Linux 上走 WebKitGTK，`:has()` 与容器查询的支持度随发行版 WebKit 版本浮动（Ubuntu 22.04 的 webkit2gtk-4.1 约相当于 Safari 15.6，`:has()` 可用；更旧的发行版不可用）。**本方案不依赖 `:has()`** —— 尺寸状态由 React 的 `activeSpeaker`/`thinkingCharacters` 驱动成 class/内联 style，这是零风险的路径。只有 §1.4 的 transform 变体需要 `:has()`，届时要么加特性检测降级到 flex-basis 方案，要么用「容器上加 `data-active-id` 属性 + 属性选择器」替代（更稳，因为属性总是可以由 JS 写上去）。

### 7.4 性能

| 问题 | 现状 | 建议 |
|---|---|---|
| 头像传输 | `get_character_avatar` 返回 base64 data URL（体积 ×1.33，每次 invoke 重读卡 JSON + 整张图片文件） | 加 `get_character_avatar_path`（沿用现有 `is_safe_image_path` + canonicalize 校验，返回路径），前端 `convertFileSrc(path)` 让 WebView 直接解码原文件，零拷贝、零 base64 |
| 重复加载 | N 个角色 = N 次 invoke，各自重读卡文件 | 一次性 `get_cast_avatars(ids) -> HashMap<String,String>`，前端模块级 Map 按 `character_id` 缓存；`edit_card_field` 返回的 `version` + `content_hash` 作为失效键，头像改动时失效 |
| 缩放尺寸 | 立绘原图通常远大于 88px | 若仍走 base64，Rust 侧生成 128px 缩略图（需引入 `image` crate）；走 `convertFileSrc` 则用 `loading="lazy"` + `decoding="async"` + `sizes` 让浏览器按显示尺寸解码 |
| 布局抖动 | 头像尺寸由 flex 决定，加载前后可能跳 | rail 高度由父容器固定（`h-[104px]`），头像 `aspect-square`，加载前先渲染同名首字占位 |
| 合成层 | `will-change` 永久挂载会耗内存 | 只在过渡期间加 `will-change: flex-basis`，`transitionend` 后移除；头像用 `transform: translateZ(0)` 即可 |
| 渲染频率 | `world-state` 事件触发频繁 | tile 用 `key={character_id}` 保证 DOM 复用；`cast` 数组用 `useMemo` 按 id+state 缓存，避免每次事件重建元素 |
| 人数上限 | 无上限 | 超过 8 人：rail 横向滚动 + 尾部 `+N` 溢出 chip（Slack/Figma 的 facepile 模式）；思考中动画在滚动外的 tile 自动降级为静态环 |

---

## 8. 一页纸小结

- **布局**：横向 flex rail（`flex-wrap` 可切两行，`overflow-x-auto` 兜底），不用网格。
- **撑开**：`flex-basis` 过渡（40/56/88px），兄弟由 flex 算法真实推开，遮挡几何上不可能；不用 transform scale、绝对定位或 JS FLIP。
- **状态三通道**：尺寸（主）+ 颜色（冗余）+ 微动效（时间）。思考中信号需要新增 `@speaker <id>` 协议行逐角色驱动。
- **管理面板**：抄 SillyTavern 的双表结构（在场 / 未加入），行内健康 chip + 位置 + 在场点；详情复用现有 `#/character/<id>` 路由，不新建弹窗；新建表单严格对齐 `create_character` 的 5 个字段，主按钮写「创建并加入当前场景」。
- **比例**：上区内容自适应（约 140–160px，`shrink-0`），下区 `flex-1 overflow-y-auto`；1px 分隔线 + Goose 眉题折叠；面板级折叠沿用 40px 竖条。
- **技术**：不新增动画依赖（CSS transition 足够）；头像从 base64 改为 `convertFileSrc` 校验路径；`min-w-0` 在容器、tile 用 `shrink-0`；状态全部由 React class 驱动，避开 `:has()` 的 WebView 兼容风险。

## 参考

- SillyTavern `public/css/rm-groups.css`（`.group_member`、`.disabled`、icon 可见性规则）、`public/scripts/group-chats.js`（`disabled_members`、`activation_strategy`）、`docs.sillytavern.app/usage/core-concepts/groupchats/`（发言/静音/跳过的语义分层）
- Zoom Multi-speaker view（活动发言者放大、其余降为小图；文档说明动态适配当前发言者）
- RisuAI 角色管理（侧栏列表 + 行内配置面板 + 拖拽排序）
- CSS-Tricks FLIP 与 Netflix 式 sibling translate（对照方案的成本与失效模式）
- Motion（原 Framer Motion，`motion/react`）layout animation 文档（`layout` / `layoutId` / `layout="position"`）
- GSAP Vault facepile 组件（人数上限、`+N` 溢出、几何由单一函数计算、预留展开态宽度避免抖动）