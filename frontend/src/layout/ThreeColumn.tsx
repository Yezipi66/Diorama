import { useEffect, useState, type ReactNode } from "react";
import { Inbox, Users } from "lucide-react";
import { useMediaQuery } from "./useMediaQuery";
import { useResizable } from "./useResizable";
import { useBackGuard } from "./useBackGuard";
import {
  CollapseButton,
  ExpandButton,
  PanelFooter,
  panelShellClass,
  railShellClass,
} from "./panelChrome";
import {
  RailHoverPanel,
  RAIL_HOVER_CLOSE_MS,
  RAIL_HOVER_OPEN_MS,
} from "./RailHoverPanel";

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
 * - `< 1200px`：左栏也收成头像列。
 *
 * 左栏断点**必须大于窗口最小宽度**（`tauri.conf.json` 的 `minWidth`
 * = 1024）。原来写的是 `< 1024px` —— 窗口根本缩不到那么窄，左栏于是
 * 永远不会自动收起（所有者 2026-10-23 真机验收 #43）。1200 落在
 * 1024–1280 之间：窗口在这一段时右栏已是窄条，左栏再收成头像列，
 * 中栏正文才有足够宽度。
 */

/** 右栏收成窄条时的宽度（够放一个图标 + 一个数字）。 */
const RIGHT_RAIL_WIDTH = 44;
/** 左栏收成头像列时的宽度。 */
const LEFT_RAIL_WIDTH = 56;
/**
 * 展开时两条栏的**默认**宽度（逻辑像素）。
 *
 * 数字来自 v2 原型的布局（`form1-mockup-v2.html` 的
 * `grid-template-columns: 268px 1fr 288px`）—— 只借**布局结构**，不借它的
 * CSS 令牌。
 *
 * 为什么必须给死宽度：栏是 `flex` 的直接子元素，不给宽度就按**内容**算
 * 尺寸。右栏的内容只有一个短标题，于是整条栏按文字宽度算，窄到标题被挤
 * 成竖条，看着像布局坏了。侧栏的宽度是设计的一部分，不是内容决定的。
 *
 * 左栏从 v2 的 268 提到 300：调研（`cast-panel-design-2026-10.md:191`）
 * 定的可拖范围是 **280–360**，268 落在范围**外面** —— 默认值必须在可拖
 * 范围内，否则用户一上手拖动宽度就跳一下。300 是 280–360 的中段。
 * 右栏的 288 落在自己范围（240–420）内，不动。
 */
const LEFT_WIDTH = 300;
const RIGHT_WIDTH = 288;

/**
 * 可拖范围。
 *
 * - **左栏 280–360**：调研给的数（角色列表里一行要放得下「名字 + 状态」，
 *   窄于 280 名字就被截；宽于 360 中栏正文开始不够放）。
 * - **右栏 240–420**：调研没给右栏的数，这里自己定：
 *   下限 240 —— 右栏里最小的可读单元是一张审批卡片（标题 + 两个按钮），
 *   240 是它不换行的宽度；上限 420 —— 再宽，右栏标题那一块就开始把
 *   中栏正文挤到 680px 以下（中栏正文最宽 680，窗口最小 1024，左栏
 *   最宽 360：1024 - 360 - 680 = -16，本来就得挤，右栏再抢就真读不了
 *   了；420 时 1280 的窗口刚好放得下三条栏）。
 */
const LEFT_MIN_WIDTH = 280;
const LEFT_MAX_WIDTH = 360;
const RIGHT_MIN_WIDTH = 240;
const RIGHT_MAX_WIDTH = 420;

/**
 * 拖出来的宽度存在哪：`localStorage` 的键名（`useResizable` 用）。
 *
 * 前缀 `diorama.layout.` 是为了别跟别的应用 / 别的页面撞键名。
 */
const LEFT_WIDTH_STORAGE_KEY = "diorama.layout.leftWidth";
const RIGHT_WIDTH_STORAGE_KEY = "diorama.layout.rightWidth";

/**
 * 拖动把手。4px 宽，贴在面板**边缘**上（`absolute` + `inset-y-0`，
 * 盖住整条边），光标 `col-resize`。
 *
 * `relative` 的参照物是面板自己：把手跟着面板走，窗口缩放、面板折叠
 * 都不用重算坐标。
 *
 * 为什么只有 4px：它是**边缘的手感**，不是一条栏。宽了会跟面板里的
 * 内容抢点击（左栏底部那个「收起」按钮就在边上）。
 *
 * `role="separator"` + `aria-label`：屏幕阅读器要读得出这是个可以调
 * 宽度的东西（键盘可操作本轮不做，裁决没要求）。
 */
function ResizeHandle({
  panel,
  edge,
  label,
  onPointerDown,
}: {
  /** 哪条栏的把手（只用来命名 `data-slot`，测试按它找）。 */
  panel: "left" | "right";
  /**
   * 把手贴在面板的哪条边上 —— 左栏的把手在**右**边（跟中栏相邻，
   * 拖的是它与中栏之间的那条缝），右栏的在**左**边。
   */
  edge: "left" | "right";
  label: string;
  onPointerDown: (e: React.PointerEvent<HTMLElement>) => void;
}) {
  return (
    <div
      data-slot={`${panel}-resize-handle`}
      role="separator"
      aria-label={label}
      aria-orientation="vertical"
      className={`absolute inset-y-0 z-10 w-1 cursor-col-resize transition-colors hover:bg-border/70 ${
        edge === "left" ? "left-0" : "right-0"
      }`}
      onPointerDown={onPointerDown}
    />
  );
}

/** 窗口窄于这个宽度：右栏收成窄条。 */
export const RIGHT_RAIL_BREAKPOINT = 1280;
/**
 * 窗口窄于这个宽度：左栏也收成头像列。
 * 必须大于窗口最小宽度 1024，否则永远触发不了（见上方「断点」一节）。
 */
export const LEFT_RAIL_BREAKPOINT = 1200;

/**
 * 窗口窄于这个宽度：**手机布局** —— 两条侧栏都不常驻，改用底部两个入口
 * 分别从左右滑出。
 *
 * 为什么手机要另起一档，而不是沿用「收成 56px 头像列 + 44px 图标条」：
 * 窄条那套是给「窗口被拖窄的桌面」用的，两侧窄条合计 100px 在 1600px 的
 * 窗口里只是挤掉一点正文；在 390px 的手机上那是**四分之一屏幕**留在
 * 两根没有内容的竖条上。而且窄条的展开靠悬停 —— 触摸屏没有悬停。
 *
 * 640 是通行的小屏上限（竖屏手机 320–430，横屏手机 640–960）。
 */
export const PHONE_BREAKPOINT = 640;

/**
 * 窄窗口下悬停展开左右栏的延迟（毫秒）。
 *
 * 数字与理由在 `RailHoverPanel.tsx`。这里再导出一次是因为 `ThreeColumn`
 * 的调用方（测试）要从同一个地方拿 —— 两处各写一个数，迟早对不上。
 */
export { RAIL_HOVER_OPEN_MS, RAIL_HOVER_CLOSE_MS };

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
 *
 * 常量本身住在 `panelChrome.tsx`：悬停浮层要用同一个高度，所以两边
 * import 同一份（浮层和常驻必须是同一个样子，见那里的注释）。
 */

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
  /**
   * 窄窗口悬停展开的延迟（毫秒），可注入。
   *
   * 产品代码用默认值（`RailHoverPanel.RAIL_HOVER_OPEN_MS` /
   * `CLOSE_MS`）；测试把它压到 1ms，再用 fake timers 精确推进 ——
   * 否则测试要么真睡几百毫秒，要么改产品代码去迁就测试环境。
   *
   * 只影响**窄窗口下的悬停浮层**；宽窗口下根本不渲染浮层，传什么都不会
   * 让宽窗口的行为变一丝一毫。
   */
  hoverDelays?: { open: number; close: number };
}

export function ThreeColumn({
  left,
  leftRail,
  center,
  right,
  rightRail,
  onVisibilityChange,
  hoverDelays,
}: ThreeColumnProps) {
  const [collapsedLeft, setCollapsedLeft] = useState(false);
  const [collapsedRight, setCollapsedRight] = useState(false);

  // 窄屏降级：窗口宽度不够时，右栏先收，再收左栏。
  const narrow = useMediaQuery(`(max-width: ${RIGHT_RAIL_BREAKPOINT - 1}px)`);
  const veryNarrow = useMediaQuery(`(max-width: ${LEFT_RAIL_BREAKPOINT - 1}px)`);
  /** 手机布局：见 `PHONE_BREAKPOINT` 的注释。 */
  const phone = useMediaQuery(`(max-width: ${PHONE_BREAKPOINT - 1}px)`);
  /**
   * 手机上正在滑出哪一条栏。`null` = 都没有。
   *
   * 手机上没法用悬停展开（触摸屏没有悬停），所以改成**点开、点空白关**。
   * 同一时刻只开一条：两条都开等于把正文全盖住。
   */
  const [sheet, setSheet] = useState<"left" | "right" | null>(null);

  // 用户折叠 与 窄屏降级 分开算，但都要告诉外层「现在看得见吗」。
  const rightVisible = !(collapsedRight || narrow);
  const leftVisible = !(collapsedLeft || veryNarrow);

  // 可拖宽：`enabled` 跟「看得见吗」是同一件事 —— 折叠态（窄条）宽度固定
  // 没得拖，窄屏降级也不读用户拖出来的宽度（跟降级不给「展开」按钮同一条
  // 规矩）。宽度持久化在 localStorage（键名见上面的常量注释）。
  const leftResizable = useResizable({
    min: LEFT_MIN_WIDTH,
    max: LEFT_MAX_WIDTH,
    initial: LEFT_WIDTH,
    storageKey: LEFT_WIDTH_STORAGE_KEY,
    edge: "right",
    enabled: leftVisible,
  });
  const rightResizable = useResizable({
    min: RIGHT_MIN_WIDTH,
    max: RIGHT_MAX_WIDTH,
    initial: RIGHT_WIDTH,
    storageKey: RIGHT_WIDTH_STORAGE_KEY,
    edge: "left",
    enabled: rightVisible,
  });

  useEffect(() => {
    onVisibilityChange?.({ leftVisible, rightVisible });
  }, [leftVisible, rightVisible, onVisibilityChange]);

  /*
   * 抽屉登记进「返回键该关谁」的栈（`overlayStack`）。
   *
   * 安卓的返回键/侧滑默认直接 `finish()`，用户在抽屉里想退回去就被弹回桌面。
   * 登记之后返回键先问这一层：开着就收起来，收完才轮到下面那一层。
   * 只在抽屉真的开着时登记，否则栈里会留下一个「点了没反应」的出口。
   */
  useBackGuard(() => setSheet(null), sheet !== null);

  const openDelay = hoverDelays?.open ?? RAIL_HOVER_OPEN_MS;
  const closeDelay = hoverDelays?.close ?? RAIL_HOVER_CLOSE_MS;

  /*
   * 手机布局：两条侧栏都不常驻，中栏独占整屏，底部两个入口分别把它们
   * 从左右滑出来（见 `PHONE_BREAKPOINT`）。
   *
   * 为什么单独一段 return 而不是在下面那棵 flex 树里加条件：桌面那棵树
   * 的每个分支都带着拖动把手、折叠按钮、悬停浮层这些只在指针设备上成立
   * 的东西，硬塞进来会让每个分支都多一个 `phone` 判断，而桌面行为必须
   * 一帧不变。分成两棵互不相干的树，两边的规矩各自完整。
   *
   * 根上的 `pb-[var(--ime-bottom)]` 是软键盘的让位：键盘弹起时整列（含底部
   * 入口条与输入框）一起上移，输入框不会被压住。桌面树不需要 —— 那里是
   * 系统输入法浮层，不是盖在应用上。
   */
  if (phone) {
    const openSheet = sheet;
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden pb-[var(--ime-bottom)]">
        <main
          data-slot="center-panel"
          className="flex min-h-0 flex-1 flex-col overflow-hidden"
        >
          {center}
        </main>

        {/*
          底部入口条。`pb-[var(--safe-bottom)]` 把系统手势条的高度让出来 ——
          安卓的导航条压在界面上面，不让就会盖住这两个入口。

          变量而不是 `env()`：安卓 WebView 不认 `env(safe-area-inset-*)`，
          详见 `index.css` 里 `--safe-bottom` 的说明。写 `env()` 的时候
          这两个入口在真机上是被手势条压住一半的。
        */}
        <nav
          data-slot="phone-tab-bar"
          className="flex shrink-0 items-stretch border-t bg-muted/30 pb-[var(--safe-bottom)]"
        >
          {left ? (
            <button
              type="button"
              data-slot="phone-left-tab"
              aria-label="打开角色栏"
              aria-expanded={openSheet === "left"}
              onClick={() => setSheet(openSheet === "left" ? null : "left")}
              className="flex h-14 flex-1 items-center justify-center gap-1.5 text-sm text-muted-foreground aria-expanded:bg-background aria-expanded:text-foreground"
            >
              <Users className="size-5" />
              角色栏
            </button>
          ) : null}
          {right ? (
            <button
              type="button"
              data-slot="phone-right-tab"
              aria-label="打开待处理栏"
              aria-expanded={openSheet === "right"}
              onClick={() => setSheet(openSheet === "right" ? null : "right")}
              className="flex h-14 flex-1 items-center justify-center gap-1.5 border-l text-sm text-muted-foreground aria-expanded:bg-background aria-expanded:text-foreground"
            >
              <Inbox className="size-5" />
              待处理栏
            </button>
          ) : null}
        </nav>

        {openSheet === null ? null : (
          <div
            data-slot={`phone-${openSheet}-sheet`}
            role="dialog"
            aria-modal="true"
            aria-label={openSheet === "left" ? "角色栏" : "待处理栏"}
            className="fixed inset-0 z-40"
          >
            {/*
              遮罩：点空白处收起。它同时挡住后面的正文，避免手指想滑掉
              面板却滚动了故事。
            */}
            <div
              data-slot={`phone-${openSheet}-scrim`}
              className="absolute inset-0 bg-black/40"
              onClick={() => setSheet(null)}
            />
            <aside
              className={`absolute inset-y-0 flex w-[min(86vw,340px)] flex-col overflow-hidden border bg-background pt-[var(--safe-top)] shadow-xl ${
                openSheet === "left" ? "left-0" : "right-0"
              }`}
            >
              <div className="min-h-0 flex-1 overflow-hidden">
                {openSheet === "left" ? left : right}
              </div>
              {/*
                面板自己带一个「收起」。手机上没有悬停移出、也没有 Esc 键，
                只有遮罩可点是**一个看不见的出口** —— 用户找不到就会以为
                关不掉。这一条与 `PanelFooter` 的立场一致：出口必须看得见。
              */}
              <div className="flex h-12 shrink-0 items-center justify-end border-t px-3 pb-[var(--safe-bottom)]">
                <button
                  type="button"
                  data-slot={`phone-${openSheet}-close`}
                  onClick={() => setSheet(null)}
                  className="rounded-md px-3 py-1.5 text-xs text-muted-foreground"
                >
                  收起
                </button>
              </div>
            </aside>
          </div>
        )}
      </div>
    );
  }

  /**
   * 左栏收起态的那条窄条 —— 窄屏降级 与 用户手动收起 **共用**同一份。
   *
   * 拆成变量是因为下面要分三种情况渲染（常驻 / 降级+悬停 / 用户收起），
   * 窄条本身长什么样只该写一次。
   */
  const leftRailElement = (
    <aside
      data-slot="left-rail"
      className={railShellClass("left")}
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
      <PanelFooter side="left" slot="left-rail-footer">
        {/* 窄屏降级导致的收起不给展开按钮：按了也展不开。 */}
        <ExpandButton
          side="left"
          degraded={veryNarrow}
          slot="left-expand-button"
          onClick={() => setCollapsedLeft(false)}
        />
      </PanelFooter>
    </aside>
  );

  /**
   * 左栏浮层里放的东西：**同一个 `left`**（常驻时那个 `<LeftPanel>`）
   * + 同一个按钮区。不是第二套 DOM —— 见 `RailHoverPanel` 顶部
   * 「为什么内容不复制一份」。
   */
  const leftHoverContent = (
    <>
      {left}
      {/*
        浮层里的按钮区：常驻侧栏有的，浮层也要有 —— 否则用户在浮层里
        想收起左栏，找不到按钮（浮层开着的时候窄条被它盖住了）。

        用**同一个** `PanelFooter` + `CollapseButton` 组件，不是抄一份
        JSX；只有 `data-slot` 换成带 `-hover` 的后缀，测试才能区分
        「这是浮层里的按钮区，不是常驻那份」。
      */}
      <PanelFooter side="left" slot="left-hover-panel-footer">
        <CollapseButton
          side="left"
          slot="left-hover-collapse-button"
          onClick={() => setCollapsedLeft(true)}
        />
      </PanelFooter>
    </>
  );

  /** 右栏窄条：与左栏同一套做法。 */
  const rightRailElement = (
    <aside
      data-slot="right-rail"
      className={railShellClass("right")}
      style={{ width: RIGHT_RAIL_WIDTH }}
    >
      {/* 内容自己滚；展开按钮固定在底部，不被内容顶出窗口。 */}
      <div className="min-h-0 flex-1 overflow-y-auto py-2">
        <div className="flex flex-col items-center gap-2">{rightRail}</div>
      </div>
      <PanelFooter side="right" slot="right-rail-footer">
        <ExpandButton
          side="right"
          degraded={narrow}
          slot="right-expand-button"
          onClick={() => setCollapsedRight(false)}
        />
      </PanelFooter>
    </aside>
  );

  /** 右栏浮层内容：同一个 `right` + 同一个按钮区。 */
  const rightHoverContent = (
    <>
      {right}
      <PanelFooter side="right" slot="right-hover-panel-footer">
        <CollapseButton
          side="right"
          slot="right-hover-collapse-button"
          onClick={() => setCollapsedRight(true)}
        />
      </PanelFooter>
    </>
  );

  return (
    // 宽屏也读 `--ime-bottom`：Windows 平板的触摸键盘同样是盖在界面上的。
    <div className="flex min-h-0 flex-1 overflow-hidden pb-[var(--ime-bottom)]">
      {/* 左栏 */}
      {leftVisible ? (
        <aside
          data-slot="left-panel"
          ref={leftResizable.panelRef}
          className={panelShellClass("left")}
          style={{ width: leftResizable.width }}
        >
          <div className="min-h-0 flex-1 overflow-hidden">{left}</div>
          {/*
            按钮区：固定高度，**在滚动区外面**。
            `shrink-0` + 固定高度 = 无论上面的内容多高（或者窗口多矮），
            这一条都在，且不被裁。内容区 `min-h-0 flex-1` 自己让出空间。
          */}
          <PanelFooter side="left" slot="left-panel-footer">
            <CollapseButton side="left" slot="left-collapse-button" onClick={() => setCollapsedLeft(true)} />
          </PanelFooter>
          {/* 拖动把手：盖在面板右边缘上（`w-1` = 4px），在滚动区外面 */}
          <ResizeHandle
            panel="left"
            edge="right"
            label="调整左栏宽度"
            onPointerDown={leftResizable.handleProps.onPointerDown}
          />
        </aside>
      ) : veryNarrow ? (
        /*
          **窄屏降级**（`veryNarrow`）：左栏是头像列，并且整条窄条是悬停
          展开浮层的触发器（#57 追加）。

          浮层由 `HoverCardPortal` 挂到 `document.body`：它**不在**这个
          flex 容器里，所以不可能挤压中间的故事（裁决红线第 2 条）。
        */
        <RailHoverPanel
          side="left"
          trigger={leftRailElement}
          content={leftHoverContent}
          openDelay={openDelay}
          closeDelay={closeDelay}
          panelWidth={leftResizable.width}
        />
      ) : (
        /*
          **用户在宽窗口里手动收起**：就是一条窄条，没有悬停浮层。

          为什么这里刻意不给悬停：折叠是用户的**持久选择**（见本文件顶部
          「折叠与降级是两件事」）—— 他合上左栏是想让它一直合着。宽窗口下
          再给悬停浮层，等于每次鼠标划过窄条都把他的选择掀一次，而且这是
          宽窗口行为的变化（裁决要求宽窗口一帧不变）。
          想再看一眼，按「展开左栏」就是（`ExpandButton` 的入口）。
        */
        leftRailElement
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
          ref={rightResizable.panelRef}
          className={panelShellClass("right")}
          style={{ width: rightResizable.width }}
        >
          <div className="min-h-0 flex-1 overflow-hidden">{right}</div>
          {/* 与左栏同一套做法：固定高度、在滚动区外面，所以不会被裁。 */}
          <PanelFooter side="right" slot="right-panel-footer">
            <CollapseButton side="right" slot="right-collapse-button" onClick={() => setCollapsedRight(true)} />
          </PanelFooter>
          {/* 拖动把手：盖在面板左边缘上（`w-1` = 4px），在滚动区外面 */}
          <ResizeHandle
            panel="right"
            edge="left"
            label="调整右栏宽度"
            onPointerDown={rightResizable.handleProps.onPointerDown}
          />
        </aside>
      ) : narrow ? (
        // 与左栏同一套：窄屏降级 → 窄条即触发器，浮层里是同一个 `right`。
        <RailHoverPanel
          side="right"
          trigger={rightRailElement}
          content={rightHoverContent}
          openDelay={openDelay}
          closeDelay={closeDelay}
          panelWidth={rightResizable.width}
        />
      ) : (
        // 用户在宽窗口里手动收起右栏：同样只给窄条，不给悬停（理由见左栏）。
        rightRailElement
      )}
    </div>
  );
}
