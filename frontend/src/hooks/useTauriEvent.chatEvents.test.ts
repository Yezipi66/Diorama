import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { useTauriEvent } from "./useTauriEvent";
import { listen, type UnlistenFn, type Event, type EventCallback } from "@tauri-apps/api/event";

// Mock the Tauri event API
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedListen = vi.mocked(listen);

/**
 * Tests for the new chat-output, llm-status, and world-state event types.
 * These verify that useTauriEvent correctly subscribes to and dispatches
 * the new events emitted by the Tauri main process from stdout parsing.
 */
describe("useTauriEvent with new event types", () => {
  let unlistenMock: UnlistenFn;

  beforeEach(() => {
    unlistenMock = vi.fn();
    mockedListen.mockResolvedValue(unlistenMock);
  });

  afterEach(() => {
    vi.clearAllMocks();
  });

  it("subscribes to chat-output event", () => {
    const handler = vi.fn();
    renderHook(() => useTauriEvent("chat-output", handler));

    expect(mockedListen).toHaveBeenCalledTimes(1);
    expect(mockedListen).toHaveBeenCalledWith(
      "chat-output",
      expect.any(Function)
    );
  });

  it("subscribes to llm-status event", () => {
    const handler = vi.fn();
    renderHook(() => useTauriEvent("llm-status", handler));

    expect(mockedListen).toHaveBeenCalledTimes(1);
    expect(mockedListen).toHaveBeenCalledWith(
      "llm-status",
      expect.any(Function)
    );
  });

  it("subscribes to world-state event", () => {
    const handler = vi.fn();
    renderHook(() => useTauriEvent("world-state", handler));

    expect(mockedListen).toHaveBeenCalledTimes(1);
    expect(mockedListen).toHaveBeenCalledWith(
      "world-state",
      expect.any(Function)
    );
  });

  it("dispatches chat-output payload with text and character_name", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("chat-output", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    const payload = {
      text: "你好，世界",
      character_name: "陆迟",
      turn_id: "turn_001",
    };
    capturedCallback!({ event: "chat-output", id: 1, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("dispatches chat-output with null character_name for system messages", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("chat-output", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    const payload = {
      text: "场景转换",
      character_name: null,
      turn_id: null,
    };
    capturedCallback!({ event: "chat-output", id: 2, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("dispatches llm-status payload with status fields", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("llm-status", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    const payload = {
      name: "Chat LLM",
      status: "working",
      queue_depth: 0,
      last_call: null,
      error_count: 0,
    };
    capturedCallback!({ event: "llm-status", id: 3, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("dispatches world-state payload with characters array", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("world-state", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    const payload = {
      scene: "青云镇",
      chapter: "第一章",
      characters: [
        {
          name: "陆迟 (char_00000113)",
          location: "realm:zone:青云镇:广场",
          health: "正常",
        },
      ],
    };
    capturedCallback!({ event: "world-state", id: 4, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("stops listening on unmount for each new event type", async () => {
    const handler = vi.fn();

    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    const { unmount } = renderHook(() => useTauriEvent("chat-output", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    unmount();

    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("handles rapid sequential events correctly", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("llm-status", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    // Simulate rapid LLM status changes
    const statuses = [
      { name: "Chat LLM", status: "working", queue_depth: 0, last_call: null, error_count: 0 },
      { name: "Chat LLM", status: "idle", queue_depth: 0, last_call: null, error_count: 0 },
      { name: "Director", status: "working", queue_depth: 0, last_call: null, error_count: 0 },
    ];

    for (let i = 0; i < statuses.length; i++) {
      capturedCallback!({ event: "llm-status", id: i + 1, payload: statuses[i] } as Event<unknown>);
    }

    expect(handler).toHaveBeenCalledTimes(3);
    expect(handler).toHaveBeenNthCalledWith(1, statuses[0]);
    expect(handler).toHaveBeenNthCalledWith(2, statuses[1]);
    expect(handler).toHaveBeenNthCalledWith(3, statuses[2]);
  });

  it("handles world-state event with empty characters", async () => {
    const handler = vi.fn();
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("world-state", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    const payload = {
      scene: "",
      chapter: "",
      characters: [],
    };
    capturedCallback!({ event: "world-state", id: 5, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("switches between event types correctly", async () => {
    const handler = vi.fn();

    mockedListen.mockImplementation((_event, _callback) => {
      return Promise.resolve(unlistenMock);
    });

    const { rerender } = renderHook(
      ({ event }) => useTauriEvent(event, handler),
      { initialProps: { event: "chat-output" } }
    );

    rerender({ event: "llm-status" });
    rerender({ event: "world-state" });

    await vi.waitFor(() => {
      expect(mockedListen).toHaveBeenCalledTimes(3);
    });

    expect(mockedListen).toHaveBeenNthCalledWith(1, "chat-output", expect.any(Function));
    expect(mockedListen).toHaveBeenNthCalledWith(2, "llm-status", expect.any(Function));
    expect(mockedListen).toHaveBeenNthCalledWith(3, "world-state", expect.any(Function));
  });
});
