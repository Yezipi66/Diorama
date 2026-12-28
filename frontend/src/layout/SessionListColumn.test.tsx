import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { SessionListColumn } from "./SessionListColumn";
import type { SessionSummaryDto } from "../api";

const SESSIONS: SessionSummaryDto[] = [
  {
    session_id: "world_a",
    title: "世界1",
    turn_count: 18,
    last_user_message_at: 1_700_000_000_000,
    last_reply_at: 1_700_000_000_000,
  },
  {
    session_id: "world_b",
    title: "世界2",
    turn_count: 3,
    last_user_message_at: null,
    last_reply_at: null,
  },
];

describe("会话列表列", () => {
  it("计数单位是「条发言记录」（turn_count 数的是发言记录，不是用户回合）", () => {
    render(<SessionListColumn sessions={SESSIONS} />);
    expect(screen.getByText(/18 条发言记录/)).toBeTruthy();
    expect(screen.queryByText(/个用户回合/)).toBeNull();
  });

  it("行是按钮：点选回调带会话 id，选中行高亮，「当前」徽章另指在跑的那个", () => {
    const onSelect = vi.fn();
    render(
      <SessionListColumn
        sessions={SESSIONS}
        currentSessionId="world_a"
        selectedId="world_b"
        onSelect={onSelect}
      />,
    );
    const rows = screen.getAllByTestId("session-list-row");
    expect(rows[0].tagName).toBe("BUTTON");
    expect(rows[0].textContent).toContain("当前");
    expect(rows[1].textContent).not.toContain("当前");
    // 选中与「当前」是两件事：一个是被编辑的，一个是在跑的。
    expect(rows[0].getAttribute("data-selected")).toBe("false");
    expect(rows[1].getAttribute("data-selected")).toBe("true");
    fireEvent.click(rows[0]);
    expect(onSelect).toHaveBeenCalledWith("world_a");
  });

  it("读取失败显示失败与重试，不冒充「还没有任何世界」", () => {
    const onRetry = vi.fn();
    render(<SessionListColumn sessions={[]} error="连接超时" onRetry={onRetry} />);
    expect(screen.getByText(/读取世界列表失败/)).toBeTruthy();
    expect(screen.queryByText("还没有任何世界。")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("空态与加载态各说各的", () => {
    const { rerender } = render(<SessionListColumn sessions={[]} loading />);
    expect(screen.getByTestId("session-list-skeleton")).toBeTruthy();
    rerender(<SessionListColumn sessions={[]} />);
    expect(screen.getByText("还没有任何世界。")).toBeTruthy();
  });
});
