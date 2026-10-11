import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { useTauriEvent } from "./useTauriEvent";
import { listen, type UnlistenFn, type Event, type EventCallback } from "@tauri-apps/api/event";

// Mock the Tauri event API
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedListen = vi.mocked(listen);

describe("useTauriEvent", () => {
  let unlistenMock: UnlistenFn;

  beforeEach(() => {
    unlistenMock = vi.fn();
    mockedListen.mockResolvedValue(unlistenMock);
  });

  afterEach(() => {
    vi.clearAllMocks();
  });

  it("subscribes to the event on mount", () => {
    const handler = vi.fn();
    renderHook(() => useTauriEvent("test-event", handler));

    expect(mockedListen).toHaveBeenCalledTimes(1);
    expect(mockedListen).toHaveBeenCalledWith(
      "test-event",
      expect.any(Function)
    );
  });

  it("calls the handler with the event payload", async () => {
    const handler = vi.fn();
    const payload = { data: "hello" };

    // Capture the callback that listen receives
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    renderHook(() => useTauriEvent("test-event", handler));

    // Wait for the then to resolve
    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    capturedCallback!({ event: "test-event", id: 1, payload } as Event<unknown>);

    expect(handler).toHaveBeenCalledWith(payload);
  });

  it("calls the latest handler (ref pattern)", async () => {
    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    const handler1 = vi.fn();
    const handler2 = vi.fn();

    const { rerender } = renderHook(
      ({ handler }) => useTauriEvent("test-event", handler),
      { initialProps: { handler: handler1 } }
    );

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    rerender({ handler: handler2 });
    capturedCallback!({ event: "test-event", id: 1, payload: { value: 42 } } as Event<unknown>);

    expect(handler1).not.toHaveBeenCalled();
    expect(handler2).toHaveBeenCalledWith({ value: 42 });
  });

  it("unlistens on unmount", async () => {
    const handler = vi.fn();

    let capturedCallback: EventCallback<unknown> | undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });

    const { unmount } = renderHook(() => useTauriEvent("test-event", handler));

    await vi.waitFor(() => {
      expect(capturedCallback).toBeDefined();
    });

    unmount();

    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("re-subscribes when the event name changes", async () => {
    const handler = vi.fn();

    const { rerender } = renderHook(
      ({ event }) => useTauriEvent(event, handler),
      { initialProps: { event: "event-a" } }
    );

    rerender({ event: "event-b" });

    await vi.waitFor(() => {
      expect(mockedListen).toHaveBeenCalledTimes(2);
    });

    expect(mockedListen).toHaveBeenNthCalledWith(
      1,
      "event-a",
      expect.any(Function)
    );
    expect(mockedListen).toHaveBeenNthCalledWith(
      2,
      "event-b",
      expect.any(Function)
    );
  });

  it("does not throw when listen fails", async () => {
    const handler = vi.fn();
    mockedListen.mockRejectedValue(new Error("Tauri not available"));

    // Should not throw
    expect(() => renderHook(() => useTauriEvent("test-event", handler))).not.toThrow();
  });
});
