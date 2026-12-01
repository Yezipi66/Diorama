import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { AppearanceSection } from "./AppearanceSection";
import {
  APPEARANCE_STORAGE_KEY,
  DEFAULT_APPEARANCE,
  portraitMask,
  readAppearancePrefs,
} from "../layout/appearancePrefs";

/**
 * 外观一节的接线：控件 → localStorage → 角色管理页的左栏立绘。
 *
 * 这一节没有「保存」按钮，改一下就该落地 —— 所以这里断言的是**每次改完
 * 盘上是什么**，而不是「点了保存之后」。断盘上值这件事很重要：只在内存
 * 里改、重开就回去，与「改完不生效」是同一种欺骗。
 */

beforeEach(() => {
  window.localStorage.clear();
});

function stored(): unknown {
  const raw = window.localStorage.getItem(APPEARANCE_STORAGE_KEY);
  return raw ? JSON.parse(raw) : null;
}

describe("设置页 · 外观 · 角色栏立绘", () => {
  it("默认显示立绘、档位为「标准」、不渐隐、不透明", () => {
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("field-list-portrait-standard") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("field-list-portrait-fade") as HTMLInputElement).value).toBe("0");
    expect((screen.getByTestId("field-list-portrait-opacity") as HTMLInputElement).value).toBe("100");
  });

  it("取消勾选后盘上记下「不显示」，其余控件同时禁用", () => {
    render(<AppearanceSection />);
    fireEvent.click(screen.getByTestId("field-list-portrait"));

    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, listPortrait: false });
    expect((screen.getByTestId("field-list-portrait-tall") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByTestId("field-list-portrait-compact") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByTestId("field-list-portrait-fade") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByTestId("field-list-portrait-opacity") as HTMLInputElement).disabled).toBe(true);
  });

  it("换档位后盘上记下新档位", () => {
    render(<AppearanceSection />);
    fireEvent.click(screen.getByTestId("field-list-portrait-tall"));
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, listPortraitHeight: "tall" });

    fireEvent.click(screen.getByTestId("field-list-portrait-compact"));
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, listPortraitHeight: "compact" });
  });

  it("拖渐隐滑杆与不透明度滑杆，盘上各记各的", () => {
    render(<AppearanceSection />);

    fireEvent.change(screen.getByTestId("field-list-portrait-fade"), { target: { value: "35" } });
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, listPortraitFade: 35 });
    // 数值当场显示出来，不靠再点一次才知道调到哪儿。
    expect(screen.getByTestId("field-list-portrait-fade-value").textContent).toBe("35%");

    fireEvent.change(screen.getByTestId("field-list-portrait-opacity"), { target: { value: "60" } });
    expect(stored()).toEqual({ ...DEFAULT_APPEARANCE, listPortraitFade: 35, listPortraitOpacity: 60 });
    expect(screen.getByTestId("field-list-portrait-opacity-value").textContent).toBe("60%");
  });

  it("打开时读盘上的既有值", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: false, listPortraitHeight: "compact" }),
    );
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("field-list-portrait-compact") as HTMLInputElement).checked).toBe(true);
    // 老版本的记录里没有这两个键：按默认值显示，不是 NaN。
    expect((screen.getByTestId("field-list-portrait-fade") as HTMLInputElement).value).toBe("0");
    expect((screen.getByTestId("field-list-portrait-opacity") as HTMLInputElement).value).toBe("100");
  });

  it("存了一个认不出的档位时退回默认值，页面照常打开", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: true, listPortraitHeight: " gigantic " }),
    );
    expect(readAppearancePrefs()).toEqual(DEFAULT_APPEARANCE);
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait-standard") as HTMLInputElement).checked).toBe(true);
  });

  it("存了越界的百分比时收进可调区间", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortraitFade: 500, listPortraitOpacity: -20 }),
    );
    const prefs = readAppearancePrefs();
    expect(prefs.listPortraitFade).toBe(70);
    expect(prefs.listPortraitOpacity).toBe(30);
  });

  it("存了半截 JSON 也不抛错", () => {
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, "{ not json");
    expect(readAppearancePrefs()).toEqual(DEFAULT_APPEARANCE);
  });

  it("改完之后通知同窗口的读者（角色管理页要跟着变）", () => {
    const heard = vi.fn();
    window.addEventListener("diorama:appearance-changed", heard);
    try {
      render(<AppearanceSection />);
      fireEvent.click(screen.getByTestId("field-list-portrait-tall"));
      expect(heard).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("diorama:appearance-changed", heard);
    }
  });
});

describe("立绘遮罩", () => {
  it("不渐隐时不给遮罩值 —— 那条样式压根不写", () => {
    expect(portraitMask(0)).toBeUndefined();
    expect(portraitMask(-10)).toBeUndefined();
    expect(portraitMask(Number.NaN)).toBeUndefined();
  });

  it("渐隐 30% 时从 70% 高度开始淡，到 100% 全透明", () => {
    expect(portraitMask(30)).toBe(
      "linear-gradient(to bottom, rgba(0,0,0,1) 70%, rgba(0,0,0,0) 100%)",
    );
  });
});
