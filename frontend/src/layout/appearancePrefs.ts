import { useCallback, useEffect, useState } from "react";

/**
 * 外观偏好：只影响界面怎么画，不参与对话、状态与任何一局的内容。
 *
 * # 为什么存 localStorage 而不是配置目录
 *
 * 这类偏好不属于某一局世界，也不该因为切换世界而重置；它跟着这台设备上
 * 的这份界面走。与 `useResizable` 存的栏宽同一个道理、同一个位置。写进
 * 配置目录反而要新增一个 `Settings` 字段并整包回传，而 `save_settings`
 * 全量覆盖 `env.conf` 的坑还没收 —— 不为一个显示开关去踩它。
 *
 * # 为什么要有变更通知
 *
 * 设置页在对话框里改，左栏立绘在对话框背后（角色管理页）。对话框不卸载
 * 背后那一页，所以它不知道值变了 —— 存完回到角色管理页会看到旧高度。写
 * 入后派发一个同窗口事件，读者随即重读，改完就能看见。
 */
export const APPEARANCE_STORAGE_KEY = "diorama.appearance";

/** 同窗口的变更通知。`storage` 事件只在**其他**标签页触发，这里用不上。 */
export const APPEARANCE_CHANGED = "diorama:appearance-changed";

export type ThemeChoice = "light" | "dark" | "system";

export interface AppearancePrefs {
  /**
   * 界面配色。只改 `:root` / `.dark` 两套 token 的选择，不参与世界内容。
   *
   * `system` 跟随操作系统；选定值存 localStorage，重开仍在。
   */
  theme: ThemeChoice;
  /**
   * 详情区是否把选中角色的立绘铺在他背后。
   *
   * 立绘属于角色，不属于列表：选中谁就画谁，没有立绘的人什么都不画。
   */
  detailPortrait: boolean;
  /** 立绘整体不透明度，100 = 完全不透明。 */
  detailPortraitOpacity: number;
  /**
   * 横向渐隐的起点，从右边量起，按详情区宽度的百分比算。100 = 不渐隐。
   *
   * 详情区右边是空的、左边压着字段，所以立绘贴右、向左淡出 —— 右边看得到人，
   * 左边让字段读得清。这个数就是「从右边多宽开始淡」，也就是那条曲线的起点。
   */
  detailPortraitFade: number;
}

/** 渐隐起点的可调范围（百分比）。 */
export const PORTRAIT_FADE = { min: 0, max: 100, step: 5 } as const;

/** 不透明度的可调范围（百分比）。30 以下基本看不清人。 */
export const PORTRAIT_OPACITY = { min: 30, max: 100, step: 5 } as const;

export const DEFAULT_APPEARANCE: AppearancePrefs = {
  theme: "light",
  detailPortrait: true,
  detailPortraitOpacity: 100,
  detailPortraitFade: 55,
};

/** 读一个百分比：认不出、越界、带小数都收进合法区间，不让页面因此打不开。 */
function percentIn(
  value: unknown,
  range: { min: number; max: number },
  fallback: number,
): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(range.max, Math.max(range.min, Math.round(value)));
}

/**
 * 立绘层要用的 `mask-image` 值；不需要渐隐时返回 `undefined`（那条样式压根不写）。
 *
 * 用遮罩而不是在上面盖一层底色：遮罩动的是图片自己的透明度，底下是什么颜色、
 * 换不换主题都不影响；盖底色则要跟背景完全一致，主题一变就露出接缝。
 */
export function detailPortraitMask(fadeStart: number): string | undefined {
  if (!Number.isFinite(fadeStart) || fadeStart >= 100) return undefined;
  const solid = Math.max(0, Math.min(100, fadeStart));
  return `linear-gradient(to left, rgba(0,0,0,1) ${solid}%, rgba(0,0,0,0) 100%)`;
}

/** 当前系统是否偏好深色；没有 matchMedia 的环境（部分测试）按浅色。 */
function systemPrefersDark(): boolean {
  return typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches;
}

/**
 * 把主题选择落到根元素。只切换 `.dark` 这个 token 分支，不重写任何颜色，
 * 所以两套主题共用同一份组件样式。
 */
export function applyTheme(choice: ThemeChoice): void {
  if (typeof document === "undefined") return;
  const dark = choice === "dark" || (choice === "system" && systemPrefersDark());
  document.documentElement.classList.toggle("dark", dark);
  document.documentElement.dataset.theme = choice;
}

/**
 * 读偏好。
 *
 * 读不出来（没存过 / 被禁 / 存了半截）一律回到默认值：外观偏好不该成为
 * 一个会让页面打不开的东西。
 */
export function readAppearancePrefs(): AppearancePrefs {
  try {
    const raw = window.localStorage.getItem(APPEARANCE_STORAGE_KEY);
    if (!raw) return DEFAULT_APPEARANCE;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return DEFAULT_APPEARANCE;
    const record = parsed as Record<string, unknown>;
    return {
      theme:
        record.theme === "light" || record.theme === "dark" || record.theme === "system"
          ? record.theme
          : DEFAULT_APPEARANCE.theme,
      // 老版本存的是 `listPortrait`（立绘在左栏那个布局）。读它当兜底，
      // 免得升级之后用户的「关掉立绘」被悄悄改回「开」。
      detailPortrait:
        typeof record.detailPortrait === "boolean"
          ? record.detailPortrait
          : typeof record.listPortrait === "boolean"
            ? record.listPortrait
            : DEFAULT_APPEARANCE.detailPortrait,
      detailPortraitOpacity: percentIn(
        record.detailPortraitOpacity,
        PORTRAIT_OPACITY,
        DEFAULT_APPEARANCE.detailPortraitOpacity,
      ),
      detailPortraitFade: percentIn(
        record.detailPortraitFade,
        PORTRAIT_FADE,
        DEFAULT_APPEARANCE.detailPortraitFade,
      ),
    };
  } catch {
    return DEFAULT_APPEARANCE;
  }
}

/** 写偏好，并通知同窗口的读者。写不进去（隐私模式）时静默 —— 本次仍然生效。 */
export function writeAppearancePrefs(next: AppearancePrefs): void {
  try {
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    /* 存不下就只在本页生效 */
  }
  window.dispatchEvent(new Event(APPEARANCE_CHANGED));
}

/**
 * 读 + 改。`update` 按当前盘上的值合并，避免两处各持一份旧副本互相覆盖。
 */
export function useAppearancePrefs(): {
  prefs: AppearancePrefs;
  update: (patch: Partial<AppearancePrefs>) => void;
} {
  const [prefs, setPrefs] = useState<AppearancePrefs>(readAppearancePrefs);

  useEffect(() => {
    const reread = () => setPrefs(readAppearancePrefs());
    window.addEventListener(APPEARANCE_CHANGED, reread);
    return () => window.removeEventListener(APPEARANCE_CHANGED, reread);
  }, []);

  const update = useCallback((patch: Partial<AppearancePrefs>) => {
    writeAppearancePrefs({ ...readAppearancePrefs(), ...patch });
  }, []);

  return { prefs, update };
}
