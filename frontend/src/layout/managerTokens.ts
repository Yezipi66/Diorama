/**
 * 三个管理页（角色管理、世界设定、场景）共用的一套样式。
 *
 * # 为什么要收成一份
 *
 * 以前是三份：角色管理在自己的 CSS 里定义一组自定义变量、
 * 世界设定抄一份挂在 `.lb-root`、场景页另起一套 `--sc-*`。同一个色值
 * 三处抄写，改一处另外两处不会跟。现在颜色统一走外壳的 shadcn token，
 * 这里只留三页共用的 `.cm-*` class：测试钉住类名，只换 class 内部
 * 的变量引用，页面之间不再各写一份。
 *
 * # 边线三档
 *
 * hairline（`--border` 50%）< border（`--border`）< strong
 * （`--muted-foreground` 30%）。**列表与详情之间、页头与正文之间**用
 * border 那一档；面板内部的字段分隔仍用 hairline。两个层次不要互相顶替。
 */
export const MANAGER_TOKENS_CSS = `
/* 管理页的页标题（场景 / 世界设定 / 角色管理共用的那一份）。
   16px + 前景色 + 字距：比正文（12px）与卡片标题（13px）都大、都亮一档，
   标题是这一页最大的一句话。三处页面用同一个类，不各写一份。

   窄屏（手机上）降一档并禁止折行：390px 宽的页头还要排「返回 / 栏入口 /
   状态 / 放弃修改 / 保存」，16px 加字距的标题会被挤成两行，看上去像排版
   事故。13px 无字距之后标题仍是页头最重的一句（字重 600 + 前景色），
   一行放得下。 */
.cm-page-title {
  font-size: var(--text-base);
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--foreground);
}
@media (max-width: 639px) {
  .cm-page-title {
    font-size: var(--text-body);
    letter-spacing: 0;
    white-space: nowrap;
    flex-shrink: 0;
  }
}

/* 页面内按钮：页头、工具条、表单里的动作按钮（填充底、紧凑）。
   与对话框的 .cm-btn 家族是两个角色，不是两套皮肤：对话框底色更亮
   （--accent），平底按钮才不糊；页面底色深，填充底才立得住。
   尺寸默认 5px/10px、11px 字，个别场景可由调用方用内联样式覆盖。 */
.cm-btn-page {
  display: inline-flex;
  flex-shrink: 0;
  white-space: nowrap;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 5px 10px;
  border: 1px solid var(--border);
  border-radius: 6px;
  color: var(--muted-foreground);
  background: var(--secondary);
  font-size: var(--text-caption);
}
.cm-btn-page:hover:not(:disabled) {
  color: var(--foreground);
  background: var(--accent);
}
/* 切换型按钮（当前设定 / 版本历史）的选中态：实心填充。
   描边路线两头都不成立（中灰太弱、纯白太乱），改由整块底色标记选中，
   对比最高且不多出一圈线条。文字必须同步换成 primary-foreground，
   否则白底白字不可读。hover 也保持实心，只压暗一档，
   不写这条会被上面的 :hover 规则盖成灰底。 */
.cm-btn-page[aria-pressed="true"] {
  color: var(--primary-foreground);
  background: var(--primary);
  border-color: var(--primary);
}
.cm-btn-page[aria-pressed="true"]:hover:not(:disabled) {
  color: var(--primary-foreground);
  background: var(--primary);
  border-color: var(--primary);
  filter: brightness(0.94);
}
.cm-btn-page:disabled { cursor: default; opacity: .45; }

/* 窄屏：页头最多同时出现「返回 / 栏入口 / 状态 / 放弃修改 / 保存」五个按钮，
   11px + 10px 内边距在 390px 上排不开，缩一档让它们留在同一行。 */
@media (max-width: 639px) {
  .cm-btn-page {
    padding: 4px 7px;
    gap: 4px;
    font-size: var(--text-micro);
    white-space: nowrap;
  }
}

/* 表单字段：标签在上、控件在下 */
.cm-field {
  display: flex;
  flex-direction: column;
  gap: 7px;
  color: var(--muted-foreground);
}

/* 表单输入框：填充底 + 显式边框（管理页里的常规输入）。
   与角色管理页的 .cm-input **不是同一角色**：那个是卡片内联编辑
   （透明底、只在 focus / 改动时出现边框），两者不要互相顶替。 */
.cm-form-input {
  width: 100%;
  padding: 9px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--muted);
  color: var(--foreground);
  font-size: var(--text-body);
  line-height: 1.7;
}
.cm-form-input:disabled { opacity: .6; }

/* 通用按钮三态：幽灵 / 危险 / 强调，全部带 hover。
   之前关系的「编辑/删除」、立绘的「更换/删除」只有静态边框、没有 hover，
   用户指出不足 —— 这里统一补上。 */
.cm-btn {
  border-radius: 6px;
  border: 1px solid var(--border);
  background: transparent;
  color: var(--muted-foreground);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn:hover:not(:disabled) {
  background: var(--secondary);
  color: var(--foreground);
  border-color: var(--border-strong);
}
.cm-btn-danger {
  border-radius: 6px;
  border: 1px solid var(--border);
  background: transparent;
  color: var(--subtle-foreground);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn-danger:hover:not(:disabled) {
  background: var(--destructive-soft);
  color: var(--destructive);
  border-color: color-mix(in srgb, var(--destructive) 50%, transparent);
}
/* 丢弃改动这种高风险操作：实心鲜红，别用那种灰扑扑的描边 */
.cm-btn-danger-solid {
  border-radius: 6px;
  border: 1px solid transparent;
  background: var(--destructive);
  color: var(--destructive-foreground);
  font-weight: 600;
  transition: background .14s, filter .14s;
  cursor: pointer;
}
.cm-btn-danger-solid:hover:not(:disabled) { background: color-mix(in srgb, var(--destructive) 90%, transparent); }
.cm-btn-danger-solid:disabled { opacity: 0.5; cursor: not-allowed; }
.cm-btn-accent {
  border-radius: 6px;
  border: 1px solid transparent;
  background: var(--primary);
  color: var(--primary-foreground);
  transition: filter .14s, background .14s, color .14s;
  cursor: pointer;
}
.cm-btn-accent:hover:not(:disabled) { filter: brightness(1.08); }
.cm-btn:disabled, .cm-btn-danger:disabled { opacity: 0.5; cursor: not-allowed; }
/* 不可点的强调按钮：去掉底色、改虚线框。原先灰底白字，和可点的按钮只差一点
   亮度，手机上看起来能点、点了没反应（2026-12-26 真机：「保存内在」「添加」）。 */
.cm-btn-accent:disabled {
  background: transparent;
  border: 1px dashed var(--border);
  color: var(--subtle-foreground);
  cursor: not-allowed;
}
`;
