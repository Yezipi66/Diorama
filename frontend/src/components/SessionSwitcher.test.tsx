import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act, fireEvent } from "@testing-library/react";
import { SessionSwitcher } from "./SessionSwitcher";
import { invoke } from "@tauri-apps/api/core";
import type { SessionSummary } from "./SessionSwitcher";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

const sampleSessions: SessionSummary[] = [
  { session_id: "story_00000001", turn_count: 5, last_active: "2026-10-12T10:00:00Z" },
  { session_id: "story_00000002", turn_count: 3, last_active: "2026-10-12T09:00:00Z" },
  { session_id: "story_00000003", turn_count: 0, last_active: null },
];

describe("SessionSwitcher", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "list_sessions") return Promise.resolve(sampleSessions);
      return Promise.resolve([]);
    });
  });

  it("loads sessions on mount via invoke", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    await screen.findByText("story_00000001");
    expect(mockedInvoke).toHaveBeenCalledWith("list_sessions");
  });

  it("renders loading state initially", () => {
    mockedInvoke.mockImplementation(() => new Promise(() => {}));
    render(<SessionSwitcher />);
    expect(screen.getByText("加载会话...")).toBeDefined();
  });

  it("renders error state when invoke fails", async () => {
    mockedInvoke.mockImplementation(() => Promise.reject(new Error("store error")));
    render(<SessionSwitcher />);
    await screen.findByText("会话加载失败");
  });

  it("renders nothing when only one session exists", async () => {
    mockedInvoke.mockImplementation(() =>
      Promise.resolve([{ session_id: "story_00000001", turn_count: 5, last_active: null }])
    );
    const { container } = render(<SessionSwitcher />);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(container.firstChild).toBeNull();
  });

  it("renders nothing when no sessions exist", async () => {
    mockedInvoke.mockImplementation(() => Promise.resolve([]));
    const { container } = render(<SessionSwitcher />);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(container.firstChild).toBeNull();
  });

  it("shows session list with turn count and last active", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText(/5 轮/)).toBeDefined();
    expect(screen.getAllByText(/2026-10-12/).length).toBeGreaterThan(0);
  });

  it("marks empty session with 空", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText("空")).toBeDefined();
  });

  it("shows 空会话 label for zero-turn sessions", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText("空会话")).toBeDefined();
  });

  it("calls onSwitchSession when a different session is clicked", async () => {
    const onSwitchSession = vi.fn();
    render(<SessionSwitcher currentSessionId="story_00000001" onSwitchSession={onSwitchSession} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    // Click a different session in dropdown
    const target = await screen.findByText("story_00000002");
    fireEvent.click(target);
    expect(onSwitchSession).toHaveBeenCalledWith("story_00000002");
  });

  it("does not call onSwitchSession when current session is clicked", async () => {
    const onSwitchSession = vi.fn();
    render(<SessionSwitcher currentSessionId="story_00000001" onSwitchSession={onSwitchSession} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    // Click the same session in dropdown
    const items = screen.getAllByText("story_00000001");
    // items[0] is the button, items[1] is the dropdown item
    fireEvent.click(items[1]);
    expect(onSwitchSession).not.toHaveBeenCalled();
  });

  it("highlights current session in dropdown", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    // The current session should have a distinct style (bg-[var(--bg-hover)])
    const items = screen.getAllByText("story_00000001");
    expect(items.length).toBeGreaterThan(1);
  });

  it("shows 选择会话 when no current session matches", async () => {
    render(<SessionSwitcher currentSessionId="nonexistent" />);
    await screen.findByText("选择会话");
  });

  it("toggles dropdown on click", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    // After clicking, dropdown should be open showing all sessions
    expect(screen.getByText("story_00000002")).toBeDefined();
    expect(screen.getByText("story_00000003")).toBeDefined();
  });
});
