import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act, fireEvent, waitFor } from "@testing-library/react";
import { MemoryBrowser } from "./MemoryBrowser";
import { invoke } from "@tauri-apps/api/core";
import type { MemoryDto } from "../types/MemoryDto";

// Mock Tauri invoke
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

const defaultMemories: MemoryDto[] = [
  {
    id: "mem-001",
    content: "Likes coffee",
    category: "preference",
    created_at: "rev1",
    revision: 1,
  },
  {
    id: "mem-002",
    content: "Afraid of spiders",
    category: "fear",
    created_at: "rev1",
    revision: 1,
  },
];

describe("MemoryBrowser", () => {
  beforeEach(() => {
    vi.clearAllMocks();

    // Default: return a populated list
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_memories") return Promise.resolve(defaultMemories);
      return Promise.resolve(null);
    });
  });

  it("renders loading state initially", () => {
    render(<MemoryBrowser characterId="char-001" />);
    expect(screen.getByText("加载中…")).toBeDefined();
  });

  it("loads and displays memory list on mount", async () => {
    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
      expect(screen.getByText("Afraid of spiders")).toBeDefined();
    });

    expect(mockedInvoke).toHaveBeenCalledWith("get_memories", {
      characterId: "char-001",
      sessionId: undefined,
    });
  });

  it("passes sessionId to get_memories when provided", async () => {
    render(<MemoryBrowser characterId="char-001" sessionId="sess-42" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    expect(mockedInvoke).toHaveBeenCalledWith("get_memories", {
      characterId: "char-001",
      sessionId: "sess-42",
    });
  });

  it("shows empty state when no memories", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_memories") return Promise.resolve([]);
      return Promise.resolve(null);
    });

    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText(/暂无记忆/)).toBeDefined();
    });
  });

  it("shows error when get_memories fails", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_memories")
        return Promise.reject(new Error("store unavailable"));
      return Promise.resolve(null);
    });

    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText(/store unavailable/)).toBeDefined();
    });
  });

  it("shows category and revision for each memory", async () => {
    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText(/preference · rev1/)).toBeDefined();
      expect(screen.getByText(/fear · rev1/)).toBeDefined();
    });
  });

  it("shows edit button for each memory", async () => {
    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      const editButtons = screen.getAllByText("编辑");
      expect(editButtons.length).toBe(2);
    });
  });

  it("enters edit mode when edit button is clicked", async () => {
    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    const editButtons = screen.getAllByText("编辑");
    await act(async () => {
      fireEvent.click(editButtons[0]);
    });

    // The content should now be in an editable textarea
    const textarea = screen.getByDisplayValue("Likes coffee");
    expect(textarea).toBeDefined();

    // Save and cancel buttons should appear
    expect(screen.getByText("取消")).toBeDefined();
    expect(screen.getByText("保存")).toBeDefined();
  });

  it("cancels edit mode without calling update_memory", async () => {
    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    const editButtons = screen.getAllByText("编辑");
    await act(async () => {
      fireEvent.click(editButtons[0]);
    });

    await act(async () => {
      fireEvent.click(screen.getByText("取消"));
    });

    expect(screen.queryByDisplayValue("Likes coffee")).toBeNull();
    expect(mockedInvoke).not.toHaveBeenCalledWith(
      "update_memory",
      expect.anything()
    );
  });

  it("calls update_memory with edited content and reloads", async () => {
    // First call returns the original list; after edit, return updated revision
    let callCount = 0;
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_memories") {
        callCount++;
        if (callCount === 1) return Promise.resolve(defaultMemories);
        // After edit: revision bumped to 2, content updated
        return Promise.resolve([
          {
            id: "mem-001",
            content: "Likes tea, not coffee",
            category: "preference",
            created_at: "rev2",
            revision: 2,
          },
          defaultMemories[1],
        ]);
      }
      if (cmd === "update_memory") return Promise.resolve(undefined);
      return Promise.resolve(null);
    });

    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    // Click edit on first memory
    const editButtons = screen.getAllByText("编辑");
    await act(async () => {
      fireEvent.click(editButtons[0]);
    });

    // Modify the textarea content
    const textarea = screen.getByDisplayValue("Likes coffee");
    await act(async () => {
      fireEvent.change(textarea, {
        target: { value: "Likes tea, not coffee" },
      });
    });

    // Click save
    await act(async () => {
      fireEvent.click(screen.getByText("保存"));
    });

    // update_memory should be called with the new content
    expect(mockedInvoke).toHaveBeenCalledWith("update_memory", {
      memoryId: "mem-001",
      content: "Likes tea, not coffee",
      reason: "manual edit",
    });

    // After save, the list should reload with the updated revision
    await waitFor(() => {
      expect(screen.getByText("Likes tea, not coffee")).toBeDefined();
      expect(screen.getByText(/rev2/)).toBeDefined();
    });
  });

  it("shows error when update_memory fails", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_memories") return Promise.resolve(defaultMemories);
      if (cmd === "update_memory")
        return Promise.reject(new Error("revision failed"));
      return Promise.resolve(null);
    });

    render(<MemoryBrowser characterId="char-001" />);

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    const editButtons = screen.getAllByText("编辑");
    await act(async () => {
      fireEvent.click(editButtons[0]);
    });

    await act(async () => {
      fireEvent.click(screen.getByText("保存"));
    });

    await waitFor(() => {
      expect(screen.getByText(/revision failed/)).toBeDefined();
    });
  });

  it("does not render when characterId is empty", async () => {
    render(<MemoryBrowser characterId="" />);

    // invoke should not be called; nothing renders
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(mockedInvoke).not.toHaveBeenCalledWith(
      "get_memories",
      expect.anything()
    );
  });

  it("refreshes when refreshKey changes", async () => {
    const { rerender } = render(
      <MemoryBrowser characterId="char-001" refreshKey={0} />
    );

    await waitFor(() => {
      expect(screen.getByText("Likes coffee")).toBeDefined();
    });

    expect(mockedInvoke).toHaveBeenCalledTimes(1);

    rerender(<MemoryBrowser characterId="char-001" refreshKey={1} />);

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledTimes(2);
    });
  });
});
