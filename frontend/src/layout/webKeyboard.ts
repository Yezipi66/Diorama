/**
 * 网页层的软键盘让位：安卓以外的平台（Windows / Linux 触屏、浏览器）。
 *
 * # 为什么需要它
 *
 * 安卓由原生量键盘高度（`androidHost.ts`）。其他平台没有原生桥，但问题一样：
 * Windows 触摸键盘在 WebView2 里默认只缩**可视视口**（visual viewport），
 * 布局视口、`vh`/`dvh`、`position: fixed` 的元素都不动 —— 居中的对话框、
 * 停在底部的输入框照样被键盘盖住。浏览器会尝试把焦点元素滚进视野，但本应用
 * `body { overflow: hidden; height: 100dvh }`，没有可滚的余地。
 *
 * 所以这里同样落成 `--ime-bottom`，组件已经在读它，不用分平台写第二套。
 *
 * # 两条路
 *
 * 1. **VirtualKeyboard API**（Chromium 94+，Windows / ChromeOS 有，Linux、Mac 没有）：
 *    `overlaysContent = true` 让视口不再被缩，`geometrychange` 给出键盘矩形，
 *    和安卓的「键盘盖在界面上、自己让」同一种模型。
 * 2. **visualViewport 兜底**：键盘只缩可视视口时，`innerHeight` 与可视视口底边
 *    之差就是被盖住的高度。捏合缩放也会缩可视视口，所以 `scale ≠ 1` 时不算。
 *
 * 没有键盘的桌面上两条路的值都是 0，`--ime-bottom` 保持 0，什么都不变。
 */

/** 可视视口底边以下被盖住的高度（CSS px）。缩放中、或量不到时返回 0。 */
export function occludedBottom(
  innerHeight: number,
  vv: Pick<VisualViewport, "height" | "offsetTop" | "scale"> | null | undefined,
): number {
  if (!vv) return 0;
  // 捏合缩放也会缩可视视口，那不是键盘。
  if (Math.abs(vv.scale - 1) > 0.01) return 0;
  const covered = innerHeight - (vv.height + vv.offsetTop);
  // 小于这个值多半是滚动条、地址栏抖动之类的噪声，不当键盘。
  return covered > 40 ? Math.round(covered) : 0;
}

type VirtualKeyboardLike = EventTarget & {
  overlaysContent: boolean;
  boundingRect: DOMRectReadOnly;
};

function setImeBottom(px: number): void {
  document.documentElement.style.setProperty("--ime-bottom", `${Math.max(0, Math.round(px))}px`);
}

/**
 * 装上网页层的键盘让位。**只该在非安卓平台、应用启动时调一次**。
 * 返回卸载函数，给测试用。
 */
export function installWebKeyboard(): () => void {
  const vk = (navigator as Navigator & { virtualKeyboard?: VirtualKeyboardLike }).virtualKeyboard;

  if (vk) {
    try {
      vk.overlaysContent = true;
    } catch {
      // 某些宿主（早期 WebView2）设不上；落到下面的 visualViewport 路径。
    }
  }

  if (vk && vk.overlaysContent) {
    const onGeometry = () => {
      const r = vk.boundingRect;
      // 浮动键盘不贴底：只让出它压在视口底部的那一段。
      const covered = r.height > 0 ? Math.max(0, window.innerHeight - r.y) : 0;
      setImeBottom(Math.min(covered, r.height));
    };
    vk.addEventListener("geometrychange", onGeometry);
    onGeometry();
    return () => {
      vk.removeEventListener("geometrychange", onGeometry);
      try {
        vk.overlaysContent = false;
      } catch {
        // 无所谓
      }
      setImeBottom(0);
    };
  }

  const vv = window.visualViewport;
  if (!vv) return () => {};

  const update = () => setImeBottom(occludedBottom(window.innerHeight, vv));
  vv.addEventListener("resize", update);
  vv.addEventListener("scroll", update);
  window.addEventListener("resize", update);
  update();
  return () => {
    vv.removeEventListener("resize", update);
    vv.removeEventListener("scroll", update);
    window.removeEventListener("resize", update);
    setImeBottom(0);
  };
}
