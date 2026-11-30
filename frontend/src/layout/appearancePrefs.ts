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

/** 角色管理页左栏立绘的高度档位。 */
export type ListPortraitHeight = "compact" | "standard" | "tall";

/** 各档位的高度（px）。`compact` 让位给列表，`tall` 以立绘为主。 */
export const LIST_PORTRAIT_HEIGHTS: Record<ListPortraitHeight, number> = {
  compact: 132,
  standard: 208,
  tall: 300,
};

export const LIST_PORTRAIT_HEIGHT_LABELS: Record<ListPortraitHeight, string> = {
  compact: "紧凑",
  standard: "标准",
  tall: "完整",
};

export interface AppearancePrefs {
  /** 角色管理页左栏是否显示立绘。 */
  listPortrait: boolean;
  /** 左栏立绘的高度档位。 */
  listPortraitHeight: ListPortraitHeight;
}

export const DEFAULT_APPEARANCE: AppearancePrefs = {
  listPortrait: true,
  listPortraitHeight: "standard",
};

function isHeight(value: unknown): value is ListPortraitHeight {
  return value === "compact" || value === "standard" || value === "tall";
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
    const record = parsed as Partial<Record<keyof AppearancePrefs, unknown>>;
    return {
      listPortrait:
        typeof record.listPortrait === "boolean"
          ? record.listPortrait
          : DEFAULT_APPEARANCE.listPortrait,
      listPortraitHeight: isHeight(record.listPortraitHeight)
        ? record.listPortraitHeight
        : DEFAULT_APPEARANCE.listPortraitHeight,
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
