/**
 * 侧栏「外壳」与折叠/展开按钮区 —— 常驻侧栏与悬停浮层**共用**这一份。
 *
 * # 为什么单独一个文件
 *
 * 窄窗口下悬停展开的浮层（`ThreeColumn` 里的 `data-slot="…-hover-panel"`）
 * 和常驻侧栏（`<aside data-slot="left-panel">`）必须是**同一个样子**：
 * 用户在窄窗口里瞄一眼浮层，拉到宽窗口看到常驻栏，不该觉得「换了套界面」。
 *
 * 所以边框、底色、按钮区、宽度计算这些不放在各自文件里各写一遍 —— 放这里，
 * 两边 import 同一份。将来改样式只改一个地方，两边不可能走偏。
 *
 * 也避免成环：`ThreeColumn` 与 `RailHoverPanel` 互相 import 会成环，
 * 共用的东西得住在这第三个文件里。
 */

import type { ReactNode } from "react";
import { Button } from "../components/ui/button";
import { PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen } from "lucide-react";

/**
 * 侧栏底部那条按钮区（折叠 / 展开按钮）的高度。
 *
 * **为什么它要有自己的高度，而不是靠内容撑着。**
 *
 * 按钮区是侧栏里唯一能让用户**把栏改回来**的出口 —— 侧栏收起之后，
 * 「展开左栏」那个按钮就是唯一的入口。所以它不能被别的东西挤走：
 * 一旦它被推出窗口（或者被 `overflow` 裁掉），用户就再也展不回来了，
 * 而界面上看不出发生了什么。
 *
 * 之前的写法有两个毛病：
 * - 展开态里按钮区是 `py-1` + 图标，高度靠内容算（33px）。它 `shrink-0`
 *   所以没被裁过，但那个高度是**碰巧**对的，不是**设计**对的。
 * - 收起态（窄条）里按钮区跟在滚动内容**后面**，而窄条是
 *   `overflow-y-auto`：头像一多，展开按钮就被顶到窗口下面去了
 *   （实测：40 个头像时按钮在 y=1188，窗口底边才 960 —— 按钮整个消失）。
 *
 * 现在两条都改成：**按钮区是一个固定高度（`h-9`，与标题栏同高）的独立
 * 区域，不在滚动区里**。内容再多也挤不到它。
 *
 * 为什么是 36px（`h-9`）：标题栏也是 `h-9`。窗口上下两条横条一样高，
 * 界面才是「有边框的窗」而不是「上面一条下面一条」的散架子。
 */
export const PANEL_FOOTER_HEIGHT = "h-9";

/**
 * 侧栏外壳的 class。
 *
 * - `relative`：拖动把手是 `absolute` 的，参照物是面板自己。
 * - `shrink-0`：栏宽是设计的一部分（见 `ThreeColumn` 里宽度常量的注释），
 *   不能被中栏挤瘪。
 * - `overflow-hidden`：子元素的溢出裁在面板里。
 * - 左右两栏只差一条边框：左栏在右边（跟中栏相邻），右栏在左边。
 *
 * 常驻侧栏和悬停浮层用**同一串** class —— 浮层浮在故事上方，但它看起来
 * 必须就是那条栏，只是暂时不占位置。
 */
export function panelShellClass(side: "left" | "right"): string {
  return `relative flex shrink-0 flex-col overflow-hidden bg-muted/30 ${
    side === "left" ? "border-r" : "border-l"
  }`;
}

/**
 * 收起态窄条的外壳 class。
 *
 * 与展开态的区别只有两条：不 `relative`（没有把手），宽度由调用方写死
 * （`LEFT_RAIL_WIDTH` / `RIGHT_RAIL_WIDTH`）。
 */
export function railShellClass(side: "left" | "right"): string {
  return `flex shrink-0 flex-col overflow-hidden bg-muted/30 ${
    side === "left" ? "border-r" : "border-l"
  }`;
}

/**
 * 侧栏底部按钮区。
 *
 * 常驻侧栏、悬停浮层用的是**同一个组件**：里面放什么按钮、按下做什么，
 * 由调用方给；高度、对齐、边框由这里定。所以「浮层里也有收起按钮」不是
 * 抄了一份 JSX，而是同一个组件渲染了两次。
 *
 * @param side   哪条栏（只决定按钮靠左还是靠右）
 * @param slot   `data-slot`。浮层那份传带 `-hover` 后缀的，测试才能区分
 *               「这是浮层里的按钮区，不是常驻那份」
 * @param children 按钮们
 */
export function PanelFooter({
  side,
  slot,
  children,
}: {
  side: "left" | "right";
  slot: string;
  children?: ReactNode;
}) {
  return (
    <div
      data-slot={slot}
      className={`flex ${PANEL_FOOTER_HEIGHT} shrink-0 items-center border-t px-2 ${
        side === "left" ? "justify-start" : "justify-end"
      }`}
    >
      {children}
    </div>
  );
}

/** 展开态侧栏的收起按钮。 */
export function CollapseButton({
  side,
  onClick,
  slot,
}: {
  side: "left" | "right";
  onClick: () => void;
  /** 浮层里那份的 slot 带 `-hover` 后缀。 */
  slot: string;
}) {
  return (
    <Button
      variant="ghost"
      size="icon-xs"
      aria-label={side === "left" ? "收起左栏" : "收起右栏"}
      title={side === "left" ? "收起左栏" : "收起右栏"}
      data-slot={slot}
      onClick={onClick}
    >
      {side === "left" ? (
        <PanelLeftClose className="size-3.5" />
      ) : (
        <PanelRightClose className="size-3.5" />
      )}
    </Button>
  );
}

/**
 * 收起态窄条的展开按钮。
 *
 * **窄屏降级导致的收起不给这个按钮**（`degraded` = true 时返回 null）：
 * 按了也展不开 —— 给一个按了没用的按钮，比不给更糟。这条规则不因追加部分
 * 而改变：裁决说的是「悬停看浮层」，不是「窄窗口下能把栏钉住」。
 *
 * 用户**自己**收起的栏（`collapsed` 而不是降级）要给：那是唯一的入口。
 */
export function ExpandButton({
  side,
  degraded,
  onClick,
  slot,
}: {
  side: "left" | "right";
  degraded: boolean;
  onClick: () => void;
  slot: string;
}) {
  if (degraded) return null;
  return (
    <Button
      variant="ghost"
      size="icon-xs"
      aria-label={side === "left" ? "展开左栏" : "展开右栏"}
      title={side === "left" ? "展开左栏" : "展开右栏"}
      data-slot={slot}
      onClick={onClick}
    >
      {side === "left" ? (
        <PanelLeftOpen className="size-3.5" />
      ) : (
        <PanelRightOpen className="size-3.5" />
      )}
    </Button>
  );
}
