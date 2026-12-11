import { describe, it, expect, vi, beforeAll } from "vitest";
import { act, fireEvent, render, waitFor } from "@testing-library/react";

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

import { listen } from "@tauri-apps/api/event";
import { NarrativeStream } from "./NarrativeStream";
import { getSessionHistory, sendMessage } from "../api";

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

/**
 * 报错横幅必须给出口。
 *
 * 真机反馈的原话是「你的报错还没退出的地方」：横幅只能等下一次发送成功才
 * 消失，用户只能退出应用。这里钉两件事 —— 横幅真的会出现，且点「关闭」
 * 之后真的没了。
 */
describe("报错横幅可以关掉", () => {
  it("发送失败后横幅出现，点「关闭」清掉", async () => {
    // 后端说「没有对话在跑」时的原话，前端据此给中文句子（见 `NO_ACTIVE_SESSION`）。
    vi.mocked(sendMessage).mockRejectedValueOnce(new Error("未进入世界"));
    const { container, getByLabelText, queryByRole } = render(
      <NarrativeStream sessionId="s1" running={true} />,
    );

    fireEvent.change(container.querySelector("textarea")!, {
      target: { value: "一" },
    });
    fireEvent.click(getByLabelText("发送"));

    await waitFor(
      () => expect(queryByRole("alert"), "横幅出现").not.toBeNull(),
      { timeout: 3000 },
    );

    fireEvent.click(getByLabelText("关闭错误提示"));
    await waitFor(() =>
      expect(queryByRole("alert"), "横幅消失").toBeNull(),
    );
  });
});

/**
 * 「再说一次」的两个入口：继续回复 / 重新回复。
 *
 * 两个都在**整轮说完之后**才出现 —— 回答中撤不了、也接不了；没有一个字的
 * 时候没有「上一轮」可操作。它们不是发言，所以点下去不能在消息里留下
 * `/continue` / `/retry` 这两行字。
 */
describe("整轮说完后的两个图标", () => {
  it("有历史时两个动作都在：继续发命令，修改打开面板", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce([
      {
        id: "m1",
        turn_id: "t1",
        role: "character",
        text: "你终于来了。",
        character_id: "char_001",
        characterName: "苏晚",
        timestamp: 0,
      },
    ]);
    vi.mocked(sendMessage).mockClear();
    const { getByLabelText, findByText } = render(
      <NarrativeStream sessionId="s1" running={true} />,
    );

    const cont = await waitFor(() => getByLabelText("继续回复"));
    expect(getByLabelText("修改这句台词")).toBeTruthy();

    fireEvent.click(cont);
    await waitFor(() => expect(vi.mocked(sendMessage)).toHaveBeenCalledWith("/continue"));

    // 命令在路上时两个图标都收起来（`commanding`）—— 连点两次就是两轮。
    const again = await waitFor(() => getByLabelText("修改这句台词"));

    // 「修改」不发命令：它打开面板（面板自己发候选请求）。
    fireEvent.click(again);
    expect(await findByText("修改这句台词")).toBeTruthy();
    expect(vi.mocked(sendMessage).mock.calls.map((c) => c[0])).toEqual(["/continue"]);
  });

  it("最近一轮没拿到回复（如 429）时，按钮重跑这一轮，而不是改上一轮的台词", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce([
      {
        id: "m1",
        turn_id: "t1",
        role: "character",
        text: "你终于来了。",
        character_id: "char_001",
        characterName: "苏晚",
        timestamp: 0,
      },
      { id: "m2", turn_id: "t2", role: "user", text: "我来了。", timestamp: 1 },
    ]);
    vi.mocked(sendMessage).mockClear();
    const { getByLabelText, queryByLabelText, queryByText } = render(
      <NarrativeStream sessionId="s1" running={true} />,
    );
    const button = await waitFor(() => getByLabelText("重新生成回复"));
    expect(queryByLabelText("修改这句台词")).toBeNull();
    fireEvent.click(button);
    await waitFor(() => expect(vi.mocked(sendMessage)).toHaveBeenCalledWith("/retry"));
    // 没有打开改上一句台词的面板。
    expect(queryByText("你终于来了。", { selector: "textarea" })).toBeNull();
  });

  it("一个字都没有时不出现", () => {
    const { queryByLabelText } = render(<NarrativeStream sessionId="s1" running={true} />);
    expect(queryByLabelText("继续回复")).toBeNull();
    expect(queryByLabelText("修改这句台词")).toBeNull();
  });

  it("没有对话在跑时不出现", () => {
    const { queryByLabelText } = render(
      <NarrativeStream sessionId="s1" running={false} />,
    );
    expect(queryByLabelText("继续回复")).toBeNull();
  });

  it("那一排靠左、与正文同宽 —— 父容器是 items-center，少了 w-full 就被居中", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce([
      {
        id: "m1",
        turn_id: "t1",
        role: "character",
        text: "你终于来了。",
        character_id: "char_001",
        characterName: "苏晚",
        timestamp: 0,
      },
    ]);
    const { container } = render(<NarrativeStream sessionId="s1" running={true} />);
    const row = await waitFor(() => {
      const node = container.querySelector('[data-slot="replay-actions"]');
      expect(node).not.toBeNull();
      return node as HTMLElement;
    });

    // 居中不是样式偏好问题：叙事流那列是 `items-center`，这一排只有拿到
    // 「满宽 + 与正文同宽的上限」才会靠左对齐到正文，否则会缩成内容宽度被居中。
    expect(row.className).toContain("w-full");
    expect(row.className).toContain("max-w-[680px]");
  });

  it("命令不是发言：它不会在消息里留下自己那一行", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce([
      {
        id: "m1",
        turn_id: "t1",
        role: "character",
        text: "你终于来了。",
        character_id: "char_001",
        characterName: "苏晚",
        timestamp: 0,
      },
    ]);
    const { getByLabelText, queryByText } = render(
      <NarrativeStream sessionId="s1" running={true} />,
    );
    fireEvent.click(await waitFor(() => getByLabelText("继续回复")));
    await waitFor(() => expect(vi.mocked(sendMessage)).toHaveBeenCalledWith("/continue"));
    expect(queryByText("/continue")).toBeNull();
  });
});

describe("提案占住回合", () => {
  it("收到 card-proposal 后禁用输入，并提供查看提案入口", async () => {
    let emit: ((event: { payload: { id: string; caller: "director" } }) => void) | undefined;
    vi.mocked(listen).mockImplementation(async (event, handler) => {
      if (event === "card-proposal") emit = handler as typeof emit;
      return () => {};
    });

    const onOpenProposals = vi.fn();
    const { container, getByRole, getByText } = render(
      <NarrativeStream sessionId="s1" running={true} onOpenProposals={onOpenProposals} />,
    );
    await waitFor(() => expect(emit).toBeDefined());
    act(() => emit?.({ payload: { id: "prop_1", caller: "director" } }));

    expect(getByText("角色卡提案待处理，保存或拒绝提案后恢复对话。")).toBeTruthy();
    expect(container.querySelector("textarea")?.disabled).toBe(true);
    fireEvent.click(getByRole("button", { name: "查看提案" }));
    expect(onOpenProposals).toHaveBeenCalledTimes(1);

    vi.mocked(listen).mockResolvedValue(() => {});
  });
});

describe("长按菜单（作者 2026-12-11）", () => {
  const history = [
    { id: "m1", turn_id: "t1", role: "user" as const, text: "在吗", character_id: null, timestamp: 0 },
    {
      id: "m2",
      turn_id: "t2",
      role: "character" as const,
      text: "你终于来了。",
      character_id: "char_001",
      characterName: "苏晚",
      timestamp: 1,
    },
  ];

  it("右键最近一句：复制、编辑、重新生成、多选四项", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce(history);
    const { findByText, getByRole } = render(<NarrativeStream sessionId="s1" running={true} />);
    fireEvent.contextMenu(await findByText("你终于来了。"));
    const menu = getByRole("menu");
    const labels = Array.from(menu.querySelectorAll('[role="menuitem"]')).map((b) => b.textContent);
    expect(labels).toEqual(["复制", "编辑", "重新生成", "多选"]);
  });

  it("更早的那一句没有「重新生成」", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce(history);
    const { findByText, getByRole } = render(<NarrativeStream sessionId="s1" running={true} />);
    fireEvent.contextMenu(await findByText("在吗"));
    const labels = Array.from(getByRole("menu").querySelectorAll('[role="menuitem"]')).map((b) => b.textContent);
    expect(labels).toEqual(["复制", "编辑", "多选"]);
  });

  it("多选：勾上之后出现选择条，退出后消失", async () => {
    vi.mocked(getSessionHistory).mockResolvedValueOnce(history);
    const { findByText, getByRole, getByText, queryByText, getAllByRole } = render(
      <NarrativeStream sessionId="s1" running={true} />,
    );
    fireEvent.contextMenu(await findByText("在吗"));
    fireEvent.click(getByRole("menuitem", { name: "多选" }));
    expect(getByText("已选 1 条")).toBeTruthy();
    const boxes = getAllByRole("checkbox");
    fireEvent.click(boxes[1]);
    expect(getByText("已选 2 条")).toBeTruthy();
    fireEvent.click(getByRole("button", { name: "退出多选" }));
    expect(queryByText(/已选/)).toBeNull();
  });
});
