import { useEffect, useRef } from "react";

import { pushOverlay } from "./overlayStack";

/**
 * 这一层开着的时候，返回键先关它。
 *
 * 用法只有一句话：在**盖住页面的那一层**里写上它，传这一层被关掉时该做的事。
 * 抽屉传「收起抽屉」，设置对话框传「关掉对话框」，角色管理页传「退回主页面」。
 * 规则由 `overlayStack` 统一裁决（后开先关），这里只负责登记与注销。
 *
 * 为什么不把 `onClose` 直接当依赖：这些回调几乎都是每次渲染新建的箭头函数，
 * 进了依赖就会每渲染一次「注销 + 重新登记」，把这一层顶到栈顶 —— 于是明明
 * 是后开的对话框在上面，返回却关掉了下面那个更早开的东西。
 *
 * `active` 给「同一个组件里有子视图」的情况：比如角色管理页里还有一页角色包
 * 管理，两页共用一层，子视图开着时返回应该先退回列表。传 `false` 就不登记，
 * 由外层（子视图自己的 hook）接管。
 */
export function useBackGuard(onClose: () => void, active = true): void {
  const latest = useRef(onClose);

  useEffect(() => {
    latest.current = onClose;
  });

  useEffect(() => {
    if (!active) return;
    return pushOverlay(() => latest.current());
  }, [active]);
}
