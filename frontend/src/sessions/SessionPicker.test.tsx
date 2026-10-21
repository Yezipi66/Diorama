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
    expect(screen.getByText(/12 轮/)).toBeTruthy();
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
});
