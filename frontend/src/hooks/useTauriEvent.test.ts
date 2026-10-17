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

  /**
   * `listen()` 是异步的：effect 结束（卸载，或事件名变了）时它的 promise 可能
   * 还没回来，那一刻没有 unlisten 可调。这时「这一轮」必须记住自己已经结束 ——
   * 否则 promise 回来时会把订阅留下，事件于是被处理两次。
   *
   * 之前这里用一个共享的 `mountedRef` 记挂载状态，它区分不出「我这一轮」和
   * 「下一轮」：第一轮的 promise 回来时看到的是第二轮设的 true。开发模式
   * （StrictMode 的 mount → unmount → mount）就是这个形状，真机上表现为每条
   * 事件处理两次 —— `chat-note` 的运行时行显示了两遍。
   *
   * 用「改事件名」触发同一实例的第二轮，比 StrictMode 更确定（测试环境里
   * StrictMode 是否双跑 effect 取决于 React 构建，不能作为关卡）。
   */
  it("第一轮的 promise 迟到时立即退订，事件只由当前那一轮处理", async () => {
    const handler = vi.fn();
    const firstUnlisten = vi.fn();
    const secondUnlisten = vi.fn();

    let resolveFirst!: (fn: UnlistenFn) => void;
    const pendingFirst = new Promise<UnlistenFn>((resolve) => {
      resolveFirst = resolve;
    });

    const callbacks: EventCallback<unknown>[] = [];
    mockedListen
      .mockImplementationOnce((_event, callback) => {
        callbacks.push(callback);
        return pendingFirst;
      })
      .mockImplementationOnce((_event, callback) => {
        callbacks.push(callback);
        return Promise.resolve(secondUnlisten);
      });

    const { rerender } = renderHook(
      ({ event }) => useTauriEvent(event, handler),
      { initialProps: { event: "event-a" } },
    );

    // 第一轮的订阅还悬着，就换到第二个事件名。
    await vi.waitFor(() => expect(mockedListen).toHaveBeenCalledTimes(1));
    rerender({ event: "event-b" });
    await vi.waitFor(() => expect(mockedListen).toHaveBeenCalledTimes(2));

    // 第一轮的 promise 现在才回来 —— 必须当场退订，而不是留着。
    resolveFirst(firstUnlisten);
    await vi.waitFor(() => expect(firstUnlisten).toHaveBeenCalledTimes(1));

    // 第一轮的 callback 已经死了：它不再碰 handler。
    callbacks[0]({ event: "event-a", id: 1, payload: { v: 1 } } as Event<unknown>);
    expect(handler).not.toHaveBeenCalled();

    // 第二轮照常工作，而且只有一次。
    callbacks[1]({ event: "event-b", id: 2, payload: { v: 2 } } as Event<unknown>);
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith({ v: 2 });
  });
});
