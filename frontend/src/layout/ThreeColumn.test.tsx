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
import { closeTopOverlay, resetOverlaysForTest } from "./overlayStack";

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

/** 组件用的三条查询。 */
const RIGHT_RAIL_QUERY = "(max-width: 1279px)";
const LEFT_RAIL_QUERY = "(max-width: 1199px)";
const PHONE_QUERY = "(max-width: 639px)";

describe("ThreeColumn", () => {
  beforeEach(() => {
    mqls.clear();
    installMatchMedia();
    setMatch(RIGHT_RAIL_QUERY, false);
    setMatch(LEFT_RAIL_QUERY, false);
    setMatch(PHONE_QUERY, false);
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

  /*
   * 手机布局（`PHONE_BREAKPOINT` 以下）。
   *
   * 这一档与「窄窗口降级」不是同一件事：降级只是在桌面窗口被拖窄时把侧栏
   * 收成窄条，窄条还能靠悬停展开；触摸屏**没有悬停**，窄条等于死路。所以
   * 手机上两条侧栏都不常驻，改成底部两个入口点开。
   */
  describe("手机宽度", () => {
    beforeEach(() => {
      setMatch(PHONE_QUERY, true);
    });

    it("两条侧栏都不常驻，底部是两个入口", () => {
      const { container } = render(<ThreeColumn {...parts()} />);

      expect(container.querySelector("[data-slot='left-panel']")).toBeNull();
      expect(container.querySelector("[data-slot='right-panel']")).toBeNull();
      // 连窄条也不画：留两条 56px / 44px 的竖条在 390px 的屏上，
      // 那是四分之一屏幕放在没有内容的地方。
      expect(container.querySelector("[data-slot='left-rail']")).toBeNull();
      expect(container.querySelector("[data-slot='right-rail']")).toBeNull();
      expect(container.querySelector("[data-slot='phone-tab-bar']")).toBeTruthy();
      // 正文独占剩下的全部宽度。
      expect(screen.getByTestId("center-content")).toBeTruthy();
    });

    it("点入口把那条栏滑出来，点「收起」收回去", () => {
      const { container } = render(<ThreeColumn {...parts()} />);

      fireEvent.click(screen.getByLabelText("打开角色栏"));
      const sheet = container.querySelector("[data-slot='phone-left-sheet']");
      expect(sheet).toBeTruthy();
      // 面板里是**同一个** `left`，不是另画一份。
      expect(sheet?.textContent).toContain("左");

      fireEvent.click(
        container.querySelector("[data-slot='phone-left-close']") as HTMLElement,
      );
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeNull();
    });

    it("点遮罩也收起（遮罩是可见出口之外的那条捷径）", () => {
      const { container } = render(<ThreeColumn {...parts()} />);

      fireEvent.click(screen.getByLabelText("打开待处理栏"));
      expect(container.querySelector("[data-slot='phone-right-sheet']")).toBeTruthy();

      fireEvent.click(
        container.querySelector("[data-slot='phone-right-scrim']") as HTMLElement,
      );
      expect(container.querySelector("[data-slot='phone-right-sheet']")).toBeNull();
    });

    it("同一时刻只开一条：点另一条入口时前一条就收起来", () => {
      const { container } = render(<ThreeColumn {...parts()} />);

      fireEvent.click(screen.getByLabelText("打开角色栏"));
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeTruthy();

      fireEvent.click(screen.getByLabelText("打开待处理栏"));
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeNull();
      expect(container.querySelector("[data-slot='phone-right-sheet']")).toBeTruthy();
    });

    it("再点一次同一个入口就收起（开关而不是只会打开）", () => {
      const { container } = render(<ThreeColumn {...parts()} />);

      const tab = screen.getByLabelText("打开角色栏");
      fireEvent.click(tab);
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeTruthy();

      fireEvent.click(tab);
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeNull();
    });

    /*
     * 返回键的那条路：抽屉开着时，安卓的返回键/侧滑必须**先收起抽屉**，
     * 而不是把用户弹回桌面。靠的是抽屉登记进 `overlayStack`，
     * `closeTopOverlay()` 就是原生问网页的那一句。
     *
     * 必须包在 `act()` 里：收抽屉是 setState，不包的话断言发生在重渲染之前，
     * DOM 还是旧的 —— 那样「关掉了」和「没关掉」看起来一模一样。
     */
    const pressBack = () => {
      let handled = false;
      act(() => {
        handled = closeTopOverlay();
      });
      return handled;
    };

    it("抽屉开着时，返回键先收起抽屉而不是退出应用", () => {
      resetOverlaysForTest();
      const { container } = render(<ThreeColumn {...parts()} />);
      expect(pressBack()).toBe(false);

      fireEvent.click(screen.getByLabelText("打开角色栏"));
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeTruthy();
      expect(pressBack()).toBe(true);
      expect(container.querySelector("[data-slot='phone-left-sheet']")).toBeNull();

      // 抽屉已经收了，第二次返回就交回原生（由它决定要不要退到后台）。
      expect(pressBack()).toBe(false);
    });

    it("收起之后不影响下一次打开（登记与注销是对称的）", () => {
      resetOverlaysForTest();
      const { container } = render(<ThreeColumn {...parts()} />);

      const tab = screen.getByLabelText("打开待处理栏");
      fireEvent.click(tab);
      expect(pressBack()).toBe(true);
      fireEvent.click(tab);
      expect(container.querySelector("[data-slot='phone-right-sheet']")).toBeTruthy();
      expect(pressBack()).toBe(true);
      expect(container.querySelector("[data-slot='phone-right-sheet']")).toBeNull();
    });
  });
});
