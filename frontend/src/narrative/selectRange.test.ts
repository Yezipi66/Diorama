import { describe, expect, it } from "vitest";
import { idsBetween, rangeHint } from "./selectRange";

const boxes = ["a", "b", "c", "d", "e"].map((id, i) => ({
  id,
  top: i * 100,
  bottom: i * 100 + 90,
}));

describe("选择到这里", () => {
  it("锚点翻到屏幕上方：选到最下面看得见的那条，箭头朝下", () => {
    expect(rangeHint(boxes, "a", 200, 400)).toEqual({
      direction: "down",
      targetId: "d",
    });
  });
  it("锚点翻到屏幕下方：选到最上面看得见的那条，箭头朝上", () => {
    expect(rangeHint(boxes, "e", 50, 250)).toEqual({
      direction: "up",
      targetId: "a",
    });
  });
  it("锚点还在屏幕里：没有按钮", () => {
    expect(rangeHint(boxes, "c", 150, 350)).toBeNull();
    expect(rangeHint(boxes, null, 0, 500)).toBeNull();
  });
  it("两端都算，先后不论", () => {
    expect(idsBetween(["a", "b", "c", "d"], "d", "b")).toEqual(["b", "c", "d"]);
    expect(idsBetween(["a", "b"], "a", "x")).toEqual([]);
  });
});
