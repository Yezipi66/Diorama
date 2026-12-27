import { describe, it, expect } from "vitest";
import { render } from "@testing-library/react";
import { TurnGroup } from "./TurnGroup";
import type { Message } from "../types/Message";

/**
 * 叙事流里「谁跟谁之间要隔开」。
 *
 * 所有者 2026-10-22 真机验收：「两个用户的发言还是挤在一起了，没有修好」。
 *
 * # 根因：间距挂在消息自己身上
 *
 * 每条消息自己带 `mb-4` 的话，间距就成了**「谁紧跟谁，谁就没有上边距」**：
 *
 * - 第一个用户气泡有下边距、第二个没有上边距 → 两个用户气泡之间只剩
 *   第一个的那份；
 * - 角色的 `mb-4` 只挂在**有名牌的那条**上（`showHeader`）→ 同一个角色的
 *   连续发言**一点间距都没有**。
 *
 * # 修法：间距由容器给
 *
 * `TurnGroup` 的 runs 容器带 `space-y-3`（容器之间 12px），消息自己不再带
 * 边距。容器**内部**的连续发言仍然紧挨着 —— 那是同一个人的一段连续的话，
 * 本来就该连着读。
 */

function user(text: string, id: string): Message {
  return {
    id,
    role: "user",
    text,
    character_id: null,
    characterName: undefined,
    timestamp: 0,
  };
}

function character(text: string, id: string, speakerId: string): Message {
  return {
    id,
    role: "character",
    text,
    character_id: speakerId,
    characterName: "苏晚",
    timestamp: 0,
  };
}

describe("TurnGroup 的间距", () => {
  it("容器带 space-y —— 间隔由容器给，不在消息上", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={[
          { key: "u1", speakerId: null, messages: [user("第一句", "u1")] },
          { key: "u2", speakerId: null, messages: [user("第二句", "u2")] },
        ]}
      />,
    );
    const list = container.querySelector(".space-y-3");
    expect(list, "runs 容器必须带 space-y-3").not.toBeNull();
  });

  it("两个用户发言是两个容器（不合并），所以它们之间有间隔", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={[
          { key: "u1", speakerId: null, messages: [user("第一句", "u1")] },
          { key: "u2", speakerId: null, messages: [user("第二句", "u2")] },
        ]}
      />,
    );
    // 两个 run = 两个 div（`TurnGroup` 里 `runs.map` 的外层）。
    const runDivs = container.querySelectorAll(".space-y-3 > div");
    expect(runDivs.length).toBe(2);
  });

  it("同一个角色的连续发言在**同一个**容器里（它们本来就该连着读）", () => {
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={[
          {
            key: "c1",
            speakerId: "char_00000001",
            messages: [
              character("第一句", "c1", "char_00000001"),
              character("第二句", "c2", "char_00000001"),
            ],
          },
        ]}
      />,
    );
    const runDivs = container.querySelectorAll(".space-y-3 > div");
    expect(runDivs.length).toBe(1);
  });
});

describe("钉住的状态行画在那条消息之后", () => {
  it("移动回执排在下令那句之后、随后的回复之前", () => {
    const u = user("走吧", "m1");
    const a = character("跟紧我。", "m2", "char_00000001");
    const b = character("（合上簿子）", "m3", "char_00000002");
    const { container } = render(
      <TurnGroup
        sceneAtStart=""
        runs={[
          { key: "m1", speakerId: null, messages: [u] },
          { key: "m2", speakerId: "char_00000001", messages: [a] },
          { key: "m3", speakerId: "char_00000002", messages: [b] },
        ]}
        notesAfter={new Map([["m1", ["→ user_00000002 移动成功"]]])}
      />,
    );
    const text = container.textContent ?? "";
    const note = text.indexOf("移动成功");
    expect(note).toBeGreaterThan(text.indexOf("走吧"));
    expect(note).toBeLessThan(text.indexOf("跟紧我"));
    expect(container.querySelectorAll('[data-slot="runtime-note"]')).toHaveLength(1);
  });
});
