import { describe, expect, it } from "vitest";
import { phaseView } from "./phase";

const base = { character_id: "char_1", gender: "female", detail: null };

describe("phaseView", () => {
  it("picks the opener from the gender pool", () => {
    expect(phaseView({ ...base, kind: "start" }, "米迦勒", () => 0)?.text).toBe("米迦勒轻轻抬起眼…");
    expect(phaseView({ ...base, gender: "male", kind: "start" }, "墨隐", () => 0)?.text).toBe("墨隐沉默了片刻…");
    expect(phaseView({ ...base, gender: "unspecified", kind: "start" }, "甲", () => 0.99)?.text).toBe("甲正要开口…");
  });

  it("never shows a tool name", () => {
    const view = phaseView({ ...base, kind: "tool", detail: "perceive_nearby" }, "米迦勒");
    expect(view).toEqual({ text: "米迦勒环顾四周…", tone: "story" });
    const unknown = phaseView({ ...base, kind: "tool", detail: "set_own_principles" }, "米迦勒");
    expect(unknown?.text).not.toContain("set_own");
  });

  it("states the error and the retry plainly", () => {
    const retry = phaseView({ ...base, kind: "retry", detail: "2/3 1500 限流（HTTP 429）" }, "米迦勒");
    expect(retry).toEqual({ text: "限流（HTTP 429），2 秒后第 2/3 次重试", tone: "status" });
    const failed = phaseView({ ...base, kind: "error", detail: "网络中断或超时" }, "米迦勒");
    expect(failed).toEqual({ text: "回复失败：网络中断或超时", tone: "error" });
  });

  it("ignores kinds it does not know", () => {
    expect(phaseView({ ...base, kind: "later" }, "米迦勒")).toBeNull();
  });
});
