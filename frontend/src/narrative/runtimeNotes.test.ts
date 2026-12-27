import { describe, it, expect } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useNarrativeStream, WORLD_CHANGING_DONE_SUFFIX } from "./useNarrativeStream";

/**
 * 问题 3：「…世界正在变化…」结算完成即消失（所有者原话：「变化完这条
 * 消息就应该完全不存在」）。
 *
 * 协议：后端开始结算时发 `@note …世界正在变化...`；结算**落地**时发
 * `@note …世界正在变化...（已结算）`。前端按 key（正文）存，收到结束
 * 信号就删掉同正文的那条，信号自己不显示。
 */
describe("运行时状态行：结算完成即消失", () => {
  const start = "…世界正在变化...";
  const done = `${start}${WORLD_CHANGING_DONE_SUFFIX}`;

  it("结束信号让那条进行中行完全不存在，信号自己也不显示", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendNote(start);
    });
    expect(result.current.runtimeNotes.map((n) => n.text)).toEqual([start]);

    act(() => {
      result.current.appendNote(done);
    });
    expect(result.current.runtimeNotes).toEqual([]);
  });

  it("结束信号找不到对应的进行中行时，什么都不显示也不报错", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendNote(done);
    });
    expect(result.current.runtimeNotes).toEqual([]);
  });

  it("按 key 存：同一正文的重复开始信号只占一条", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendNote(start);
      result.current.appendNote(start);
    });
    expect(result.current.runtimeNotes).toHaveLength(1);
  });

  it("结束信号只删它指名的那条，别的运行时行不受影响", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendNote("…导演点名中…");
      result.current.appendNote(start);
      result.current.appendNote(done);
    });
    expect(result.current.runtimeNotes.map((n) => n.text)).toEqual([
      "…导演点名中…",
    ]);
  });

  it("后端与前端钉的是同一个后缀字面值", () => {
    // 两边各自有测试钉这个字面：后端 chat.rs 的 WORLD_CHANGING_DONE_SUFFIX，
    // 这里是前端的。改动任何一边，两边至少一边转红。
    expect(WORLD_CHANGING_DONE_SUFFIX).toBe("（已结算）");
  });
});

/**
 * 2026-12-26 所有者：「→ … 移动成功」显示在随后几位角色的回复之后，看起来像
 * 说完话才动的。状态行要钉在到达那一刻的最后一条消息之后。
 */
describe("运行时状态行：钉在到达时的位置", () => {
  it("记下到达时最后一条消息；之后的回复不改变它的位置", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendOutput("拉斐尔", "跟紧我。", "T-1", "char_00000001");
    });
    const anchor = result.current.messages[result.current.messages.length - 1].id;
    act(() => {
      result.current.appendNote("→ user_00000002 移动成功");
    });
    act(() => {
      result.current.appendOutput("乌列", "（合上簿子）", "T-2", "char_00000002");
    });

    const note = result.current.runtimeNotes.find((n) => n.text.includes("移动成功"));
    expect(note?.afterId).toBe(anchor);
  });

  it("说到一半的流式气泡不当锚点", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));

    act(() => {
      result.current.appendOutput("拉斐尔", "跟紧我。", "T-1", "char_00000001");
    });
    const anchor = result.current.messages[0].id;
    act(() => {
      result.current.appendStream("char_00000002", "乌列", "我", false);
    });
    act(() => {
      result.current.appendNote("→ char_00000003 跟到了");
    });
    expect(result.current.runtimeNotes[0].afterId).toBe(anchor);
  });

  it("还没有消息时没有锚点，画在流的最下面", () => {
    const { result } = renderHook(() => useNarrativeStream(null, true, {}));
    act(() => {
      result.current.appendNote("→ user_00000002 移动成功");
    });
    expect(result.current.runtimeNotes[0].afterId).toBeNull();
  });
});
