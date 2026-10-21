import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";

/**
 * 窗口 API 的唯一入口。
 *
 * 为什么有这一层：自绘标题栏要在**浏览器里**（vite dev、vitest、mock 截图）
 * 也活着，而 `getCurrentWindow()` 在没有 Tauri 运行时时会读
 * `window.__TAURI_INTERNALS__.metadata.currentWindow.label` —— 那里是
 * undefined，直接调会抛。
 *
 * 所以每一步都先问「这是不是 Tauri」。这里只做**是否可用**的判断，
 * 不做「该不该做」的判断 —— 该不该由调用方（标题栏）决定。
 */

/** 当前窗口；不在 Tauri 里时是 null。 */
export function currentWindow(): Window | null {
  if (!isTauri()) return null;
  try {
    return getCurrentWindow();
  } catch {
    // 有 __TAURI_INTERNALS__ 但没有 metadata（半初始化的窗口）也算不可用。
    return null;
  }
}

/** 最小化。 */
export async function minimizeWindow(): Promise<void> {
  await currentWindow()?.minimize();
}

/** 最大化 / 还原。 */
export async function toggleMaximizeWindow(): Promise<void> {
  await currentWindow()?.toggleMaximize();
}

/** 关窗。 */
export async function closeWindow(): Promise<void> {
  await currentWindow()?.close();
}

/** 拖动窗口（手动调用；标题栏通常用 `data-tauri-drag-region`）。 */
export async function startDraggingWindow(): Promise<void> {
  await currentWindow()?.startDragging();
}

/**
 * 现在是不是最大化状态。
 *
 * 读不出来时（不在 Tauri 里、或者还没初始化完）返回 false ——
 * 按钮的图标最多画错一次，不该让整个标题栏崩掉。
 */
export async function isWindowMaximized(): Promise<boolean> {
  try {
    return (await currentWindow()?.isMaximized()) ?? false;
  } catch {
    return false;
  }
}
