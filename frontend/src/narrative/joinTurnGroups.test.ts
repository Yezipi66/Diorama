import { describe, it, expect } from "vitest";
import { joinTurnGroups, type TurnGroupDto } from "./joinTurnGroups";
import type { Message } from "../types/Message";

function user(id: string, text: string, turn_id?: string): Message {
  return { id, turn_id, role: "user", text, character_id: null, timestamp: 0 };
}
function char(id: string, who: string, text: string, turn_id?: string): Message {
  return { id, turn_id, role: "character", text, character_id: who, characterName: who, timestamp: 0 };
}
function group(group_id: string, user_turn_id: string | null, turn_ids: string[]): TurnGroupDto {
  return { group_id, user_turn_id, turn_ids, scene_at_start: "", reply_count: turn_ids.length, round_index: 0 };
}
const texts = (ms: Message[]) => ms.map((m) => m.text);

/**
 * #46：所有者真机 —— 乐观插入的用户句没有 turn_id，旧 join 把它们全塞进同一个
 * `__no_turn__` 桶，排在角色回复前面。`/retry` 重读历史后才恢复。
 */
describe("joinTurnGroups 尾组顺序（#46）", () => {
  it("实时：用户两句与角色回复交替，尾组保持到达顺序", () => {
    const history = [user("h1", "开场", "T-1"), char("h2", "A", "嗯", "T-2")];
    const live = [
      user("user_1", "你这是什么？"),
      char("live_1", "A", "一把琴", "T-3"),
      user("user_2", "哦？来历是什么？"),
      char("live_2", "B", "这是他母亲的遗物", "T-5"),
    ];
    const out = joinTurnGroups([...history, ...live], [group("g1", "T-1", ["T-2"])]);

    expect(out).toHaveLength(2);
    expect(texts(out[0].messages)).toEqual(["开场", "嗯"]);
    expect(out[1].groupId).toBe("__ungrouped__");
    expect(texts(out[1].messages)).toEqual([
      "你这是什么？",
      "一把琴",
      "哦？来历是什么？",
      "这是他母亲的遗物",
    ]);
  });

  it("重读历史后（每句都有 turn_id）与实时看到的顺序一致", () => {
    const history = [
      user("h1", "你这是什么？", "T-1"),
      char("h2", "A", "一把琴", "T-2"),
      user("h3", "哦？来历是什么？", "T-3"),
      char("h4", "B", "这是他母亲的遗物", "T-4"),
    ];
    const out = joinTurnGroups(history, [group("g1", "T-1", ["T-2"]), group("g2", "T-3", ["T-4"])]);
    expect(out.flatMap((g) => texts(g.messages))).toEqual([
      "你这是什么？",
      "一把琴",
      "哦？来历是什么？",
      "这是他母亲的遗物",
    ]);
  });

  it("join 上的消息不再出现在尾组，没 join 上的不丢", () => {
    const ms = [user("a", "u", "T-1"), char("b", "A", "r", "T-2"), char("c", "A", "孤儿", "T-9")];
    const out = joinTurnGroups(ms, [group("g1", "T-1", ["T-2"])]);
    expect(texts(out[0].messages)).toEqual(["u", "r"]);
    expect(texts(out[1].messages)).toEqual(["孤儿"]);
  });

  it("没有分组数据时整段一组，原样顺序", () => {
    const ms = [user("a", "1"), char("b", "A", "2", "T-2"), user("c", "3")];
    const out = joinTurnGroups(ms, []);
    expect(out).toHaveLength(1);
    expect(texts(out[0].messages)).toEqual(["1", "2", "3"]);
  });

  it("没有消息时返回空", () => {
    expect(joinTurnGroups([], [group("g1", "T-1", [])])).toEqual([]);
  });
});
