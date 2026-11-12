import { describe, it, expect } from "vitest";
import {
  clampRect,
  moveRect,
  cornerResizeRect,
  rectForRatio,
  normalizeRectCrop,
} from "./portrait";

/** 自由矩形裁剪框（立绘）的核心数学：宽/高独立、迁移、预设比例。 */
describe("RectCrop（立绘自由裁剪）", () => {
  it("clampRect 夹到图内且宽高各自不低于 0.05", () => {
    expect(clampRect({ x: -0.2, y: 1.4, w: 1.5, h: 1.2 })).toEqual({
      x: 0,
      y: 0,
      w: 1,
      h: 1,
    });
    // 小框贴着右边，不越界：x 被推到 1-w。
    expect(clampRect({ x: 0.98, y: 0, w: 0.3, h: 0.3 })).toEqual({
      x: 0.7,
      y: 0,
      w: 0.3,
      h: 0.3,
    });
  });

  it("moveRect 只平移，不动宽高", () => {
    const c = { x: 0.2, y: 0.2, w: 0.4, h: 0.5 };
    const m = moveRect(c, 0.1, -0.1);
    expect(m.w).toBeCloseTo(0.4);
    expect(m.h).toBeCloseTo(0.5);
    expect(m.x).toBeCloseTo(0.3);
    expect(m.y).toBeCloseTo(0.1);
  });

  it("cornerResizeRect 宽/高独立——水平位移改宽、垂直改高，互不牵连", () => {
    const base = { x: 0.1, y: 0.1, w: 0.5, h: 0.5 };
    // 只向右拉（dw>0, dh=0）：宽变大，高不变。
    const widened = cornerResizeRect(base, 0.2, 0);
    expect(widened.w).toBeCloseTo(0.7);
    expect(widened.h).toBeCloseTo(0.5);
    // 只向下拉（dw=0, dh>0）：高变大，宽不变。
    const taller = cornerResizeRect(base, 0, 0.2);
    expect(taller.w).toBeCloseTo(0.5);
    expect(taller.h).toBeCloseTo(0.7);
    // 高不能越出下边界（y+h ≤ 1）：0.1 + 0.5 + 0.6 = 1.2 → 夹到 h=0.9。
    const clamped = cornerResizeRect(base, 0, 0.6);
    expect(clamped.h).toBeCloseTo(0.9);
  });

  it("rectForRatio 按目标宽高比 snap（面积≈原，居中），任意比例都成立", () => {
    const base = { x: 0.1, y: 0.1, w: 0.8, h: 0.8 };
    const a = 300 / 400; // imgAspect = W/H（竖图 300×400）
    const r = rectForRatio(base, 3, 4, a);
    // 屏幕宽高比 = w / (h/a) = w*a/h 应 ≈ 3/4。
    expect((r.w * a) / r.h).toBeCloseTo(3 / 4, 4);
    // 面积大致保持（夹紧前后）。
    expect(r.w * r.h).toBeGreaterThan(0.2);
  });

  it("normalizeRectCrop：新数据原样，老方形 size 版迁移成 w=h=size，脏数据返 undefined", () => {
    expect(normalizeRectCrop({ x: 0.1, y: 0.2, w: 0.4, h: 0.5 })).toEqual({
      x: 0.1,
      y: 0.2,
      w: 0.4,
      h: 0.5,
    });
    // 老数据：方形 size 版。
    expect(normalizeRectCrop({ x: 0.2, y: 0.2, size: 0.3 })).toEqual({
      x: 0.2,
      y: 0.2,
      w: 0.3,
      h: 0.3,
    });
    expect(normalizeRectCrop(undefined)).toBeUndefined();
    expect(normalizeRectCrop({ x: 0.2, y: 0.2 })).toBeUndefined();
  });
});
