import { describe, it, expect } from "vitest";
import { parseInnerThought } from "./parseInnerThought";

describe("parseInnerThought", () => {
  it("把中文括号内容切成内心想法", () => {
    expect(parseInnerThought("无妨。（按着左臂退开半步）皮外伤。")).toEqual([
      { kind: "spoken", text: "无妨。" },
      { kind: "thought", text: "按着左臂退开半步" },
      { kind: "spoken", text: "皮外伤。" },
    ]);
  });

  it("把英文括号内容切成内心想法", () => {
    expect(parseInnerThought("No matter. (steps back) Just a scratch.")).toEqual([
      { kind: "spoken", text: "No matter. " },
      { kind: "thought", text: "steps back" },
      { kind: "spoken", text: " Just a scratch." },
    ]);
  });

  it("没有括号时整段都是说出来的话", () => {
    expect(parseInnerThought("他的伤我来。")).toEqual([
      { kind: "spoken", text: "他的伤我来。" },
    ]);
  });

  it("括号在开头时没有前置的 spoken 段", () => {
    expect(parseInnerThought("（叹气）算了。")).toEqual([
      { kind: "thought", text: "叹气" },
      { kind: "spoken", text: "算了。" },
    ]);
  });

  it("相邻的同类片段合并成一段", () => {
    expect(parseInnerThought("（A）（B）说话")).toEqual([
      { kind: "thought", text: "AB" },
      { kind: "spoken", text: "说话" },
    ]);
  });

  it("空括号不产出 thought 段", () => {
    expect(parseInnerThought("说话（）继续")).toEqual([
      { kind: "spoken", text: "说话继续" },
    ]);
  });

  it("空字符串产出空数组", () => {
    expect(parseInnerThought("")).toEqual([]);
  });
});
