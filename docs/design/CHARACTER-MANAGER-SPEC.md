# 角色管理页设计规范

**日期**：2026-10-16
**状态**：定稿，作为实现验收标准
**来源**：`character-page-demo-v6.html`（用户已认可）+ 多轮讨论结果

---

## 一、页面定位

**独立子页面**，不是主界面的一部分。

- 入口：左栏「角色库」的「管理」按钮（唯一入口）
- 不显示会话 ID
- 不显示对话流相关内容
- 只有：角色列表 + 角色详情（状态 tab / 角色卡 tab）

---

## 二、布局结构

```
┌────────────────────────────────────────┐
│ ← 返回    角色管理                      │  ← 顶栏 44px
├──────────┬─────────────────────────────┤
│ 角色列表  │  ┌───────────────────────┐  │
│          │  │ 立绘（铺满，可缩放）    │  │
│ ● 云锦   │  │ + 暗色蒙版            │  │
│   剑修   │  ├───────────────────────┤  │
│   狐妖   │  │ 头像 云锦             │  │
│          │  │ 剑修 · 女            │  │
│          │  ├───────────────────────┤  │
│          │  │ [角色状态] [角色卡]    │  │
│          │  ├───────────────────────┤  │
│          │  │ 身份                  │  │
│          │  │ 性格内核  a/b 徽章    │  │
│          │  │ 冷启动 · 已退役       │  │
│          │  └───────────────────────┘  │
└──────────┴─────────────────────────────┘
   左栏 220px      右详情区 flex-1
```

### 尺寸

| 区域 | 尺寸 |
|---|---|
| 顶栏 | 44px 高 |
| 左栏 | 220px 宽 |
| 右详情区 | flex-1（填满剩余） |
| 身份段头像 | 48px 圆形 |
| 左栏角色头像 | 32px 圆形 |

---

## 三、视觉规范

### 3.1 配色方案

**核心原则**：立绘主色通过 `get_portrait_hue` 提取后必须应用到 `--char-hue`，页面配色要跟着立绘走。

```css
:root {
  /* colorthief 运行时注入；file:// 下提取失败时保持 null，页面用中性色 */
  --char-hue: null;
  --char-50:  oklch(.97 .01 var(--char-hue));
  --char-200: oklch(.88 .04 var(--char-hue));
  --char-400: oklch(.72 .12 var(--char-hue));
  --char-600: oklch(.55 .15 var(--char-hue));
  --char-800: oklch(.35 .10 var(--char-hue));
}
```

**必须使用 `--char-hue` 的元素**（角色相关）：
- 页面背景渐变（`radial-gradient` 用 `var(--char-hue)`）
- 角色列表选中态（`border-left-color: var(--char-600)`）
- 身份段头像描边（`border: 2px solid var(--char-600)`）
- 分页 tab 下划线（`border-bottom-color: var(--char-600)`）
- 版本链圆点（`background: var(--char-600)`）
- 字段卡片 hover 边框（`border-color: var(--char-400)`）

**禁止使用 `--accent` 替代角色色**：`--accent` 是固定暖金属色，只用于主按钮和强调元素，不用于角色相关配色。

**提取失败时的 fallback**：
- `get_portrait_hue` 返回 `None` 或命令不存在时，`--char-hue` 保持 `null`
- 页面元素使用 `var(--char-hue, 270)` 回退到中性蓝紫色
- 立绘背景蒙版保持固定暗色（不依赖角色色）

### 3.2 立绘背景

```css
.detail-bg img {
  width: 100%; height: 100%;
  object-fit: cover; object-position: center top;
  opacity: .75;
}
.detail-bg::after {
  content: ''; position: absolute; inset: 0;
  background: linear-gradient(90deg,
    oklch(.14 .012 270 / .92) 0%,
    oklch(.165 .012 270 / .78) 45%,
    oklch(.165 .012 270 / .35) 100%);
}
```

- 立绘 `opacity: .75`（能看清是谁）
- 暗色蒙版：左暗右亮渐变，保证左侧字段可读
- 立绘只在右详情区，不覆盖顶栏和左栏

### 3.3 身份段

```css
.detail-header {
  display: flex; align-items: center; gap: 16px;
  padding: 14px 24px;
  border-bottom: 1px solid var(--edge-hairline);
  background: oklch(.165 .012 270 / .88);
  backdrop-filter: blur(8px);
}
.detail-header .avatar {
  width: 48px; height: 48px; border-radius: 999px;
  border: 2px solid var(--char-600);
  background: var(--bg-overlay);
}
```

- 身份段在 tab 切换之上，两个 tab 共享
- 头像 48px 圆形，角色色描边
- 头像可点击编辑（复用 AvatarCrop）

### 3.4 字段区

```css
.field-card {
  display: flex; align-items: center; justify-content: space-between; gap: 12px;
  padding: 10px 14px;
  background: var(--bg-raised); border: 1px solid var(--edge-border);
  border-radius: 8px;
}
.field-label { font-size: 12px; color: var(--fg-muted); min-width: 72px; }
.field-value { flex: 1; font-size: 13px; color: var(--fg); font-family: var(--serif); }
.field-badge {
  font-size: 10px; padding: 2px 7px; border-radius: 999px;
  background: var(--bg-overlay); color: var(--fg-faint);
}
```

- 字段卡片：`--bg-raised` 背景 + `--edge-border` 描边 + 8px 圆角
- 徽章：`a/b` 格式，到阈值变色（`--degraded`）

### 3.5 滚动条

```css
::-webkit-scrollbar { width: 8px; height: 8px; }
::-webkit-scrollbar-track { background: var(--bg-canvas); }
::-webkit-scrollbar-thumb { background: var(--edge-border); border-radius: 4px; }
::-webkit-scrollbar-thumb:hover { background: var(--edge-strong); }
```

---

## 四、交互逻辑

### 4.1 立绘上传

- 入口：右上角「上传立绘」按钮
- 复用 `portrait.ts` 的 `importPortraitFile` + `savePortrait`
- 上传成功后刷新立绘显示
- 支持格式：PNG / JPEG / WebP

### 4.2 立绘缩放

- 控件位置：右上角，上传按钮旁边
- 默认 100%，范围 50%-200%，步进 10%
- 用 CSS `transform: scale()` 实现

### 4.3 头像编辑

- 入口：身份段里点头像
- 复用 `AvatarCrop` 组件
- 编辑后保存到角色卡

### 4.4 新建角色

- 入口：左栏底部「+ 新建角色」按钮
- 点击后右侧详情区替换为创建表单
- 表单字段（8 个，中文标签）：

| 字段 | 中文标签 | 类型 | 必填？ | 控件 |
|---|---|---|---|---|
| name | 姓名 | String | ✅ 必填 | 文本输入 |
| gender | 性别 | Enum | ✅ 必填 | 下拉选择 |
| species | 物种 | String | ⚠️ 建议填 | 文本输入 |
| core_identity | 核心身份 | String | ❌ 可选 | 文本输入 |
| core_personality | 性格特征 | Vec<String> | ❌ 可选 | 多行文本（分号分隔） |
| core_principles | 核心原则 | Vec<String> | ❌ 可选 | 多行文本（分号分隔） |
| role_anchors | 角色定位 | Vec<String> | ❌ 可选 | 多行文本（分号分隔） |
| long_term_goals | 长期目标 | Vec<String> | ❌ 可选 | 多行文本（分号分隔） |

- 必填字段：标签旁加红色 `*`
- 建议填字段：标签旁加「建议填」标记（`--fg-faint` 色）
- 可选字段：标签旁加「可选」标记（`--fg-faint` 色）
- 表单顶部说明：「* 必填，其余可选」
- 性别下拉选项：**女 / 男 / 中性 / 未指定**（不暴露内部代词逻辑）
- 必填字段为空时禁用「创建」按钮
- 创建成功后刷新角色列表 + 自动选中新角色 + 显示角色详情

### 4.5 创建成功后的行为

- 调 `list_characters` 刷新角色列表
- 自动选中新角色
- 显示角色详情，停在进入创建流程前的那个 tab；新建的是角色卡，用户可自己切去角色卡 tab 查看
- 不跳转对话界面（用户还没开始对话，跳转会困惑）

---

## 五、验收标准

### 5.1 配色

- [ ] 立绘主色通过 `get_portrait_hue` 提取后应用到 `--char-hue`
- [ ] 页面背景渐变使用 `var(--char-hue)`
- [ ] 角色列表选中态使用 `var(--char-600)`
- [ ] 身份段头像描边使用 `var(--char-600)`
- [ ] 分页 tab 下划线使用 `var(--char-600)`
- [ ] 版本链圆点使用 `var(--char-600)`
- [ ] 字段卡片 hover 边框使用 `var(--char-400)`
- [ ] 提取失败时 fallback 到中性色 270°

### 5.2 布局

- [ ] 顶栏 44px 高
- [ ] 左栏 220px 宽
- [ ] 右详情区 flex-1
- [ ] 身份段在 tab 之上，两个 tab 共享
- [ ] 立绘只在右详情区，不覆盖顶栏和左栏

### 5.3 交互

- [ ] 立绘上传按钮在右上角
- [ ] 立绘缩放控件在右上角（50%-200%，步进 10%）
- [ ] 身份段点头像可以编辑头像
- [ ] 新建角色表单显示 8 个字段
- [ ] 必填字段标注红色 `*`
- [ ] 建议填字段标注「建议填」
- [ ] 可选字段标注「可选」
- [ ] 性别下拉选项：女 / 男 / 中性 / 未指定
- [ ] 必填为空时禁用「创建」按钮
- [ ] 创建成功后刷新列表 + 选中新角色 + 显示角色详情

### 5.4 文案

- [ ] 所有用户可见文案加 `⭐ Bilingual-ready` 注释
- [ ] 性别标签只用「女/男/中性/未指定」，不暴露「用她/用他」等内部代词逻辑

---

## 六、设计令牌

```css
:root {
  --bg-canvas: oklch(.165 .012 270);
  --bg-rail:   oklch(.196 .013 270);
  --bg-raised: oklch(.232 .014 270);
  --bg-overlay:oklch(.268 .015 270);
  --fg:        oklch(.97 .004 270);
  --fg-muted:  oklch(.74 .012 270);
  --fg-subtle: oklch(.60 .014 270);
  --fg-faint:  oklch(.48 .012 270);
  --edge-hairline: oklch(1 0 0 / 7%);
  --edge-border:   oklch(1 0 0 / 12%);
  --edge-strong:   oklch(1 0 0 / 20%);
  --accent:    oklch(.80 .11 82);
  --degraded:  oklch(.78 .14 80);
  --serif: "Noto Serif SC", "Source Han Serif SC", "Songti SC", serif;
  --sans: ui-sans-serif, system-ui, "Noto Sans SC", sans-serif;
}
```

---

## 七、来源

- `character-page-demo-v6.html`（用户已认可）
- 多轮讨论结果（2026-10-15 ~ 2026-10-16）
