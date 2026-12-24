import { describe, expect, it } from "vitest";
import { selectedMemoriesCopy, selectedTurnsCopy } from "./uiCopy";

describe("多选计数文案", () => {
  it("完整句子模板：数字只出现一次，将来整句替换即可翻译", () => {
    expect(selectedTurnsCopy(1)).toBe("已选 1 条");
    expect(selectedTurnsCopy(3)).toBe("已选 3 条");
    expect(selectedMemoriesCopy(2)).toBe("已选 2 条统一记忆");
  });
});
