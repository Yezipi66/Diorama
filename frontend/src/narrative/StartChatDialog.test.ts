import { describe, it, expect } from "vitest";
import { characterSpec, formatPosition } from "./StartChatDialog";

/**
 * `--characters` 的格式是 `id@realm:zone:scene:detail`。
 *
 * 拼错的话不会报错，只会静默地让位置变成空的 —— 世界注记里的移动就永远
 * 不出现，而界面上看不出任何异常。所以这一层值得锁死。
 */
describe("formatPosition", () => {
  it("四个层级都填了", () => {
    expect(
      formatPosition({ realm: "冥界", zone: "渡口", scene: "石阶", detail: "角落" }),
    ).toBe("冥界:渡口:石阶:角落");
  });

  it("全空时返回空串 —— 那是「不带位置」，不是空位置", () => {
    expect(formatPosition({ realm: "", zone: "", scene: "", detail: "" })).toBe("");
    expect(formatPosition({ realm: " ", zone: " ", scene: "", detail: " " })).toBe("");
  });

  it("部分填了就保留空段（位置是分层的，不能压缩）", () => {
    expect(formatPosition({ realm: "冥界", zone: "", scene: "石阶", detail: "" })).toBe(
      "冥界::石阶:",
    );
  });

  it("去掉各段前后空白", () => {
    expect(
      formatPosition({ realm: " 冥界 ", zone: "渡口", scene: " 石阶", detail: "角落 " }),
    ).toBe("冥界:渡口:石阶:角落");
  });
});

describe("characterSpec", () => {
  it("有位置时带上 @", () => {
    expect(
      characterSpec("char_00000003", { realm: "冥界", zone: "渡口", scene: "石阶", detail: "" }),
    ).toBe("char_00000003@冥界:渡口:石阶:");
  });

  it("没位置时就是裸 id，不带孤零零的 @", () => {
    expect(characterSpec("char_00000003", { realm: "", zone: "", scene: "", detail: "" })).toBe(
      "char_00000003",
    );
  });
});
