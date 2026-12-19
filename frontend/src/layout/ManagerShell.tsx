import type { CSSProperties, ReactNode } from "react";
import { useMediaQuery } from "./useMediaQuery";
import { PHONE_BREAKPOINT } from "./ThreeColumn";

/**
 * 管理页（世界管理、角色管理、世界设定、场景）共用的外壳：整屏半透明遮罩 +
 * 居中面板卡。以前 App.tsx 里同一段 JSX 抄了四份。
 *
 * 手机宽度下面板铺满整屏：留着 1rem 边距和圆角阴影，四周会露出一圈遮罩，
 * 横向又只剩 390px 左右，页面像一张没放稳的卡片。
 *
 * 遮罩的内边距让出系统栏与软键盘，面板高度按 `100%` 取剩下的区域 —— 用 `vh`
 * 的话键盘弹起时面板不缩，下半截（保存按钮、正在编辑的字段）被键盘盖住。
 */
const BACKDROP: CSSProperties = {
  background: "rgb(0 0 0 / 0.5)",
  paddingTop: "var(--safe-top)",
  paddingLeft: "var(--safe-left)",
  paddingRight: "var(--safe-right)",
  paddingBottom: "calc(var(--safe-bottom) + var(--ime-bottom))",
  boxSizing: "border-box",
};

const PANEL: CSSProperties = {
  width: "min(1180px, calc(100% - 1rem))",
  height: "min(860px, calc(100% - 1rem))",
  background: "var(--background)",
  border: "1px solid rgba(255,255,255,0.08)",
  boxShadow: "0 24px 80px rgb(0 0 0 / 0.6)",
};

const PANEL_PHONE: CSSProperties = {
  width: "100%",
  height: "100%",
  background: "var(--background)",
};

export function ManagerShell({ children }: { children: ReactNode }) {
  const phone = useMediaQuery(`(max-width: ${PHONE_BREAKPOINT - 1}px)`);
  return (
    <div
      className="dio-scrim-enter fixed inset-0 z-50 flex items-center justify-center"
      style={BACKDROP}
      data-slot="manager-shell"
    >
      <div
        className={`dio-enter relative overflow-hidden ${phone ? "" : "rounded-xl"}`}
        style={phone ? PANEL_PHONE : PANEL}
      >
        {children}
      </div>
    </div>
  );
}
