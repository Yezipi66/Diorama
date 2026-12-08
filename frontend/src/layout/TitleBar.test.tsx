import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";

/**
 * 自绘标题栏。
 *
 * 窗口 API 走 `layout/windowApi.ts` 那一层（里面判「是不是 Tauri」）。
 * 这里 mock 那一层，断言的是**按钮调了哪个窗口动作** —— 那几个动作
 * 在 Tauri 2 里确实存在（`@tauri-apps/api/window` 的 `.d.ts`：
 * `minimize()` / `toggleMaximize()` / `close()` / `startDragging()`）。
 */

const minimizeMock = vi.fn(async () => {});
const toggleMaximizeMock = vi.fn(async () => {});
const closeMock = vi.fn(async () => {});
const isMaximizedMock = vi.fn(async () => false);
const showSnapLayoutMock = vi.fn(async () => {});
/** 安卓判定：默认不是安卓，个别用例改成 true。 */
const isAndroidMock = vi.fn(() => false);

vi.mock("./windowApi", () => ({
  minimizeWindow: () => minimizeMock(),
  toggleMaximizeWindow: () => toggleMaximizeMock(),
  closeWindow: () => closeMock(),
  startDraggingWindow: vi.fn(async () => {}),
  isWindowMaximized: () => isMaximizedMock(),
  showSnapLayout: () => showSnapLayoutMock(),
  isAndroidPlatform: () => isAndroidMock(),
}));

import { SNAP_LAYOUT_HOVER_MS, TitleBar } from "./TitleBar";

describe("TitleBar", () => {
  beforeEach(() => {
    minimizeMock.mockClear();
    toggleMaximizeMock.mockClear();
    closeMock.mockClear();
    isMaximizedMock.mockClear();
    isMaximizedMock.mockResolvedValue(false);
    isAndroidMock.mockReturnValue(false);
  });

  it("显示世界名", () => {
    render(<TitleBar worldName="云隐剑冢" />);
    expect(screen.getByText("云隐剑冢")).toBeTruthy();
  });

  it("没对话时显示「未进入世界」", () => {
    render(<TitleBar worldName={null} />);
    expect(screen.getByText("未进入世界")).toBeTruthy();
  });

  it("顶栏是拖动区（无系统边框，自绘标题栏必须能拖窗口）", () => {
    const { container } = render(<TitleBar worldName="世界1" />);
    const header = container.querySelector("[data-slot='title-bar']");
    expect(header).toBeTruthy();
    // `deep` 而不是裸属性：裸属性只认「直接点在 header 上」的那一下，
    // 点标题栏里的「DIORAMA」字样就拖不动了。
    expect(header?.getAttribute("data-tauri-drag-region")).toBe("deep");
  });

  it("最小化按钮调 minimize", async () => {
    render(<TitleBar worldName="世界1" />);
    screen.getByLabelText("最小化").click();
    await waitFor(() => expect(minimizeMock).toHaveBeenCalledTimes(1));
  });

  it("最大化按钮调 toggleMaximize", async () => {
    render(<TitleBar worldName="世界1" />);
    screen.getByLabelText("最大化").click();
    await waitFor(() => expect(toggleMaximizeMock).toHaveBeenCalledTimes(1));
  });

  it("已最大化时按钮的标签变成「还原」", async () => {
    isMaximizedMock.mockResolvedValue(true);
    render(<TitleBar worldName="世界1" />);
    await waitFor(() => expect(screen.getByLabelText("还原")).toBeTruthy());
  });

  it("关闭按钮调 close", async () => {
    render(<TitleBar worldName="世界1" />);
    screen.getByLabelText("关闭").click();
    await waitFor(() => expect(closeMock).toHaveBeenCalledTimes(1));
  });

  it("场景路径显示在标题栏上", () => {
    render(<TitleBar worldName="世界1" scenePath="长安 › 酒馆 › 大厅" />);
    expect(screen.getByText("长安 › 酒馆 › 大厅")).toBeTruthy();
  });

  it("给了世界名下拉内容时，世界名是个按钮（点得开）", () => {
    render(
      <TitleBar
        worldName="世界1"
        worldMenu={<div>会话列表</div>}
      />,
    );
    expect(screen.getByLabelText("切换世界")).toBeTruthy();
  });

  /**
   * 世界菜单得**看得出来**是个菜单。
   *
   * 它原来画成幽灵按钮（只有文字 + 小箭头），用过的反馈是「不知道有这个
   * 菜单」—— 幽灵态在那个位置看起来就是一行标题。改成描边按钮：有边框、
   * 有底色，一眼是能点的东西。`data-variant` 是 Button 自己写的属性，
   * 拿它当判据，比断言一串 Tailwind class 稳。
   */
  it("世界名是描边按钮，不是一个看起来像标题的幽灵文字", () => {
    render(<TitleBar worldName="世界1" worldMenu={<div>世界列表</div>} />);
    const trigger = screen.getByLabelText("切换世界");
    expect(trigger.getAttribute("data-variant")).toBe("outline");
    // 悬停提示点名里面有哪几件事 —— 手机上读不到 title，桌面上能。
    expect(trigger.getAttribute("title")).toContain("世界列表");
  });

  it("没有下拉内容时，世界名是纯文本（不是一个点了没反应的按钮）", () => {
    render(<TitleBar worldName="世界1" />);
    expect(screen.queryByLabelText("切换世界")).toBeNull();
  });

  /**
   * ⭐ 裁决（#11）要顶栏右上角是「⚙️ 设置 → 最小化 → 最大化/还原 → 关闭」。
   *
   * 之前设置按钮是**条件渲染**的（`{onSettingsClick ? (...) : null}`），
   * 而 App 根本没传那个 prop —— 所以按钮**从来没有出现过**，位置上只有
   * — ▢ ✕。这条锁住「按钮永远在」。
   */
  it("设置按钮永远在（哪怕没有人接上它的动作）", () => {
    render(<TitleBar worldName="世界1" />);
    expect(screen.getByLabelText("设置")).toBeTruthy();
  });

  /** 顺序：设置 → 最小化 → 最大化 → 关闭。 */
  it("右上角的顺序是 设置 → 最小化 → 最大化 → 关闭", () => {
    render(<TitleBar worldName="世界1" />);
    const labels = screen
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"))
      .filter((l) =>
        ["设置", "最小化", "最大化", "还原", "关闭"].includes(l ?? ""),
      );
    expect(labels).toEqual(["设置", "最小化", "最大化", "关闭"]);
  });

  /**
   * 没接上动作时按钮是**禁用**的，不是「点了弹一句说明」。
   *
   * 原来这里挂的是一句「设置页还没做（切片 2 第三批）」。设置页落地之后那句话
   * 就变成假话 —— 而它恰恰只在「有人忘了接动作」时才会显示，也就是最需要说
   * 真话的时候。禁用的按钮不解释、也不撒谎。
   */
  it("没人接上动作时，设置按钮是禁用的，且不解释理由", () => {
    render(<TitleBar worldName="世界1" />);
    const button = screen.getByLabelText("设置") as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(screen.queryByText(/还没做/)).toBeNull();
  });

  /** 有人接上动作时，就走那条路。 */
  it("给了 onSettingsClick 时，点设置调它一次", () => {
    const onSettingsClick = vi.fn();
    render(<TitleBar worldName="世界1" onSettingsClick={onSettingsClick} />);

    const button = screen.getByLabelText("设置") as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);

    expect(onSettingsClick).toHaveBeenCalledTimes(1);
  });

  describe("Win11 贴靠布局（悬停最大化按钮）", () => {
    beforeEach(() => {
      showSnapLayoutMock.mockClear();
      vi.useFakeTimers();
    });
    afterEach(() => {
      vi.useRealTimers();
    });

    it("悬停够久才弹", () => {
      render(<TitleBar worldName="世界1" />);
      const btn = screen.getByLabelText("最大化");
      fireEvent.pointerEnter(btn);
      vi.advanceTimersByTime(SNAP_LAYOUT_HOVER_MS - 1);
      expect(showSnapLayoutMock).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(showSnapLayoutMock).toHaveBeenCalledTimes(1);
    });

    it("鼠标只是划过（提前离开）不弹", () => {
      render(<TitleBar worldName="世界1" />);
      const btn = screen.getByLabelText("最大化");
      fireEvent.pointerEnter(btn);
      vi.advanceTimersByTime(SNAP_LAYOUT_HOVER_MS / 2);
      fireEvent.pointerLeave(btn);
      vi.advanceTimersByTime(SNAP_LAYOUT_HOVER_MS * 2);
      expect(showSnapLayoutMock).not.toHaveBeenCalled();
    });

    it("悬停中点了最大化就不再弹（点击优先）", () => {
      render(<TitleBar worldName="世界1" />);
      const btn = screen.getByLabelText("最大化");
      fireEvent.pointerEnter(btn);
      fireEvent.click(btn);
      vi.advanceTimersByTime(SNAP_LAYOUT_HOVER_MS * 2);
      expect(showSnapLayoutMock).not.toHaveBeenCalled();
      expect(toggleMaximizeMock).toHaveBeenCalledTimes(1);
    });

    it("其他按钮悬停不弹", () => {
      render(<TitleBar worldName="世界1" />);
      fireEvent.pointerEnter(screen.getByLabelText("最小化"));
      fireEvent.pointerEnter(screen.getByLabelText("关闭"));
      vi.advanceTimersByTime(SNAP_LAYOUT_HOVER_MS * 2);
      expect(showSnapLayoutMock).not.toHaveBeenCalled();
    });
  });

  /*
   * 安卓：三个窗口控制按钮**不画**。
   *
   * 它们代表的三件事在手机上都不由窗口承担 —— 最小化是系统返回手势，
   * 屏幕固定所以没有最大化，关闭由任务切换器做。画出来就是一排按不动的
   * 按钮。设置按钮留着：它开的是页内对话框，与窗口无关。
   */
  describe("安卓", () => {
    it("不画最小化 / 最大化 / 关闭，设置还在", () => {
      isAndroidMock.mockReturnValue(true);
      render(<TitleBar worldName="世界1" onSettingsClick={() => {}} />);

      expect(screen.queryByLabelText("最小化")).toBeNull();
      expect(screen.queryByLabelText("最大化")).toBeNull();
      expect(screen.queryByLabelText("关闭")).toBeNull();
      expect(screen.getByLabelText("设置")).toBeTruthy();
    });

    it("世界名照常显示（降级只去窗口控制，不去信息）", () => {
      isAndroidMock.mockReturnValue(true);
      render(<TitleBar worldName="云隐剑冢" />);
      expect(screen.getByText("云隐剑冢")).toBeTruthy();
    });
  });
});
