import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { AppearanceSection } from "./AppearanceSection";
import {
  APPEARANCE_STORAGE_KEY,
  DEFAULT_APPEARANCE,
  applyTheme,
  detailPortraitMask,
  readAppearancePrefs,
} from "../layout/appearancePrefs";

/**
 * 外观一节的接线：控件 → localStorage → 角色管理页详情区的立绘。
 *
 * 这一节没有「保存」按钮，改一下就该落地 —— 所以这里断言的是**每次改完
 * 盘上是什么**，而不是「点了保存之后」。断盘上值这件事很重要：只在内存
 * 里改、重开就回去，与「改完不生效」是同一种欺骗。
 */

beforeEach(() => {
  window.localStorage.clear();
  document.documentElement.classList.remove("dark");
  delete document.documentElement.dataset.theme;
});

function stored(): unknown {
  const raw = window.localStorage.getItem(APPEARANCE_STORAGE_KEY);
  return raw ? JSON.parse(raw) : null;
}

describe("设置页 · 外观 · 详情区立绘", () => {
  it("主题默认浅色，点深色后落盘并切换根 class", () => {
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-theme-light") as HTMLButtonElement).getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(screen.getByTestId("field-theme-dark"));
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, theme: "dark" });

    applyTheme("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    applyTheme("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
  });

  it("默认显示立绘、渐隐起点 55%、不透明", () => {
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-detail-portrait") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("field-detail-portrait-fade") as HTMLInputElement).value).toBe("55");
    expect((screen.getByTestId("field-detail-portrait-opacity") as HTMLInputElement).value).toBe("100");
  });

  it("取消勾选后盘上记下「不显示」，两个滑杆同时禁用", () => {
    render(<AppearanceSection />);
    fireEvent.click(screen.getByTestId("field-detail-portrait"));

    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, detailPortrait: false });
    expect((screen.getByTestId("field-detail-portrait-fade") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByTestId("field-detail-portrait-opacity") as HTMLInputElement).disabled).toBe(true);
  });

  it("拖渐隐滑杆与不透明度滑杆，盘上各记各的", () => {
    render(<AppearanceSection />);

    fireEvent.change(screen.getByTestId("field-detail-portrait-fade"), { target: { value: "35" } });
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, detailPortraitFade: 35 });
    // 数值当场显示出来，不靠再点一次才知道调到哪儿。
    expect(screen.getByTestId("field-detail-portrait-fade-value").textContent).toBe("35%");

    fireEvent.change(screen.getByTestId("field-detail-portrait-opacity"), { target: { value: "60" } });
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, detailPortraitFade: 35, detailPortraitOpacity: 60 });
    expect(screen.getByTestId("field-detail-portrait-opacity-value").textContent).toBe("60%");
  });

  it("打开时读盘上的既有值", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ detailPortrait: false, detailPortraitFade: 20 }),
    );
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-detail-portrait") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("field-detail-portrait-fade") as HTMLInputElement).value).toBe("20");
    // 没存过的那一项按默认值显示，不是 NaN。
    expect((screen.getByTestId("field-detail-portrait-opacity") as HTMLInputElement).value).toBe("100");
  });

  it("老版本存的 listPortrait=false 仍然算「不显示」", () => {
    // 立绘从「左栏一块」改成「详情区背景」时，旧记录里只有 listPortrait。
    // 不读它，用户关掉的立绘会在升级后自己回来。
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: false, listPortraitHeight: "tall" }),
    );
    expect(readAppearancePrefs().detailPortrait).toBe(false);
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-detail-portrait") as HTMLInputElement).checked).toBe(false);
  });

  it("存了越界的百分比时收进可调区间", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ detailPortraitFade: 500, detailPortraitOpacity: -20 }),
    );
    const prefs = readAppearancePrefs();
    expect(prefs.detailPortraitFade).toBe(100);
    expect(prefs.detailPortraitOpacity).toBe(30);
  });

  it("存了半截 JSON 也不抛错", () => {
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, "{ not json");
    expect(readAppearancePrefs()).toEqual(DEFAULT_APPEARANCE);
  });

  it("改完之后通知同窗口的读者（详情区要跟着变）", () => {
    const heard = vi.fn();
    window.addEventListener("diorama:appearance-changed", heard);
    try {
      render(<AppearanceSection />);
      fireEvent.change(screen.getByTestId("field-detail-portrait-fade"), { target: { value: "40" } });
      expect(heard).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("diorama:appearance-changed", heard);
    }
  });
});

describe("立绘遮罩", () => {
  it("100% 起点表示不渐隐 —— 那条样式压根不写", () => {
    expect(detailPortraitMask(100)).toBeUndefined();
    expect(detailPortraitMask(120)).toBeUndefined();
    expect(detailPortraitMask(Number.NaN)).toBeUndefined();
  });

  it("起点 55% 时右边 55% 是实的，往左淡到 0", () => {
    expect(detailPortraitMask(55)).toBe(
      "linear-gradient(to left, rgba(0,0,0,1) 55%, rgba(0,0,0,0) 100%)",
    );
  });
});
