import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { RightSidebar } from "./RightSidebar";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

const emptyHeartbeat = {
  lanes: [
    { lane: "write", state: "inactive", queue_depth: 0, head_pending_ms: 0, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
    { lane: "director", state: "inactive", queue_depth: 0, head_pending_ms: 0, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
    { lane: "state", state: "inactive", queue_depth: 0, head_pending_ms: 0, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
  ],
  total_anomalies: 0,
};

const oneItemInbox = {
  items: [
    {
      id: "job:7",
      kind: "task_failed" as const,
      title: "后台任务 7 失败",
      target_character: null,
      age_ms: 300_000,
      anchor: null,
      actions: [
        { id: "retry", label: "重试" },
        { id: "abandon", label: "放弃" },
      ],
    },
  ],
  total_open: 1,
};

function mockBackend(inbox: unknown, heartbeat: unknown = emptyHeartbeat) {
  mockedInvoke.mockImplementation((cmd: string) => {
    if (cmd === "get_action_inbox") return Promise.resolve(inbox);
    if (cmd === "get_heartbeat") return Promise.resolve(heartbeat);
    if (cmd === "resolve_action") return Promise.resolve("已重试任务 7");
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

// No jest-dom matcher setup in this project (managed by vite.config's test
// block), so presence is asserted through testing-library's query helpers.
const present = (text: string) => screen.queryByText(text) !== null;

describe("RightSidebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders only the heartbeat when the inbox is empty", async () => {
    mockBackend({ items: [], total_open: 0 });
    const { container } = render(<RightSidebar />);

    await waitFor(() => expect(present("记忆提取")).toBe(true));
    // The inbox eyebrow is absent rather than rendered empty — an empty inbox
    // must not occupy space (FORM-1-IMPL-PLAN §五之三).
    expect(present("需要你处理")).toBe(false);
    expect(container.querySelectorAll("aside > div").length).toBe(1);
  });

  it("renders an inbox card with both actions when items exist", async () => {
    mockBackend(oneItemInbox);
    render(<RightSidebar />);

    await waitFor(() => expect(present("需要你处理")).toBe(true));
    expect(present("后台任务 7 失败")).toBe(true);
    // 300s → 5 minutes, the coarse age label
    expect(present("5 分钟前")).toBe(true);
    expect(present("重试")).toBe(true);
    expect(present("放弃")).toBe(true);
  });

  it("submits resolve_action with the item id and the chosen action def", async () => {
    mockBackend(oneItemInbox);
    render(<RightSidebar />);

    fireEvent.click(await screen.findByText("重试"));

    await waitFor(() =>
      expect(mockedInvoke).toHaveBeenCalledWith("resolve_action", {
        actionId: "job:7",
        actionDefId: "retry",
      }),
    );
  });

  it("shows the three heartbeat lanes with queue captions", async () => {
    mockBackend({ items: [], total_open: 0 }, {
      lanes: [
        { lane: "write", state: "working", queue_depth: 2, head_pending_ms: 4000, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
        { lane: "director", state: "idle", queue_depth: 0, head_pending_ms: 0, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
        { lane: "state", state: "degraded", queue_depth: 0, head_pending_ms: 0, last_call_at_ms: 0, error_count: 0, last_outcomes: [] },
      ],
      total_anomalies: 1,
    });

    render(<RightSidebar />);

    await waitFor(() => expect(present("记忆提取")).toBe(true));
    expect(present("导演")).toBe(true);
    expect(present("世界状态")).toBe(true);
    // queue depth + backoff, exactly as the mockup's `队列 2 · 退避 4s`
    expect(present("队列 2 · 退避 4s")).toBe(true);
    expect(present("⚠ 1 项异常")).toBe(true);
  });

  it("stays quiet when the backend refuses — a refused reading is not a broken rail", async () => {
    mockedInvoke.mockImplementation(() => Promise.reject(new Error("No active chat session")));
    render(<RightSidebar />);

    // The heartbeat block is permanent; with no session it degrades to
    // inactive lanes rather than erroring out.
    await waitFor(() => expect(present("记忆提取")).toBe(true));
    expect(present("需要你处理")).toBe(false);
    expect(present("运行正常")).toBe(true);
  });
});
