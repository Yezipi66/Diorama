import { useEffect, useRef, type ReactNode } from "react";
import { Check, ChevronLeft, ChevronRight, Copy, ListChecks, Pencil, Square, Undo2, Volume2 } from "lucide-react";

/**
 * 长按一条消息之后的东西：菜单、版本切换、多选勾。
 *
 * # 菜单只有四项（作者 2026-12-11）
 *
 * 复制 / 编辑 / 重新生成 / 多选。「重新生成」只出现在**最近的那一句**上，
 * 而且只重新生成那一句 —— 前面已经说完的话一句都不动。
 *
 * # 打开方式
 *
 * - 触屏：按住 450ms。按住期间消息有按压底色（M3 pressed state layer），
 *   手指挪开超过 10px 算滚动，取消。
 * - 鼠标：右键。桌面上的右键就是长按。
 *
 * 安卓 WebView 长按文字会先弹系统的选字，所以消息在粗指针设备上关掉了文字选择
 * （`dio-message` 的 CSS），复制走菜单。
 */

/** 长按多久算长按。M3 / Android 的 long press timeout 是 400~500ms。 */
export const LONG_PRESS_MS = 450;
/** 按住时挪动超过这个距离就是在滚动，不是长按。 */
const MOVE_TOLERANCE = 10;

export interface MenuPoint {
  x: number;
  y: number;
}

/** 一个元素上的长按 / 右键。 */
export function useLongPress(onOpen: (point: MenuPoint) => void, enabled = true) {
  const timer = useRef<number | null>(null);
  const start = useRef<MenuPoint | null>(null);
  //  长按触发之后，浏览器还会补一个 contextmenu（安卓）和一个 click：吞掉它们。
  const fired = useRef(false);

  const clear = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
    start.current = null;
  };

  useEffect(() => clear, []);

  if (!enabled) return {};

  return {
    onPointerDown: (e: React.PointerEvent) => {
      fired.current = false;
      if (e.pointerType === "mouse") return;
      start.current = { x: e.clientX, y: e.clientY };
      const point = { x: e.clientX, y: e.clientY };
      timer.current = window.setTimeout(() => {
        fired.current = true;
        timer.current = null;
        navigator.vibrate?.(10);
        onOpen(point);
      }, LONG_PRESS_MS);
    },
    onPointerMove: (e: React.PointerEvent) => {
      if (!start.current) return;
      if (Math.hypot(e.clientX - start.current.x, e.clientY - start.current.y) > MOVE_TOLERANCE) clear();
    },
    onPointerUp: clear,
    onPointerCancel: clear,
    onPointerLeave: clear,
    onContextMenu: (e: React.MouseEvent) => {
      e.preventDefault();
      if (fired.current) return;
      clear();
      onOpen({ x: e.clientX, y: e.clientY });
    },
    onClickCapture: (e: React.MouseEvent) => {
      if (fired.current) {
        e.stopPropagation();
        e.preventDefault();
        fired.current = false;
      }
    },
  };
}

export interface MessageMenuProps {
  point: MenuPoint;
  canEdit: boolean;
  onCopy: () => void;
  /** 编辑：手改文字，角色的话还能让模型重写（同一个面板，作者 2026-12-12）。 */
  onEdit: () => void;
  onSelect: () => void;
  /** 撤回到此句：删除其后的全部发言（二次确认）；没有就不显示（其后没有发言、或正在生成）。 */
  onRewind?: () => void;
  /** 朗读这一句；没有就不显示这一项（语音一路没接、或不是角色台词）。 */
  onSpeak?: () => void;
  /** 这一句正在读：菜单项变成「停止朗读」。 */
  speaking?: boolean;
  onClose: () => void;
}

/** 菜单本体：贴着按下的位置，靠屏幕边时往里收。 */
export function MessageMenu({
  point,
  canEdit,
  onCopy,
  onEdit,
  onSelect,
  onRewind,
  onSpeak,
  speaking = false,
  onClose,
}: MessageMenuProps) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const width = 168;
  const height = (3 + (onSpeak ? 1 : 0) + (onRewind ? 1 : 0)) * 44 + 8;
  const left = Math.max(8, Math.min(point.x, window.innerWidth - width - 8));
  const top = Math.max(8, Math.min(point.y, window.innerHeight - height - 8));

  const item = (label: string, icon: ReactNode, action: () => void, disabled = false) => (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={() => {
        onClose();
        action();
      }}
      className="dio-press flex h-11 w-full items-center gap-3 rounded-md px-3 text-sm disabled:opacity-40"
    >
      {icon}
      {label}
    </button>
  );

  return (
    <>
      <div
        className="fixed inset-0 z-50"
        onClick={onClose}
        onContextMenu={(e) => {
          e.preventDefault();
          onClose();
        }}
        data-testid="message-menu-scrim"
      />
      <div
        ref={ref}
        role="menu"
        aria-label="消息操作"
        className="dio-enter fixed z-50 rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-lg"
        style={{ left, top, width, transformOrigin: "top left" }}
      >
        {item("复制", <Copy className="h-4 w-4" />, onCopy)}
        {item("编辑", <Pencil className="h-4 w-4" />, onEdit, !canEdit)}
        {item("多选", <ListChecks className="h-4 w-4" />, onSelect)}
        {onRewind ? item("撤回到此句", <Undo2 className="h-4 w-4" />, onRewind) : null}
        {onSpeak
          ? item(
              speaking ? "停止朗读" : "朗读",
              speaking ? <Square className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />,
              onSpeak,
            )
          : null}
      </div>
    </>
  );
}

/** 「‹ 2/3 ›」：在一句话的版本之间切换。 */
export function VersionSwitcher({
  index,
  total,
  busy,
  onPrev,
  onNext,
}: {
  index: number;
  total: number;
  busy?: boolean;
  onPrev: () => void;
  onNext: () => void;
}) {
  return (
    <div
      data-slot="version-switcher"
      className="mt-1 flex items-center gap-0.5 text-caption text-muted-foreground"
    >
      <button
        type="button"
        aria-label="上一版"
        disabled={busy || index <= 1}
        onClick={onPrev}
        className="dio-press rounded p-1 disabled:opacity-30"
      >
        <ChevronLeft className="h-3.5 w-3.5" />
      </button>
      <span className="tabular-nums">
        {index}/{total}
      </span>
      <button
        type="button"
        aria-label="下一版"
        disabled={busy || index >= total}
        onClick={onNext}
        className="dio-press rounded p-1 disabled:opacity-30"
      >
        <ChevronRight className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

/** 多选时消息左边的勾。 */
export function SelectMark({ selected }: { selected: boolean }) {
  return (
    <span
      aria-hidden
      className={`mt-1 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-2 transition-colors ${
        selected ? "border-primary bg-primary text-primary-foreground" : "border-muted-foreground/50"
      }`}
    >
      {selected ? <Check className="h-3 w-3" /> : null}
    </span>
  );
}

/** 复制到剪贴板；WebView 不给 Clipboard API 时退到 execCommand。 */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    if (!ok) throw new Error("剪贴板不可用");
  }
}
