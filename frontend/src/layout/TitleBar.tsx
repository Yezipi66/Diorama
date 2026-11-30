import { useEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDown, Copy, Minus, Settings, Square, X } from "lucide-react";
import { Button } from "../components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "../components/ui/popover";
import {
  closeWindow,
  isAndroidPlatform,
  isWindowMaximized,
  minimizeWindow,
  showSnapLayout,
  toggleMaximizeWindow,
} from "./windowApi";

/**
 * 悬停多久弹 Win11 贴靠布局。系统按钮大约是半秒多；与 tauri-plugin-decorum
 * 取同一个值，太短会在鼠标划过时误弹。
 */
export const SNAP_LAYOUT_HOVER_MS = 620;

/**
 * 自绘标题栏。
 *
 * 按 Windows / Linux（Wayland）惯例：左侧世界名 + 场景路径，
 * 右上 ⚙️ 设置 → 最小化 → 最大化/还原 → 关闭。
 *
 * **无系统边框**（`tauri.conf.json` 的 `decorations: false`），所以这一条
 * 就是用户唯一的窗口控制。拖动靠 `data-tauri-drag-region` —— Tauri 的
 * window 插件在初始化脚本里装了拖动监听：元素带这个属性时按下即拖，
 * **双击自动最大化**（见 tauri 的 `src/window/scripts/drag.js`：
 * `const cmd = e.detail === 2 ? 'internal_toggle_maximize' : 'start_dragging'`）。
 *
 * 为什么不用 React 事件自己实现拖动：双击最大化与拖动是**系统级**手势，
 * Tauri 已经按平台惯例实现好了（macOS 上还是 mouseup 时最大化，允许取消）。
 * 自己写一遍只会得到一个「在 Windows 上像 Windows、在 Linux 上不像 Linux」
 * 的版本。
 *
 * 交互元素（按钮、链接）会**自动**让拖动失效 —— Tauri 的脚本把
 * BUTTON / A / INPUT 等视为「可点击」，不作拖动区。所以世界名按钮
 * 不会被误拖走。
 */

export interface TitleBarProps {
  /** 当前世界名；null = 还没开局。 */
  worldName: string | null;
  /** 场景路径，形如「长安 › 酒馆 › 大厅」；空则不显示。 */
  scenePath?: string;
  /**
   * 世界名下拉的内容（会话列表）。给了就是可点的世界名，没给就是纯文本。
   */
  worldMenu?: ReactNode;
  /**
   * 下拉开合是受控的吗？给 `worldMenuOpen` + `onWorldMenuOpenChange`
   * 就是受控的（App 用它在下拉里点「开新故事」时先把下拉关上）。
   * 只给 `onWorldMenuOpenChange` 就是半受控（只通知，不控制）。
   */
  worldMenuOpen?: boolean;
  /** 下拉开合时通知外层。 */
  onWorldMenuOpenChange?: (open: boolean) => void;
  /**
   * 右上 ⚙️ 设置。`App` 把设置页的开关交给它。
   *
   * **不给也能看见**：裁决要的是那个位置的入口，所以按钮无条件渲染。
   * 没接上动作时按钮是禁用的 —— 一个看起来能点、点了什么都不发生的按钮
   * 比一个明确不可点的按钮糟糕得多。这里不再挂「设置页还没做」之类的说明：
   * 设置页早已落地，那句话在没人接动作时会变成假话。
   */
  onSettingsClick?: () => void;
  /** 当前会话 id（界面上显示用，不当名字用）。 */
  sessionId?: string | null;
}

export function TitleBar({
  worldName,
  scenePath,
  worldMenu,
  worldMenuOpen,
  onWorldMenuOpenChange,
  onSettingsClick,
  sessionId,
}: TitleBarProps) {
  const [maximized, setMaximized] = useState(false);
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  /**
   * 安卓上不画最小化 / 最大化 / 关闭。
   *
   * 这三个动作在安卓上都不由窗口承担：最小化是系统的返回手势（退到后台），
   * 屏幕大小固定所以没有「最大化」，关闭由系统的任务切换器完成。画出来
   * 就是一排按不动的按钮 —— 与「按了没用就别给」同一条规矩。
   *
   * 设置按钮两边都有：它开的是页内对话框，与窗口无关。
   */
  const touchPlatform = isAndroidPlatform();
  // 最大化按钮的悬停计时器（Win11 贴靠布局）。离开、点击、卸载都要清。
  const snapTimer = useRef<number | null>(null);
  const cancelSnap = () => {
    if (snapTimer.current !== null) {
      window.clearTimeout(snapTimer.current);
      snapTimer.current = null;
    }
  };
  useEffect(() => cancelSnap, []);

  // 受控 / 非受控：给了 `worldMenuOpen` 就听外层的，没给就自己管。
  const menuOpen = worldMenuOpen ?? uncontrolledOpen;

  // 窗口最大化状态变化时按钮图标要跟着变。问一次不够：用户按了标题栏的
  // 最大化按钮，或者双击了标题栏，状态就变了 —— 而那两条路都不会
  // 重新挂载这个组件。轮询是最省事又够用的办法：桌面应用，一秒一次
  // 的窗口状态查询不心疼。
  useEffect(() => {
    let cancelled = false;
    const read = () =>
      void isWindowMaximized().then((value) => {
        if (!cancelled) setMaximized(value);
      });

    read();
    const timer = window.setInterval(read, 1000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  const handleOpenChange = (open: boolean) => {
    // 非受控时自己记一份；受控时外层是唯一真相。
    if (worldMenuOpen === undefined) setUncontrolledOpen(open);
    onWorldMenuOpenChange?.(open);
  };

  return (
    <header
      data-slot="title-bar"
      // `deep` 而不是裸属性：裸属性（"" / "true"）只认**直接点在 header 上**
      // 的那一下（`el === composedPath[0]`），点标题栏里的「DIORAMA」字样
      // 就拖不动了。`deep` 让整棵子树都是拖动区。
      //
      // 按钮仍然会挡住拖动 —— Tauri 的脚本把 BUTTON / A / INPUT 当
      // 「可点击」，遇到它们直接 return false。所以世界名按钮点得开、
      // 也不会把窗口拖走。
      data-tauri-drag-region="deep"
      /*
        高度写成 `calc(2.25rem + 顶部安全区)` 并同时留出同样的 padding-top：
        `viewport-fit=cover` 下，手机的状态栏压在网页上面，不留这段，世界名
        和设置按钮会被状态栏的时间、信号图标盖住。桌面上 `env()` 是 0，
        这一串等于原来的 `h-9`，一像素不差。
      */
      className="flex h-[calc(2.25rem+var(--safe-top))] shrink-0 items-center gap-3 border-b bg-background px-3 pt-[var(--safe-top)] select-none"
    >
      <span className="font-serif text-xs font-semibold tracking-[0.14em]">
        DIORAMA
      </span>

      {/* 世界名：点开 = 世界列表。这是按钮而不是 div —— 按钮在 Tauri 的
          拖动脚本里是「可点击」，所以点它不会误触发拖窗口。

          画成**描边按钮**而不是幽灵按钮：幽灵态的文字加一个小箭头，看上去
          就是一行标题，用过的反馈是「不知道有这个菜单」。它开的是一个下拉
          （切换 / 新建 / 删除世界），长得就得像个能点的东西。 */}
      {worldMenu ? (
        <Popover open={menuOpen} onOpenChange={handleOpenChange}>
          <PopoverTrigger asChild>
            <Button
              variant="outline"
              size="xs"
              className="h-6 shrink-0 gap-1 px-1.5 font-serif text-xs font-normal"
              aria-label="切换世界"
              title="世界列表：切换世界、新建世界、删除世界"
            >
              <span className="max-w-[9rem] truncate sm:max-w-[16rem]">{worldName ?? "未进入世界"}</span>
              <ChevronDown className="size-3 opacity-70" />
            </Button>
          </PopoverTrigger>
          <PopoverContent align="start" className="w-80 p-0">
            {worldMenu}
          </PopoverContent>
        </Popover>
      ) : (
        <span className="font-serif text-xs text-muted-foreground">
          {worldName ?? "未进入世界"}
        </span>
      )}

      {scenePath ? (
        <span className="truncate text-[11px] text-muted-foreground">
          {scenePath}
        </span>
      ) : null}

      {/* 会话 id 只在宽屏显示：手机标题栏一行要放世界名、场景路径和设置入口，
          一串 uuid 在 390px 上谁也读不出信息，却会把别的挤成省略号。 */}
      {sessionId ? (
        <span className="hidden truncate text-[10px] text-muted-foreground/60 sm:inline">
          {sessionId}
        </span>
      ) : null}

      <div className="ml-auto flex items-center gap-0.5">
        {/*
          ⚙️ 设置 —— **无条件渲染**。
          之前它是 `{onSettingsClick ? (...) : null}`，而 App 根本没传这个
          prop，所以按钮**从来没有出现过** —— 裁决要的位置上只有 — ▢ ✕。
          入口的位置是设计的一部分，不是「有人接上了才画」。
        */}
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label="设置"
          title="设置"
          disabled={!onSettingsClick}
          onClick={() => onSettingsClick?.()}
        >
          <Settings className="size-3.5" />
        </Button>

        {touchPlatform ? null : (
          <>
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="最小化"
              title="最小化"
              onClick={() => void minimizeWindow()}
            >
              <Minus className="size-3.5" />
            </Button>

            <Button
              variant="ghost"
              size="icon-xs"
              aria-label={maximized ? "还原" : "最大化"}
              title={maximized ? "还原" : "最大化"}
              // Win11：悬停一会儿弹贴靠布局（非 Windows 时 showSnapLayout 是空操作）。
              onPointerEnter={() => {
                cancelSnap();
                snapTimer.current = window.setTimeout(() => {
                  snapTimer.current = null;
                  void showSnapLayout();
                }, SNAP_LAYOUT_HOVER_MS);
              }}
              onPointerLeave={cancelSnap}
              onClick={() => {
                cancelSnap();
                void toggleMaximizeWindow();
              }}
            >
              {maximized ? (
                <Copy className="size-3" />
              ) : (
                <Square className="size-3" />
              )}
            </Button>

            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="关闭"
              title="关闭"
              onClick={() => void closeWindow()}
            >
              <X className="size-3.5" />
            </Button>
          </>
        )}
      </div>
    </header>
  );
}
