import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";

export interface UseEventDrivenRefreshOptions {
  /** Tauri event whose arrival forces an immediate refresh. */
  event: string;
  /** Idle fallback cadence in ms — the insurance refresh when no event lands. */
  idleMs: number;
  /** The refresh itself: the event leg and the idle leg both call this. */
  onRefresh: () => void | Promise<void>;
  /** When false neither leg is armed (no listener, no timer). Defaults to true. */
  enabled?: boolean;
}

/**
 * Event-driven refresh with a lazy idle fallback.
 *
 * Two legs reach the same `onRefresh`: the Tauri event named `event` fires it
 * the moment the backend announces something, and an idle timer fires it if
 * `idleMs` passed with no event — insurance against a dropped event, nothing
 * more. Both legs re-arm the timer, so an event refresh never doubles up with
 * the fallback a few milliseconds later. A mount performs one refresh so the
 * first screen is never a full `idleMs` stale.
 *
 * While the document is hidden the idle leg is disarmed entirely (no wasted
 * invokes behind a covered window); becoming visible refreshes once and
 * re-arms. A refresh still in flight is never overlapped — a second trigger
 * that arrives while one is running is dropped, and the idle leg picks the
 * change up on its next cadence.
 *
 * The hook renders nothing and owns no user-visible text, so there is no
 * bilingual annotation here; every call site keeps its own strings.
 */
export function useEventDrivenRefresh({
  event,
  idleMs,
  onRefresh,
  enabled = true,
}: UseEventDrivenRefreshOptions): void {
  // The handler lives in a ref so a new closure each render does not
  // re-subscribe the listener and restart the idle cadence every render.
  const onRefreshRef = useRef(onRefresh);

  useEffect(() => {
    onRefreshRef.current = onRefresh;
  }, [onRefresh]);

  useEffect(() => {
    if (!enabled) return undefined;

    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    let idleTimer: ReturnType<typeof setInterval> | undefined;
    let inFlight = false;

    // A missing document (non-browser render) always counts as visible.
    const isHidden = (): boolean =>
      typeof document !== "undefined" && document.visibilityState === "hidden";

    const stopIdle = (): void => {
      if (idleTimer !== undefined) {
        clearInterval(idleTimer);
        idleTimer = undefined;
      }
    };

    /** Re-arm the idle leg so the next fallback is a full `idleMs` away. */
    const armIdle = (): void => {
      stopIdle();
      if (disposed || isHidden()) return;
      idleTimer = setInterval(() => {
        if (isHidden()) return;
        run();
      }, idleMs);
    };

    /** The one refresh path both legs walk. */
    const run = (): void => {
      if (inFlight || disposed) return;
      inFlight = true;
      // Reset the cadence now, not on completion: the fallback must measure
      // "time since the last refresh started", never "time since it landed".
      armIdle();
      try {
        const result = onRefreshRef.current();
        if (result && typeof result.then === "function") {
          void result.catch(() => {
            // A refusing backend must not poison the hook — the idle leg
            // retries on its next cadence and events still come through.
          }).finally(() => {
            inFlight = false;
          });
        } else {
          inFlight = false;
        }
      } catch {
        inFlight = false;
      }
    };

    const onVisibilityChange = (): void => {
      if (disposed) return;
      if (isHidden()) {
        stopIdle();
      } else {
        run();
      }
    };

    listen<unknown>(event, () => run())
      .then((fn) => {
        if (disposed) {
          fn(); // 立即清理
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        console.error(`useEventDrivenRefresh: failed to listen to ${event}:`, err);
      });

    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibilityChange);
    }

    run();
    // armIdle() is idempotent and run() already re-armed; the second call only
    // guards the (unreachable) case where run() dropped as already in flight.
    armIdle();

    return () => {
      disposed = true;
      stopIdle();
      unlisten?.();
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibilityChange);
      }
    };
  }, [event, idleMs, enabled]);
}
