import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { JobQueuePanel } from "./JobQueuePanel";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn, type Event, type EventCallback } from "@tauri-apps/api/event";
import type { BgJobOutcomeDto } from "../types/TauriEvents";

// Mock Tauri invoke
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// Mock the Tauri event API — the panel is event-driven via bg-job-outcome.
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);
const unlistenMock: UnlistenFn = () => {};

const defaultStats = {
  pending: 0,
  running: 0,
  failed: 0,
  done: 0,
};

const defaultJob: BgJobOutcomeDto = {
  job_id: "job-001",
  kind: "write_done",
  status: "done",
  retry_count: 0,
  next_retry_at: null,
  error_redacted: null,
};

describe("JobQueuePanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockedListen.mockResolvedValue(unlistenMock);

    // Default: no stats, no jobs
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve([]);
      return Promise.resolve([]);
    });
  });

  it("renders nothing when no jobs and no stats", () => {
    const { container } = render(<JobQueuePanel />);
    expect(container.firstChild).toBeNull();
  });

  it("renders empty state message when stats exist but no jobs", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve({ ...defaultStats, pending: 2 });
      if (cmd === "get_recent_outcomes") return Promise.resolve([]);
      return Promise.resolve([]);
    });
    render(<JobQueuePanel />);
    // Wait for async invoke to resolve
    await screen.findByText("暂无后台任务");
  });

  it("displays job history when outcomes are returned", async () => {
    const jobs: BgJobOutcomeDto[] = [
      { ...defaultJob, job_id: "job-001", kind: "write_done", status: "done" },
      { ...defaultJob, job_id: "job-002", kind: "state_trouble", status: "trouble", retry_count: 2, error_redacted: "state_trouble" },
    ];
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve({ ...defaultStats, done: 1, failed: 1 });
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_done");
    expect(screen.getByText("state_trouble")).toBeDefined();
  });

  it("shows queue stats summary", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve({ pending: 3, running: 1, failed: 2, done: 10 });
      if (cmd === "get_recent_outcomes") return Promise.resolve([]);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText(/pending: 3/);
    expect(screen.getByText(/running: 1/)).toBeDefined();
    expect(screen.getByText(/failed: 2/)).toBeDefined();
    expect(screen.getByText(/done: 10/)).toBeDefined();
  });

  it("shows retry button for failed jobs", async () => {
    const jobs: BgJobOutcomeDto[] = [
      { ...defaultJob, job_id: "job-001", kind: "write_trouble", status: "trouble", retry_count: 1, error_redacted: "write_trouble" },
    ];
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_trouble");

    // Expand the job card
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);

    // Retry button should be visible
    const retryBtn = screen.getByText("↻ 重试");
    expect(retryBtn).toBeDefined();
  });

  it("calls retry_job when retry button is clicked", async () => {
    const jobs: BgJobOutcomeDto[] = [
      { ...defaultJob, job_id: "job-001", kind: "write_trouble", status: "trouble", retry_count: 1, error_redacted: "write_trouble" },
    ];
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      if (cmd === "retry_job") return Promise.resolve(undefined);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_trouble");

    // Expand the job card
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);

    // Click retry
    const retryBtn = screen.getByText("↻ 重试");
    fireEvent.click(retryBtn);

    expect(mockedInvoke).toHaveBeenCalledWith("retry_job", { jobId: "job-001" });
  });

  it("does not show retry button for done jobs", async () => {
    const jobs: BgJobOutcomeDto[] = [
      { ...defaultJob, job_id: "job-001", kind: "write_done", status: "done" },
    ];
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_done");

    // Expand the job card
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);

    // Retry button should NOT be visible
    expect(screen.queryByText("↻ 重试")).toBeNull();
  });

  it("limits job history to 20 entries", async () => {
    const jobs: BgJobOutcomeDto[] = Array.from({ length: 25 }, (_, i) => ({
      ...defaultJob,
      job_id: `job-${String(i).padStart(3, "0")}`,
      kind: `kind_${i}`,
    }));
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText(/最近任务 \(20\)/);
  });

  it("shows job details when expanded", async () => {
    const jobs: BgJobOutcomeDto[] = [
      {
        ...defaultJob,
        job_id: "job-001",
        kind: "write_trouble",
        status: "trouble",
        retry_count: 3,
        next_retry_at: "2026-10-12T10:00:00Z",
        error_redacted: "write_trouble",
      },
    ];
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve(jobs);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_trouble");

    // Expand the job card
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);

    // Details should be visible
    expect(screen.getByText(/Job ID:/)).toBeDefined();
    expect(screen.getByText(/Retries:/)).toBeDefined();
    expect(screen.getByText(/Next retry:/)).toBeDefined();
    expect(screen.getByText(/Error:/)).toBeDefined();
  });

  it("refreshes job list on a bg-job-outcome event", async () => {
    // Capture the event callback the hook hands to `listen`. Real timers are
    // fine here — the hook no longer owns a debounce timer for the panel.
    const listeners: EventCallback<BgJobOutcomeDto>[] = [];
    mockedListen.mockImplementation((_event, callback) => {
      listeners.push(callback as EventCallback<BgJobOutcomeDto>);
      return Promise.resolve(unlistenMock);
    });

    let outcomesCalls = 0;
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") {
        outcomesCalls++;
        return Promise.resolve(
          outcomesCalls === 1
            ? []
            : [{ ...defaultJob, job_id: "job-new", kind: "new_job", status: "done" }],
        );
      }
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);

    // Mount refresh finds an empty queue.
    await screen.findByText("暂无后台任务");
    await vi.waitFor(() => expect(listeners.length).toBeGreaterThan(0));

    // A bg-job-outcome event is the trigger now, not a 500ms timer.
    listeners[0]!({
      event: "bg-job-outcome",
      id: 1,
      payload: { ...defaultJob, job_id: "job-new", kind: "new_job", status: "done" },
    } as Event<BgJobOutcomeDto>);

    await screen.findByText("new_job");
    expect(listeners.length).toBe(1);
  });

  it("updates existing job after a bg-job-outcome event", async () => {
    const listeners: EventCallback<BgJobOutcomeDto>[] = [];
    mockedListen.mockImplementation((_event, callback) => {
      listeners.push(callback as EventCallback<BgJobOutcomeDto>);
      return Promise.resolve(unlistenMock);
    });
    const fireOutcome = () =>
      listeners[0]!({
        event: "bg-job-outcome",
        id: 1,
        payload: { ...defaultJob, job_id: "job-001", kind: "write_done", status: "done", retry_count: 1 },
      } as Event<BgJobOutcomeDto>);

    let outcomesCallCount = 0;
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") {
        outcomesCallCount++;
        if (outcomesCallCount === 1) {
          return Promise.resolve([
            { ...defaultJob, job_id: "job-001", kind: "write_trouble", status: "trouble", retry_count: 1, error_redacted: "error1" },
          ]);
        }
        return Promise.resolve([
          { ...defaultJob, job_id: "job-001", kind: "write_trouble", status: "trouble", retry_count: 2, error_redacted: "error2" },
        ]);
      }
      if (cmd === "retry_job") return Promise.resolve(undefined);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_trouble");
    await vi.waitFor(() => expect(listeners.length).toBeGreaterThan(0));

    // Expand to see retry count
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);
    expect(screen.getByText("1")).toBeDefined();

    // Click retry → handleRetry calls invoke('retry_job') then refreshes.
    const retryBtn = screen.getByText("↻ 重试");
    fireEvent.click(retryBtn);
    fireOutcome();

    // Retry count should update to 2 (event-driven refresh, no 500ms wait).
    await vi.waitFor(() => expect(screen.getByText("2")).toBeDefined());
  });
});
