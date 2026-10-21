import { useEffect, useState, type ReactNode } from "react";
import {
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
} from "lucide-react";
import { Button } from "../components/ui/button";
import { useMediaQuery } from "./useMediaQuery";

/**
 * 三栏容器：左栏（角色）/ 中栏（叙事流）/ 右栏（审批 + LLM 状态）。
 *
 * # 折叠与降级是**两件事**
 *
 * - **折叠**是用户按按钮做的选择（右栏先收，左栏后收），并且是**持久的**：
 *   用户合上右栏就希望它合着，窗口拉宽拉窄都不该把它弹回来。
 * - **降级**是窗口太窄时**不得不**收：右栏先收成「图标 + 待处理数」，
 *   再窄左栏收成头像列。这跟用户的选择无关，是空间不够时的妥协。
 *
 * 所以两者分开存：折叠状态在 `collapsedLeft` / `collapsedRight`，
 * 降级状态由窗口宽度算出来（`useMediaQuery`）。两者都收时才真的收起来。
 *
 * 降级**压过**用户的选择：窗口只有 800px 宽时，用户点了「展开右栏」
 * 也展不开 —— 那样正文会被挤到读不了。所以降级时**不画**展开按钮：
 * 给一个按了没用的按钮，比不给更糟。
 *
 * # 断点为什么是这几个数
 *
 * 裁决给的是「默认 1600×960，最小 1024×640」。
 * - `< 1280px`：右栏收成窄条（图标 + 待处理数）。
 * - `< 1024px`：左栏也收成头像列。
 *
 * 中栏的正文最宽 680px，加上两条边栏，1024 以下左栏如果还展开，
 * 正文就被挤到没法看了。
 */

/** 右栏收成窄条时的宽度（够放一个图标 + 一个数字）。 */
const RIGHT_RAIL_WIDTH = 44;
/** 左栏收成头像列时的宽度。 */
const LEFT_RAIL_WIDTH = 56;
/**
 * 展开时两条栏各多宽（逻辑像素）。
 *
 * 数字来自 v2 原型的布局（`form1-mockup-v2.html` 的
 * `grid-template-columns: 268px 1fr 288px`）—— 只借**布局结构**，不借它的
 * CSS 令牌。
 *
 * 为什么必须给死宽度：栏是 `flex` 的直接子元素，不给宽度就按**内容**算
 * 尺寸。右栏的内容是「需要你处理」这五个字，于是整条栏只有 65px 宽 ——
 * 文字挤成竖条，看着像布局坏了。侧栏的宽度是设计的一部分，不是内容
 * 决定的。
 */
const LEFT_WIDTH = 268;
const RIGHT_WIDTH = 288;

/** 窗口窄于这个宽度：右栏收成窄条。 */
const RIGHT_RAIL_BREAKPOINT = 1280;
/** 窗口窄于这个宽度：左栏也收成头像列。 */
const LEFT_RAIL_BREAKPOINT = 1024;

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
const PANEL_FOOTER_HEIGHT = "h-9";

export interface ThreeColumnProps {
  /** 左栏（角色：场景树 / 在场 / 角色库）。 */
  left?: ReactNode;
  /** 左栏收成头像列时显示的东西（窄屏降级用）。 */
  leftRail?: ReactNode;
  /** 中栏（叙事流 + 输入框）。 */
  center: ReactNode;
  /** 右栏（审批 + LLM 状态）。 */
  right?: ReactNode;
  /** 右栏收成窄条时显示的东西（通常是图标 + 待处理数）。 */
  rightRail?: ReactNode;
  /** 侧栏可见性变化时通知外层（让标题栏的徽标跟着变）。 */
  onVisibilityChange?: (state: { leftVisible: boolean; rightVisible: boolean }) => void;
}

export function ThreeColumn({
  left,
  leftRail,
  center,
  right,
  rightRail,
  onVisibilityChange,
}: ThreeColumnProps) {
  const [collapsedLeft, setCollapsedLeft] = useState(false);
  const [collapsedRight, setCollapsedRight] = useState(false);

  // 窄屏降级：窗口宽度不够时，右栏先收，再收左栏。
  const narrow = useMediaQuery(`(max-width: ${RIGHT_RAIL_BREAKPOINT - 1}px)`);
  const veryNarrow = useMediaQuery(`(max-width: ${LEFT_RAIL_BREAKPOINT - 1}px)`);

  // 用户折叠 与 窄屏降级 分开算，但都要告诉外层「现在看得见吗」。
  const rightVisible = !(collapsedRight || narrow);
  const leftVisible = !(collapsedLeft || veryNarrow);

  useEffect(() => {
    onVisibilityChange?.({ leftVisible, rightVisible });
  }, [leftVisible, rightVisible, onVisibilityChange]);

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* 左栏 */}
      {leftVisible ? (
        <aside
          data-slot="left-panel"
          className="flex shrink-0 flex-col overflow-hidden border-r bg-muted/30"
          style={{ width: LEFT_WIDTH }}
        >
          <div className="min-h-0 flex-1 overflow-hidden">{left}</div>
          {/*
            按钮区：固定高度，**在滚动区外面**。
            `shrink-0` + 固定高度 = 无论上面的内容多高（或者窗口多矮），
            这一条都在，且不被裁。内容区 `min-h-0 flex-1` 自己让出空间。
          */}
          <div
            data-slot="left-panel-footer"
            className={`flex ${PANEL_FOOTER_HEIGHT} shrink-0 items-center justify-start border-t px-2`}
          >
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="收起左栏"
              title="收起左栏"
              onClick={() => setCollapsedLeft(true)}
            >
              <PanelLeftClose className="size-3.5" />
            </Button>
          </div>
        </aside>
      ) : (
        <aside
          data-slot="left-rail"
          className="flex shrink-0 flex-col overflow-hidden border-r bg-muted/30"
          style={{ width: LEFT_RAIL_WIDTH }}
        >
          {/*
            窄条：内容**自己滚**，按钮固定在底部。
            之前内容区和按钮在同一个 `overflow-y-auto` 的流里，头像一多
            按钮就被顶出窗口（实测 40 个头像时按钮 y=1188 > 窗口底 960）。
            现在分成两段：上面那段滚，下面这条固定。
          */}
          <div className="min-h-0 flex-1 overflow-y-auto py-2">
            <div className="flex flex-col items-center gap-2">{leftRail}</div>
          </div>
          <div
            data-slot="left-rail-footer"
            className={`flex ${PANEL_FOOTER_HEIGHT} shrink-0 items-center justify-center border-t`}
          >
            {/* 窄屏降级导致的收起不给展开按钮：按了也展不开。 */}
            {veryNarrow ? null : (
              <Button
                variant="ghost"
                size="icon-xs"
                aria-label="展开左栏"
                title="展开左栏"
                onClick={() => setCollapsedLeft(false)}
              >
                <PanelLeftOpen className="size-3.5" />
              </Button>
            )}
          </div>
        </aside>
      )}

      {/* 中栏 */}
      <main
        data-slot="center-panel"
        className="flex min-w-0 flex-1 flex-col overflow-hidden"
      >
        {center}
      </main>

      {/* 右栏 */}
      {rightVisible ? (
        <aside
          data-slot="right-panel"
          className="flex shrink-0 flex-col overflow-hidden border-l bg-muted/30"
          style={{ width: RIGHT_WIDTH }}
        >
          <div className="min-h-0 flex-1 overflow-hidden">{right}</div>
          {/* 与左栏同一套做法：固定高度、在滚动区外面，所以不会被裁。 */}
          <div
            data-slot="right-panel-footer"
            className={`flex ${PANEL_FOOTER_HEIGHT} shrink-0 items-center justify-end border-t px-2`}
          >
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="收起右栏"
              title="收起右栏"
              onClick={() => setCollapsedRight(true)}
            >
              <PanelRightClose className="size-3.5" />
            </Button>
          </div>
        </aside>
      ) : (
        <aside
          data-slot="right-rail"
          className="flex shrink-0 flex-col overflow-hidden border-l bg-muted/30"
          style={{ width: RIGHT_RAIL_WIDTH }}
        >
          {/* 内容自己滚；展开按钮固定在底部，不被内容顶出窗口。 */}
          <div className="min-h-0 flex-1 overflow-y-auto py-2">
            <div className="flex flex-col items-center gap-2">{rightRail}</div>
          </div>
          <div
            data-slot="right-rail-footer"
            className={`flex ${PANEL_FOOTER_HEIGHT} shrink-0 items-center justify-center border-t`}
          >
            {narrow ? null : (
              <Button
                variant="ghost"
                size="icon-xs"
                aria-label="展开右栏"
                title="展开右栏"
                onClick={() => setCollapsedRight(false)}
              >
                <PanelRightOpen className="size-3.5" />
              </Button>
            )}
          </div>
        </aside>
      )}
    </div>
  );
}
