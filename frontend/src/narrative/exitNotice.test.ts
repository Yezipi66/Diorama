import { describe, it, expect } from "vitest";
import { exitNotice } from "./exitNotice";

describe("exitNotice", () => {
  it("报退出码", () => {
    expect(exitNotice({ code: 1, stderr_tail: [] })).toBe(
      "对话进程已结束（退出码 1）。",
    );
  });

  it("被信号杀死时不编一个 0", () => {
    const text = exitNotice({ code: null, stderr_tail: [] });
    expect(text).toContain("信号");
    expect(text).not.toContain("退出码 0");
  });

  it("带出 stderr 的最后几行", () => {
    const text = exitNotice({
      code: 101,
      stderr_tail: ["thread panicked", "at chat.rs:4389"],
    });
    expect(text).toContain("退出码 101");
    expect(text).toContain("thread panicked");
    expect(text).toContain("at chat.rs:4389");
  });

  it("stderr 很长时只留最后几行", () => {
    const tail = ["一", "二", "三", "四", "五", "最后一句"];
    const text = exitNotice({ code: 1, stderr_tail: tail });
    expect(text).toContain("最后一句");
    expect(text).not.toContain("一\n");
    expect(text).not.toContain("二\n");
  });

  it("没有 stderr 时不加空行", () => {
    const text = exitNotice({ code: 0, stderr_tail: [] });
    expect(text.split("\n")).toHaveLength(1);
  });
});
