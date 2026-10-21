import { useEffect, useState } from "react";

/**
 * 窄屏降级用的媒体查询。
 *
 * 为什么自己写而不是直接用 `window.matchMedia`：
 * - jsdom **没有** `matchMedia`（不是「有但返回 false」）—— 组件在测试里
 *   一读就炸。所以这里先问「有没有」。
 * - `matchMedia` 的监听要用 `addEventListener`；老 Safari 只有
 *   `addListener`。这里只支持新接口（Electron/WebKitGTK 的 WebView2 /
 *   WebKit 都是新的），并在缺少时安静降级。
 */

/** 读一次当前是否匹配；没有 matchMedia 时按「不匹配」处理。 */
export function matchesMedia(query: string): boolean {
  if (typeof window === "undefined") return false;
  if (typeof window.matchMedia !== "function") return false;
  return window.matchMedia(query).matches;
}

/**
 * 订阅一条媒体查询。
 *
 * 订阅失败（老接口 / 没有 matchMedia）**不抛** —— 布局降级是锦上添花，
 * 不能因为浏览器的怪癖把整个界面搞崩。
 */
export function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => matchesMedia(query));

  useEffect(() => {
    if (typeof window === "undefined") return;
    if (typeof window.matchMedia !== "function") return;

    const mql = window.matchMedia(query);
    const onChange = () => setMatches(mql.matches);
    onChange();

    if (typeof mql.addEventListener === "function") {
      mql.addEventListener("change", onChange);
      return () => mql.removeEventListener("change", onChange);
    }
    return undefined;
  }, [query]);

  return matches;
}
