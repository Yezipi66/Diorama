import { toast } from "sonner";
import { closeTopOverlay } from "./overlayStack";

/**
 * 安卓宿主（`MainActivity.kt`）与网页之间的窄接口。
 *
 * # 为什么需要它
 *
 * 三件在桌面成立、在手机上不成立的事：
 *
 * 1. **安全区**：安卓 WebView 不认 `env(safe-area-inset-*)`（那是 iOS 的机制），
 *    量出来恒为 0。界面又是 edge-to-edge 画的，于是状态栏压住标题栏、手势条
 *    盖住底部入口 —— 而 CSS 里那句留白看起来完全正确，只是不生效。
 *    所以真实 inset 必须由原生量、由原生给，这里把它落成 `--safe-*` 变量。
 * 2. **返回键**：Tauri 把 `handleBackNavigation` 关掉了，侧滑一下就 finish。
 *    现在原生先问网页一句「还有浮层要关吗」，这个决定在这里做。
 * 3. **选文件**：系统给的是 `content://` URI，Rust 侧 `std::fs` 读不了。
 *    原生把选中的文件复制进缓存目录后交回真实路径，这里包成 Promise。
 *
 * 所有入口都判空：不在安卓里（vite dev、vitest、浏览器）时它们是 undefined，
 * 该走 `env()` 兜底、该什么都不做。
 */

type HostInsets = { top: number; bottom: number; left: number; right: number; ime?: number };

/** 选文件请求的自增号，拼上启动时刻避免与上一次的残留混淆。 */
let pickSeq = 0;
/** 在途的选文件请求：回调 id → 结算函数。 */
const pendingPicks = new Map<string, (r: { path: string | null; error: string | null }) => void>();

/**
 * 见过的最大 `window.innerHeight`（CSS px）。
 *
 * 用来判断「这次键盘弹起，系统有没有替我们缩窗口」。两种实现并存：
 * 缩了窗口说明内容自然上移，再按键盘高度留白就留重了；没缩说明键盘盖在
 * 界面上，必须自己让。
 */
let fullHeight = 0;

declare global {
  interface Window {
    DioramaHost?: {
      insets(): string;
      pickFile(mime: string, callbackId: string): void;
      /** 旧版安装包没有这个方法。 */
      saveFile?(srcPath: string, suggestedName: string, mime: string, callbackId: string): void;
      /** 重启应用；旧版安装包没有这个方法。 */
      relaunch?(): void;
    };
    /** 原生推送的 inset 变化。 */
    __dioramaHostInsets?: (v: HostInsets) => void;
    /** 原生推过来的事件（目前只有 `back-hint`）。 */
    __dioramaHostEvent?: (name: string) => void;
    /** 原生问「还有浮层要关吗」，返回 true 表示已处理。 */
    __dioramaBack?: () => boolean;
    /** 原生选完文件后的回调。 */
    __dioramaPickDone?: (id: string, path: string | null, error: string | null) => void;
  }
}

/** 把 inset 写进 CSS 变量。单位是 CSS px，原生那边已经除过 density。 */
function applyInsets(v: HostInsets): void {
  const root = document.documentElement;
  root.style.setProperty("--safe-top", `${Math.max(0, Math.round(v.top))}px`);
  root.style.setProperty("--safe-bottom", `${Math.max(0, Math.round(v.bottom))}px`);
  root.style.setProperty("--safe-left", `${Math.max(0, Math.round(v.left))}px`);
  root.style.setProperty("--safe-right", `${Math.max(0, Math.round(v.right))}px`);
  root.style.setProperty("--ime-bottom", `${imeBottom(v)}px`);
}

/**
 * 键盘该给底部让出多少（CSS px）。
 *
 * 只在**布局视口没有缩**时全额让出：系统若已经替我们缩过窗口，内容本来就在
 * 键盘上方，再让一次会把输入框顶到半空。`shrink` 就是「缩了多少」。
 * 没有键盘时顺手把满高度记下来 —— 那时的 `innerHeight` 才是真满高。
 */
function imeBottom(v: HostInsets): number {
  const raw = Math.max(0, v.ime ?? 0);
  const h = window.innerHeight;
  if (raw <= 0) {
    if (h > fullHeight) fullHeight = h;
    return 0;
  }
  const shrink = Math.max(0, fullHeight - h);
  return Math.max(0, Math.round(raw - shrink));
}

/** 主动拉一次。原生侧是同步返回的普通方法，不用等推送。 */
function pullInsets(): void {
  try {
    const raw = window.DioramaHost?.insets?.();
    if (raw) applyInsets(JSON.parse(raw) as HostInsets);
  } catch {
    // 拉不到就等推送；两边都没有时 CSS 的 env() 兜底还在。
  }
}

/**
 * 装上宿主接口。**只该在应用启动时调一次**。
 *
 * 返回卸载函数，给测试用（同一个 jsdom 里装两次会把回调互相覆盖）。
 */
export function installAndroidHost(): () => void {
  const win = window;

  win.__dioramaHostInsets = applyInsets;
  win.__dioramaHostEvent = (name) => {
    if (name === "back-hint") {
      toast("再按一次返回键回到桌面");
    }
  };
  win.__dioramaPickDone = (id, path, error) => {
    const settle = pendingPicks.get(id);
    if (!settle) return;
    pendingPicks.delete(id);
    settle({ path, error });
  };
  win.__dioramaBack = () => closeTopOverlay();

  pullInsets();
  // 转屏、分屏、手势条显隐都会改 inset；`resize` 是最便宜的观察点。
  const onResize = () => pullInsets();
  // 转屏换了宽高比，满高度要重新学，否则横屏会被判成「缩过窗口」。
  const onRotate = () => {
    fullHeight = 0;
    pullInsets();
  };
  window.addEventListener("resize", onResize);
  window.addEventListener("orientationchange", onRotate);

  return () => {
    window.removeEventListener("resize", onResize);
    window.removeEventListener("orientationchange", onRotate);
    pendingPicks.clear();
    fullHeight = 0;
    delete win.__dioramaHostInsets;
    delete win.__dioramaHostEvent;
    delete win.__dioramaBack;
    delete win.__dioramaPickDone;
  };
}

/**
 * 打开系统文件选择器，返回**可被后端直接读取**的绝对路径。
 *
 * 用户取消时给 `null`；读失败时 reject。后端拿到的路径一定在应用缓存里
 * （原生的 `cacheDir/imports/`），所以不需要任何存储权限。
 */
export function pickFileOnAndroid(mime = "*/*"): Promise<string | null> {
  const host = window.DioramaHost;
  if (!host) return Promise.reject(new Error("不在安卓宿主里"));

  return new Promise((resolve, reject) => {
    const id = `pick-${Date.now()}-${++pickSeq}`;
    pendingPicks.set(id, ({ path, error }) => {
      if (error) reject(new Error(error));
      else resolve(path);
    });
    try {
      host.pickFile(mime, id);
    } catch (e) {
      pendingPicks.delete(id);
      reject(e instanceof Error ? e : new Error(String(e)));
    }
  });
}

/** 当前安卓宿主能否自行重启（旧安装包不能）。 */
export function canRelaunchOnAndroid(): boolean {
  return typeof window.DioramaHost?.relaunch === "function";
}

/** 重启整个应用。用于语义召回模型装好后让进程级单例重新加载。 */
export function relaunchOnAndroid(): void {
  window.DioramaHost?.relaunch?.();
}

/** 当前安卓宿主是否支持「另存为」（旧安装包不支持）。 */
export function canSaveFileOnAndroid(): boolean {
  return typeof window.DioramaHost?.saveFile === "function";
}

/**
 * 打开系统「另存为」，把应用内已导出的文件复制到用户选的位置。
 *
 * 返回所选文件的显示名；用户取消时给 `null`；写失败时 reject。
 */
export function saveFileOnAndroid(
  srcPath: string,
  suggestedName: string,
  mime = "application/octet-stream",
): Promise<string | null> {
  const host = window.DioramaHost;
  if (!host?.saveFile) return Promise.reject(new Error("当前安装包不支持选择保存位置"));
  const save = host.saveFile.bind(host);

  return new Promise((resolve, reject) => {
    const id = `save-${Date.now()}-${++pickSeq}`;
    pendingPicks.set(id, ({ path, error }) => {
      if (error) reject(new Error(error));
      else resolve(path);
    });
    try {
      save(srcPath, suggestedName, mime, id);
    } catch (e) {
      pendingPicks.delete(id);
      reject(e instanceof Error ? e : new Error(String(e)));
    }
  });
}
