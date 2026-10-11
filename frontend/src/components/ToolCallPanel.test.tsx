import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import { ToolCallPanel } from "./ToolCallPanel";
import { useTauriEvent } from "../hooks/useTauriEvent";
import type { ToolCallEvent, ToolCallMeta } from "../types/TauriEvents";

// Mock useTauriEvent
vi.mock("../hooks/useTauriEvent", () => ({
  useTauriEvent: vi.fn(),
}));

const mockedUseTauriEvent = vi.mocked(useTauriEvent);

// Helper: capture the handler passed to useTauriEvent
let capturedHandler: ((payload: ToolCallEvent) => void) | undefined;

function mockToolCallEvent(calls: ToolCallMeta[]) {
  capturedHandler?.({ turn_id: "test-turn", calls });
}

const defaultCall: ToolCallMeta = {
  name: "search_memory",
  arguments: { query: "test" },
  result: "found 3 memories",
  success: true,
};

describe("ToolCallPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    capturedHandler = undefined;

    mockedUseTauriEvent.mockImplementation((_event, handler) => {
      capturedHandler = handler as (payload: ToolCallEvent) => void;
    });
  });

  it("renders empty state when no tool calls received", () => {
    render(<ToolCallPanel />);
    expect(screen.getByText("暂无工具调用")).toBeDefined();
  });

  it("displays current tool calls when event received", () => {
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([defaultCall]);
    });
    // Tool name appears in both current and history sections
    expect(screen.getAllByText("search_memory").length).toBeGreaterThan(0);
    expect(screen.getAllByText("✓").length).toBeGreaterThan(0);
  });

  it("displays failure indicator for failed calls", () => {
    const failedCall: ToolCallMeta = { ...defaultCall, name: "bad_tool", success: false, result: "error" };
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([failedCall]);
    });
    expect(screen.getAllByText("bad_tool").length).toBeGreaterThan(0);
    expect(screen.getAllByText("✗").length).toBeGreaterThan(0);
  });

  it("accumulates history across multiple events", () => {
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([defaultCall]);
    });
    act(() => {
      mockToolCallEvent([{ ...defaultCall, name: "second_tool" }]);
    });
    // History section should show both calls
    expect(screen.getByText(/历史/)).toBeDefined();
    expect(screen.getAllByText("search_memory").length).toBeGreaterThan(0);
    expect(screen.getAllByText("second_tool").length).toBeGreaterThan(0);
  });

  it("limits history to 20 entries", () => {
    render(<ToolCallPanel />);
    // Send 25 calls in one event
    const calls: ToolCallMeta[] = Array.from({ length: 25 }, (_, i) => ({
      ...defaultCall,
      name: `tool_${i}`,
    }));
    act(() => {
      mockToolCallEvent(calls);
    });
    // History header shows 20 (the limit)
    expect(screen.getByText(/历史 \(20\)/)).toBeDefined();
  });

  it("shows current calls section when there are active calls", () => {
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([defaultCall, { ...defaultCall, name: "other_tool" }]);
    });
    expect(screen.getByText(/当前执行/)).toBeDefined();
  });

  it("does not show current calls section when no active calls", () => {
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([]);
    });
    expect(screen.queryByText(/当前执行/)).toBeNull();
  });

  it("collapses history by default", () => {
    render(<ToolCallPanel />);
    act(() => {
      mockToolCallEvent([defaultCall]);
    });
    // History section exists but is collapsed (inside <details>)
    const historySummary = screen.getByText(/历史/);
    expect(historySummary).toBeDefined();
    // The summary element is inside a <details> that's not open
    const details = historySummary.closest("details");
    expect(details?.open).toBe(false);
  });
});
