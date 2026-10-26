import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  resolveThemeColor,
  extractThemeColor,
  getThemeOverride,
  setThemeOverride,
  clearThemeCache,
  themeOverrideKey,
} from "./themeColor";

//  Vibrant 是唯一的 IO 边界：mock 掉它，提取逻辑本身就测得到。
vi.mock("node-vibrant/browser", () => ({
  Vibrant: { from: vi.fn() },
}));

import { Vibrant } from "node-vibrant/browser";

const mockedFrom = vi.mocked(Vibrant.from);

function swatchOf(rgb: [number, number, number], population = 10) {
  return { rgb, population };
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  clearThemeCache();
});

describe("themeColor", () => {
  it("手动覆盖优先于自动提取 —— 人定的 beats 机器猜的", async () => {
    setThemeOverride("char_1", "#ff8800");
    mockedFrom.mockReturnValue({
      getPalette: async () => ({ Vibrant: swatchOf([10, 20, 30]) }),
    } as never);

    const color = await resolveThemeColor("char_1", "data:image/png;base64,xxx");
    expect(color).toBe("#ff8800");
    //  有覆盖就根本不该去碰图片。
    expect(mockedFrom).not.toHaveBeenCalled();
  });

  it("没有覆盖才自动提取，且每角色只算一次（缓存）", async () => {
    const getPalette = vi.fn(async () => ({ Vibrant: swatchOf([250, 1, 2]) }));
    mockedFrom.mockReturnValue({ getPalette } as never);

    const first = await resolveThemeColor("char_2", "data:image/png;base64,aaa");
    expect(first).toBe("#fa0102");
    expect(mockedFrom).toHaveBeenCalledTimes(1);

    //  第二次直接吃缓存：同一个 dataUrl 也不再进 Vibrant。
    const second = await resolveThemeColor("char_2", "data:image/png;base64,aaa");
    expect(second).toBe("#fa0102");
    expect(mockedFrom).toHaveBeenCalledTimes(1);
    expect(getPalette).toHaveBeenCalledTimes(1);
  });

  it("Vibrant 主色缺席时退而求其次（人口最多的色板）", async () => {
    mockedFrom.mockReturnValue({
      getPalette: async () => ({
        Vibrant: undefined,
        Muted: swatchOf([1, 2, 3], 5),
        DarkVibrant: swatchOf([200, 100, 50], 99),
      }),
    } as never);

    expect(await extractThemeColor("data:image/png;base64,x")).toBe("#c86432");
  });

  it("提取失败缓存 null，而不是每次都炸", async () => {
    mockedFrom.mockReturnValue({
      getPalette: async () => {
        throw new Error("no pixels");
      },
    } as never);

    expect(await resolveThemeColor("char_3", "data:image/png;base64,bad")).toBeNull();
    expect(await resolveThemeColor("char_3", "data:image/png;base64,bad")).toBeNull();
  });

  it("没有立绘时直接给缓存/空，不碰 Vibrant", async () => {
    const color = await resolveThemeColor("char_4", null);
    expect(color).toBeNull();
    expect(mockedFrom).not.toHaveBeenCalled();
  });

  it("覆盖的存取是往返的，清除就是回到自动", async () => {
    expect(getThemeOverride("char_5")).toBeNull();
    setThemeOverride("char_5", "#12abef");
    expect(getThemeOverride("char_5")).toBe("#12abef");
    expect(themeOverrideKey("char_5")).toBe("diorama.theme-color.char_5");
    setThemeOverride("char_5", null);
    expect(getThemeOverride("char_5")).toBeNull();
  });
});
