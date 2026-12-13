import { describe, it, expect, vi, beforeAll, beforeEach } from "vitest";
import { render, waitFor } from "@testing-library/react";
import { TurnGroup } from "./TurnGroup";
import type { Message } from "../types/Message";

/**
 * 地点变化 → 一行「场景由 A 切换至 B」。
 *
 * 四条契约：换场要出现、同地不出现、缺一边不出现、跨轮组也要出现。
 * 换场行是显示元素，不往消息数组里加假消息 —— 这里只检查界面上的文字。
 */

beforeAll(() => {
  // jsdom 没有实现 `scrollIntoView`（NarrativeStream 挂载时会调用）。
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
});

const fixture = vi.hoisted(() => ({
  history: [] as Message[],
  groups: [] as unknown[],
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getSessionHistory: vi.fn(async () => fixture.history),
    getSessionHistoryPage: vi.fn(async () => ({ messages: fixture.history, hasMore: false, firstSeq: null })),
    groupTurns: vi.fn(async () => fixture.groups),
    sendMessage: vi.fn(async () => ""),
    getVisibilityMap: vi.fn(async () => ({})),
  };
});

import { NarrativeStream } from "./NarrativeStream";

function message(
  id: string,
  text: string,
  scene?: string,
  speakerId = "char_00000001",
): Message {
  return {
    id,
    role: "character",
    text,
    character_id: speakerId,
    characterName: "苏晚",
    scene,
    timestamp: 0,
  };
}

/** 一段连续发言里的两条消息。 */
function groupOf(messages: Message[]) {
  return [
    {
      key: messages[0].id,
      speakerId: messages[0].character_id ?? null,
      messages,
    },
  ];
}

function showsShift(container: HTMLElement, from: string, to: string): boolean {
  const pattern = new RegExp(
    `场景由\\s*${from}\\s*切换至\\s*${to}`,
  );
  return pattern.test(container.textContent ?? "");
}

describe("叙述流里的换场行", () => {
  it("相邻两条地点不同：出现「场景由 X 切换至 Y」", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={groupOf([
          message("m1", "第一句。", "冥界/渡口/石阶"),
          message("m2", "第二句。", "冥界/渡口/岸边"),
        ])}
      />,
    );

    expect(showsShift(container, "冥界/渡口/石阶", "冥界/渡口/岸边")).toBe(true);
  });

  it("地点相同：不出现换场行", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={groupOf([
          message("m1", "第一句。", "冥界/渡口/石阶"),
          message("m2", "第二句。", "冥界/渡口/石阶"),
        ])}
      />,
    );

    expect(container.textContent).not.toContain("场景由");
  });

  it("有一条地点为空：不出现换场行", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={groupOf([
          message("m1", "第一句。", "冥界/渡口/石阶"),
          message("m2", "第二句。"),
        ])}
      />,
    );

    expect(container.textContent).not.toContain("场景由");
  });

  it("跨轮组：上一组末尾与下一组开头地点不同，也出现换场行", async () => {
    fixture.history = [
      message("t1", "上一组的话。", "冥界/渡口/石阶", "char_00000001"),
      message("t2", "下一组的话。", "冥界/渡口/岸边", "char_00000003"),
    ];
    fixture.groups = [
      {
        group_id: "g1",
        user_turn_id: null,
        turn_ids: ["t1"],
        scene_at_start: "冥界/渡口/石阶",
        reply_count: 1,
        round_index: 1,
      },
      {
        group_id: "g2",
        user_turn_id: null,
        turn_ids: ["t2"],
        scene_at_start: "冥界/渡口/岸边",
        reply_count: 1,
        round_index: 2,
      },
    ];

    const { container } = render(
      <NarrativeStream sessionId="story_1" running={true} />,
    );

    await waitFor(() => {
      expect(container.textContent).toContain("下一组的话。");
    });
    expect(showsShift(container, "冥界/渡口/石阶", "冥界/渡口/岸边")).toBe(true);
  });
});

beforeEach(() => {
  fixture.history = [];
  fixture.groups = [];
});
