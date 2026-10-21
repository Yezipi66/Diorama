import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";

/**
 * 三栏容器：折叠 + 窄屏降级。
 *
 * jsdom **没有** `matchMedia`（不是「有但返回 false」—— 是一读就炸）。
 * 所以这里自己装一个可编程的 `matchMedia`：按查询串返回匹配 / 不匹配，
 * 并且能触发 `change` 事件，模拟窗口被拉宽拉窄。
 */

import { ThreeColumn } from "./ThreeColumn";

type Listener = (event: MediaQueryListEvent) => void;

interface FakeMql {
  media: string;
  matches: boolean;
  listeners: Set<Listener>;
}

const mqls = new Map<string, FakeMql>();

/** 让某条查询匹配 / 不匹配，并通知所有订阅者。 */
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

/** 组件用的两条查询。 */
const RIGHT_RAIL_QUERY = "(max-width: 1279px)";
const LEFT_RAIL_QUERY = "(max-width: 1023px)";

describe("ThreeColumn", () => {
  beforeEach(() => {
    mqls.clear();
    installMatchMedia();
    setMatch(RIGHT_RAIL_QUERY, false);
    setMatch(LEFT_RAIL_QUERY, false);
    // 拖出来的宽度存在 localStorage 里 —— 不清掉，上一个用例拖的宽度会
    // 漏进下一个用例（它们断言的是默认宽度）。
    window.localStorage.clear();
  });

  afterEach(() => {
    // @ts-expect-error 卸掉我们装的 matchMedia，别留给别的测试。
    delete window.matchMedia;
  });

  const parts = () => ({
    left: <div data-testid="left-content">左</div>,
    right: <div data-testid="right-content">右</div>,
    center: <div data-testid="center-content">中</div>,
  });

  it("宽窗口：三条栏都在", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    expect(container.querySelector("[data-slot='left-panel']")).toBeTruthy();
    expect(container.querySelector("[data-slot='center-panel']")).toBeTruthy();
    expect(container.querySelector("[data-slot='right-panel']")).toBeTruthy();
  });

  it("收起右栏：右栏变成窄条", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起右栏"));

    expect(container.querySelector("[data-slot='right-panel']")).toBeNull();
    expect(container.querySelector("[data-slot='right-rail']")).toBeTruthy();
  });

  it("收起左栏：左栏变成头像列", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起左栏"));

    expect(container.querySelector("[data-slot='left-panel']")).toBeNull();
    expect(container.querySelector("[data-slot='left-rail']")).toBeTruthy();
  });

  it("收起的栏还能再展开", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起右栏"));
    fireEvent.click(screen.getByLabelText("展开右栏"));

    expect(container.querySelector("[data-slot='right-panel']")).toBeTruthy();
  });

  it("窄屏：右栏自动收成窄条（不是用户点的）", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    const { container } = render(<ThreeColumn {...parts()} />);

    expect(container.querySelector("[data-slot='right-panel']")).toBeNull();
    expect(container.querySelector("[data-slot='right-rail']")).toBeTruthy();
    expect(container.querySelector("[data-slot='left-panel']")).toBeTruthy();
  });

  it("很窄：左栏也收成头像列", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    setMatch(LEFT_RAIL_QUERY, true);
    const { container } = render(<ThreeColumn {...parts()} />);

    expect(container.querySelector("[data-slot='left-panel']")).toBeNull();
    expect(container.querySelector("[data-slot='left-rail']")).toBeTruthy();
    expect(container.querySelector("[data-slot='center-panel']")).toBeTruthy();
  });

  it("窄屏降级压过用户的选择：降级时不给「展开」按钮（按了也没用）", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    render(<ThreeColumn {...parts()} />);

    expect(screen.queryByLabelText("展开右栏")).toBeNull();
  });

  it("窗口拉宽后降级解除，栏自己回来", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    const { container } = render(<ThreeColumn {...parts()} />);
    expect(container.querySelector("[data-slot='right-panel']")).toBeNull();

    // 媒体查询变化是 React 之外的事件 —— 要包在 act 里，否则这次
    // setState 不会立刻反映到 DOM 上。
    act(() => {
      setMatch(RIGHT_RAIL_QUERY, false);
    });
    expect(container.querySelector("[data-slot='right-panel']")).toBeTruthy();
  });

  it("用户手动收起的栏，窗口拉宽拉窄都不弹回来（折叠是持久的）", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起右栏"));

    act(() => {
      setMatch(RIGHT_RAIL_QUERY, true);
      setMatch(RIGHT_RAIL_QUERY, false);
    });

    expect(container.querySelector("[data-slot='right-panel']")).toBeNull();
  });

  it("窄条里显示窄屏用的内容（图标 + 待处理数）", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    render(
      <ThreeColumn
        {...parts()}
        rightRail={<div data-testid="right-rail-content">2</div>}
      />,
    );
    expect(screen.getByTestId("right-rail-content")).toBeTruthy();
  });

  it("展开的侧栏有固定宽度（不给宽度就按内容算，右栏会窄成一条）", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const left = container.querySelector("[data-slot='left-panel']") as HTMLElement;
    const right = container.querySelector("[data-slot='right-panel']") as HTMLElement;
    // 默认宽度来自设计（左栏 300 / 右栏 288），不是内容；两者都落在各自
    // 的可拖范围内（左 280–360、右 240–420），否则一上手拖就会跳。
    expect(left.style.width).toBe("300px");
    expect(right.style.width).toBe("288px");
  });

  it("告诉外层现在哪几条栏看得见", () => {
    const onVisibilityChange = vi.fn();
    render(<ThreeColumn {...parts()} onVisibilityChange={onVisibilityChange} />);
    expect(onVisibilityChange).toHaveBeenCalledWith({
      leftVisible: true,
      rightVisible: true,
    });
  });

  /**
   * ⭐ 侧栏底部那条按钮区（折叠 / 展开按钮）必须**完整可见**。
   *
   * 它是侧栏唯一的「把栏改回来」出口 —— 被裁掉就再也展不回来了，
   * 而界面上看不出发生了什么。
   *
   * 之前的写法：展开态里按钮区靠内容撑着（`py-1` + 图标 = 33px），
   * 收起态（窄条）里按钮跟在滚动内容**后面**，而窄条是
   * `overflow-y-auto` —— 头像一多，展开按钮就被顶出窗口。
   *
   * 现在：按钮区是固定高度、且**在滚动区外面**。
   */
  it("展开态的两条侧栏都有底部按钮区", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    expect(container.querySelector("[data-slot='left-panel-footer']")).toBeTruthy();
    expect(container.querySelector("[data-slot='right-panel-footer']")).toBeTruthy();
  });

  it("收起态的两条窄条都有底部按钮区", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起左栏"));
    fireEvent.click(screen.getByLabelText("收起右栏"));

    expect(container.querySelector("[data-slot='left-rail-footer']")).toBeTruthy();
    expect(container.querySelector("[data-slot='right-rail-footer']")).toBeTruthy();
  });

  /**
   * 按钮区有**自己的高度** —— 不是靠内容撑出来的。
   *
   * `h-9` = 36px，与标题栏同高：窗口上下两条横条一样高，界面才是
   * 「有边框的窗」而不是散架子。这条断言写的是 class，因为 jsdom 不做
   * 布局（`getBoundingClientRect` 全是 0，量不到高度）。
   */
  it("底部按钮区有固定的高度（h-9，与标题栏同高）", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const footer = container.querySelector(
      "[data-slot='left-panel-footer']",
    ) as HTMLElement;
    expect(footer.className).toContain("h-9");
    expect(footer.className).toContain("shrink-0");
  });

  /**
   * 窄条里内容多的时候，展开按钮**不能**被顶出窗口。
   *
   * 之前的窄条是「内容 + 按钮」在同一个 `overflow-y-auto` 的流里，
   * 按钮在流的末尾 —— 头像一多它就掉到窗口下面去了（实测 40 个头像时
   * 按钮在 y=1188，而窗口底边才 960）。现在按钮在独立的固定区里。
   */
  it("窄条里内容再多，展开按钮也在按钮区里（不在滚动内容里）", () => {
    const { container } = render(
      <ThreeColumn
        {...parts()}
        leftRail={
          <div>
            {Array.from({ length: 40 }, (_, i) => (
              <div key={i} data-testid={`avatar-${i}`} />
            ))}
          </div>
        }
      />,
    );
    fireEvent.click(screen.getByLabelText("收起左栏"));

    const rail = container.querySelector("[data-slot='left-rail']") as HTMLElement;
    const footer = container.querySelector(
      "[data-slot='left-rail-footer']",
    ) as HTMLElement;
    const expandBtn = screen.getByLabelText("展开左栏");

    // 按钮在 footer 里，而 footer 不在滚动区里。
    expect(footer.contains(expandBtn)).toBe(true);
    // 滚动区是 footer 的兄弟，不是它的祖先。
    const scroller = footer.previousElementSibling as HTMLElement;
    expect(scroller.contains(expandBtn)).toBe(false);
    expect(scroller.className).toContain("overflow-y-auto");
    expect(rail.contains(footer)).toBe(true);
  });

  /** 窄屏降级导致的收起不给展开按钮（按了也展不开）—— 这条规则不变。 */
  it("很窄时窄条里没有展开按钮（降级压过一切）", () => {
    setMatch(RIGHT_RAIL_QUERY, true);
    setMatch(LEFT_RAIL_QUERY, true);
    render(<ThreeColumn {...parts()} />);

    expect(screen.queryByLabelText("展开左栏")).toBeNull();
    expect(screen.queryByLabelText("展开右栏")).toBeNull();
  });
});
