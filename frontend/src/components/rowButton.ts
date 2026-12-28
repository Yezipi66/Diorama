import type { KeyboardEvent } from "react";

/**
 * 整行可点（UI 第二守则 #8）：把一个非按钮的行容器变成键盘可达的点击目标。
 *
 * 行里还有独立的小按钮（破坏性动作、另一件事）时，那颗按钮自己 stopPropagation；
 * 键盘事件只在**行本身**获得焦点时触发，焦点在内层按钮上按回车不会被行吃掉。
 *
 * 参考：Linear 的 issue 列表、Telegram 的对话列表，整行是一个目标。
 */
export function rowButton(onActivate: () => void, label?: string) {
  return {
    role: "button" as const,
    tabIndex: 0,
    "aria-label": label,
    onClick: onActivate,
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
      if (e.target !== e.currentTarget) return;
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        onActivate();
      }
    },
  };
}
