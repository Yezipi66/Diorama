import { describe, it, expect, vi, beforeEach } from "vitest";

/**
 * api 层必须把后端的真实形状转成前端 Message。
 *
 * 后端 get_session_history 返回 ChatOutput：snake_case，**没有** id / role /
 * timestamp。直接 cast 成 Message[] 会让 characterName 永远是 undefined，
 * 每一句角色台词都被渲染成用户输入。这组测试锁死转换本身。
 */

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { chatOutputToMessage, getSessionHistory, getChatStatus } from "./index";

describe("chatOutputToMessage", () => {
  it("角色台词转成 character 角色，保留 speaker_id 和名字", () => {
    const msg = chatOutputToMessage(
      {
        text: "无妨。（按着左臂退开半步）皮外伤。",
        character_name: "剑修",
        turn_id: "turn_7",
        speaker_id: "char_001",
      },
      0,
    );
    expect(msg.role).toBe("character");
    expect(msg.characterName).toBe("剑修");
    expect(msg.character_id).toBe("char_001");
    expect(msg.turn_id).toBe("turn_7");
    expect(msg.id).toBe("turn_7");
  });

  it("没有 speaker_id 和名字的行是用户发言", () => {
    const msg = chatOutputToMessage(
      { text: "这雨停得急。", character_name: null, turn_id: "turn_6", speaker_id: null },
      1,
    );
    expect(msg.role).toBe("user");
    expect(msg.characterName).toBeUndefined();
    expect(msg.character_id).toBeNull();
  });

  it("turn_id 缺失时用下标兜底，id 不会全是 undefined", () => {
    const a = chatOutputToMessage(
      { text: "一", character_name: "云锦", turn_id: null, speaker_id: "char_002" },
      0,
    );
    const b = chatOutputToMessage(
      { text: "二", character_name: "狐妖", turn_id: null, speaker_id: "char_003" },
      1,
    );
    expect(a.id).not.toBe(b.id);
  });
});

describe("getSessionHistory", () => {
  beforeEach(() => invokeMock.mockReset());

  it("把后端的 snake_case 数组转成 Message[]", async () => {
    invokeMock.mockResolvedValueOnce([
      { text: "这雨停得急。", character_name: null, turn_id: "t1", speaker_id: null },
      { text: "无妨。", character_name: "剑修", turn_id: "t2", speaker_id: "char_001" },
    ]);
    const out = await getSessionHistory("s1");
    expect(out).toHaveLength(2);
    expect(out[0].role).toBe("user");
    expect(out[1].role).toBe("character");
    expect(out[1].characterName).toBe("剑修");
  });

  it("后端返回 null 时得到空数组，不炸", async () => {
    invokeMock.mockResolvedValueOnce(null);
    await expect(getSessionHistory("s1")).resolves.toEqual([]);
  });
});

describe("getChatStatus", () => {
  beforeEach(() => invokeMock.mockReset());

  it("没有对话在跑时 running 为 false", async () => {
    invokeMock.mockResolvedValueOnce({ running: false, session_id: null });
    const status = await getChatStatus();
    expect(status.running).toBe(false);
    expect(status.session_id).toBeNull();
  });

  it("有对话在跑时给出会话 id", async () => {
    invokeMock.mockResolvedValueOnce({ running: true, session_id: "s_42" });
    const status = await getChatStatus();
    expect(status.running).toBe(true);
    expect(status.session_id).toBe("s_42");
  });
});
