import { useCallback, useEffect, useState } from "react";

import { PHONE_BREAKPOINT } from "./ThreeColumn";
import { useMediaQuery } from "./useMediaQuery";

/**
 * 管理页（角色库 / 世界设定 / 场景）的列表栏在手机上收成一个抽屉。
 *
 * # 为什么是抽屉，不是上下分栏
 *
 * 这三页的正文是「立绘 + 字段」：立绘按 `contain` 铺满详情区，宽度和高度都
 * 要够。上下分栏只给详情一半屏高，立绘看上去被腰斩；而 390px 宽时，那道
 * 「左实右透」的渐变又正好把立绘吃掉一半。抽屉把这个矛盾整个消掉：详情拿
 * 全屏，列表按需滑出，交互与主页面那两条侧栏一致。
 *
 * # 为什么列表留在原地
 *
 * 抽屉不把列表搬到另一个容器里，而是让 CSS 把它 `position: fixed` 到屏幕
 * 左边（见 `index.css` 的 `.mgr-split`）。搬家意味着重新挂载：列表的滚动
 * 位置、选中态、正在输入的草稿每次都归零，而这些页里恰恰有「改名草稿」。
 */
export function usePhoneListDrawer() {
  const phone = useMediaQuery(`(max-width: ${PHONE_BREAKPOINT - 1}px)`);
  const [open, setOpen] = useState(false);

  // 转成宽屏时抽屉必须自己收起：那时列表回到常驻列，抽屉若还开着就是一层
  // 没人能关的浮层（它的「收起」按钮和遮罩只在手机上渲染）。
  useEffect(() => {
    if (!phone) setOpen(false);
  }, [phone]);

  const show = useCallback(() => setOpen(true), []);
  const hide = useCallback(() => setOpen(false), []);
  const toggle = useCallback(() => setOpen((v) => !v), []);

  return { phone, open, show, hide, toggle };
}

export type PhoneListDrawer = ReturnType<typeof usePhoneListDrawer>;

/**
 * 打开列表的那颗入口，摆在页头「返回」右边。
 *
 * `label` 是这一栏的名字，写成「角色栏」这种「名词 + 栏」——与主页面底部
 * 那两个入口同一个说法，不另起一套叫法。
 */
export function ManagerListToggle({
  label,
  onClick,
  expanded,
}: {
  label: string;
  onClick: () => void;
  expanded: boolean;
}) {
  return (
    <button
      type="button"
      data-slot="manager-list-toggle"
      aria-label={`打开${label}`}
      aria-expanded={expanded}
      onClick={onClick}
      className="shrink-0 whitespace-nowrap rounded-md border px-2.5 py-1 text-xs"
      style={{ borderColor: "var(--border)", background: "var(--secondary)", color: "var(--muted-foreground)" }}
    >
      {label}
    </button>
  );
}

/**
 * 抽屉的遮罩与「收起」。列表本身由 CSS 滑出，这里只补两个出口。
 *
 * 只在手机上渲染：宽屏没有抽屉，这两个节点不该存在（不然多一层看不见的
 * 全屏遮罩，点哪儿都关不掉东西）。
 */
export function ManagerListChrome({
  phone,
  open,
  onClose,
}: {
  phone: boolean;
  open: boolean;
  onClose: () => void;
}) {
  if (!phone || !open) return null;
  return (
    <>
      <div
        data-slot="manager-list-scrim"
        className="dio-scrim-enter fixed inset-0 z-20 bg-black/40"
        onClick={onClose}
      />
      <button type="button" data-slot="manager-list-close" onClick={onClose}>
        收起
      </button>
    </>
  );
}
