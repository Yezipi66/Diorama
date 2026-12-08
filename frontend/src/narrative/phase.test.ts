import { describe, expect, it } from "vitest";
import { phaseView } from "./phase";

const base = { character_id: "char_1", gender: "female", detail: null };

describe("phaseView", () => {
  it("speaks as the character, opener picked by gender", () => {
    expect(phaseView({ ...base, kind: "start" }, () => 0)?.text).toBe("我轻轻抬起眼…");
    expect(phaseView({ ...base, gender: "male", kind: "start" }, () => 0)?.text).toBe("我沉默了片刻…");
    expect(phaseView({ ...base, gender: "unspecified", kind: "start" }, () => 0.99)?.text).toBe("我正要开口…");
  });

  it("never shows a tool name", () => {
    const view = phaseView({ ...base, kind: "tool", detail: "perceive_nearby" });
    expect(view).toEqual({ text: "我环顾四周…", tone: "story" });
    const unknown = phaseView({ ...base, kind: "tool", detail: "set_own_principles" });
    expect(unknown?.text).not.toContain("set_own");
  });

  it("names the other person by their gender", () => {
    const tool = (detail: string) => phaseView({ ...base, gender: "male", kind: "tool", detail })?.text;
    expect(tool("observe_target female")).toBe("我打量着她…");
    expect(tool("observe_target male")).toBe("我打量着他…");
    expect(tool("observe_target neutral")).toBe("我打量着TA…");
    expect(tool("observe_target unspecified")).toBe("我打量着对方…");
    expect(tool("observe_target")).toBe("我打量着对方…");
  });

  it("states the error and the retry plainly", () => {
    const retry = phaseView({ ...base, kind: "retry", detail: "2/3 1500 限流（HTTP 429）" });
    expect(retry).toEqual({ text: "限流（HTTP 429），2 秒后第 2/3 次重试", tone: "status" });
    const failed = phaseView({ ...base, kind: "error", detail: "网络中断或超时" });
    expect(failed).toEqual({ text: "回复失败：网络中断或超时", tone: "error" });
  });

  it("ignores kinds it does not know", () => {
    expect(phaseView({ ...base, kind: "later" })).toBeNull();
  });
});
