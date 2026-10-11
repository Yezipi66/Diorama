import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act, fireEvent } from "@testing-library/react";
import { JobQueuePanel } from "./JobQueuePanel";
import { useTauriEvent } from "../hooks/useTauriEvent";
import { invoke } from "@tauri-apps/api/core";
import type { BgJobOutcomeEvent, BgJobOutcomeDto } from "../types/TauriEvents";

// Mock useTauriEvent
vi.mock("../hooks/useTauriEvent", () => ({
  useTauriEvent: vi.fn(),
}));

// Mock Tauri invoke
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedUseTauriEvent = vi.mocked(useTauriEvent);
const mockedInvoke = vi.mocked(invoke);

// Helper: capture the handler passed to useTauriEvent
let capturedHandler: ((payload: BgJobOutcomeEvent) => void) | undefined;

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
    capturedHandler = undefined;

    mockedUseTauriEvent.mockImplementation((_event, handler) => {
      capturedHandler = handler as (payload: BgJobOutcomeEvent) => void;
    });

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

  it("updates job list when bg-job-outcome event is received", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_queue_stats") return Promise.resolve(defaultStats);
      if (cmd === "get_recent_outcomes") return Promise.resolve([defaultJob]);
      return Promise.resolve([]);
    });

    render(<JobQueuePanel />);
    await screen.findByText("write_done");

    // Simulate a new outcome event
    act(() => {
      capturedHandler?.({
        job_id: "job-002",
        kind: "state_evaluated",
        status: "done",
        retry_count: 0,
        next_retry_at: null,
        error_redacted: null,
      });
    });

    expect(screen.getByText("state_evaluated")).toBeDefined();
  });

  it("updates existing job when event matches job_id", async () => {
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

    // Simulate an update to the same job
    act(() => {
      capturedHandler?.({
        job_id: "job-001",
        kind: "write_done",
        status: "trouble",
        retry_count: 1,
        next_retry_at: "2026-10-12T10:00:00Z",
        error_redacted: "write_trouble",
      });
    });

    // The job should now show trouble status (expand to see details)
    const expandBtn = screen.getByText("▶");
    fireEvent.click(expandBtn);
    expect(screen.getByText("write_trouble")).toBeDefined();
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
});
