import { invoke, isTauri } from "@tauri-apps/api/core";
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

/**
 * 是不是 Windows。贴靠布局是 Win11 独有的；macOS / Linux 上不做任何事。
 * 读 userAgent 而不是引 `@tauri-apps/plugin-os`：只为这一个判断不值得多一个插件。
 */
export function isWindowsPlatform(): boolean {
  return typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
}

/**
 * 是不是安卓。设置页用它决定「实验性功能」那几项要不要**生成**——
 * 不支持的平台不渲染节点，而不是渲染一个点了没反应的入口。
 * 与 `isWindowsPlatform` 同法：读 userAgent，不引 `@tauri-apps/plugin-os`。
 */
export function isAndroidPlatform(): boolean {
  return typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent);
}

/**
 * 打开 Win11 贴靠布局（后端模拟 Win+Z，见 `src-tauri/src/snap_layout.rs`）。
 *
 * 无边框窗口里最大化按钮是网页画的，系统认不出来，悬停时不会自己弹。
 * 不在 Tauri 里、或者不是 Windows 时什么都不做；失败也只吞掉 ——
 * 弹不出贴靠布局不该让标题栏报错。
 */
export async function showSnapLayout(): Promise<void> {
  if (!isTauri() || !isWindowsPlatform()) return;
  try {
    await invoke("show_snap_layout");
  } catch {
    // 典型原因：前台是更高权限的窗口，系统拦了模拟按键。
  }
}
