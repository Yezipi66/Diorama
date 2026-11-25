import { describe, it, expect } from "vitest";
import { avatarRegion } from "./portrait";

/** 方形头像源区：非方图取较小边、在各自维度内居中、夹到图内。 */
describe("avatarRegion（圆头像取景）", () => {
  it("方图：居中取 size 方块", () => {
    // 100×100，框 {x:0.25,y:0.25,size:0.5} → 源区 50×50，位于 (25,25)。
    expect(avatarRegion({ x: 0.25, y: 0.25, size: 0.5 }, 100, 100)).toEqual({
      sx: 25,
      sy: 25,
      s: 50,
    });
  });

  it("竖图：取较小边（宽）当方块边长，垂直方向在框内居中", () => {
    // 100×200，框 {x:0,y:0.25,size:0.5}：rw=50, rh=100 → s=50（较小边）。
    // sx = 0；sy = 0.25*200 + (100-50)/2 = 50 + 25 = 75。
    expect(avatarRegion({ x: 0, y: 0.25, size: 0.5 }, 100, 200)).toEqual({
      sx: 0,
      sy: 75,
      s: 50,
    });
  });

  it("越界的框夹回图内（sx 不超 W-s，sy 不超 H-s）", () => {
    // 100×100，框贴到右下角：{x:0.9,y:0.9,size:0.5} → sx 夹到 50。
    const r = avatarRegion({ x: 0.9, y: 0.9, size: 0.5 }, 100, 100);
    expect(r.sx).toBe(50);
    expect(r.sy).toBe(50);
    expect(r.s).toBe(50);
  });
});
