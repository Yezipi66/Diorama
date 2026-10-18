import { describe, it, expect } from "vitest";
import { buildStreamSections, mergeSpeakerRuns } from "./mergeSpeakerRuns";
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

/**
 * 跨节的连续发言：实时流里分组数据可能是一份**中途快照**（开局时查一次，
 * 那时第一条回复已经落库），于是同一段连续发言被切成「有名分的节」和
 * 「未分组尾节」两截 —— 界面上就是两个名牌。owner 实测到过：鬼差连着三条
 * 回复，窗口里出现两个「鬼差」头。
 */
describe("buildStreamSections", () => {
  function group(groupId: string, sceneAtStart: string, messages: Message[]) {
    return { groupId, sceneAtStart, messages };
  }

  it("跨节的同一角色连续发言并成一个容器（owner 实测形状）", () => {
    const sections = buildStreamSections([
      group("g_1782", "", [message("m1", "char_00000003", "第一句", "T-1783")]),
      group("__ungrouped__", "", [
        message("m2", "char_00000003", "第二句", "T-1784"),
        message("m3", "char_00000003", "第三句", "T-1785"),
        message("m4", "char_00000001", "苏晚的话", "T-1786"),
      ]),
    ]);

    // 鬼差的三条发言在同一个容器里：一个名牌，三条内容。
    expect(sections[0].runs.map((r) => [r.speakerId, r.messages.length])).toEqual([
      ["char_00000003", 3],
    ]);
    // 第二个节只剩苏晚那条。
    expect(sections[1].runs.map((r) => r.speakerId)).toEqual(["char_00000001"]);
  });

  it("下一节带场景行时不合并（场景变了就是断开）", () => {
    const sections = buildStreamSections([
      group("g1", "", [message("a", "char_1", "甲")]),
      group("g2", "灯塔镇 › 廊子", [message("b", "char_1", "乙")]),
    ]);

    expect(sections[0].runs.map((r) => r.messages.length)).toEqual([1]);
    expect(sections[1].runs.map((r) => r.messages.length)).toEqual([1]);
    expect(sections[1].sceneAtStart).toBe("灯塔镇 › 廊子");
  });

  it("下一节以别的说话人开头时原样保留", () => {
    const sections = buildStreamSections([
      group("g1", "", [message("a", "char_1", "甲")]),
      group("g2", "", [message("b", "char_2", "乙")]),
    ]);

    expect(sections[0].runs[0].speakerId).toBe("char_1");
    expect(sections[1].runs[0].speakerId).toBe("char_2");
  });

  it("下一节以用户发言开头时原样保留（用户打断对话）", () => {
    const sections = buildStreamSections([
      group("g1", "", [message("a", "char_1", "甲")]),
      group("g2", "", [message("b", null, "用户又说了一句")]),
    ]);

    expect(sections[0].runs[0].speakerId).toBe("char_1");
    expect(sections[1].runs[0].speakerId).toBeNull();
  });

  it("单节内部照旧合并（历史加载路径）", () => {
    const sections = buildStreamSections([
      group("g", "", [
        message("a", "char_1", "甲"),
        message("b", "char_1", "乙"),
        message("c", null, "用户"),
      ]),
    ]);

    expect(sections[0].runs.map((r) => [r.speakerId, r.messages.length])).toEqual([
      ["char_1", 2],
      [null, 1],
    ]);
  });

  it("空输入产出空结果", () => {
    expect(buildStreamSections([])).toEqual([]);
  });
});
