import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { installAndroidHost } from "./layout/androidHost";
import { installWebKeyboard } from "./layout/webKeyboard";
import { applyTheme, readAppearancePrefs } from "./layout/appearancePrefs";
import { isAndroidPlatform } from "./layout/windowApi";
import { installEscapeClose } from "./layout/overlayStack";
import "./index.css";

// 安卓宿主的三件接口（系统栏留白 / 返回键 / 选文件）必须在 React 挂载之前装好：
// 首屏就要靠 `--safe-*` 留白，晚一帧就会看到标题栏先被状态栏压一下再跳开。
// 桌面与浏览器上什么都不装，`env(safe-area-inset-*)` 兜底照旧。
if (isAndroidPlatform()) installAndroidHost();
// 其他平台（Windows 触屏、浏览器）没有原生桥，键盘高度由网页自己量，同样落成 `--ime-bottom`。
else installWebKeyboard();
// 桌面键盘的 Esc 与返回键同一条规则：关最上面那一层（见 overlayStack）。
installEscapeClose();

// 首屏之前就把主题 class 落到 <html> 上；放到 React 里会先闪一帧默认配色。
applyTheme(readAppearancePrefs().theme);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
