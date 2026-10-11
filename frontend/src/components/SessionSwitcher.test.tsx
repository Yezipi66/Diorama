import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { SessionSwitcher } from "./SessionSwitcher";
import type { SessionSummary } from "./SessionSwitcher";

const sampleSessions: SessionSummary[] = [
  { session_id: "story_00000001", turn_count: 5, last_active: "2026-10-12T10:00:00Z" },
  { session_id: "story_00000002", turn_count: 3, last_active: "2026-10-12T09:00:00Z" },
  { session_id: "story_00000003", turn_count: 0, last_active: null },
];

describe("SessionSwitcher", () => {
  it("renders loading state when loading prop is true", () => {
    render(<SessionSwitcher sessions={[]} loading={true} />);
    expect(screen.getByText("加载会话...")).toBeDefined();
  });

  it("renders nothing when loading is false and only one session exists", () => {
    const { container } = render(
      <SessionSwitcher
        sessions={[{ session_id: "story_00000001", turn_count: 5, last_active: null }]}
        loading={false}
      />
    );
    expect(container.firstChild).toBeNull();
  });

  it("renders nothing when no sessions exist", () => {
    const { container } = render(<SessionSwitcher sessions={[]} loading={false} />);
    expect(container.firstChild).toBeNull();
  });

  it("shows session list with turn count and last active", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" sessions={sampleSessions} loading={false} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText(/5 轮/)).toBeDefined();
    expect(screen.getAllByText(/2026-10-12/).length).toBeGreaterThan(0);
  });

  it("marks empty session with 空", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" sessions={sampleSessions} loading={false} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText("空")).toBeDefined();
  });

  it("shows 空会话 label for zero-turn sessions", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" sessions={sampleSessions} loading={false} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText("空会话")).toBeDefined();
  });

  it("calls onSwitchSession when a different session is clicked", async () => {
    const onSwitchSession = vi.fn();
    render(
      <SessionSwitcher
        currentSessionId="story_00000001"
        onSwitchSession={onSwitchSession}
        sessions={sampleSessions}
        loading={false}
      />
    );
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    const target = await screen.findByText("story_00000002");
    fireEvent.click(target);
    expect(onSwitchSession).toHaveBeenCalledWith("story_00000002");
  });

  it("does not call onSwitchSession when current session is clicked", async () => {
    const onSwitchSession = vi.fn();
    render(
      <SessionSwitcher
        currentSessionId="story_00000001"
        onSwitchSession={onSwitchSession}
        sessions={sampleSessions}
        loading={false}
      />
    );
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    const items = screen.getAllByText("story_00000001");
    fireEvent.click(items[1]);
    expect(onSwitchSession).not.toHaveBeenCalled();
  });

  it("highlights current session in dropdown", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" sessions={sampleSessions} loading={false} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    const items = screen.getAllByText("story_00000001");
    expect(items.length).toBeGreaterThan(1);
  });

  it("shows 选择会话 when no current session matches", async () => {
    render(<SessionSwitcher currentSessionId="nonexistent" sessions={sampleSessions} loading={false} />);
    await screen.findByText("选择会话");
  });

  it("toggles dropdown on click", async () => {
    render(<SessionSwitcher currentSessionId="story_00000001" sessions={sampleSessions} loading={false} />);
    const toggle = await screen.findByText("story_00000001");
    fireEvent.click(toggle);
    expect(screen.getByText("story_00000002")).toBeDefined();
    expect(screen.getByText("story_00000003")).toBeDefined();
  });
});
