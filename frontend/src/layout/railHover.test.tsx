import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";

/**
 * 窄窗口下悬停展开左右栏（#57 追加部分）。
 *
 * # 这个文件测的是什么
 *
 * 窗口窄到断点以下时，侧栏收成窄条（右栏先收、再窄收左栏）。所有者要的是：
 * 鼠标悬停在窄条上，完整的栏**浮出来**，浮在故事上方，移开就收回。
 *
 * # 测试怎么「变窄窗口」
 *
 * jsdom 没有 `matchMedia`（见 `ThreeColumn.test.tsx` 的说明），所以这里装一个
 * **可编程**的：按查询串返回匹配 / 不匹配，并且能触发 `change` 事件 ——
 * 也就是能真的把窗口「拉窄」。
 *
 * # 延迟怎么测（不许真等）
 *
 * 悬停延迟是产品行为（防止鼠标划过就弹），测试必须**推进**它而不是**睡**它：
 * - `vi.useFakeTimers()` —— `setTimeout` 由 vitest 接管
 * - `hoverDelays={{ open: 1, close: 1 }}` 通过 prop 注入 1ms ——
 *   所以这里没有 `await new Promise(r => setTimeout(r, 300))` 这种东西
 * - `act(() => vi.advanceTimersByTime(n))` 精确推进 n 毫秒
 *
 * 注入的 1ms 与产品的 200/260 是**两个不同的数**，这正好让测试能断言
 * 「延迟期间不弹、过了延迟才弹」—— 用产品的 200ms 也能这么断言，但那样
 * 每个用例都要多推 200ms，且把测试跟产品数字绑死了（调手感就得改测试）。
 */

import { ThreeColumn } from "./ThreeColumn";

type Listener = (event: MediaQueryListEvent) => void;

interface FakeMql {
  media: string;
  matches: boolean;
  listeners: Set<Listener>;
}

const mqls = new Map<string, FakeMql>();

/** 让某条查询匹配 / 不匹配，并通知所有订阅者（= 窗口被拉宽 / 拉窄）。 */
function setMatch(media: string, matches: boolean) {
  const mql = mqls.get(media) ?? {
    media,
    matches: false,
    listeners: new Set<Listener>(),
  };
  mql.matches = matches;
  mqls.set(media, mql);
  for (const listener of mql.listeners) {
    listener({ matches } as MediaQueryListEvent);
  }
}

function installMatchMedia() {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => {
      const mql = mqls.get(query) ?? {
        media: query,
        matches: false,
        listeners: new Set<Listener>(),
      };
      mqls.set(query, mql);
      return {
        media: query,
        get matches() {
          return mql.matches;
        },
        addEventListener: (_: string, cb: Listener) => mql.listeners.add(cb),
        removeEventListener: (_: string, cb: Listener) => mql.listeners.delete(cb),
        addListener: (cb: Listener) => mql.listeners.add(cb),
        removeListener: (cb: Listener) => mql.listeners.delete(cb),
        onchange: null,
        dispatchEvent: () => false,
      } as unknown as MediaQueryList;
    },
  });
}

/** 组件用的两条查询（与 `ThreeColumn.test.tsx` 同一组）。 */
const RIGHT_RAIL_QUERY = "(max-width: 1279px)";
const LEFT_RAIL_QUERY = "(max-width: 1199px)";

/**
 * 悬停一条窄条，推进注入的延迟。
 *
 * # 为什么发 pointer 事件而不是任务书说的 mouseEnter
 *
 * radix 的 HoverCard 触发器听的是 `onPointerEnter` / `onPointerLeave`
 * （`Primitive.a` 把它们当委托事件处理），**不是** `onMouseEnter`。
 * 实测（本目录下 `__probe57.test.tsx` 已删）：单独发 `fireEvent.mouseEnter`
 * → 浮层 closed；单独发 `fireEvent.pointerOver` 或 `fireEvent.pointerEnter`
 * → OPENED。
 *
 * 所以这里发 `pointerEnter` + `pointerOver`（两者都发，与真实浏览器
 * 「指针进入一个元素」最接近）。任务书测试要求 1 写的
 * `fireEvent.mouseEnter` 在这个原语上打不开浮层 —— 这是原语的选择，
 * 不是测试写错。
 */
function hover(el: HTMLElement, ms: number) {
  fireEvent.pointerEnter(el);
  fireEvent.pointerOver(el);
  act(() => void vi.advanceTimersByTime(ms));
}

/** 鼠标移开一条窄条，推进注入的 close 延迟。 */
function unhover(el: HTMLElement, ms: number) {
  fireEvent.pointerLeave(el);
  fireEvent.pointerOut(el);
  act(() => void vi.advanceTimersByTime(ms));
}

/**
 * 左右两栏共用的内容。
 *
 * 左栏给的是**角色项**（`data-testid="cast-item"`），右栏给的是审批卡片
 * （`data-testid="approval-card"`）—— 断言浮层内容时找的是这些，不是
 * 「有个 div 出来了」。
 */
const parts = () => ({
  left: (
    <div data-slot="left-panel-content" data-testid="left-content">
      <ul>
        <li data-testid="cast-item">剑修</li>
        <li data-testid="cast-item">药师</li>
      </ul>
    </div>
  ),
  leftRail: <div data-testid="left-rail-content">头像列</div>,
  right: (
    <div data-slot="right-panel-content" data-testid="right-content">
      <div data-testid="approval-card">地图改动待批准</div>
    </div>
  ),
  rightRail: <div data-testid="right-rail-content">3</div>,
  center: <div data-testid="center-content">故事</div>,
});

/** 延迟注入成 1ms：测试推进的是产品延迟，不是真的在睡。 */
const FAST = { open: 1, close: 1 };

describe("窄窗口悬停展开左右栏（#57 追加）", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mqls.clear();
    installMatchMedia();
    // 默认宽窗口：只有个别用例把它拉窄。
    setMatch(RIGHT_RAIL_QUERY, false);
    setMatch(LEFT_RAIL_QUERY, false);
    window.localStorage.clear();
  });

  afterEach(() => {
    vi.useRealTimers();
    // @ts-expect-error 卸掉我们装的 matchMedia，别留给别的测试。
    delete window.matchMedia;
    window.localStorage.clear();
  });

  /** 把窗口拉到「很窄」：右栏收成窄条，左栏也收成头像列。 */
  function goVeryNarrow() {
    setMatch(RIGHT_RAIL_QUERY, true);
    setMatch(LEFT_RAIL_QUERY, true);
  }

  /** 浮层 DOM（portal 挂在 body 上，不在 container 里）。 */
  const hoverPanel = (side: "left" | "right") =>
    document.querySelector(`[data-slot='${side}-hover-panel']`);

  // ---------------------------------------------------------------- 验收 4

  /**
   * 验收 4 的前半：悬停左栏 → 完整左栏浮出。
   *
   * 同时钉住三件事：
   * 1. 窄窗口下左栏**确实**是头像列（不是常驻面板）；
   * 2. 悬停之后浮层 DOM 出现；
   * 3. 浮层里出现的是**常驻时那个内容**（角色项），不是别的什么。
   */
  it("很窄：悬停左栏头像列 → 完整左栏浮出来", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);

    // 窄窗口：左栏是头像列，常驻面板不在。
    expect(document.querySelector("[data-slot='left-panel']")).toBeNull();
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    expect(rail).toBeTruthy();

    // 悬停前没有浮层。
    expect(hoverPanel("left")).toBeNull();

    hover(rail, 1);

    const panel = hoverPanel("left") as HTMLElement;
    expect(panel).toBeTruthy();
    // 常驻时渲染的关键元素（角色项）在浮层里 —— 内容与常驻一致。
    expect(panel.querySelectorAll("[data-testid='cast-item']").length).toBe(2);
    // 同一个 `left` 组件（`data-slot` 由 `LeftPanel` 根元素给）。
    expect(panel.querySelector("[data-slot='left-panel-content']")).toBeTruthy();
  });

  /**
   * 验收 4 的前半（右栏）：悬停右栏窄条 → 完整右栏浮出来。
   *
   * issue 验收 4 明说「右栏同样」—— 所以右栏有自己的一条，不是把左栏的
   * 用例参数化跑两遍就完事（那会漏掉「右栏从右边出来」这类只属于右栏的事）。
   */
  it("很窄：悬停右栏窄条 → 完整右栏浮出来", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);

    expect(document.querySelector("[data-slot='right-panel']")).toBeNull();
    const rail = document.querySelector("[data-slot='right-rail']") as HTMLElement;
    expect(rail).toBeTruthy();

    hover(rail, 1);

    const panel = hoverPanel("right") as HTMLElement;
    expect(panel).toBeTruthy();
    // 常驻时渲染的关键元素（审批卡片）在浮层里。
    expect(panel.querySelector("[data-testid='approval-card']")).toBeTruthy();
    expect(panel.querySelector("[data-slot='right-panel-content']")).toBeTruthy();
  });

  /**
   * 验收 4 的后半：鼠标移开就收回。
   */
  it("很窄：鼠标移开 → 浮层收回", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    hover(rail, 1);
    expect(hoverPanel("left")).toBeTruthy();

    unhover(rail, 1);
    expect(hoverPanel("left")).toBeNull();
  });

  /**
   * 验收 4 的后半（右栏）：右栏同样会收回。
   */
  it("很窄：鼠标移开 → 右栏浮层收回", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='right-rail']") as HTMLElement;

    hover(rail, 1);
    expect(hoverPanel("right")).toBeTruthy();

    unhover(rail, 1);
    expect(hoverPanel("right")).toBeNull();
  });

  /**
   * 验收 4 的「能点角色」：浮层不是一层只能看的画片 —— 里面点得动。
   */
  it("很窄：浮层里的角色能点", () => {
    goVeryNarrow();
    const onCastClick = vi.fn();
    render(
      <ThreeColumn
        {...parts()}
        hoverDelays={FAST}
        left={
          <div data-slot="left-panel-content">
            <button type="button" data-testid="cast-button" onClick={onCastClick}>
              剑修
            </button>
          </div>
        }
      />,
    );
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const button = hoverPanel("left")?.querySelector(
      "[data-testid='cast-button']",
    ) as HTMLElement;
    expect(button).toBeTruthy();
    fireEvent.click(button);
    expect(onCastClick).toHaveBeenCalledTimes(1);
  });

  // ---------------------------------------------------------------- 验收 5

  /**
   * 验收 5：宽窗口下**没有**浮层。
   *
   * 这条是防回归的第一道闸：宽窗口下常驻、可拖宽、可手动收起/展开，一帧
   * 都不该变。同样在宽窗口的常驻栏上悬停，断言浮层 DOM **不存在**。
   */
  it("宽窗口：悬停常驻侧栏也不出浮层（宽窗口行为不变）", () => {
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const leftPanel = document.querySelector("[data-slot='left-panel']") as HTMLElement;
    const rightPanel = document.querySelector("[data-slot='right-panel']") as HTMLElement;
    expect(leftPanel).toBeTruthy();
    expect(rightPanel).toBeTruthy();

    hover(leftPanel, 1);
    hover(rightPanel, 1);

    expect(hoverPanel("left")).toBeNull();
    expect(hoverPanel("right")).toBeNull();
    // 也没有任何 HoverCard 的残留 DOM（portal 空着）。
    expect(document.querySelector("[data-slot='hover-card-content']")).toBeNull();
  });

  /**
   * 验收 5 的另一半：宽窗口下用户**手动收起**侧栏后，也没有浮层。
   *
   * 手动收起与窄屏降级是两件事（见 `ThreeColumn` 顶部注释）：手动收起是
   * 用户的持久选择，收窄窗口不会把它弹回来。浮层只服务「窗口太窄没地方放」
   * 这一种情形 —— 用户在宽窗口里主动收起，说明他现在不想看见它，
   * 悬停再弹出来就是跟用户作对。
   */
  it("宽窗口：用户手动收起的栏，悬停也不出浮层", () => {
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    fireEvent.click(screen.getByLabelText("收起左栏"));
    fireEvent.click(screen.getByLabelText("收起右栏"));

    const leftRail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    const rightRail = document.querySelector("[data-slot='right-rail']") as HTMLElement;
    expect(leftRail).toBeTruthy();

    hover(leftRail, 1);
    hover(rightRail, 1);

    expect(hoverPanel("left")).toBeNull();
    expect(hoverPanel("right")).toBeNull();
  });

  // ------------------------------------------------------- 实现要求 3：延迟

  /**
   * 实现要求 3：进入要延迟（鼠标划过不弹）。
   *
   * 悬停上去但**不推进时间**，浮层不出现；推进 1ms（注入的 openDelay）才出现。
   * 这就是 issue 里「防止鼠标划过就弹」那条的测试形态。
   */
  it("进入有延迟：悬停上去但没过延迟 → 不弹", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    fireEvent.pointerEnter(rail);
    fireEvent.pointerOver(rail);
    // 0ms：定时器还没到。
    act(() => void vi.advanceTimersByTime(0));
    expect(hoverPanel("left")).toBeNull();

    act(() => void vi.advanceTimersByTime(1));
    expect(hoverPanel("left")).toBeTruthy();
  });

  /**
   * 实现要求 3：鼠标**划过**（进入后立刻离开）不弹。
   *
   * 这是「划过」的真正形态：从左往右扫过窄条去点故事，不该在路上弹一次。
   * radix 的 `onOpen` 第一件事是 `clearTimeout(closeTimerRef)`，而离开时
   * `onClose` 也会 clear 掉打开定时器 —— 所以划过 = 两个定时器互相清掉。
   */
  it("鼠标划过窄条（进了一下就走）不弹浮层", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    fireEvent.pointerEnter(rail);
    fireEvent.pointerOver(rail);
    fireEvent.pointerLeave(rail);
    fireEvent.pointerOut(rail);
    act(() => void vi.advanceTimersByTime(50));

    expect(hoverPanel("left")).toBeNull();
  });

  // ------------------------------------- 实现要求 3（右栏）+ issue 原话的那条

  /**
   * ⭐ issue 原话：「移到面板里时闪掉」—— 这条就是它。
   *
   * 场景：鼠标离开窄条、在飞往浮层的路上（两个定时器之间那段缝），
   * 然后落进浮层。浮层必须还在。
   *
   * radix 的做法：`HoverCardContent` 上挂了 `onPointerEnter` →
   * `context.onOpen`，而 `onOpen` 第一行是 `clearTimeout(closeTimerRef)`。
   * 所以「落到面板里」这个动作本身就把离开定时器取消了。
   *
   * 这里刻意**不推进 closeDelay** 就落到面板上 —— 推进了就说明是「closeDelay
   * 自己走完了也没收」，测的不是同一件事。
   */
  it("移到浮层上不会闪掉（进入浮层时清掉了离开定时器）", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    hover(rail, 1);
    const panel = hoverPanel("left") as HTMLElement;
    expect(panel).toBeTruthy();

    // 离开窄条（**不推进时间** —— 还在 closeDelay 里）。
    fireEvent.pointerLeave(rail);
    fireEvent.pointerOut(rail);
    expect(hoverPanel("left")).toBeTruthy();

    // 落到浮层上：清掉离开定时器。
    fireEvent.pointerEnter(panel);
    fireEvent.pointerOver(panel);

    // 哪怕过了很多个 closeDelay 也不该收。
    act(() => void vi.advanceTimersByTime(1000));
    expect(hoverPanel("left")).toBeTruthy();
  });

  /**
   * 上一条的右栏版本：issue 验收 4 说了「右栏同样」，这条规则也是右栏同样。
   */
  it("右栏：移到浮层上不会闪掉", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='right-rail']") as HTMLElement;

    hover(rail, 1);
    const panel = hoverPanel("right") as HTMLElement;
    expect(panel).toBeTruthy();

    fireEvent.pointerLeave(rail);
    fireEvent.pointerOut(rail);
    fireEvent.pointerEnter(panel);
    fireEvent.pointerOver(panel);

    act(() => void vi.advanceTimersByTime(1000));
    expect(hoverPanel("right")).toBeTruthy();
  });

  /**
   * 上面那条的**反面**：从浮层里移开（没回窄条）就该收。
   *
   * 没有这条，「不会闪掉」可以靠「永不收起」蒙混过去 —— 那条才是错的。
   */
  it("从浮层里移开 → 收回（不是永不收起）", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    hover(rail, 1);
    const panel = hoverPanel("left") as HTMLElement;

    fireEvent.pointerLeave(panel);
    fireEvent.pointerOut(panel);
    act(() => void vi.advanceTimersByTime(1));

    expect(hoverPanel("left")).toBeNull();
  });

  // ------------------------------------------------ 实现要求 4：内容同一套

  /**
   * 实现要求 4：浮层内容 = 常驻内容，**不是两套代码**。
   *
   * 断言的是同一棵 DOM 结构（`data-slot` 是 `LeftPanel` 根元素给的，两边
   * 都是同一个组件渲染的）：窄窗口浮层里那份，与宽窗口常驻那份，slot 相同、
   * 里面同样的角色项。
   *
   * 更硬的证据在代码结构里：`ThreeColumn` 把同一个 `left` prop 同时递给
   * 常驻 `<aside>` 和浮层 `content`（见那里的注释），没有第二份 JSX。
   */
  it("浮层内容与常驻内容同一套（同一个组件的 slot、同样的关键元素）", () => {
    // 宽窗口：常驻那份。
    const wide = render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const residentLeft = wide.container.querySelector(
      "[data-slot='left-panel-content']",
    ) as HTMLElement;
    expect(residentLeft).toBeTruthy();
    expect(residentLeft.querySelectorAll("[data-testid='cast-item']").length).toBe(2);
    wide.unmount();

    // 窄窗口：浮层那份。
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const hoveredLeft = hoverPanel("left")?.querySelector(
      "[data-slot='left-panel-content']",
    ) as HTMLElement;
    expect(hoveredLeft).toBeTruthy();
    expect(hoveredLeft.querySelectorAll("[data-testid='cast-item']").length).toBe(2);
  });

  /**
   * 实现要求 4（右栏）：右栏同理 —— 浮层里是同一个 `RightPanel`。
   */
  it("右栏：浮层内容与常驻内容同一套", () => {
    const wide = render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const resident = wide.container.querySelector(
      "[data-slot='right-panel-content']",
    ) as HTMLElement;
    expect(resident.querySelector("[data-testid='approval-card']")).toBeTruthy();
    wide.unmount();

    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='right-rail']") as HTMLElement;
    hover(rail, 1);

    const hovered = hoverPanel("right")?.querySelector(
      "[data-slot='right-panel-content']",
    ) as HTMLElement;
    expect(hovered.querySelector("[data-testid='approval-card']")).toBeTruthy();
  });

  /**
   * 实现要求 5（能滚）：浮层里的内容容器是**能滚的**容器。
   *
   * jsdom 不做布局（量不到真实滚动），所以这里断言的是**让滚动成为可能的
   * 那个结构**：
   * - 浮层给内容的那层 wrapper 是 `min-h-0 flex-1` —— 不写 `min-h-0` 的话
   *   flex 子项默认 `min-height: auto`，容器会被内容顶高，高度上限就失效了；
   * - wrapper 自己 `overflow-hidden` 裁住溢出，**滚交给内容自己滚**
   *   （`LeftPanel` / `RightPanel` 的根元素上就是 `overflow-y-auto`）。
   *
   * 这与常驻侧栏完全同构（常驻那边也是 wrapper `min-h-0 flex-1` +
   * 面板根 `overflow-y-auto`），所以这里用的是**同一棵结构**：
   * 断言 wrapper 自身不滚、给内容让位。
   */
  it("浮层里的内容容器能滚（wrapper min-h-0 flex-1，滚交给内容自己）", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const content = hoverPanel("left")?.querySelector(
      "[data-slot='left-panel-content']",
    ) as HTMLElement;

    const wrapper = content.parentElement as HTMLElement;
    expect(wrapper.className).toContain("min-h-0");
    expect(wrapper.className).toContain("flex-1");
    expect(wrapper.className).toContain("overflow-hidden");
    expect(wrapper.className).toContain("overscroll-contain");
  });

  /**
   * 同一条的**真内容**版本：传真正的 `LeftPanel` 进来，断言它根元素上
   * 那个 `overflow-y-auto` 还在 —— 浮层不会把它剥掉（内容与常驻同一套，
   * 见上面那条「浮层内容与常驻内容同一套」）。
   */
  it("浮层里的真左栏（LeftPanel）带着自己的 overflow-y-auto", async () => {
    goVeryNarrow();
    const { LeftPanel } = await import("./LeftPanel");
    render(
      <ThreeColumn
        {...parts()}
        hoverDelays={FAST}
        left={
          <LeftPanel
            sceneTree={<div data-testid="scene-tree">场景树</div>}
            present={<div data-testid="present">在场</div>}
            cast={[
              { id: "a", name: "剑修" },
              { id: "b", name: "药师" },
            ]}
            castLoaded
          />
        }
      />,
    );
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const panel = hoverPanel("left") as HTMLElement;
    // 真左栏的三个段都在浮层里（不是空壳）。
    expect(panel.querySelector("[data-testid='scene-tree']")).toBeTruthy();
    expect(panel.querySelector("[data-testid='present']")).toBeTruthy();
    // 名册里的两个角色（`cast` 传的剑修 / 药师）在浮层里。
    expect(panel.textContent).toContain("剑修");
    expect(panel.textContent).toContain("药师");
    // 滚的属性还在。
    expect(
      (
        panel.querySelector("[data-slot='left-panel-content']") as HTMLElement
      ).className,
    ).toContain("overflow-y-auto");
  });

  // --------------------------------------------- 实现要求 1：宽窗口一帧不变

  /**
   * 实现要求 1：宽窗口下窄条上**没有**悬停触发器（`data-state` 那个属性）。
   *
   * 宽窗口常驻面板不该带 HoverCard 触发器的一切痕迹。
   */
  it("宽窗口：常驻侧栏不带悬停触发器痕迹", () => {
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const leftPanel = document.querySelector("[data-slot='left-panel']") as HTMLElement;
    // radix 的 HoverCardTrigger 会写 data-state；常驻面板不该有。
    expect(leftPanel.getAttribute("data-state")).toBeNull();
  });

  /**
   * 实现要求 1：宽窗口下拖宽照旧（可拖宽没被悬停逻辑碰坏）。
   *
   * 这条与 `threeColumnResizable.test.tsx` 的用例重叠，但那个文件装的是
   * 「永远不窄」的假 matchMedia；这里同文件里刚把窗口拉窄过，确认**拉窄再
   * 拉宽**之后拖宽还是照旧 —— 悬停逻辑不该在状态里留脏。
   */
  it("拉窄再拉宽：拖宽照旧（悬停逻辑不留脏状态）", () => {
    goVeryNarrow();
    const { container } = render(<ThreeColumn {...parts()} hoverDelays={FAST} />);

    // 拉宽：降级解除，两栏常驻。
    act(() => {
      setMatch(RIGHT_RAIL_QUERY, false);
      setMatch(LEFT_RAIL_QUERY, false);
    });

    const handle = container.querySelector(
      "[data-slot='left-resize-handle']",
    ) as HTMLElement;
    const panel = container.querySelector("[data-slot='left-panel']") as HTMLElement;
    expect(handle).toBeTruthy();

    fireEvent.pointerDown(handle, { clientX: 100, pointerId: 1 });
    act(() => {
      fireEvent.pointerMove(window, { clientX: 320, pointerId: 1 });
    });
    fireEvent.pointerUp(window, { pointerId: 1 });
    expect(panel.style.width).toBe("320px");
  });

  /**
   * 实现要求 1 + 断点不许动：断点还是 #50 定的那两个数。
   *
   * `breakpoints.test.ts` 已经把它们跟 `tauri.conf.json` 绑在一起；这里再钉
   * 一次字面量，因为追加部分的实现就在这两个分支里 —— 谁为了「让悬停好
   * 触发」把断点改了，这里会红。
   */
  it("断点没被动过（左 1200 / 右 1280）", async () => {
    const { LEFT_RAIL_BREAKPOINT, RIGHT_RAIL_BREAKPOINT } = await import("./ThreeColumn");
    expect(LEFT_RAIL_BREAKPOINT).toBe(1200);
    expect(RIGHT_RAIL_BREAKPOINT).toBe(1280);
  });

  // ---------------------------------------------------- 实现要求 2：不挤压

  /**
   * 实现要求 2：浮层**不挤压**中间的故事区。
   *
   * jsdom 量不到真实布局，所以这里断言的是结构上的保证：浮层由
   * `HoverCardPortal` 挂到 `document.body`，**不是** flex 容器的子元素。
   * 不是 flex 子元素 = 不可能占 flex 的位置 = 不可能把中栏挤窄。
   */
  it("浮层挂在 body 上，不是 flex 容器的子元素（不挤压故事）", () => {
    goVeryNarrow();
    const { container } = render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const panel = hoverPanel("left") as HTMLElement;
    expect(panel).toBeTruthy();

    const flexRoot = container.querySelector("div.flex") as HTMLElement;
    // 浮层不在 flex 容器里（portal 到 body 了）。
    expect(flexRoot.contains(panel)).toBe(false);
    expect(document.body.contains(panel)).toBe(true);

    // 触发器（窄条）仍然在 flex 容器里，宽度没变 —— 中栏的位置没被挪。
    expect(flexRoot.contains(rail)).toBe(true);
    expect(rail.style.width).toBe("56px");
  });

  /**
   * 窄条的宽度在悬停前后不变（浮层没有把窄条顶宽）。
   */
  it("悬停不改变窄条自身的宽度", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    expect(rail.style.width).toBe("56px");
    hover(rail, 1);
    expect(rail.style.width).toBe("56px");
  });

  // ------------------------------------------------------ 浮层里也有关按钮

  /**
   * 浮层开着的时候窄条被它盖住，所以浮层里要有同一个「收起左栏」按钮 ——
   * 否则用户在浮层里找不到收起入口。
   *
   * 用的是**同一个** `CollapseButton` 组件（`panelChrome.tsx`），不是抄一份。
   */
  it("浮层里有同一个「收起左栏」按钮（不是一个新造的）", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);

    const footer = hoverPanel("left")?.querySelector(
      "[data-slot='left-hover-panel-footer']",
    ) as HTMLElement;
    expect(footer).toBeTruthy();
    // 固定高度（h-9）与常驻那份一样 —— 同一个 PanelFooter 组件。
    expect(footer.className).toContain("h-9");

    const collapse = footer.querySelector("[aria-label='收起左栏']") as HTMLElement;
    expect(collapse).toBeTruthy();

    // 点了真的把栏收起来（与常驻那个按钮做同一件事）。
    fireEvent.click(collapse);
    expect(document.querySelector("[data-slot='left-rail']")).toBeTruthy();
    expect(document.querySelector("[data-slot='left-panel']")).toBeNull();
  });

  /**
   * 右栏同样：浮层里有「收起右栏」。
   */
  it("浮层里有同一个「收起右栏」按钮", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='right-rail']") as HTMLElement;
    hover(rail, 1);

    const collapse = hoverPanel("right")?.querySelector(
      "[aria-label='收起右栏']",
    ) as HTMLElement;
    expect(collapse).toBeTruthy();
    fireEvent.click(collapse);
    expect(document.querySelector("[data-slot='right-rail']")).toBeTruthy();
    expect(document.querySelector("[data-slot='right-panel']")).toBeNull();
  });

  /**
   * 窄屏降级导致的收起**仍然不给**「展开」按钮（规则不因追加部分而改）。
   *
   * 窄条自己不给（按了也展不开），浮层里也不给 —— 裁决要的是「悬停看一眼」，
   * 不是「窄窗口下能把栏钉住」。
   */
  it("降级收起的栏，窄条和浮层里都没有「展开」按钮", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;

    // 窄条里没有。
    expect(rail.querySelector("[aria-label='展开左栏']")).toBeNull();

    hover(rail, 1);
    // 浮层里也没有。
    expect(
      hoverPanel("left")?.querySelector("[aria-label='展开左栏']"),
    ).toBeNull();
  });

  /**
   * 窄窗口下右栏先收、左栏后收：**只窄到 1200–1279 这一段**时左栏还是常驻的，
   * 只有右栏能悬停展开。这条钉住「两级降级」在悬停版里没有串味。
   */
  it("只窄过右栏断点（1200–1279）：左栏常驻，只有右栏能悬停展开", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    const { container } = render(<ThreeColumn {...parts()} hoverDelays={FAST} />);

    // 左栏还是常驻面板。
    expect(container.querySelector("[data-slot='left-panel']")).toBeTruthy();
    // 左栏没有浮层触发器（宽窗口那条规则在左栏上仍成立）。
    expect(hoverPanel("left")).toBeNull();

    const rightRail = container.querySelector("[data-slot='right-rail']") as HTMLElement;
    hover(rightRail, 1);
    expect(hoverPanel("right")).toBeTruthy();
    expect(hoverPanel("left")).toBeNull();
  });

  /**
   * 窗口从窄拉宽：浮层消失，两栏常驻（验收 5 的另一种形态）。
   */
  it("窗口拉宽后浮层收回，两栏常驻", () => {
    goVeryNarrow();
    render(<ThreeColumn {...parts()} hoverDelays={FAST} />);
    const rail = document.querySelector("[data-slot='left-rail']") as HTMLElement;
    hover(rail, 1);
    expect(hoverPanel("left")).toBeTruthy();

    act(() => {
      setMatch(RIGHT_RAIL_QUERY, false);
      setMatch(LEFT_RAIL_QUERY, false);
    });

    expect(hoverPanel("left")).toBeNull();
    expect(document.querySelector("[data-slot='left-panel']")).toBeTruthy();
    expect(document.querySelector("[data-slot='right-panel']")).toBeTruthy();
  });
});
