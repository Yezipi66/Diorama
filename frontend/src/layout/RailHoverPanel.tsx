import { cn } from "cn";
import {
  HoverCard,
  HoverCardContent,
  HoverCardTrigger,
} from "../components/ui/hover-card";
import { panelShellClass } from "./panelChrome";

/**
 * 窄窗口下的「悬停展开」浮层。
 *
 * # 它解决什么问题
 *
 * 窗口窄到断点以下时，侧栏**不得不**收起（右栏先收成窄条，再窄左栏收成
 * 头像列 —— 见 `ThreeColumn` 顶部「断点」一节）。用户于是只剩下一条
 * 44px / 56px 的边，想看完整的栏只能去最大化窗口。
 *
 * 裁决（#57 追加，2026-10-23 所有者定）：窄窗口下鼠标悬停在窄条上，完整
 * 的栏**浮出来**，浮在故事**上方**（不挤压中间的故事），鼠标移开就收回。
 *
 * # 为什么是 HoverCard 而不是自己写
 *
 * 「悬停一段时间才弹、移开一段时间才收、鼠标从触发器移到面板里时不闪掉」
 * 正是 HoverCard 的 `openDelay` / `closeDelay` 语义，而且**移到内容上会
 * clear 掉离开定时器**这件事 radix 已经做好了（`HoverCardContentImpl` 上
 * 挂了 `onPointerEnter` → `context.onOpen`，而 `onOpen` 第一件事就是
 * `clearTimeout(closeTimerRef)`）。自己搓一套 setTimeout 只会得到一份
 * 行为不一样、还得自己维护的副本。
 *
 * 唯一要自己决定的是两个延迟的数字（见下面的常量）。
 *
 * # 为什么内容不复制一份
 *
 * 浮层里渲染的就是 `content` 这个 prop —— 也就是**常驻时同一个
 * `<LeftPanel>` / `<RightPanel>` 组件、同一份 props**。调用方把同一个
 * 元素同时递给 `ThreeColumn` 的 `left` / `right`（常驻）和这里的
 * `content`（浮层），React 渲染出两棵相同的子树。没有第二套 DOM 结构、
 * 没有第二份 props、也没有第二套样式 —— 样式走 `panelChrome` 的同一串
 * class。
 *
 * # 为什么不用 Sheet
 *
 * Sheet 是**点击**打开的抽屉，方向对不上（裁决要的是悬停）。而且它盖遮罩、
 * 抢焦点、要点别处才关 —— 浮层要能一边开着一边继续看故事、点故事里的东西。
 * Dialog 系（含 Sheet）在这里是错的工具。
 */

/**
 * 悬停多久才弹（毫秒）。
 *
 * 与标题栏 Win11 贴靠布局取同一个量级（`TitleBar.SNAP_LAYOUT_HOVER_MS`
 * = 620）—— 那一个已经按「鼠标划过不会误弹」调过。再短，鼠标从左往右
 * 划过窄条去点故事，会在路上弹出一次浮层，烦。
 *
 * **测试里要能注入这个数字**：`ThreeColumn` 上有个可选的 `hoverDelays`
 * prop 就是为它准备的（见 `ThreeColumn.test.tsx` 里那几条的说明），否则
 * 测试要么真的等 200ms，要么改产品代码去迁就测试。
 */
export const RAIL_HOVER_OPEN_MS = 200;

/**
 * 移开多久才收（毫秒）。
 *
 * 比进入时长：**从触发器移到浮层里要过一条缝**（浮层贴着窗口边缘，触发器
 * 就是它旁边那条窄条）。这段路上鼠标既不在触发器上也不在浮层里 —— 收得
 * 比这更快，用户就永远进不了浮层。
 *
 * 这也正是 issue 里那句「防止移到面板里时闪掉」：radix 的 closeDelay
 * 把这段缝盖住了，进入浮层的 `pointerEnter` 再 clear 掉离开定时器。
 */
export const RAIL_HOVER_CLOSE_MS = 260;

export interface RailHoverPanelProps {
  /** 哪一条栏（决定浮层从哪边出来、往哪边对齐）。 */
  side: "left" | "right";
  /**
   * 触发器：就是那条**窄条**本身（`<aside data-slot="left-rail">`）。
   *
   * HoverCard 的触发器会拿到 `data-state="open"`，测试按它判断状态。
   */
  trigger: React.ReactNode;
  /**
   * 浮层里的内容 —— **与常驻侧栏同一个组件、同一份 props**（见顶部注释）。
   */
  content: React.ReactNode;
  /**
   * 悬停延迟，可注入（默认 `RAIL_HOVER_OPEN_MS` / `RAIL_HOVER_CLOSE_MS`）。
   *
   * 存在的唯一理由是让测试能把它压到 1ms，用 fake timers 精确推进，
   * 而不是在测试里真睡几百毫秒。
   */
  openDelay?: number;
  closeDelay?: number;
  /**
   * 浮层的宽度（逻辑像素）—— 就是常驻侧栏的宽度。
   *
   * 常驻时是用户拖出来的宽度（降级时是默认宽度）。浮层里给同一个数，
   * 用户在窄窗口里看到的面板才和宽窗口里那条一样宽。传 undefined 就
   * 用 `--diorama-hover-panel-width` 的 fallback（300px）。
   */
  panelWidth?: number;
}

/**
 * 窄窗口下悬停展开的那条栏。
 *
 * 返回的树是 `HoverCard` 本身：调用方把它跟窄条一起放进 flex 容器 ——
 * 触发器**就是**窄条，所以它照旧占 56px / 44px 的位置；浮层由
 * `HoverCardPortal` 挂到 `document.body` 上，不占 flex 的位置，
 * 也就**不可能挤压中间的故事**。
 */
export function RailHoverPanel({
  side,
  trigger,
  content,
  openDelay = RAIL_HOVER_OPEN_MS,
  closeDelay = RAIL_HOVER_CLOSE_MS,
  panelWidth,
}: RailHoverPanelProps) {
  return (
    <HoverCard openDelay={openDelay} closeDelay={closeDelay}>
      <HoverCardTrigger asChild>{trigger}</HoverCardTrigger>
      <HoverCardContent
        data-slot={`${side}-hover-panel`}
        side={side}
        align="start"
        sideOffset={0}
        /*
          宽度跟常驻时一样：用户拖出来的那个宽度（降级时是默认宽度）。

          写成 CSS 变量而不是 `style={{ width }}`：`HoverCardContent` 是个
          forwardRef 组件，而 radix 的 Popper 自己也要往同一个元素上写
          style（位置、`--radix-popper-*` 变量）—— 从 props 传进去的 style
          会被它覆盖掉。变量由外层 wrapper 继承下来，稳。
        */
        style={
          panelWidth === undefined
            ? undefined
            : ({
                "--diorama-hover-panel-width": `${panelWidth}px`,
              } as React.CSSProperties)
        }
        className={cn(
          panelShellClass(side),
          // 浮层不是「卡片」：圆角、边框、内边距都不要，它就是那条栏本身。
          "max-w-none rounded-none border-0 p-0",
          "w-[var(--diorama-hover-panel-width,300px)]",
        )}
      >
        {/*
          滚动容器：与常驻侧栏同构 —— 常驻那边是
          `ThreeColumn` 里的 `<div className="min-h-0 flex-1 overflow-hidden">`
          包着面板内容，面板自己 `overflow-y-auto`。

          `min-h-0` 是关键：flex 列里默认 `min-height: auto`，内容一高就会
          把容器顶出去，高度上限也就失效了。所以这里必须写 `min-h-0`，
          再让**内容自己滚**（`LeftPanel` / `RightPanel` 根元素上就有
          `overflow-y-auto`）。

          `overscroll-contain`：滚到底之后继续滚不会带着后面的故事一起跑。
        */}
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden overscroll-contain">
          {content}
        </div>
      </HoverCardContent>
    </HoverCard>
  );
}
