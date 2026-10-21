import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

/**
 * 侧栏宽度可拖。
 *
 * # 为什么自己写
 *
 * 调研（`docs/research/cast-panel-design-2026-10.md`）点名要一个
 * `useResizable`：左栏把手在**右**边缘（宽度 = `e.clientX`），右栏把手在
 * **左**边缘（宽度 = `rect.right - e.clientX`）。那个分支上的实现不在
 * `dev` 上，所以这里按裁决重写一份，语义是裁决给的那三条，不抄别处的行号。
 *
 * # 拖动时的三件事
 *
 * 1. **不能选中文字** —— 拖过中栏时会划出一大片选区。所以拖动期间把
 *    `user-select: none` 打在 `<body>` 上，抬手就摘掉（打在 body 上而不是
 *    把手上：把手只有 4px 宽，鼠标早晚会拖到中栏去）。
 * 2. **指针事件不能透到中栏** —— 把手 `setPointerCapture`，之后的
 *    pointermove / pointerup 全都发给把手自己，中栏拿不到（hover 高亮、
 *    拖选都不会触发）。没有 capture API 时（老 WebView）退化成 window
 *    监听 —— 拖动照样跟手，只是中栏会看到 hover。
 * 3. **光标得一直是 col-resize** —— 所以拖动期间把 `cursor` 也打在 body 上。
 *
 * # 持久化
 *
 * 抬手才写 `localStorage`（拖动中每帧写一次纯属浪费），键名由调用方给。
 *
 * # 降级压过用户的选择
 *
 * `enabled` 是「这一栏现在**能**被调宽吗」—— 窄屏降级时是 `false`：
 * 既不画把手，也不读用户存的宽度（回到 `initial`）。跟折叠态不给
 * 「展开」按钮是同一条规矩：给一个按了没用的把手，比不给更糟。
 * 窗口拉宽回来（`enabled` 变回 `true`）才把用户存的宽度读回来。
 *
 * 注意**用户自己折叠**不影响 `enabled`：折叠再展开必须还是用户拖出来的
 * 那个宽度，否则「折叠一下」就把用户的选择吞了。
 */

/** 拖到左边就顶到 `min`，拖过头就顶到 `max`。 */
function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/**
 * 读持久化的宽度。
 *
 * 读不出来（没有值 / 不是数 / `localStorage` 被禁）都当没有：回到
 * `initial`。存的值越界也要夹回范围内 —— 范围可能随版本改小，不能让
 * 上个版本存下来的一个数把这一版的布局撑坏。
 */
export function readStoredWidth(
  key: string,
  min: number,
  max: number,
  fallback: number,
): number {
  if (typeof window === "undefined") return fallback;
  let raw: string | null = null;
  try {
    raw = window.localStorage.getItem(key);
  } catch {
    // 隐私模式 / 存储被禁：布局不能因为读不到存储就崩。
    return fallback;
  }
  if (raw === null) return fallback;
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return fallback;
  return clamp(parsed, min, max);
}

/** 写持久化的宽度；写失败（存储被禁）就当没存，界面照常用。 */
function writeStoredWidth(key: string, value: number): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(key, String(value));
  } catch {
    // 存不进去只是「下次打开回到默认宽度」，不值得报错。
  }
}

export interface UseResizableOptions {
  /** 最小宽度（逻辑像素）。 */
  min: number;
  /** 最大宽度（逻辑像素）。 */
  max: number;
  /** 没有存过、或者降级时用的宽度。 */
  initial: number;
  /** `localStorage` 的键名。 */
  storageKey: string;
  /**
   * 把手在面板的哪条边 —— 同时决定宽度怎么算：
   * - `"right"`：把手在**右**边缘，宽度 = `e.clientX`（面板左边缘就是窗口
   *   左边缘，左栏才是这样）。
   * - `"left"`：把手在**左**边缘，宽度 = `panelRect.right - e.clientX`
   *   （面板右边缘顶着窗口右边缘，拖动时它不动）。
   */
  edge: "right" | "left";
  /** 这一栏现在可调吗（窄屏降级时为 false）。 */
  enabled: boolean;
}

export interface UseResizableResult {
  /** 当前宽度（已经夹在 `[min, max]` 里）。 */
  width: number;
  /** 拖动中吗（给把手一个高亮态用）。 */
  isDragging: boolean;
  /** 挂到面板元素上：`edge: "left"` 时要用它的右边缘当基准。 */
  panelRef: (el: HTMLElement | null) => void;
  /** 挂到把手元素上（`onPointerDown`）。 */
  handleProps: { onPointerDown: (e: ReactPointerEvent<HTMLElement>) => void };
}

export function useResizable({
  min,
  max,
  initial,
  storageKey,
  edge,
  enabled,
}: UseResizableOptions): UseResizableResult {
  const [width, setWidth] = useState(() =>
    enabled ? readStoredWidth(storageKey, min, max, initial) : initial,
  );
  const [isDragging, setIsDragging] = useState(false);

  // 拖动中的最新宽度 —— 抬手时要写进 localStorage，而那次写不在
  // setState 的回调里（监听器是 window 上的），所以得有个 ref 兜着。
  const widthRef = useRef(width);
  const panelElRef = useRef<HTMLElement | null>(null);
  const stopDraggingRef = useRef<(() => void) | null>(null);

  const panelRef = useCallback((el: HTMLElement | null) => {
    panelElRef.current = el;
  }, []);

  // enabled 变化（降级开始 / 解除）时对齐宽度：降级 → 回默认（不读用户的），
  // 解除 → 把用户的读回来。
  useEffect(() => {
    const next = enabled
      ? readStoredWidth(storageKey, min, max, initial)
      : initial;
    widthRef.current = next;
    setWidth(next);
  }, [enabled, storageKey, min, max, initial]);

  // 卸载时把手还按着的话，把 window 上的监听和 body 上的样式清干净 ——
  // 否则下一次渲染的界面会带着 `user-select: none` 和一个再也收不到
  // pointerup 的监听器。
  useEffect(() => () => stopDraggingRef.current?.(), []);

  const handlePointerDown = useCallback(
    (e: ReactPointerEvent<HTMLElement>) => {
      if (!enabled) return;
      e.preventDefault();

      const handle = e.currentTarget;
      // 边缘位置按下那一刻就定死：拖动中面板自己在变宽（`edge: "left"`
      // 时右边缘也跟着动），拿拖动中的 rect 当基准会越拖越不准。
      const baseRight =
        edge === "left"
          ? (panelElRef.current?.getBoundingClientRect().right ?? 0)
          : 0;

      const onMove = (ev: PointerEvent) => {
        const next =
          edge === "right" ? ev.clientX : baseRight - ev.clientX;
        const clamped = clamp(Math.round(next), min, max);
        widthRef.current = clamped;
        setWidth(clamped);
      };

      const stop = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", stop);
        window.removeEventListener("pointercancel", stop);
        document.body.style.removeProperty("user-select");
        document.body.style.removeProperty("cursor");
        stopDraggingRef.current = null;
        writeStoredWidth(storageKey, widthRef.current);
        setIsDragging(false);
      };
      stopDraggingRef.current = stop;

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", stop);
      window.addEventListener("pointercancel", stop);
      document.body.style.setProperty("user-select", "none");
      document.body.style.setProperty("cursor", "col-resize");
      // 指针捕获：之后的 move / up 都发给把手，中栏拿不到。
      if (typeof handle.setPointerCapture === "function") {
        try {
          handle.setPointerCapture(e.pointerId);
        } catch {
          // 某些 WebView 对早已失效的 pointerId 会抛 —— 拖动照样能用
          // （window 监听还在）。
        }
      }
      setIsDragging(true);
    },
    [enabled, edge, min, max, storageKey],
  );

  return { width, isDragging, panelRef, handleProps: { onPointerDown: handlePointerDown } };
}
