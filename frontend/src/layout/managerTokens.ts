/**
 * 三个管理页（角色管理、世界设定、场景）共用的一套设计 token。
 *
 * # 为什么要收成一份
 *
 * 以前是三份：角色管理在自己的 CSS 里往 `:root` 上定义一组 `--cm-*`、
 * 世界设定又抄了一份挂在 `.lb-root` 上、场景页另起一套 `--sc-*`。同一个
 * 色值三处抄写，改一处另外两处不会跟——三页的字色、边线会慢慢走散。
 * 收成一份后三个根 class 取同一组变量（`:where(...)` 不加重选择器），
 * 改值只改这里。
 *
 * # `--cm-divider`：区域隔离的那条线
 *
 * 比正文区内部的 `--cm-edge-hairline`（7%）重一档、比轮廓线
 * `--cm-edge-border`（12%）轻一档。**列表与详情之间、页头与正文之间**用它；
 * 面板内部的字段分隔仍用 hairline。两个层次不要互相顶替。
 */
export const MANAGER_TOKENS_CSS = `
:where(.cm-root, .lb-root, .sc-root) {
  --cm-bg-canvas: oklch(0.165 0.012 270);
  --cm-bg-rail: oklch(0.196 0.013 270);
  --cm-bg-raised: oklch(0.232 0.014 270);
  --cm-bg-overlay: oklch(0.268 0.015 270);
  --cm-fg: oklch(0.97 0.004 270);
  --cm-fg-muted: oklch(0.74 0.012 270);
  --cm-fg-subtle: oklch(0.60 0.014 270);
  --cm-fg-faint: oklch(0.48 0.012 270);
  --cm-edge-hairline: oklch(1 0 0 / 7%);
  --cm-edge-border: oklch(1 0 0 / 12%);
  --cm-edge-strong: oklch(1 0 0 / 20%);
  /* 区域隔离线：列表|详情、页头|正文。比 hairline 重、比 border 轻。 */
  --cm-divider: oklch(1 0 0 / 10%);
  /* 提示条（浅蓝）：这是**状态说明**，不是错误、也不是正文。
     错误用 --cm-degraded，正文用 --cm-fg / --cm-bg-*；三者互不顶替。 */
  --cm-notice-bg: oklch(0.70 0.08 235 / 0.18);
  --cm-notice-fg: oklch(0.84 0.05 235);
  --cm-notice-edge: oklch(0.70 0.08 235 / 0.35);
  --cm-accent: oklch(0.80 0.11 82);
  --cm-degraded: oklch(0.78 0.14 80);
  --cm-dirty: oklch(0.72 0.12 225);
  /* 危险动作（删除）：只在 hover 时用，平时不占视觉。 */
  --cm-danger: oklch(0.68 0.2 25);
  /* 页标题专属：比纯白收一点点，比正文（--cm-fg）实 —— 纯白在暗底上发飘，
     层级由字号（16px）与字重承担，不必靠最亮的那一档。 */
  --cm-title: oklch(0.60 0.004 270);
  --cm-serif: "Noto Serif SC", "Source Han Serif SC", "Songti SC", serif;
  /* 左栏（列表列）宽度：角色管理、世界设定、场景三页同一个数。
     以前三个页面各写各的（220 / 340 / 340），同一层结构两种宽度，
     并排看像三套界面。取 220：角色列表本来就是按这个宽度排的，
     世界行的标题与元信息在 220 下仍放得下（标题截断，元信息换行）。
     值的归属只在这里。 */
  --cm-list-column-width: 220px;
  --cm-panel-bg: transparent;
  --cm-panel-bg-solid: oklch(0.18 0.012 270 / 0.5);
}

/* 管理页的页标题（场景 / 世界设定 / 角色管理共用的那一份）。
   16px + 纯白 + 字距：比正文（12px）与卡片标题（13px）都大、都亮一档，
   标题是这一页最大的一句话。三处页面用同一个类，不各写一份。 */
.cm-page-title {
  font-size: 16px;
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--cm-title);
}

/* 页面内按钮：页头、工具条、表单里的动作按钮（填充底、紧凑）。
   与对话框的 .cm-btn 家族是两个角色，不是两套皮肤：对话框底色更亮
   （--cm-bg-raised），平底按钮才不糊；页面底色深，填充底才立得住。
   尺寸默认 5px/10px、11px 字，个别场景可由调用方用内联样式覆盖。 */
.cm-btn-page {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 5px 10px;
  border: 1px solid var(--cm-edge-border);
  border-radius: 6px;
  color: var(--cm-fg-muted);
  background: var(--cm-bg-overlay);
  font-size: 11px;
}
.cm-btn-page:hover:not(:disabled) {
  color: var(--cm-fg);
  background: var(--cm-bg-raised);
}
/* 切换型按钮（当前设定 / 版本历史）的选中态 */
.cm-btn-page[aria-pressed="true"] {
  color: var(--cm-accent);
  border-color: var(--cm-accent);
}
.cm-btn-page:disabled { cursor: default; opacity: .45; }

/* 表单字段：标签在上、控件在下 */
.cm-field {
  display: flex;
  flex-direction: column;
  gap: 7px;
  color: var(--cm-fg-muted);
}

/* 表单输入框：填充底 + 显式边框（管理页里的常规输入）。
   与角色管理页的 .cm-input **不是同一角色**：那个是卡片内联编辑
   （透明底、只在 focus / 改动时出现边框），两者不要互相顶替。 */
.cm-form-input {
  width: 100%;
  padding: 9px 12px;
  border: 1px solid var(--cm-edge-border);
  border-radius: 8px;
  background: var(--cm-bg-rail);
  color: var(--cm-fg);
  font-size: 13px;
  line-height: 1.7;
}
.cm-form-input:disabled { opacity: .6; }

/* 通用按钮三态：幽灵 / 危险 / 强调，全部带 hover。
   之前关系的「编辑/删除」、立绘的「更换/删除」只有静态边框、没有 hover，
   用户指出不足 —— 这里统一补上。 */
.cm-btn {
  border-radius: 6px;
  border: 1px solid var(--cm-edge-border);
  background: transparent;
  color: var(--cm-fg-muted);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn:hover:not(:disabled) {
  background: var(--cm-bg-overlay);
  color: var(--cm-fg);
  border-color: var(--cm-edge-strong);
}
.cm-btn-danger {
  border-radius: 6px;
  border: 1px solid var(--cm-edge-border);
  background: transparent;
  color: var(--cm-fg-faint);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn-danger:hover:not(:disabled) {
  background: oklch(0.55 0.17 25 / 0.18);
  color: oklch(0.85 0.16 25);
  border-color: oklch(0.55 0.17 25 / 0.5);
}
/* 丢弃改动这种高风险操作：实心鲜红，别用那种灰扑扑的描边 */
.cm-btn-danger-solid {
  border-radius: 6px;
  border: 1px solid transparent;
  background: oklch(0.62 0.235 27);
  color: oklch(0.99 0.005 27);
  font-weight: 600;
  transition: background .14s, filter .14s;
  cursor: pointer;
}
.cm-btn-danger-solid:hover:not(:disabled) { background: oklch(0.68 0.24 27); }
.cm-btn-danger-solid:disabled { opacity: 0.5; cursor: not-allowed; }
.cm-btn-accent {
  border-radius: 6px;
  border: 1px solid transparent;
  background: var(--cm-accent);
  color: var(--cm-bg-canvas);
  transition: filter .14s, background .14s, color .14s;
  cursor: pointer;
}
.cm-btn-accent:hover:not(:disabled) { filter: brightness(1.08); }
.cm-btn:disabled, .cm-btn-danger:disabled { opacity: 0.5; cursor: not-allowed; }
.cm-btn-accent:disabled {
  background: var(--cm-bg-raised);
  color: var(--cm-fg-faint);
  cursor: not-allowed;
}
`;
