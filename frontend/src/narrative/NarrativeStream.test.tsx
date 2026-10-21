import { describe, it, expect, vi, beforeAll } from "vitest";
import { render } from "@testing-library/react";

// jsdom 没有实现 `scrollIntoView`（组件挂载时的自动滚动 effect 会直接崩）——
// 补一个哑实现；它不是本文件要断言的东西。
beforeAll(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
});

// 前端测试不碰后端：事件订阅与 api 都换成哑实现。
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getSessionHistory: vi.fn(async () => []),
    groupTurns: vi.fn(async () => []),
    sendMessage: vi.fn(async () => {}),
    getVisibilityMap: vi.fn(async () => ({})),
  };
});

import { NarrativeStream } from "./NarrativeStream";

/**
 * 问题 2：`ScrollArea` 缺 `min-h-0`。
 *
 * flex 子项默认 `min-height: auto` → 滚动区不肯收缩 → 中栏内容一高就把
 * Composer 顶出屏幕（真机验收 2026-10-21 的「中栏不能滚、输入框消失」是
 * 同一个根因）。jsdom 不做布局，能钉的契约就是那个类名在不在。
 */
describe("叙事流滚动区能收缩（Composer 不被顶出屏幕）", () => {
  it("ScrollArea 根节点带 min-h-0", () => {
    const { container } = render(
      <NarrativeStream sessionId={null} running={false} />,
    );

    const scroll = container.querySelector('[data-slot="scroll-area"]');
    expect(scroll, "滚动区在渲染结果里").not.toBeNull();
    expect(scroll!.className).toContain("min-h-0");
    expect(scroll!.className).toContain("flex-1");
  });

  it("输入框照常渲染在滚动区之外", () => {
    const { container } = render(
      <NarrativeStream sessionId={null} running={false} />,
    );

    const scroll = container.querySelector('[data-slot="scroll-area"]');
    expect(scroll!.querySelector("textarea")).toBeNull();
    expect(container.querySelector("textarea")).not.toBeNull();
  });
});
