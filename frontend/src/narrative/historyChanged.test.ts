import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import {
  useNarrativeStream,
  WORLD_CHANGING_DONE_SUFFIX,
  HISTORY_CHANGED_NOTE,
} from "./useNarrativeStream";

/**
 * 撤回 / 重发 / 改写之后，界面上**旧的那一轮必须消失**。
 *
 * 所有者原话：「`/retry` 完你的前端还是显示了上一轮，OOC 就是 OOC 了，
 * 不能把问题藏起来」。
 *
 * 机制：后端撤回之后发一条 `@note history-changed`，前端认出它就**重读一次
 * 历史** —— 作废的旧行由后端 `recent_turns` 过滤掉（它过滤 `superseded_by`
 * 非空的行）。前端**不自己算**「哪些行该删」：那份清单会跟后端的过滤规则
 * 分叉。
 */

const getSessionHistory = vi.fn();
const groupTurns = vi.fn();

vi.mock("../api", async () => {
  const actual = await vi.importActual<typeof import("../api")>("../api");
  return {
    ...actual,
    getSessionHistory: (...args: unknown[]) => getSessionHistory(...args),
    getSessionHistoryPage: async (...args: unknown[]) => ({
      messages: await getSessionHistory(...args),
      hasMore: false,
      firstSeq: null,
    }),
    groupTurns: (...args: unknown[]) => groupTurns(...args),
  };
});

beforeEach(() => {
  getSessionHistory.mockReset();
  groupTurns.mockReset();
  groupTurns.mockResolvedValue([]);
  // 第一次（挂载）读到旧的一轮；重拉之后读到撤回后的版本。
  getSessionHistory
    .mockResolvedValueOnce([
      {
        text: "旧的一轮",
        character_name: "鬼差",
        turn_id: "T-1",
        speaker_id: "char_00000003",
      },
    ])
    .mockResolvedValue([
      {
        text: "新的一轮",
        character_name: "吟游诗人",
        turn_id: "T-2",
        speaker_id: "char_00000004",
      },
    ]);
});

describe("撤回之后界面重读历史", () => {
  it("收到 history-changed 就重新读一次历史", async () => {
    const { result } = renderHook(() => useNarrativeStream("story_1", true, {}));

    await waitFor(() => {
      expect(result.current.messages.map((m) => m.text)).toEqual(["旧的一轮"]);
    });
    const callsBefore = getSessionHistory.mock.calls.length;

    act(() => {
      result.current.appendNote(HISTORY_CHANGED_NOTE);
    });

    await waitFor(() => {
      expect(getSessionHistory.mock.calls.length).toBeGreaterThan(callsBefore);
    });
  });

  it("重读之后，撤回的旧行不见了", async () => {
    // 这是「旧的不消失」那个 bug 的正脸：后端过滤掉了作废的行，
    // 界面重读一次就跟着对上了。
    const { result } = renderHook(() => useNarrativeStream("story_1", true, {}));

    await waitFor(() => {
      expect(result.current.messages.map((m) => m.text)).toEqual(["旧的一轮"]);
    });

    act(() => {
      result.current.appendNote(HISTORY_CHANGED_NOTE);
    });

    await waitFor(() => {
      expect(result.current.messages.map((m) => m.text)).toEqual(["新的一轮"]);
    });
    expect(result.current.messages.map((m) => m.text)).not.toContain("旧的一轮");
  });

  it("history-changed 自己不显示成一行字", async () => {
    // 它是给机器看的标记 —— 显示出来就是协议噪音。
    const { result } = renderHook(() => useNarrativeStream("story_1", true, {}));

    await waitFor(() => {
      expect(result.current.runtimeNotes).toEqual([]);
    });

    act(() => {
      result.current.appendNote(HISTORY_CHANGED_NOTE);
    });

    await waitFor(() => {
      expect(result.current.runtimeNotes).toEqual([]);
    });
  });

  it("别的 note 不触发重读", async () => {
    // 「世界正在变化」是状态行，不是「历史变了」——
    // 收到它就重拉历史会把正在进行的流冲掉。
    const { result } = renderHook(() => useNarrativeStream("story_1", true, {}));

    await waitFor(() => {
      expect(result.current.messages.length).toBe(1);
    });
    const callsBefore = getSessionHistory.mock.calls.length;

    act(() => {
      result.current.appendNote("…世界正在变化...");
    });

    await waitFor(() => {
      expect(result.current.runtimeNotes.map((n) => n.text)).toEqual(["…世界正在变化..."]);
    });
    expect(getSessionHistory.mock.calls.length).toBe(callsBefore);
  });
});

describe("结算完成即消失（原有行为，不能被这条改动碰坏）", () => {
  const start = "…世界正在变化...";
  const done = `${start}${WORLD_CHANGING_DONE_SUFFIX}`;

  it("结束信号让那条进行中行完全不存在", async () => {
    const { result } = renderHook(() => useNarrativeStream("story_1", true, {}));

    act(() => {
      result.current.appendNote(start);
    });
    expect(result.current.runtimeNotes.map((n) => n.text)).toEqual([start]);

    act(() => {
      result.current.appendNote(done);
    });
    expect(result.current.runtimeNotes).toEqual([]);
  });
});
