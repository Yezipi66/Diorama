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
