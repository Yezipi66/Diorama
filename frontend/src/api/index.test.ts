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

import {
  chatOutputToMessage,
  getSessionHistory,
  getChatStatus,
  getSessionRoster,
  getWorldLorebook,
  isPlaceholderLine,
  NO_ACTIVE_SESSION,
} from "./index";

describe("chatOutputToMessage", () => {
  it("角色台词转成 character 角色，保留 speaker_id 和名字", () => {
    const msg = chatOutputToMessage(
      {
        text: "无妨。（按着左臂退开半步）皮外伤。",
        character_name: "剑修",
        turn_id: "turn_7",
        speaker_id: "char_001",
        scene: "",
      },
      0,
    )!;
    expect(msg.role).toBe("character");
    expect(msg.characterName).toBe("剑修");
    expect(msg.character_id).toBe("char_001");
    expect(msg.turn_id).toBe("turn_7");
    expect(msg.id).toBe("turn_7");
  });

  it("地点带过来；空串按没有处理", () => {
    const withScene = chatOutputToMessage(
      {
        text: "石阶上风大。",
        character_name: "剑修",
        turn_id: "turn_8",
        speaker_id: "char_001",
        scene: "冥界/渡口/石阶",
      },
      0,
    )!;
    expect(withScene.scene).toBe("冥界/渡口/石阶");

    const emptyScene = chatOutputToMessage(
      {
        text: "无妨。",
        character_name: "剑修",
        turn_id: "turn_9",
        speaker_id: "char_001",
        scene: "",
      },
      1,
    )!;
    expect(emptyScene.scene).toBeUndefined();
  });

  it("没有 speaker_id 和名字的行是用户发言", () => {
    const msg = chatOutputToMessage(
      { text: "这雨停得急。", character_name: null, turn_id: "turn_6", speaker_id: null, scene: "" },
      1,
    )!;
    expect(msg.role).toBe("user");
    expect(msg.characterName).toBeUndefined();
    expect(msg.character_id).toBeNull();
  });

  it("turn_id 缺失时用下标兜底，id 不会全是 undefined", () => {
    const a = chatOutputToMessage(
      { text: "一", character_name: "云锦", turn_id: null, speaker_id: "char_002", scene: "" },
      0,
    );
    const b = chatOutputToMessage(
      { text: "二", character_name: "狐妖", turn_id: null, speaker_id: "char_003", scene: "" },
      1,
    );
    expect(a!.id).not.toBe(b!.id);
  });

  /**
   * Hark 阻塞项 1：真实 store 的 turns 表里有 `[role_reply]` 这种模板标记，
   * 不是任何角色说的话。渲染出协议标记就是 bug。
   */
  it("协议占位符 [role_reply] 不产出消息", () => {
    const msg = chatOutputToMessage(
      { text: "[role_reply]", character_name: "char_00000100", turn_id: "T-2", speaker_id: "char_00000100", scene: "" },
      0,
    );
    expect(msg).toBeNull();
  });

  it("前后有空白的占位符也算", () => {
    expect(isPlaceholderLine("  [role_reply]\n")).toBe(true);
  });

  /** 角色真的说了方括号内容时不能误杀。 */
  it("角色台词里的方括号叙事不是占位符", () => {
    expect(isPlaceholderLine("[鬼差不语]")).toBe(false);
    const msg = chatOutputToMessage(
      { text: "[鬼差不语]", character_name: "鬼差", turn_id: "T-9", speaker_id: "char_00000100", scene: "" },
      0,
    );
    expect(msg).not.toBeNull();
  });

  /**
   * Hark 阻塞项 3：角色卡查不到时后端返回 character_name: null 但
   * speaker_id 有值。那条仍是**角色台词**，不能因为没名字就画成用户输入。
   */
  it("名字缺失但有 speaker_id 的行仍是角色台词", () => {
    const msg = chatOutputToMessage(
      { text: "无妨。", character_name: null, turn_id: "T-2", speaker_id: "char_00000100", scene: "" },
      0,
    );
    expect(msg!.role).toBe("character");
    expect(msg!.character_id).toBe("char_00000100");
    expect(msg!.characterName).toBeUndefined();
  });
});

describe("getSessionHistory", () => {
  beforeEach(() => invokeMock.mockReset());

  it("把后端的 snake_case 数组转成 Message[]", async () => {
    invokeMock.mockResolvedValueOnce([
      { text: "这雨停得急。", character_name: null, turn_id: "t1", speaker_id: null, scene: "" },
      { text: "无妨。", character_name: "剑修", turn_id: "t2", speaker_id: "char_001", scene: "" },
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

  /**
   * 以真实 fixture 的行为作输入：录制的会话里就有 `[role_reply]` 那一行，
   * 它必须被过滤掉，而不是渲染成一条空角色台词。
   */
  it("过滤掉占位符行，其余照常返回", async () => {
    invokeMock.mockResolvedValueOnce([
      { text: "哎哟，这大半夜的……", character_name: null, turn_id: "T-1", speaker_id: null, scene: "" },
      { text: "[role_reply]", character_name: null, turn_id: "T-2", speaker_id: "char_00000100", scene: "" },
      { text: "哟，这位朋友，好眼力。", character_name: "吟游诗人", turn_id: "T-4", speaker_id: "char_00000106", scene: "" },
    ]);
    const out = await getSessionHistory("story_00000001");
    expect(out).toHaveLength(2);
    expect(out.map((m) => m.id)).toEqual(["T-1", "T-4"]);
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

describe("getSessionRoster", () => {
  beforeEach(() => invokeMock.mockReset());

  it("按会话 id 读名册", async () => {
    invokeMock.mockResolvedValueOnce([
      { character_id: "char_00000001", name: "苏晚" },
      { character_id: "char_00000003", name: null },
    ]);
    const roster = await getSessionRoster("story_00000042");

    expect(invokeMock).toHaveBeenCalledWith("get_session_roster", {
      sessionId: "story_00000042",
    });
    expect(roster).toHaveLength(2);
    expect(roster[0].name).toBe("苏晚");
    // 查不到卡的角色**在**名册里，只是没有名字 —— 不能被丢掉。
    expect(roster[1].character_id).toBe("char_00000003");
    expect(roster[1].name).toBeNull();
  });

  it("后端返回 null 时得到空数组，不炸", async () => {
    invokeMock.mockResolvedValueOnce(null);
    await expect(getSessionRoster("story_00000042")).resolves.toEqual([]);
  });
});

describe("getWorldLorebook 的形状校验", () => {
  beforeEach(() => invokeMock.mockReset());

  it("正常对象原样返回，enabled 缺失时补空表", async () => {
    invokeMock.mockResolvedValueOnce({
      present: true,
      chapters: [{ id: "c1", title: "序章", entries: [] }],
      history: [],
    });
    const view = await getWorldLorebook("story_00000042");
    expect(view.present).toBe(true);
    expect(view.chapters).toHaveLength(1);
    expect(view.enabled).toEqual({});
  });

  it("返回数组（装配错形状）时抛可展示的中文，不让 TypeError 穿透", async () => {
    // 曾经的回归：mock 把 WorldView 给成 []，组件里 `[].chapters.map` 抛
    // `TypeError: Cannot read properties of undefined`，那句话直接显示在界面上。
    invokeMock.mockResolvedValueOnce([]);
    await expect(getWorldLorebook("story_00000042")).rejects.toThrow(
      "返回的数据不完整",
    );
  });

  it("返回 null 时同样抛中文，不抛英文", async () => {
    invokeMock.mockResolvedValueOnce(null);
    await expect(getWorldLorebook("story_00000042")).rejects.toThrow(
      "返回的数据不完整",
    );
  });
});

describe("NO_ACTIVE_SESSION 的前后端一致性", () => {
  // 这个串是**接口的一部分**：后端拿它当「没有正在运行的世界」的状态返回，
  // 前端用 `message.includes(...)` 判定并静默处理。只改一边，比对就会失败，
  // 于是「没进入世界」这个正常状态被当成真错误弹给用户 —— 之前没有任何测试
  // 守着这条约定，改一边不会被发现。
  it("前端常量与 Rust 侧逐字一致", () => {
    // @ts-expect-error type error without @types/node package
    const fs = require("node:fs") as typeof import("node:fs");
    // @ts-expect-error type error without @types/node package
    const path = require("node:path") as typeof import("node:path");
    // @ts-expect-error type error without @types/node package
    const rustPath = path.resolve(process.cwd(), "src-tauri/src/lib.rs");
    const rust = fs.readFileSync(rustPath, "utf8");
    const match = rust.match(/const NO_ACTIVE_SESSION: &str = "([^"]*)"/);
    expect(match).not.toBeNull();
    expect(NO_ACTIVE_SESSION).toBe(match![1]);
  });
});
