import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { StateApprovalPanel } from "./StateApprovalPanel";
import {
  NO_ACTIVE_SESSION,
  approveStateChange,
  listPendingStateChanges,
  rejectStateChange,
  reviewStateChangeByStateLlm,
  type PendingStateChangeDto,
} from "@/api";

vi.mock("@/api", () => ({
  NO_ACTIVE_SESSION: "未进入世界",
  listPendingStateChanges: vi.fn(),
  approveStateChange: vi.fn(),
  rejectStateChange: vi.fn(),
  reviewStateChangeByStateLlm: vi.fn(),
}));

const mockedList = vi.mocked(listPendingStateChanges);
const mockedApprove = vi.mocked(approveStateChange);
const mockedReject = vi.mocked(rejectStateChange);
const mockedReview = vi.mocked(reviewStateChangeByStateLlm);

function healthRow(overrides: Partial<PendingStateChangeDto> = {}): PendingStateChangeDto {
  return {
    id: 7,
    target_id: "char_00000102",
    field: "health",
    before_value: "normal",
    after_value: "injured",
    reason: "他挡了一箭",
    proposed_by: "char_00000101",
    proposed_at: "2026-11-27 00:00:00",
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  mockedList.mockResolvedValue([]);
  mockedApprove.mockResolvedValue("ok");
  mockedReject.mockResolvedValue("ok");
  mockedReview.mockResolvedValue("ok");
});

describe("StateApprovalPanel", () => {
  it("shows the read failure instead of claiming there is nothing to answer", async () => {
    mockedList.mockRejectedValueOnce(new Error("连接超时"));
    render(<StateApprovalPanel hasSession />);
    expect(await screen.findByText(/读取待审核提议失败/)).toBeTruthy();
    expect(screen.queryByText("当前没有待处理事项。")).toBeNull();
  });

  it("says there is nothing to answer, rather than leaving the section blank", async () => {
    mockedList.mockResolvedValue([]);
    render(<StateApprovalPanel hasSession />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("当前没有待处理事项。")).toBeTruthy();
  });

  it("says the world has not been entered, which is not an error", async () => {
    mockedList.mockResolvedValue([]);
    render(<StateApprovalPanel hasSession={false} />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("未进入世界，暂无待处理事项。")).toBeTruthy();
  });

  it("names the proposer, the target and the before/after values", async () => {
    mockedList.mockResolvedValue([healthRow()]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText(/char_00000101 提议将 char_00000102 的健康由 normal 改为 injured/)).toBeTruthy();
    expect(screen.getByText("他挡了一箭")).toBeTruthy();
  });

  it("labels a position proposal as 位置", async () => {
    mockedList.mockResolvedValue([
      healthRow({ field: "position", before_value: "长安/酒馆/大厅", after_value: "长安/酒馆/后院" }),
    ]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(screen.queryByText(/的健康由/)).toBeNull();
    expect(screen.getByText(/的位置由 长安\/酒馆\/大厅 改为 长安\/酒馆\/后院/)).toBeTruthy();
  });

  it("approves with the id of the row", async () => {
    mockedList.mockResolvedValue([healthRow()]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "允许" }));
    await waitFor(() => expect(mockedApprove).toHaveBeenCalledWith(7));
  });

  it("rejects with the id of the row", async () => {
    mockedList.mockResolvedValue([healthRow()]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "拒绝" }));
    await waitFor(() => expect(mockedReject).toHaveBeenCalledWith(7));
  });

  it("sends the edited value to approval", async () => {
    mockedList.mockResolvedValue([healthRow()]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "编辑" }));
    const input = await screen.findByLabelText("改后值");
    fireEvent.change(input, { target: { value: "unconscious" } });
    fireEvent.click(screen.getByRole("button", { name: "按此批准" }));
    await waitFor(() =>
      expect(mockedApprove).toHaveBeenCalledWith(7, "unconscious"),
    );
  });

  it("hands the proposal to the state model for review", async () => {
    mockedList.mockResolvedValue([healthRow()]);
    render(<StateApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "交由状态模型" }));
    await waitFor(() => expect(mockedReview).toHaveBeenCalledWith(7));
  });

  it("does not treat a missing session as an error", async () => {
    mockedList.mockRejectedValue(NO_ACTIVE_SESSION);
    render(<StateApprovalPanel hasSession={false} />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("未进入世界，暂无待处理事项。")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
