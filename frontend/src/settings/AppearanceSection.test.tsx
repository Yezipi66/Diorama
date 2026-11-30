import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { AppearanceSection } from "./AppearanceSection";
import { APPEARANCE_STORAGE_KEY, readAppearancePrefs } from "../layout/appearancePrefs";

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
  it("默认显示立绘、档位为「标准」", () => {
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("field-list-portrait-standard") as HTMLInputElement).checked).toBe(true);
  });

  it("取消勾选后盘上记下「不显示」，档位选择同时禁用", () => {
    render(<AppearanceSection />);
    fireEvent.click(screen.getByTestId("field-list-portrait"));

    expect(stored()).toEqual({ listPortrait: false, listPortraitHeight: "standard" });
    expect((screen.getByTestId("field-list-portrait-tall") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByTestId("field-list-portrait-compact") as HTMLInputElement).disabled).toBe(true);
  });

  it("换档位后盘上记下新档位", () => {
    render(<AppearanceSection />);
    fireEvent.click(screen.getByTestId("field-list-portrait-tall"));
    expect(stored()).toEqual({ listPortrait: true, listPortraitHeight: "tall" });

    fireEvent.click(screen.getByTestId("field-list-portrait-compact"));
    expect(stored()).toEqual({ listPortrait: true, listPortraitHeight: "compact" });
  });

  it("打开时读盘上的既有值", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: false, listPortraitHeight: "compact" }),
    );
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("field-list-portrait-compact") as HTMLInputElement).checked).toBe(true);
  });

  it("存了一个认不出的档位时退回默认值，页面照常打开", () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: true, listPortraitHeight: " gigantic " }),
    );
    expect(readAppearancePrefs()).toEqual({ listPortrait: true, listPortraitHeight: "standard" });
    render(<AppearanceSection />);
    expect((screen.getByTestId("field-list-portrait-standard") as HTMLInputElement).checked).toBe(true);
  });

  it("存了半截 JSON 也不抛错", () => {
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, "{ not json");
    expect(readAppearancePrefs()).toEqual({ listPortrait: true, listPortraitHeight: "standard" });
  });

  it("改完之后通知同窗口的读者（角色管理页要跟着变高）", () => {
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
