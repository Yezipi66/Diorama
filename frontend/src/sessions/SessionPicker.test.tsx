import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";

/**
 * 会话列表：从标题栏的世界名点开。
 *
 * 前端测试**不碰后端**：mock 掉 api 模块（`vi.mock("../api")`）。
 */

const listSessionsMock = vi.fn();

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    listSessions: (...args: unknown[]) => listSessionsMock(...args),
  };
});

import { SessionPicker } from "./SessionPicker";
import type { SessionSummaryDto } from "../api";

function s(
  session_id: string,
  title: string,
  overrides: Partial<SessionSummaryDto> = {},
): SessionSummaryDto {
  return {
    session_id,
    turn_count: 3,
    title,
    last_user_message_at: null,
    last_reply_at: null,
    ...overrides,
  };
}

describe("SessionPicker", () => {
  beforeEach(() => {
    listSessionsMock.mockReset();
  });

  it("列出世界名、轮数与最后活跃时间", async () => {
    listSessionsMock.mockResolvedValue([
      s("story_1", "云隐剑冢", { turn_count: 12, last_user_message_at: Date.now() }),
    ]);

    render(<SessionPicker />);

    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());
    expect(screen.getByText(/12 个用户回合/)).toBeTruthy();
  });

  it("按最后活跃倒序：新的在前", async () => {
    const now = Date.now();
    listSessionsMock.mockResolvedValue([
      s("story_old", "旧世界", { last_user_message_at: now - 10_000 }),
      s("story_new", "新世界", { last_user_message_at: now }),
    ]);

    render(<SessionPicker />);

    await waitFor(() => expect(screen.getByText("新世界")).toBeTruthy());
    const rows = screen.getAllByRole("button");
    const titles = rows.map((r) => r.textContent ?? "");
    expect(titles.findIndex((t) => t.includes("新世界"))).toBeLessThan(
      titles.findIndex((t) => t.includes("旧世界")),
    );
  });

  it("没时间的排最后", async () => {
    const now = Date.now();
    listSessionsMock.mockResolvedValue([
      s("story_unknown", "没有时间的世界"),
      s("story_known", "有时间的世界", { last_user_message_at: now }),
    ]);

    render(<SessionPicker />);

    await waitFor(() => expect(screen.getByText("有时间的世界")).toBeTruthy());
    const rows = screen.getAllByRole("button");
    const titles = rows.map((r) => r.textContent ?? "");
    expect(titles.findIndex((t) => t.includes("有时间的世界"))).toBeLessThan(
      titles.findIndex((t) => t.includes("没有时间的世界")),
    );
  });

  it("搜索框按世界名过滤", async () => {
    listSessionsMock.mockResolvedValue([
      s("story_1", "云隐剑冢"),
      s("story_2", "长安酒馆"),
    ]);

    const { container } = render(<SessionPicker />);
    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());

    const input = container.querySelector("input") as HTMLInputElement;
    expect(input).toBeTruthy();

    // 用 React 的方式改值：直接设 value 不会触发 onChange。
    const setter = Object.getOwnPropertyDescriptor(
      window.HTMLInputElement.prototype,
      "value",
    )?.set;
    setter?.call(input, "长安");
    input.dispatchEvent(new Event("input", { bubbles: true }));

    await waitFor(() => {
      expect(screen.queryByText("云隐剑冢")).toBeNull();
    });
    expect(screen.getByText("长安酒馆")).toBeTruthy();
  });

  it("点一行回调那个会话", async () => {
    listSessionsMock.mockResolvedValue([s("story_1", "云隐剑冢")]);
    const onSelect = vi.fn();

    render(<SessionPicker onSelect={onSelect} />);
    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());

    screen.getByText("云隐剑冢").click();
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onSelect.mock.calls[0][0].session_id).toBe("story_1");
  });

  it("当前正在跑的会话标出来", async () => {
    listSessionsMock.mockResolvedValue([s("story_1", "云隐剑冢")]);

    render(<SessionPicker currentSessionId="story_1" />);
    await waitFor(() => expect(screen.getByText("当前")).toBeTruthy());
  });

  it("没有会话时给出空态，不是空白", async () => {
    listSessionsMock.mockResolvedValue([]);

    render(<SessionPicker />);
    await waitFor(() => expect(screen.getByText("还没有任何世界。")).toBeTruthy());
  });

  it("读不到列表时说明原因，但页面还能用", async () => {
    listSessionsMock.mockRejectedValue(new Error("db locked"));

    render(<SessionPicker />);
    await waitFor(() =>
      expect(screen.getByText(/读不到会话列表/)).toBeTruthy(),
    );
  });

  /**
   * 「已有对话」与「开新故事」必须**看起来是两组**。
   *
   * 真机验收的原话：「`世界7` 和 `开始新故事` 的布局上没有做分割」——
   * 之前两块之间只有一条 `border-t`，底部按钮看着像列表的最后一行。
   * 现在两块各有分组标签，且「开新故事」那块是 `session-picker` 的
   * 直接子元素（不在滚动区里）：列表再长也滚不到它，空列表时它
   * 也不会被裁掉。
   */
  it("已有对话与开新故事是两块：各有分组标签，开新故事在滚动区外面", async () => {
    listSessionsMock.mockResolvedValue([s("story_1", "云隐剑冢")]);
    const { container } = render(<SessionPicker />);
    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());

    // 两块各有分组标签。「开新故事」这个名字在标签和按钮上都有，
    // 所以标签要按位置找（滚动区后面的那块的第一个子元素）。
    expect(screen.getByText("已有对话")).toBeTruthy();
    const picker = container.querySelector(
      "[data-slot='session-picker']",
    ) as HTMLElement;
    expect(
      picker.querySelector("[data-slot='session-group-new'] > div")?.textContent,
    ).toBe("开新故事");

    const newStory = picker.querySelector(
      "[data-slot='session-group-new']",
    ) as HTMLElement;
    // 「开新故事」那块是 picker 的直接子元素 —— 不在滚动区里，滚不到它。
    expect(newStory.parentElement).toBe(picker);
    // 且它在滚动区**之后**（视觉上在下面）。方向别搞反：
    // `a.compareDocumentPosition(b) & FOLLOWING` 问的是「b 在 a 后面吗」，
    // 所以 a 是滚动区、b 是 footer。
    //
    // 滚动区是**普通 div**（不是 Radix ScrollArea）—— 见
    // `SessionPicker.tsx` 里那段注释：Radix 的 `Viewport` 用 `size-full`，
    // 百分比高度在 flex item 上不成立，viewport 会比它的框还高、溢出后被
    // 外层裁掉（实测溢出 84px）。普通 div 的 `overflow-y-auto` 由 flex 给它
    // 的确定高度决定，不需要百分比高度。
    const scroller = picker.querySelector(
      "[data-slot='session-scroller']",
    ) as HTMLElement;
    expect(scroller).toBeTruthy();
    expect(
      scroller.compareDocumentPosition(newStory) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  /**
   * 容器与滚动区的高度必须**自洽** —— 只能有一个上限。
   *
   * 真机验收抓到过一次：容器 `max-h-[26rem]`(416) 与滚动区
   * `max-h-[20rem]`(320) 各管各的，加起来 454 > 416，footer 被挤出容器
   * 底边、被裁掉半个字。所以锁死两条：容器有 max-h，滚动区**没有**自己的
   * max-h（只有 `flex-1 min-h-0`，按容器让位）。
   */
  it("容器是唯一的高度上限：滚动区不自带 max-h（否则 footer 被挤出容器）", async () => {
    listSessionsMock.mockResolvedValue([s("story_1", "云隐剑冢")]);

    const { container } = render(<SessionPicker />);
    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());

    const picker = container.querySelector(
      "[data-slot='session-picker']",
    ) as HTMLElement;
    expect(picker.className).toContain("max-h-");

    const scroller = picker.querySelector(
      "[data-slot='session-scroller']",
    ) as HTMLElement;
    expect(scroller).toBeTruthy();
    expect(scroller.className).not.toContain("max-h-");
    // `min-h-0`：flex 子项的 min-height 默认是 auto（按内容算），
    // 不给 0 它就缩不下去，容器的 max-h 会被内容顶穿。
    expect(scroller.className).toContain("min-h-0");
    expect(scroller.className).toContain("flex-1");
    // `overflow-y-auto`：内容超出就在自己里面滚。**不能用 Radix 的
    // `ScrollArea`** —— 它的 viewport 用 `size-full`，百分比高度在 flex item
    // 上不成立，会溢出（实测 84px）后被外层裁掉。
    expect(scroller.className).toContain("overflow-y-auto");

    // footer 在滚动区外面且不让位。
    const newStory = container.querySelector(
      "[data-slot='session-group-new']",
    ) as HTMLElement;
    expect(newStory.className).toContain("shrink-0");
  });

  it("空列表时「开新故事」那块还在（不是被裁掉的一部分）", async () => {
    listSessionsMock.mockResolvedValue([]);

    const { container } = render(<SessionPicker />);
    await waitFor(() => expect(screen.getByText("还没有任何世界。")).toBeTruthy());

    const newStory = container.querySelector(
      "[data-slot='session-group-new']",
    ) as HTMLElement;
    expect(newStory).toBeTruthy();
    // `shrink-0`：上面那块塌了它也保持自己的尺寸，不被 flex 压扁。
    expect(newStory.className).toContain("shrink-0");
    // 「开新故事」按钮在这一块里面。
    expect(newStory.textContent).toContain("开新故事");
  });
});
