import { describe, it, expect } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useNarrativeStream } from "./useNarrativeStream";

/**
 * Hark 阻塞项 #3：思考点的名字必须来自真实名册，不是消息回溯。
 *
 * 回溯消息的做法在「开局第一个发言者」上必然失效 —— 他还没说过话，
 * 就没有消息可取名字，思考点整个不显示。这组测试锁死这一点：
 * speaker-change 到达时 messages 还是空的，名字仍必须能取到。
 *
 * useNarrativeStream 在 sessionId 为 null 时不发请求，所以这里用 null，
 * 只验证「名字从 roster 来」这一条。
 */
describe("useNarrativeStream 思考点名册", () => {
  it("开局第一个发言者：还没有任何消息，名字仍从名册取到", () => {
    const roster = { char_001: "剑修", char_002: "云锦" };
    const { result } = renderHook(() => useNarrativeStream(null, true, roster));

    // 一条消息都没有 —— 回溯法在这里必然拿不到名字。
    expect(result.current.messages).toHaveLength(0);

    // 导演选中第一个人（开局第一句话就是他说）。
    act(() => result.current.setSpeaker("char_001"));

    expect(result.current.typingCharacterId).toBe("char_001");
    expect(result.current.typingCharacterName).toBe("剑修");
  });

  it("名册里没有这个 id 时返回 null，不编名字", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));
    act(() => result.current.setSpeaker("char_999"));
    expect(result.current.typingCharacterId).toBe("char_999");
    expect(result.current.typingCharacterName).toBeNull();
  });

  it("该角色说过话之后，名字仍然来自名册而不是消息", () => {
    const roster = { char_001: "剑修" };
    const { result } = renderHook(() => useNarrativeStream(null, true, roster));

    // 收到一条台词（带 speaker_id），然后导演又选中他。
    act(() => {
      result.current.appendOutput("剑修", "无妨。", "t_1", "char_001");
      result.current.setSpeaker("char_001");
    });

    expect(result.current.typingCharacterName).toBe("剑修");
  });

  it("换人时思考点跟着换，不会停留在上一个人", () => {
    const roster = { char_001: "剑修", char_002: "云锦" };
    const { result } = renderHook(() => useNarrativeStream(null, true, roster));

    act(() => result.current.setSpeaker("char_001"));
    expect(result.current.typingCharacterName).toBe("剑修");

    act(() => result.current.setSpeaker("char_002"));
    expect(result.current.typingCharacterName).toBe("云锦");
  });
});

/**
 * 运行时状态行（`chat-note`）：`…世界正在变化...` 这类进程自己打印的行。
 *
 * 它**不是**任何角色说的话，所以不能进 messages：进了就会被当作台词渲染，
 * 早先甚至被当成上一条回复的续行接进角色正文。
 */
describe("useNarrativeStream 运行时行", () => {
  it("appendNote 收进 runtimeNotes，不进 messages", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => result.current.appendNote("…世界正在变化..."));

    expect(result.current.runtimeNotes.map((n) => n.text)).toEqual([
      "…世界正在变化...",
    ]);
    expect(result.current.messages).toHaveLength(0);
  });

  it("空文本不产出运行时行", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));
    act(() => result.current.appendNote(""));
    expect(result.current.runtimeNotes).toHaveLength(0);
  });

  it("多次到达按顺序累积", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));
    act(() => {
      result.current.appendNote("第一次");
      result.current.appendNote("第二次");
    });
    expect(result.current.runtimeNotes.map((n) => n.text)).toEqual([
      "第一次",
      "第二次",
    ]);
  });
});

/**
 * 输入框禁用是 `running` 和 `sessionId` 的**派生值**，不是 state。
 *
 * 之前是一个 `noSession` state：挂载时 `running === false` 就置 true，
 * 之后再没有代码把它改回 false。于是一次「没有对话」就把输入框永久锁死，
 * 即使后来真的开了局 —— 那正是「对话已开始」但输入框仍禁用的那个 bug。
 */
describe("输入框禁用是派生的", () => {
  it("开局后（running true 且有 sessionId）可用", () => {
    const { result } = renderHook(() =>
      useNarrativeStream("story_00000042", true, {}),
    );
    expect(result.current.noSession).toBe(false);
  });

  it("没在跑时禁用", () => {
    const { result } = renderHook(() => useNarrativeStream(null, false, {}));
    expect(result.current.noSession).toBe(true);
  });

  it("running 还没查到时禁用，但查到就解禁（不留在旧状态）", () => {
    const { result, rerender } = renderHook(
      ({ running, sid }: { running: boolean | null; sid: string | null }) =>
        useNarrativeStream(sid, running, {}),
      { initialProps: { running: null as boolean | null, sid: null as string | null } },
    );
    expect(result.current.noSession, "还没查到时先禁用").toBe(true);

    // 后端说在跑，且给得出会话 —— 应该解禁。
    rerender({ running: true, sid: "story_00000042" });
    expect(result.current.noSession).toBe(false);
  });

  it("新会话读历史失败时仍可用（错误另行显示，不锁输入框）", async () => {
    // sessionId 有值但 get_session_history / group_turns 会抛（无后端）。
    const { result } = renderHook(() => useNarrativeStream("story_x", true, {}));
    // 让 reload 的异步失败跑完。
    await act(async () => {
      await new Promise((r) => setTimeout(r, 50));
    });
    expect(result.current.noSession).toBe(false);
    expect(result.current.error).toBeTruthy();
  });
});
