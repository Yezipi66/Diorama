import { describe, it, expect, vi, beforeEach } from "vitest";

/**
 * 「进入这个会话」= 切换世界。
 *
 * 两条裁决（#11 第 2 条）：
 * - **停当前子进程再切**；
 * - **仅在角色正在生成回复时**二次确认（确认框在 App 层，这里测的是
 *   「什么时候需要问」的那条界线）。
 *
 * 前端测试**不碰后端**：这里注入假的依赖，断言的是**调用顺序**和
 * **参数**——那两样是这一页最容易错的地方：
 * - 顺序错了 = 两个世界同时在跑（`send_message` 会把话发给旧世界）。
 * - 参数错了 = 带了不存在的角色卡，CLI 直接报错退出。
 */

import {
  enterSession,
  type EnterSessionDeps,
} from "./enterSession";
import type {
  SessionSummaryDto,
  StartupInfoDto,
  StartChatParams,
} from "../api";

const SESSION: SessionSummaryDto = {
  session_id: "story_00000042",
  turn_count: 7,
  title: "云隐剑冢",
  last_user_message_at: 1_700_000_000_000,
  last_reply_at: 1_700_000_001_000,
};

const INFO: StartupInfoDto = {
  cards_dir: "/tmp/cards",
  store: "/tmp/memory.db",
  config_dir: "/tmp/config",
  user_cards: [
    { character_id: "user_00000002", name: "旅人", species: "人类", active: true },
  ],
  characters: [
    { character_id: "char_00000001", name: "云锦", species: "人", active: true },
    { character_id: "char_00000003", name: "剑修", species: "人", active: true },
  ],
};

interface Recorder extends EnterSessionDeps {
  calls: string[];
  started: StartChatParams[];
  stopped: number;
}

function makeDeps(
  overrides: Partial<EnterSessionDeps> = {},
): Recorder {
  const calls: string[] = [];
  const started: StartChatParams[] = [];
  const rec = {
    calls,
    started,
    stopped: 0,
    stopChat: vi.fn(async () => {
      calls.push("stop");
      rec.stopped += 1;
      return "Chat stopped";
    }),
    getStartupInfo: vi.fn(async () => {
      calls.push("startupInfo");
      return INFO;
    }),
    getSessionRoster: vi.fn(async () => {
      calls.push("sessionRoster");
      return [
        { character_id: "char_00000001", name: "云锦" },
        { character_id: "char_00000003", name: "剑修" },
      ];
    }),
    getSpeakerStats: vi.fn(async () => {
      calls.push("speakerStats");
      return [
        { character_id: "char_00000001", count: 5 },
        { character_id: "char_00000003", count: 2 },
      ];
    }),
    startChat: vi.fn(async (params: StartChatParams) => {
      calls.push("startChat");
      started.push(params);
      return "Chat started";
    }),
    ...overrides,
  };
  return rec as Recorder;
}

describe("enterSession", () => {
  beforeEach(() => vi.clearAllMocks());

  it("先停子进程，再起新会话", async () => {
    const deps = makeDeps();
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(true);
    // 顺序是这一页最要紧的东西：反了就是两个世界同时在跑。
    expect(deps.calls).toEqual(["startupInfo", "stop", "sessionRoster", "startChat"]);
    expect(deps.calls.indexOf("stop")).toBeLessThan(deps.calls.indexOf("startChat"));
  });

  it("用 --session 续上这个会话，不是开新故事", async () => {
    const deps = makeDeps();
    await enterSession(SESSION, deps);

    expect(deps.started).toHaveLength(1);
    expect(deps.started[0].session).toBe("story_00000042");
    expect(deps.started[0].user).toBe("user_00000002");
    expect(deps.started[0].store).toBe("/tmp/memory.db");
  });

  /**
   * ⭐ 名册来自**名册表**，不是发言记录。
   *
   * 这条锁住「不用 get_speaker_stats 近似」：发言统计是「最近谁说过话」，
   * 很久没说话的角色会掉出去 —— 那个世界就少了人，而界面上看不出为什么。
   */
  it("带进世界的是名册里的人，不是最近说过话的人", async () => {
    const deps = makeDeps();
    await enterSession(SESSION, deps);

    expect(deps.started[0].characters).toEqual([
      "char_00000001",
      "char_00000003",
    ]);
    expect(deps.calls).not.toContain("speakerStats");
  });

  /** 名册里有、但很久没说话的人 —— 他必须**在**。 */
  it("名册里有但没说过话的角色不会被丢掉", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => [
        { character_id: "char_00000001", name: "云锦", realm: "冥界", zone: "渡口", scene: "石阶", detail: "", health: "Normal" },
        { character_id: "char_00000003", name: "剑修", realm: "冥界", zone: "渡口", scene: "石阶", detail: "", health: "Normal" },
      ]),
      getSpeakerStats: vi.fn(async () => [
        { character_id: "char_00000001", count: 5 },
      ]),
    });
    await enterSession(SESSION, deps);

    expect(deps.started[0].characters).toEqual([
      "char_00000001",
      "char_00000003",
    ]);
  });

  /** 磁盘上没有卡的**不在**名册里（CLI 遇到没有卡的 id 会直接报错退出）。 */
  it("磁盘上没有卡的角色不带进去（CLI 遇到它会直接退出）", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => [
        { character_id: "char_00000001", name: "云锦", realm: "冥界", zone: "渡口", scene: "石阶", detail: "", health: "Normal" },
        { character_id: "char_99999999", name: null, realm: "冥界", zone: "渡口", scene: "石阶", detail: "", health: "Normal" },
      ]),
    });
    await enterSession(SESSION, deps);

    expect(deps.started[0].characters).toEqual(["char_00000001"]);
  });

  /** 名册里的名字优先 —— 它来自那张卡本身。 */
  it("报给用户的名字来自名册", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => [
        { character_id: "char_00000001", name: "云锦", realm: "冥界", zone: "渡口", scene: "石阶", detail: "", health: "Normal" },
      ]),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.castNames).toEqual(["云锦"]);
    expect(result.castSource).toBe("roster");
  });

  /** 名册读不到 → 退到发言统计，并且**说明**这份名单可能不齐。 */
  it("名册读不到时退到发言统计，并说明这份名单不一定齐", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => {
        throw new Error("no active chat session");
      }),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(true);
    expect(deps.calls).toContain("speakerStats");
    expect(result.castSource).toBe("speakers");
    expect(result.message).toContain("可能不完整");
  });

  /** 名册和发言统计都空 → 兜底：带磁盘上第一个卡，并**说明**。 */
  it("查不到名册也查不到发言记录时退回磁盘上的第一个角色卡，并说明是兜底", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => []),
      getSpeakerStats: vi.fn(async () => []),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(true);
    expect(deps.started[0].characters).toEqual(["char_00000001"]);
    expect(result.castSource).toBe("fallback");
    expect(result.message).toContain("未读取到角色名册");
  });

  it("停不掉当前对话就不起新会话", async () => {
    const deps = makeDeps({
      stopChat: vi.fn(async () => {
        throw new Error("kill failed");
      }),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(false);
    expect(result.message).toContain("停不掉");
    expect(deps.started).toHaveLength(0);
  });

  it("没有玩家角色卡时不进入", async () => {
    const deps = makeDeps({
      getStartupInfo: vi.fn(async () => ({
        ...INFO,
        user_cards: [],
      })),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(false);
    expect(deps.started).toHaveLength(0);
  });

  it("磁盘上一个角色卡都没有时不进入", async () => {
    const deps = makeDeps({
      getSessionRoster: vi.fn(async () => []),
      getSpeakerStats: vi.fn(async () => []),
      getStartupInfo: vi.fn(async () => ({ ...INFO, characters: [] })),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(false);
    expect(deps.started).toHaveLength(0);
  });

  it("起会话失败时报告失败", async () => {
    const deps = makeDeps({
      startChat: vi.fn(async () => {
        throw new Error("no card for char_00000001");
      }),
    });
    const result = await enterSession(SESSION, deps);

    expect(result.ok).toBe(false);
    expect(result.message).toContain("进入世界失败");
  });
});
