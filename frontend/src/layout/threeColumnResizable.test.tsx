import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
/**
 * 侧栏可拖宽。
 *
 * 拖动的算术在 `useResizable` 里，但那是一层没有 DOM 形状的 hook ——
 * 把手在哪条边、宽度有没有真的写进面板的 `style`，只有把
 * `ThreeColumn` 渲染出来才知道。所以这些用例都在 `ThreeColumn` 上做：
 * 按住把手 → 在 window 上发 pointermove（真实浏览器里拖动就是这么走的）
 * → 抬手。
 *
 * jsdom 没有 `matchMedia`（见 `ThreeColumn.test.tsx` 的说明），这里装一个
 * 永远「不窄」的：拖宽只在展开态讨论，降级另有一组用例。
 *
 * pointer 事件：jsdom 30 有 `PointerEvent`，但没有 `setPointerCapture`
 * —— `useResizable` 本来就对它做了能力检查，缺了照样能拖（走 window
 * 监听），所以这里不用补。
 */
import { ThreeColumn } from "./ThreeColumn";

function installAlwaysWideMatchMedia() {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      media: query,
      matches: false,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      onchange: null,
      dispatchEvent: () => false,
    }) as unknown as MediaQueryList,
  });
}

const parts = () => ({
  left: <div data-testid="left-content">左</div>,
  right: <div data-testid="right-content">右</div>,
  center: <div data-testid="center-content">中</div>,
});

/** 按住把手，移动到 `clientX`，松手。 */
function dragHandle(handle: HTMLElement, clientX: number) {
  fireEvent.pointerDown(handle, { clientX: 100, pointerId: 1 });
  act(() => {
    fireEvent.pointerMove(window, { clientX, pointerId: 1 });
  });
  fireEvent.pointerUp(window, { pointerId: 1 });
}

describe("侧栏可拖宽", () => {
  beforeEach(() => {
    installAlwaysWideMatchMedia();
    window.localStorage.clear();
  });

  afterEach(() => {
    // @ts-expect-error 卸掉我们装的 matchMedia，别留给别的测试。
    delete window.matchMedia;
    window.localStorage.clear();
  });

  it("左栏的把手在面板右边缘，宽度 = e.clientX", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const handle = container.querySelector(
      "[data-slot='left-resize-handle']",
    ) as HTMLElement;
    const panel = container.querySelector(
      "[data-slot='left-panel']",
    ) as HTMLElement;

    // 把手在右边缘（跟中栏相邻的那条缝），不是左边缘。
    expect(handle.className).toContain("right-0");
    expect(handle.className).toContain("w-1"); // 4px
    expect(handle.className).toContain("cursor-col-resize");

    dragHandle(handle, 320);
    expect(panel.style.width).toBe("320px");
  });

  it("右栏的把手在面板左边缘，宽度 = rect.right - clientX", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const handle = container.querySelector(
      "[data-slot='right-resize-handle']",
    ) as HTMLElement;
    const panel = container.querySelector(
      "[data-slot='right-panel']",
    ) as HTMLElement;

    expect(handle.className).toContain("left-0");
    expect(handle.className).toContain("w-1");

    // jsdom 里 `getBoundingClientRect` 全是 0（不做布局），所以把面板的
    // 右边缘摆成 1280（窗口右边缘）：往左拖到 clientX=1000，宽度就是
    // 1280 - 1000 = 280。
    panel.getBoundingClientRect = () =>
      ({ left: 992, right: 1280, width: 288, top: 0, bottom: 960 }) as DOMRect;

    dragHandle(handle, 1000);
    expect(panel.style.width).toBe("280px");
  });

  it("拖不过头：左栏顶在 280–360 之间", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const handle = container.querySelector(
      "[data-slot='left-resize-handle']",
    ) as HTMLElement;
    const panel = container.querySelector(
      "[data-slot='left-panel']",
    ) as HTMLElement;

    dragHandle(handle, 100); // 远小于下限
    expect(panel.style.width).toBe("280px");

    dragHandle(handle, 900); // 远大于上限
    expect(panel.style.width).toBe("360px");
  });

  it("拖出来的宽度写进 localStorage（键名是 diorama.layout.leftWidth）", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const handle = container.querySelector(
      "[data-slot='left-resize-handle']",
    ) as HTMLElement;

    dragHandle(handle, 340);
    expect(window.localStorage.getItem("diorama.layout.leftWidth")).toBe("340");
  });

  it("窗口重开（重新渲染）还是上次拖出来的宽度", () => {
    window.localStorage.setItem("diorama.layout.leftWidth", "355");
    const { container } = render(<ThreeColumn {...parts()} />);
    const panel = container.querySelector(
      "[data-slot='left-panel']",
    ) as HTMLElement;
    expect(panel.style.width).toBe("355px");
  });

  it("存下来的宽度越界了就夹回范围（版本改小范围时不能撑坏布局）", () => {
    window.localStorage.setItem("diorama.layout.leftWidth", "9999");
    const { container } = render(<ThreeColumn {...parts()} />);
    const panel = container.querySelector(
      "[data-slot='left-panel']",
    ) as HTMLElement;
    expect(panel.style.width).toBe("360px");
  });

  it("拖动中不让选中文字（user-select 打在 body 上），抬手就摘掉", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    const handle = container.querySelector(
      "[data-slot='left-resize-handle']",
    ) as HTMLElement;

    fireEvent.pointerDown(handle, { clientX: 300, pointerId: 1 });
    act(() => {
      fireEvent.pointerMove(window, { clientX: 330, pointerId: 1 });
    });
    expect(document.body.style.getPropertyValue("user-select")).toBe("none");
    expect(document.body.style.getPropertyValue("cursor")).toBe("col-resize");

    fireEvent.pointerUp(window, { pointerId: 1 });
    expect(document.body.style.getPropertyValue("user-select")).toBe("");
  });

  it("收起的窄条没有把手（宽度固定，没得拖）", () => {
    const { container } = render(<ThreeColumn {...parts()} />);
    fireEvent.click(screen.getByLabelText("收起左栏"));
    fireEvent.click(screen.getByLabelText("收起右栏"));

    expect(container.querySelector("[data-slot='left-resize-handle']")).toBeNull();
    expect(container.querySelector("[data-slot='right-resize-handle']")).toBeNull();
  });

  it("窄屏降级时没有把手（降级压过用户的选择，按了也没用）", () => {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        media: query,
        matches: true,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        onchange: null,
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList,
    });
    const { container } = render(<ThreeColumn {...parts()} />);

    expect(container.querySelector("[data-slot='left-resize-handle']")).toBeNull();
    expect(container.querySelector("[data-slot='right-resize-handle']")).toBeNull();
  });

  it("降级时不读用户存的宽度：窄屏里是默认宽度，拉宽回来才读", () => {
    window.localStorage.setItem("diorama.layout.leftWidth", "355");

    // 可编程的 matchMedia（同 `ThreeColumn.test.tsx` 的做法）：能触发
    // change，模拟窗口被拉宽。
    type Listener = () => void;
    const listeners = new Set<Listener>();
    let narrowNow = true;
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        media: query,
        get matches() {
          return narrowNow;
        },
        addEventListener: (_: string, cb: Listener) => listeners.add(cb),
        removeEventListener: (_: string, cb: Listener) => listeners.delete(cb),
        addListener: (cb: Listener) => listeners.add(cb),
        removeListener: (cb: Listener) => listeners.delete(cb),
        onchange: null,
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList,
    });

    const { container } = render(<ThreeColumn {...parts()} />);
    // 窄：左栏是窄条，没有把手，也没读 355（读了的话拉宽后才会看到，
    // 这里先确认它被收起了）。
    expect(container.querySelector("[data-slot='left-panel']")).toBeNull();

    // 窗口拉宽 → 降级解除 → 这时才读用户存的宽度。
    narrowNow = false;
    act(() => {
      for (const listener of listeners) listener();
    });
    const panel = container.querySelector("[data-slot='left-panel']") as HTMLElement;
    expect(panel.style.width).toBe("355px");
  });
});
