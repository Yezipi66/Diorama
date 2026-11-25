import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { MapApprovalPanel } from "./MapApprovalPanel";
import {
  approveMapChange,
  editMapChange,
  listPendingChanges,
  rejectMapChange,
  type PendingMapChangeDto,
} from "@/api";

vi.mock("@/api", () => ({
  // 面板用它把「没有活跃会话」认成正常状态；整块 mock 也得给出这个常量，
  // 而且必须是**真实常量**的值 —— 写旧值会让失败分支与正常分支判错。
  NO_ACTIVE_SESSION: "没有检测到对话",
  listPendingChanges: vi.fn(),
  approveMapChange: vi.fn(),
  rejectMapChange: vi.fn(),
  editMapChange: vi.fn(),
}));

const mockedList = vi.mocked(listPendingChanges);
const mockedApprove = vi.mocked(approveMapChange);
const mockedReject = vi.mocked(rejectMapChange);
const mockedEdit = vi.mocked(editMapChange);

function moveRow(overrides: Partial<PendingMapChangeDto> = {}): PendingMapChangeDto {
  return {
    id: 7,
    layer: 3,
    action: "add",
    parent_id: "map_z1",
    name: "冥界/渡口/石阶",
    reason: "有人来了",
    proposed_at: "2026-10-26 00:00:00",
    kind: "move",
    requested_by: "char_00000003",
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  mockedList.mockResolvedValue([]);
  mockedApprove.mockResolvedValue("ok");
  mockedReject.mockResolvedValue("ok");
  mockedEdit.mockResolvedValue("ok");
});

describe("MapApprovalPanel", () => {
  it("shows the read failure instead of claiming there is nothing to answer", async () => {
    mockedList.mockRejectedValueOnce(new Error("连接超时"));
    render(<MapApprovalPanel hasSession />);
    expect(await screen.findByText(/读取待审批事项失败/)).toBeTruthy();
    expect(screen.queryByText("当前没有待处理事项。")).toBeNull();
  });

  it("says there is nothing to answer, rather than leaving the section blank", async () => {
    mockedList.mockResolvedValue([]);
    render(<MapApprovalPanel hasSession />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("当前没有待处理事项。")).toBeTruthy();
  });

  it("says the story has not started, which is not an error", async () => {
    mockedList.mockResolvedValue([]);
    render(<MapApprovalPanel hasSession={false} />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("没有检测到对话，暂无待处理事项。")).toBeTruthy();
  });

  it("names the character who asked, and where it wants to go", async () => {
    mockedList.mockResolvedValue([moveRow()]);
    render(<MapApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText(/char_00000003 要去 冥界\/渡口\/石阶/)).toBeTruthy();
  });

  it("shows a map proposal without a character", async () => {
    mockedList.mockResolvedValue([
      moveRow({ id: 1, kind: "map", name: "洛阳", requested_by: "", layer: 2 }),
    ]);
    render(<MapApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("新增域：洛阳")).toBeTruthy();
  });

  it("approves with the id of the row", async () => {
    mockedList.mockResolvedValue([moveRow()]);
    render(<MapApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "同意" }));
    await waitFor(() => expect(mockedApprove).toHaveBeenCalledWith(7));
  });

  it("rejects with the id of the row", async () => {
    mockedList.mockResolvedValue([moveRow()]);
    render(<MapApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "拒绝" }));
    await waitFor(() => expect(mockedReject).toHaveBeenCalledWith(7));
  });

  it("edits the whole path, not one segment", async () => {
    mockedList.mockResolvedValue([moveRow()]);
    render(<MapApprovalPanel />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "编辑" }));

    // The three segments are editable, and all three are sent.
    const realm = await screen.findByPlaceholderText("界");
    const scene = await screen.findByPlaceholderText("场");
    fireEvent.change(realm, { target: { value: "冥界" } });
    fireEvent.change(scene, { target: { value: "岸边" } });

    fireEvent.click(screen.getByRole("button", { name: "按此批准" }));
    await waitFor(() =>
      expect(mockedEdit).toHaveBeenCalledWith(7, "冥界", "渡口", "岸边"),
    );
  });

  it("does not treat a missing session as an error", async () => {
    mockedList.mockRejectedValue("没有检测到对话");
    render(<MapApprovalPanel hasSession={false} />);
    await waitFor(() => expect(mockedList).toHaveBeenCalled());
    expect(await screen.findByText("没有检测到对话，暂无待处理事项。")).toBeTruthy();
  });
});
