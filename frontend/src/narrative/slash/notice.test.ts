import { describe, expect, it } from "vitest";
import { isNoticeCommand } from "./notice";

describe("isNoticeCommand", () => {
  it("把只改状态的命令认作通知", () => {
    expect(isNoticeCommand("/move user_00000002 天堂:天界大门:安检处")).toBe(true);
    expect(isNoticeCommand("  /heal 米迦勒 正常")).toBe(true);
    expect(isNoticeCommand("/map")).toBe(true);
  });

  it("会产生台词的命令和普通发言不算", () => {
    expect(isNoticeCommand("/as 米迦勒 走了。")).toBe(false);
    expect(isNoticeCommand("/retry")).toBe(false);
    expect(isNoticeCommand("/status")).toBe(false);
    expect(isNoticeCommand("/mover x")).toBe(false);
    expect(isNoticeCommand("move 到门口")).toBe(false);
  });
});
