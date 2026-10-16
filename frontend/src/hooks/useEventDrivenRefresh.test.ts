import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { useEventDrivenRefresh } from "./useEventDrivenRefresh";
import { listen, type UnlistenFn, type Event, type EventCallback } from "@tauri-apps/api/event";

// Mock the Tauri event API — the hook only needs `listen`.
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedListen = vi.mocked(listen);

/** Fire the captured event callback as the Tauri runtime would. */
function fireEvent(cb: EventCallback<unknown> | undefined, payload: unknown = {}): void {
  cb!({ event: "bg-job-outcome", id: 1, payload } as Event<unknown>);
}

describe("useEventDrivenRefresh", () => {
  let unlistenMock: UnlistenFn;
  let unlistenCalls: ReturnType<typeof vi.fn>;
  let capturedCallback: EventCallback<unknown> | undefined;

  beforeEach(() => {
    unlistenCalls = vi.fn();
    unlistenMock = unlistenCalls as unknown as UnlistenFn;
    capturedCallback = undefined;
    mockedListen.mockImplementation((_event, callback) => {
      capturedCallback = callback;
      return Promise.resolve(unlistenMock);
    });
  });

  afterEach(() => {
    vi.clearAllMocks();
    vi.useRealTimers();
    // jsdom keeps document.visibilityState across tests — normalise it.
    Object.defineProperty(document, "visibilityState", {
      value: "visible",
      configurable: true,
    });
  });

  function setVisibility(state: "visible" | "hidden"): void {
    Object.defineProperty(document, "visibilityState", {
      value: state,
      configurable: true,
    });
    document.dispatchEvent(new Event("visibilitychange"));
  }

  it("refreshes immediately on mount", async () => {
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    await vi.waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(1));
  });

  it("refreshes when the event arrives", async () => {
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    await vi.waitFor(() => expect(capturedCallback).toBeDefined());
    onRefresh.mockClear();

    fireEvent(capturedCallback);
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("refreshes at the idle cadence when no event arrives", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    // Mount refresh only — nothing else yet.
    expect(onRefresh).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(15_000);
    expect(onRefresh).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(15_000);
    expect(onRefresh).toHaveBeenCalledTimes(3);
  });

  it("does not fall back early after an event-triggered refresh", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    await vi.waitFor(() => expect(capturedCallback).toBeDefined());
    onRefresh.mockClear();

    // Event at t=5s → refresh #2, timer restarts from zero.
    await vi.advanceTimersByTimeAsync(5_000);
    fireEvent(capturedCallback);
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // 10s later: only 10s of the 15s cadence elapsed → still no fallback.
    await vi.advanceTimersByTimeAsync(10_000);
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // 5s more → the full 15s after the event lands.
    await vi.advanceTimersByTimeAsync(5_000);
    expect(onRefresh).toHaveBeenCalledTimes(2);
  });

  it("never overlaps an async refresh still in flight", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    // A refresh that never resolves within the test window.
    onRefresh.mockImplementation(() => new Promise<void>(() => {}));

    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));
    await vi.waitFor(() => expect(capturedCallback).toBeDefined());

    // Mount refresh is in flight forever; both legs are dropped while it runs.
    fireEvent(capturedCallback);
    await vi.advanceTimersByTimeAsync(45_000);
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("keeps the idle cadence going once an in-flight refresh finally settles", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    let resolveNext: (() => void) | undefined;
    onRefresh.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          resolveNext = resolve;
        }),
    );

    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));
    await vi.waitFor(() => expect(capturedCallback).toBeDefined());

    // While in flight nothing else runs.
    await vi.advanceTimersByTimeAsync(30_000);
    expect(onRefresh).toHaveBeenCalledTimes(1);

    resolveNext!();
    await vi.advanceTimersByTimeAsync(0);

    // Freed: the idle leg resumes on a full cadence.
    await vi.advanceTimersByTimeAsync(15_000);
    expect(onRefresh).toHaveBeenCalledTimes(2);
  });

  it("unlistens and clears the timer on unmount", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    const { unmount } = renderHook(() =>
      useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }),
    );

    await vi.waitFor(() => expect(capturedCallback).toBeDefined());
    fireEvent(capturedCallback);
    const beforeUnmount = onRefresh.mock.calls.length;

    unmount();

    // No more event delivery…
    fireEvent(capturedCallback);
    // …and no more idle firing.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(onRefresh).toHaveBeenCalledTimes(beforeUnmount);
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("does not subscribe or poll when enabled is false", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    const { rerender } = renderHook(
      ({ enabled }) => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh, enabled }),
      { initialProps: { enabled: false } },
    );

    // Even after the whole idle window there is nothing: no mount refresh.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(mockedListen).not.toHaveBeenCalled();
    expect(onRefresh).not.toHaveBeenCalled();

    // Enabling arms both legs.
    rerender({ enabled: true });
    await vi.waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(1));
    expect(mockedListen).toHaveBeenCalledTimes(1);

    // Disabling again tears both down.
    unlistenCalls.mockClear();
    rerender({ enabled: false });
    expect(unlistenMock).toHaveBeenCalledTimes(1);
    onRefresh.mockClear();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it("pauses the idle leg while hidden and refreshes once on becoming visible", async () => {
    vi.useFakeTimers();
    setVisibility("hidden");
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    // The mount load happens whatever the visibility (first paint is not
    // delayed), but a hidden window never starts the fallback leg.
    expect(onRefresh).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(onRefresh).toHaveBeenCalledTimes(1);

    setVisibility("visible");
    expect(onRefresh).toHaveBeenCalledTimes(2);

    // And the cadence resumes from the moment of visibility.
    await vi.advanceTimersByTimeAsync(14_000);
    expect(onRefresh).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(onRefresh).toHaveBeenCalledTimes(3);

    // Going hidden again stops it; staying hidden keeps it stopped.
    setVisibility("hidden");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(onRefresh).toHaveBeenCalledTimes(3);
  });

  it("ignores idle ticks that arrive while hidden", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));

    // Visible at mount: one refresh, cadence armed.
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // A hidden tab still keeps its (stopped) timer from firing; a timer that
    // somehow fires while hidden must not refresh.
    setVisibility("hidden");
    onRefresh.mockClear();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it("swallows a rejecting refresh and keeps both legs alive", async () => {
    vi.useFakeTimers();
    const onRefresh = vi.fn();
    onRefresh.mockRejectedValue(new Error("backend unavailable"));

    renderHook(() => useEventDrivenRefresh({ event: "bg-job-outcome", idleMs: 15_000, onRefresh }));
    await vi.waitFor(() => expect(capturedCallback).toBeDefined());

    await vi.advanceTimersByTimeAsync(15_000);
    expect(onRefresh).toHaveBeenCalledTimes(2);

    fireEvent(capturedCallback);
    expect(onRefresh).toHaveBeenCalledTimes(3);
  });

  it("re-subscribes when the event name or idle cadence changes", async () => {
    const onRefresh = vi.fn();
    const { rerender } = renderHook(
      ({ event, idleMs }) => useEventDrivenRefresh({ event, idleMs, onRefresh }),
      { initialProps: { event: "event-a", idleMs: 15_000 } },
    );

    await vi.waitFor(() => expect(mockedListen).toHaveBeenCalledTimes(1));
    expect(unlistenCalls).not.toHaveBeenCalled();

    // await a tick so each subscription's promise has assigned its unlisten
    // before the teardown that replaces it runs.
    rerender({ event: "event-b", idleMs: 15_000 });
    await vi.waitFor(() => expect(mockedListen).toHaveBeenCalledTimes(2));
    expect(unlistenCalls).toHaveBeenCalledTimes(1);

    rerender({ event: "event-b", idleMs: 20_000 });
    await vi.waitFor(() => expect(unlistenCalls).toHaveBeenCalledTimes(2));
    expect(mockedListen).toHaveBeenCalledTimes(3);
  });
});
