import { describe, it, expect } from "vitest";
import { mergeSpeakerRuns } from "./mergeSpeakerRuns";
import type { Message } from "../types/Message";

function message(
  id: string,
  characterId: string | null,
  text: string,
  turnId?: string,
): Message {
  return {
    id,
    turn_id: turnId,
    role: characterId === null ? "user" : "character",
    text,
    character_id: characterId,
    characterName: characterId === null ? undefined : "苏晚",
    timestamp: 0,
  };
}

describe("mergeSpeakerRuns", () => {
  /**
   * #6 第 6 条的真实形状：story_00000027 里苏晚的两条 turn 紧挨着，
   * 中间没有别人说话 —— 界面上却有两个「苏晚」头。
   */
  it("同一个角色的两条 turn 合成一个容器", () => {
    const runs = mergeSpeakerRuns([
      message("a", null, "这是哪?"),
      message("b", "char_00000001", "*海风卷着潮气扑进来。*", "T-1778"),
      message("c", "char_00000001", "*海风从门缝挤进来。*", "T-1779"),
    ]);

    expect(runs.map((r) => [r.speakerId, r.messages.length])).toEqual([
      [null, 1],
      ["char_00000001", 2],
    ]);
  });

  it("中间有别人说话就断开", () => {
    const runs = mergeSpeakerRuns([
      message("a", "char_00000001", "第一句"),
      message("b", null, "用户插了一句"),
      message("c", "char_00000001", "第二句"),
    ]);

    expect(runs.map((r) => r.messages.length)).toEqual([1, 1, 1]);
  });

  it("两个不同角色各自成段", () => {
    const runs = mergeSpeakerRuns([
      message("a", "char_00000001", "苏晚说"),
      message("b", "char_00000003", "鬼差说"),
    ]);

    expect(runs.map((r) => r.speakerId)).toEqual(["char_00000001", "char_00000003"]);
  });

  it("用户连发两条也各自成段（不合并）", () => {
    const runs = mergeSpeakerRuns([
      message("a", null, "第一句"),
      message("b", null, "第二句"),
    ]);

    expect(runs.map((r) => r.messages.length)).toEqual([1, 1]);
  });

  it("三个同角色发言合成一段，容器 key 是第一段的 id", () => {
    const runs = mergeSpeakerRuns([
      message("a", "char_00000001", "一"),
      message("b", "char_00000001", "二"),
      message("c", "char_00000001", "三"),
    ]);

    expect(runs).toHaveLength(1);
    expect(runs[0].key).toBe("a");
  });

  it("空列表产出空结果", () => {
    expect(mergeSpeakerRuns([])).toEqual([]);
  });
});
