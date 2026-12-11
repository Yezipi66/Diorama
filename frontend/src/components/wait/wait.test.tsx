import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PendingLines } from "./PendingLines";
import { formatElapsed } from "./useElapsed";
import { WaitDialog } from "./WaitDialog";

describe("等待弹窗", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("转圈、计时，取消键约 1 秒后才可点", () => {
    const onCancel = vi.fn();
    render(<WaitDialog open label="正在生成角色卡" onCancel={onCancel} />);
    expect(screen.getByTestId("wait-dialog").textContent).toContain("正在生成角色卡");
    expect(screen.getByTestId("wait-elapsed").textContent).toBe("已用 0 秒");
    const cancel = screen.getByTestId("wait-cancel");
    expect(cancel.getAttribute("tabindex")).toBe("-1");

    act(() => vi.advanceTimersByTime(3100));
    expect(screen.getByTestId("wait-elapsed").textContent).toBe("已用 3 秒");
    expect(cancel.getAttribute("tabindex")).toBe("0");
    fireEvent.click(cancel);
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("关着时什么都不画", () => {
    render(<WaitDialog open={false} label="x" />);
    expect(screen.queryByTestId("wait-dialog")).toBeNull();
  });

  it("超过一分钟按「分 秒」写", () => {
    expect(formatElapsed(65)).toBe("已用 1 分 05 秒");
  });
});

describe("候选占位", () => {
  it("按将要拿到的句数摆占位卡", () => {
    render(<PendingLines count={3} testId="idea-pending" />);
    expect(screen.getAllByTestId("idea-pending")).toHaveLength(3);
  });
});
